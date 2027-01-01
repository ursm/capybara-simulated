// A 2D context's drawing state (HTML §4.12.5.1.1 "the canvas state"): the current transformation matrix, the clipping
// region, the compositing, line, shadow, fill / stroke and text styles — each attribute's setter ignoring a value out of
// its range as the spec has it — and the stack `save()` pushes it onto and `restore()` pops it off. A context's object
// holds a handle on V8's C++ heap (`__dom.CanvasStateBase`, as a range's does: ranges.rs) that owns the state; the paint
// objects of its fill and stroke styles — a gradient, a pattern, the same object reading back — and its clip mask are
// references it traces, the current state's and each saved one's. Drawing reads it here (canvas.rs `draw`, the
// shapes and paths of canvas_path.rs): the bindings pack none of it.

use std::cell::{Cell, RefCell, UnsafeCell};

use crate::dom::NodeId;
use style::properties::ComputedValues;

use crate::cssom_decl::{AreaUnits, FontBase, FontBases};
use crate::dom::RealmArena;
use crate::style::StyleEngine;
use v8::cppgc::{GarbageCollected, Visitor};

// The wrapper tag `Object::wrap` / `unwrap` file the handle under (a node's is 1, a range's 2, an iterator's 3).
const TAG: u16 = 4;

// What marks an object as a canvas state's (its internal field 0).
static BRAND: u8 = 0;

// The drawing-state attributes, by the code the bindings name each with — CanvasRenderingContext2D's in the order its
// IDL lists them (canvas.js `CONTEXT_ATTRIBUTES`).
pub(crate) const GLOBAL_ALPHA: u32 = 0;
pub(crate) const COMPOSITE: u32 = 1;
pub(crate) const SMOOTHING: u32 = 2;
pub(crate) const SMOOTHING_QUALITY: u32 = 3;
pub(crate) const STROKE_STYLE: u32 = 4;
pub(crate) const FILL_STYLE: u32 = 5;
pub(crate) const SHADOW_OFFSET_X: u32 = 6;
pub(crate) const SHADOW_OFFSET_Y: u32 = 7;
pub(crate) const SHADOW_BLUR: u32 = 8;
pub(crate) const SHADOW_COLOR: u32 = 9;
pub(crate) const FILTER: u32 = 10;
pub(crate) const LINE_WIDTH: u32 = 11;
pub(crate) const LINE_CAP: u32 = 12;
pub(crate) const LINE_JOIN: u32 = 13;
pub(crate) const MITER_LIMIT: u32 = 14;
pub(crate) const LINE_DASH_OFFSET: u32 = 15;
pub(crate) const LANG: u32 = 16;
pub(crate) const FONT: u32 = 17;
pub(crate) const TEXT_ALIGN: u32 = 18;
pub(crate) const TEXT_BASELINE: u32 = 19;
pub(crate) const DIRECTION: u32 = 20;
pub(crate) const LETTER_SPACING: u32 = 21;
pub(crate) const FONT_KERNING: u32 = 22;
pub(crate) const FONT_STRETCH: u32 = 23;
pub(crate) const FONT_VARIANT_CAPS: u32 = 24;
pub(crate) const TEXT_RENDERING: u32 = 25;
pub(crate) const WORD_SPACING: u32 = 26;

// Each enumerated attribute's keywords — a setter takes one exactly (no case folding, no trimming) and ignores anything
// else — its value the index of one.
pub(crate) const COMPOSITE_OPS: [&str; 28] = [
    "source-over", "source-in", "source-out", "source-atop", "destination-over", "destination-in", "destination-out",
    "destination-atop", "copy", "xor", "lighter", "plus-lighter", "clear", "multiply", "screen", "overlay", "darken",
    "lighten", "color-dodge", "color-burn", "hard-light", "soft-light", "difference", "exclusion", "hue", "saturation",
    "color", "luminosity",
];
const QUALITIES: [&str; 3] = ["low", "medium", "high"];
pub(crate) const CAPS: [&str; 3] = ["butt", "round", "square"];
pub(crate) const JOINS: [&str; 3] = ["miter", "round", "bevel"];
pub(crate) const ALIGNS: [&str; 5] = ["start", "end", "left", "right", "center"];
pub(crate) const BASELINES: [&str; 6] = ["top", "hanging", "middle", "alphabetic", "ideographic", "bottom"];
pub(crate) const DIRECTIONS: [&str; 3] = ["ltr", "rtl", "inherit"];
pub(crate) const KERNINGS: [&str; 3] = ["auto", "normal", "none"];
const STRETCHES: [&str; 9] = [
    "normal", "ultra-condensed", "extra-condensed", "condensed", "semi-condensed", "semi-expanded", "expanded",
    "extra-expanded", "ultra-expanded",
];
// …each the stretch it is, in percent (CSS Fonts 4 §2.3).
const STRETCH_PERCENTS: [f64; 9] = [100.0, 50.0, 62.5, 75.0, 87.5, 112.5, 125.0, 150.0, 200.0];
pub(crate) const VARIANT_CAPS: [&str; 7] = ["normal", "small-caps", "all-small-caps", "petite-caps", "all-petite-caps", "unicase", "titling-caps"];
const RENDERINGS: [&str; 4] = ["auto", "optimizeSpeed", "optimizeLegibility", "geometricPrecision"];

// A colour as a canvas keeps it: its sRGB bytes and alpha — and, for one written in a CSS Color 4 form, the
// serialization it reads back as.
#[derive(Clone, PartialEq)]
pub(crate) struct Color {
    pub(crate) rgb: [u8; 3],
    pub(crate) a: f64,
    css: Option<String>,
}

impl Color {
    // A computed colour as a canvas keeps it: its sRGB bytes, and a Color 4 one's serialization.
    pub(crate) fn of(color: style::color::AbsoluteColor) -> Color {
        use style_traits::ToCss;
        let srgb = color.to_color_space(style::color::ColorSpace::Srgb);
        let [r, g, b, _] = *srgb.raw_components();
        // (…in its own precision, as its serialization rounds it)
        let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        let css = (!color.is_legacy_syntax()).then(|| color.to_css_string());
        Color { rgb: [byte(r), byte(g), byte(b)], a: f64::from(color.alpha).clamp(0.0, 1.0), css }
    }
    pub(crate) const fn rgba(rgb: [u8; 3], a: f64) -> Color {
        Color { rgb, a, css: None }
    }
    const fn opaque_black() -> Color {
        Color::rgba([0, 0, 0], 1.0)
    }
    const fn transparent_black() -> Color {
        Color::rgba([0, 0, 0], 0.0)
    }
    // HTML "serialization of a color" as a canvas writes it: a Color 4 one as written; an opaque one (its alpha byte 255)
    // `#rrggbb`; else `rgba(r, g, b, a)`, its alpha the shortest decimal of its byte (Chrome and Firefox: `#ff000080`
    // reads `rgba(255, 0, 0, 0.5)`).
    fn serialize(&self) -> String {
        if let Some(css) = &self.css {
            return css.clone();
        }
        let [r, g, b] = self.rgb;
        let byte = (self.a * 255.0).round();
        if byte >= 255.0 {
            return format!("#{r:02x}{g:02x}{b:02x}");
        }
        format!("rgba({r}, {g}, {b}, {})", crate::numbers::to_js_string(serialize_alpha(byte / 255.0)))
    }
}

// An alpha as CSS serializes one: the fewest decimals (up to two, else three) that round to the same byte.
fn serialize_alpha(a: f64) -> f64 {
    let byte = (a * 255.0).round();
    for places in [1, 2] {
        let candidate: f64 = format!("{a:.places$}").parse().unwrap_or(a);
        if (candidate * 255.0).round() == byte {
            return candidate;
        }
    }
    format!("{a:.3}").parse().unwrap_or(a)
}

// The `font`, as its setter computed it (cssom_decl.rs `canvas_font`).
#[derive(Clone)]
pub(crate) struct Font {
    pub(crate) css: String,
    pub(crate) px: f64,
    pub(crate) weight: f64,
    pub(crate) slant: crate::font_faces::Slant,
    pub(crate) small_caps: bool,
    pub(crate) family: String,
}

// The settings a context was made with (CanvasRenderingContext2DSettings, its binding's to convert), which nothing
// changes afterwards: not `reset()`, and not a resize, which reset its bitmap and its drawing state alone.
const COLOR_SPACES: [&str; 4] = ["srgb", "srgb-linear", "display-p3", "display-p3-linear"];
const DISPLAY_P3: u8 = 2;
const COLOR_TYPES: [&str; 2] = ["unorm8", "float16"];
struct Settings {
    alpha: bool,
    color_space: u8,
    color_type: u8,
    desynchronized: bool,
    will_read_frequently: bool,
}

impl Settings {
    // CanvasRenderingContext2DSettings' defaults: an opaque-capable sRGB bitmap of bytes — what a context made with no
    // dictionary has, and the painter's surface (`surface`).
    const DEFAULT: Settings = Settings { alpha: true, color_space: 0, color_type: 0, desynchronized: false, will_read_frequently: false };
    // The converted dictionary's members, each keyword one of its enum's.
    fn of(scope: &mut v8::PinScope<'_, '_>, dictionary: v8::Local<'_, v8::Value>) -> Settings {
        let object = v8::Local::<v8::Object>::try_from(dictionary).ok();
        let mut flag = |name: &str| object.and_then(|o| crate::dom::member(scope, o, name)).is_some_and(|v| v.is_true());
        let (alpha, desynchronized, will_read_frequently) = (flag("alpha"), flag("desynchronized"), flag("willReadFrequently"));
        let mut keyword = |name: &str, list: &[&str]| {
            let given = object.and_then(|o| crate::dom::member(scope, o, name)).map(|v| v.to_rust_string_lossy(scope));
            given.and_then(|k| list.iter().position(|c| *c == k)).unwrap_or(0) as u8
        };
        let (color_space, color_type) = (keyword("colorSpace", &COLOR_SPACES), keyword("colorType", &COLOR_TYPES));
        Settings { alpha, color_space, color_type, desynchronized, will_read_frequently }
    }
    fn color_space(&self) -> &'static str {
        COLOR_SPACES[self.color_space as usize]
    }
}

// The state but the objects it traces.
#[derive(Clone)]
pub(crate) struct State {
    pub(crate) m: [f64; 6],
    pub(crate) alpha: f64,
    pub(crate) composite: u8,
    pub(crate) smoothing: bool,
    smoothing_quality: u8,
    pub(crate) line_width: f64,
    pub(crate) cap: u8,
    pub(crate) join: u8,
    pub(crate) miter: f64,
    pub(crate) dash: Vec<f64>,
    pub(crate) dash_offset: f64,
    pub(crate) shadow_blur: f64,
    pub(crate) shadow_x: f64,
    pub(crate) shadow_y: f64,
    pub(crate) shadow: Color,
    pub(crate) fill: Color,
    pub(crate) stroke: Color,
    // (none: `none`)
    pub(crate) filter: Option<std::rc::Rc<crate::canvas_filter::CanvasFilter>>,
    lang: String,
    pub(crate) font: Font,
    pub(crate) align: u8,
    pub(crate) baseline: u8,
    pub(crate) direction: u8,
    pub(crate) letter_spacing: String,
    pub(crate) word_spacing: String,
    pub(crate) kerning: u8,
    stretch: u8,
    pub(crate) variant_caps: u8,
    rendering: u8,
}

impl State {
    pub(crate) fn op(&self) -> crate::canvas::Op {
        crate::canvas::Op::parse(COMPOSITE_OPS[usize::from(self.composite)])
    }
}

impl Default for State {
    fn default() -> State {
        State {
            m: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            alpha: 1.0,
            composite: 0,
            smoothing: true,
            smoothing_quality: 0,
            line_width: 1.0,
            cap: 0,
            join: 0,
            miter: 10.0,
            dash: Vec::new(),
            dash_offset: 0.0,
            shadow_blur: 0.0,
            shadow_x: 0.0,
            shadow_y: 0.0,
            shadow: Color::transparent_black(),
            fill: Color::opaque_black(),
            stroke: Color::opaque_black(),
            filter: None,
            lang: "inherit".into(),
            font: default_font(),
            align: 0,
            baseline: 3,
            direction: 2,
            letter_spacing: "0px".into(),
            word_spacing: "0px".into(),
            kerning: 0,
            stretch: 0,
            variant_caps: 0,
            rendering: 0,
        }
    }
}

fn default_font() -> Font {
    match crate::cssom_decl::canvas_font("10px sans-serif", || unreachable!("an absolute size asks no bases")) {
        Some(f) => Font { css: f.css, px: f.px, weight: f.weight, slant: f.slant, small_caps: f.small_caps, family: f.family },
        None => Font { css: "10px sans-serif".into(), px: 10.0, weight: 400.0, slant: crate::font_faces::Slant::NORMAL, small_caps: false, family: "sans-serif".into() },
    }
}

// The objects a state traces: its fill style's and stroke style's (a gradient or a pattern, else none) and its clip
// mask (none: no clip).
pub(crate) const FILL: usize = 0;
pub(crate) const STROKE: usize = 1;
pub(crate) const CLIP: usize = 2;

pub(crate) struct CanvasStateHandle {
    settings: Settings,
    state: RefCell<State>,
    refs: [UnsafeCell<v8::TracedReference<v8::Object>>; 3],
    // The states `save()` pushed, each with whether it has objects — those it has three a state in one array on V8's
    // heap, which the handle traces through a reference of its own: the collector reads only fixed fields of the
    // handle, whatever the stack does.
    stack: RefCell<Vec<(State, bool)>>,
    saved: UnsafeCell<v8::TracedReference<v8::Object>>,
    // The canvas's bitmap (a Uint8ClampedArray of its width × height RGBA pixels, in its colour space), the context's
    // own — none until something is drawn, and none again once the canvas is reset or resized — which every draw writes
    // and every read of the canvas as a source reads (`readable_bitmap`). On V8's heap, so the collector counts it.
    bitmap: UnsafeCell<v8::TracedReference<v8::Object>>,
    // Its size, which HTML's "set bitmap dimensions" sets as the canvas is resized (`canvasResize`): no area where no
    // bitmap of the canvas's size can be allocated (as a browser, which draws nothing into one) — a size an
    // [EnforceRange] unsigned long long admits, past any typed array.
    size: Cell<[usize; 2]>,
    // The bitmap's origin-clean flag: false once a source that is not origin-clean — a cross-origin image whose bytes
    // are not CORS-approved, a tainted canvas or bitmap, a pattern made of one — was drawn or set as a paint, which
    // getImageData / toDataURL / toBlob then refuse with a SecurityError. Not drawing state, and nothing sets it true
    // again (HTML §4.12.5.1.2): `restore()`, `reset()` and a resize keep it — a resize as the spec and Firefox, where
    // Chrome cleans the bitmap (measured).
    origin_clean: Cell<bool>,
    // The colour space its bitmap holds, by its index in `COLOR_SPACES`: its settings', but a transferred bitmap's own.
    color_space: Cell<u8>,
    // A `bitmaprenderer` context's: whether its output bitmap is one a script transferred to it ("valid", HTML
    // §4.12.5.2.2), as large as that is, and whether it is shown over opaque black (its alpha flag false).
    transferred: Cell<bool>,
    opaque: bool,
    // The canvas element's direction as last read (`inherited_rtl`), with the element, its realm and that realm's
    // generations it was read at: a text op of a state whose `direction` inherits — the default — asks it every time.
    direction_read: Cell<Option<((NodeId, i32, [u32; 6]), bool)>>,
    // An OffscreenCanvas's, which a `<canvas>` shows (HTML §4.12.5.3 "placeholder canvas element"): whether what it draws is
    // to be pushed there, the canvas itself, which the rendering update that pushes it is told — and the direction it
    // inherits, that element's directionality as it gave up its control.
    shown: Cell<Shown>,
    offscreen: UnsafeCell<v8::TracedReference<v8::Object>>,
    inherited_rtl: Cell<bool>,
}

// Whether a `<canvas>` elsewhere shows a context's bitmap: none does; one shows it as it is, or is owed what was drawn since
// at the next rendering update of the realm its OffscreenCanvas is of.
#[derive(Clone, Copy)]
enum Shown {
    Nowhere,
    AsIs(i32),
    Owed(i32),
}

unsafe impl GarbageCollected for CanvasStateHandle {
    fn trace(&self, visitor: &mut Visitor) {
        for r in self.refs.iter().chain([&self.saved, &self.bitmap, &self.offscreen]) {
            // SAFETY: the collector reads the reference as TracedReference's barriers allow; nothing here hands one out.
            visitor.trace(unsafe { &*r.get() });
        }
    }
    fn get_name(&self) -> &'static std::ffi::CStr {
        c"CanvasStateHandle"
    }
}

impl CanvasStateHandle {
    pub(crate) fn state(&self) -> std::cell::Ref<'_, State> {
        self.state.borrow()
    }
    pub(crate) fn size(&self) -> [usize; 2] {
        self.size.get()
    }
    // The bitmap no longer origin-clean.
    pub(crate) fn taint(&self) {
        self.origin_clean.set(false);
    }
    pub(crate) fn origin_clean(&self) -> bool {
        self.origin_clean.get()
    }
    // What it says of its bitmap as an image source (canvas_image.rs): whether it is origin-clean, and whether anything was
    // drawn into it (none: transparent black).
    pub(crate) fn source_facts(&self, scope: &mut v8::PinScope<'_, '_>) -> (bool, bool) {
        (self.origin_clean.get(), !self.settings.alpha || !self.bitmap(scope).is_undefined())
    }
    // The colour space its bitmap holds, by its index in `COLOR_SPACES` (canvas.rs `Space::of_code`).
    pub(crate) fn color_space_code(&self) -> u8 {
        self.color_space.get()
    }
    // The size of the bitmap a script transferred to it, whatever its canvas's is.
    pub(crate) fn transferred_size(&self) -> Option<[usize; 2]> {
        self.transferred.get().then(|| self.size.get())
    }
    // Whether the canvas shows its bitmap over opaque black — which a script that reads the canvas does not get (Chrome).
    pub(crate) fn shown_opaque(&self) -> bool {
        self.opaque
    }
    // Whether its bitmap has an alpha channel: none has it fixed at opaque.
    pub(crate) fn alpha(&self) -> bool {
        self.settings.alpha
    }
    // Its bitmap as it stands — undefined for none yet, which reads as its initial pixels.
    pub(crate) fn bitmap<'s>(&self, scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
        // SAFETY: the main thread reads the reference; nothing else writes it meanwhile.
        unsafe { (*self.bitmap.get()).get(scope) }.map_or_else(|| v8::undefined(scope).into(), Into::into)
    }
    // …for what takes its pixels whole (a draw of the canvas as an image, a screenshot): undefined for transparent black,
    // whoever asks has that to itself; a bitmap with its alpha `false` "starts off as opaque black instead of transparent
    // black", made here as it is asked for.
    pub(crate) fn readable_bitmap<'s>(&self, scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
        if self.settings.alpha {
            return self.bitmap(scope);
        }
        self.made_bitmap(scope).ok().flatten().unwrap_or_else(|| v8::undefined(scope).into())
    }
    // …what an operation draws into, which the canvas that shows it is owed.
    pub(crate) fn drawable_bitmap<'s>(&self, scope: &mut v8::PinScope<'s, '_>) -> Result<Option<v8::Local<'s, v8::Value>>, crate::canvas::Oom> {
        self.changed(scope);
        self.made_bitmap(scope)
    }
    // Its bitmap changed, which a `<canvas>` elsewhere may show: owed it at the next rendering update.
    fn changed(&self, scope: &mut v8::PinScope<'_, '_>) {
        let Shown::AsIs(realm) = self.shown.get() else { return };
        // SAFETY: as `bitmap`.
        let Some(canvas) = (unsafe { (*self.offscreen.get()).get(scope) }) else { return };
        self.shown.set(Shown::Owed(realm));
        let canvas = v8::Global::new(scope, canvas);
        crate::timers::owe_canvas(scope, realm, canvas);
    }
    // …made now, of its initial pixels, where it has none — none for a bitmap of no area.
    fn made_bitmap<'s>(&self, scope: &mut v8::PinScope<'s, '_>) -> Result<Option<v8::Local<'s, v8::Value>>, crate::canvas::Oom> {
        let [w, h] = self.size.get();
        if w == 0 || h == 0 {
            return Ok(None);
        }
        // SAFETY: as `bitmap`.
        if let Some(kept) = unsafe { (*self.bitmap.get()).get(scope) } {
            return Ok(Some(kept.into()));
        }
        let made = crate::dom::zeroed_clamped_array(scope, w * h * 4).ok_or(crate::canvas::Oom)?;
        if !self.settings.alpha {
            if let Some(pixels) = crate::canvas::bytes_mut(made) {
                pixels.chunks_exact_mut(4).for_each(|px| px[3] = 255);
            }
        }
        // SAFETY: the main thread writes the reference.
        unsafe { (*self.bitmap.get()).reset(scope, v8::Local::<v8::Object>::try_from(made).ok()) };
        Ok(Some(made))
    }
    // …`pixels` of it in the encoded colour space an ImageBitmap keeps them in.
    fn encode(&self, pixels: v8::Local<'_, v8::Value>) {
        let space = crate::canvas::Space::of_code(self.color_space_code());
        if let Some(pixels) = crate::canvas::bytes_mut(pixels) {
            crate::canvas::convert_buffer(space, space.encoded(), pixels);
        }
    }
    // The object the current state traces in `slot` (`FILL`, `STROKE`, `CLIP`).
    pub(crate) fn object<'s>(&self, scope: &mut v8::PinScope<'s, '_>, slot: usize) -> Option<v8::Local<'s, v8::Object>> {
        // SAFETY: the main thread reads the reference; nothing else writes it meanwhile.
        unsafe { (*self.refs[slot].get()).get(scope) }
    }
    pub(crate) fn set_object(&self, scope: &mut v8::PinScope<'_, '_>, slot: usize, object: Option<v8::Local<'_, v8::Object>>) {
        // SAFETY: as `object`.
        unsafe { (*self.refs[slot].get()).reset(scope, object) };
    }
    // The array the saved states' objects are in, made where there is none yet.
    fn saved<'s>(&self, scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Array> {
        // SAFETY: the main thread reads and writes the reference.
        let kept = unsafe { (*self.saved.get()).get(scope) }.and_then(|o| v8::Local::<v8::Array>::try_from(o).ok());
        kept.unwrap_or_else(|| {
            let made = v8::Array::new(scope, 0);
            // SAFETY: as above.
            unsafe { (*self.saved.get()).reset(scope, Some(made.into())) };
            made
        })
    }
    // The CTM set to `m`, as `setTransform` does: kept where a number of it is not finite.
    pub(crate) fn set_matrix(&self, m: [f64; 6]) {
        if m.iter().all(|v| v.is_finite()) {
            self.state.borrow_mut().m = m;
        }
    }
    // Its `globalAlpha`, set.
    pub(crate) fn set_alpha(&self, alpha: f64) {
        self.state.borrow_mut().alpha = alpha;
    }
    // …and its `globalCompositeOperation`, one of `COMPOSITE_OPS`.
    pub(crate) fn set_op(&self, op: &str) {
        self.state.borrow_mut().composite = COMPOSITE_OPS.iter().position(|o| *o == op).unwrap_or(0) as u8;
    }
    // The fill style set to a colour, as `fillStyle` does: its gradient or pattern, where it had one, let go of.
    pub(crate) fn set_fill(&self, scope: &mut v8::PinScope<'_, '_>, color: Color) {
        self.state.borrow_mut().fill = color;
        self.set_object(scope, FILL, None);
    }
    // "Push a copy of the current drawing state onto the drawing state stack."
    pub(crate) fn save(&self, scope: &mut v8::PinScope<'_, '_>) {
        let objects = [0, 1, 2].map(|slot| self.object(scope, slot));
        // (…none kept for a state with no paint object and no clip, as most are)
        let any = objects.iter().any(Option::is_some);
        if any {
            let saved = self.saved(scope);
            // (…own data properties, whatever setters a page put on `Array.prototype`)
            for object in objects {
                let object: v8::Local<'_, v8::Value> = object.map_or_else(|| v8::null(scope).into(), Into::into);
                let index = v8::Integer::new_from_unsigned(scope, saved.length()).to_string(scope).expect("an index");
                saved.create_data_property(scope, index.into(), object);
            }
        }
        self.stack.borrow_mut().push((self.state.borrow().clone(), any));
    }
    // "Pop the top entry in the drawing state stack, and reset the drawing state it describes" — none: nothing.
    pub(crate) fn restore(&self, scope: &mut v8::PinScope<'_, '_>) {
        let Some((state, any)) = self.stack.borrow_mut().pop() else { return };
        *self.state.borrow_mut() = state;
        if !any {
            for slot in 0..3 {
                self.set_object(scope, slot, None);
            }
            return;
        }
        let saved = self.saved(scope);
        let base = saved.length().saturating_sub(3);
        for slot in 0..3 {
            let object = saved.get_index(scope, base + slot as u32).and_then(|v| v8::Local::<v8::Object>::try_from(v).ok());
            self.set_object(scope, slot, object);
        }
        let length = v8::String::new(scope, "length").expect("a short string");
        let shorter = v8::Integer::new_from_unsigned(scope, base);
        saved.set(scope, length.into(), shorter.into());
    }
    // "Reset the rendering context to its default state": the bitmap transparent black, the stack emptied, every
    // attribute its default, no clip — not the settings, and not the origin-clean flag.
    fn reset(&self, scope: &mut v8::PinScope<'_, '_>) {
        // SAFETY: the main thread writes the references.
        unsafe { (*self.bitmap.get()).reset(scope, None) };
        self.stack.borrow_mut().clear();
        *self.state.borrow_mut() = State::default();
        for slot in 0..3 {
            self.set_object(scope, slot, None);
        }
        // SAFETY: as above.
        unsafe { (*self.saved.get()).reset(scope, None) };
    }
}

// The size a bitmap of a canvas's `size` has: no area where its bytes are past any array's.
fn bitmap_size([w, h]: [f64; 2]) -> [usize; 2] {
    if w * h * 4.0 > crate::canvas_image::MAX_IMAGE_BYTES as f64 { [0, 0] } else { [w as usize, h as usize] }
}

// The constructor a context's state object is made with (`new __dom.CanvasStateBase(settings, width, height, canvas, opaque)`, a
// converted CanvasRenderingContext2DSettings, its canvas's size, its canvas and `opaque`): branded, a wrapper of a fresh handle in
// the default state — a `<canvas>`'s recorded as its context (`context_of`).
fn construct(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if args.new_target().is_undefined() {
        return;
    }
    let obj = args.this();
    let size = [1, 2].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    let settings = Settings::of(scope, args.get(0));
    let opaque = args.get(4).is_true();
    wrap(scope, obj, settings, size, opaque);
    if let Some(canvas) = crate::node_handle::nid_of(scope, args.get(3)) {
        let context = v8::Weak::new(scope, obj);
        let arena = &mut crate::dom::dom(scope).arena;
        arena.canvas_contexts.insert(canvas, context);
        if let Some(state) = arena.get(canvas).map(|n| n.realm).and_then(|cid| arena.realm_state_mut(cid)) {
            state.paint_timing.look_again();
        }
    }
}
// …an object of the template's branded and made the wrapper of a fresh handle of `settings` in the default state, over a
// bitmap of `size`.
fn wrap(scope: &mut v8::PinScope<'_, '_>, obj: v8::Local<'_, v8::Object>, settings: Settings, size: [f64; 2], opaque: bool) {
    let brand = v8::External::new(scope, std::ptr::addr_of!(BRAND) as *mut std::ffi::c_void);
    obj.set_internal_field(0, brand.into());
    let handle = CanvasStateHandle {
        color_space: Cell::new(settings.color_space),
        settings,
        size: Cell::new(bitmap_size(size)),
        state: RefCell::new(State::default()),
        refs: [(); 3].map(|_| UnsafeCell::new(v8::TracedReference::empty())),
        stack: RefCell::new(Vec::new()),
        saved: UnsafeCell::new(v8::TracedReference::empty()),
        bitmap: UnsafeCell::new(v8::TracedReference::empty()),
        origin_clean: Cell::new(true),
        transferred: Cell::new(false),
        opaque,
        direction_read: Cell::new(None),
        shown: Cell::new(Shown::Nowhere),
        offscreen: UnsafeCell::new(v8::TracedReference::empty()),
        inherited_rtl: Cell::new(false),
    };
    let heap = scope.get_cpp_heap().expect("CanvasStateBase is installed only on an isolate with a C++ heap");
    // SAFETY: the handle is moved onto the cppgc heap and its pointer straight into the wrapper, which traces it.
    unsafe {
        let ptr = v8::cppgc::make_garbage_collected(heap, handle);
        v8::Object::wrap::<TAG, CanvasStateHandle>(scope, obj, &ptr);
    }
}

// The painter's surface (paint.rs): a state of the default settings over a bitmap of `width` × `height`, of no canvas —
// its object, which keeps it, and its handle; none on an isolate with no C++ heap.
pub(crate) fn surface<'s>(scope: &mut v8::PinScope<'s, '_>, width: f64, height: f64) -> Option<(v8::Local<'s, v8::Object>, &'s CanvasStateHandle)> {
    let obj = template(scope)?.instance_template(scope).new_instance(scope)?;
    wrap(scope, obj, Settings::DEFAULT, [width, height], false);
    Some((obj, handle(scope, obj.into())?))
}

// The state of the 2D context of the `<canvas>` `canvas`, none where it has none — what drawing it as an image reads
// (canvas_image.rs), the bindings' context and the painter's alike.
// (…as long as the handle scope the context's object is held in)
pub(crate) fn context_of<'s>(scope: &mut v8::PinScope<'s, '_>, canvas: NodeId) -> Option<&'s CanvasStateHandle> {
    let context = crate::dom::dom(scope).arena.canvas_contexts.get(&canvas)?.clone();
    let context = context.to_local(scope)?;
    handle(scope, context.into())
}

// The handle `value` wraps, or None for anything that is no canvas state's object (the brand first: `unwrap` reads
// garbage from an object it never wrapped).
pub(crate) fn handle_of(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<v8::cppgc::UnsafePtr<CanvasStateHandle>> {
    let obj = v8::Local::<v8::Object>::try_from(value).ok().filter(|o| o.internal_field_count() == 1)?;
    let field = obj.get_internal_field(scope, 0)?;
    let brand = v8::Local::<v8::Value>::try_from(field).ok().and_then(|v| v8::Local::<v8::External>::try_from(v).ok())?;
    if brand.value() as *const u8 != std::ptr::addr_of!(BRAND) {
        return None;
    }
    // SAFETY: a branded object was made by `construct`, which wrapped a CanvasStateHandle under TAG.
    unsafe { v8::Object::unwrap::<TAG, CanvasStateHandle>(scope, obj) }
}

// `__dom.CanvasStateBase`'s template, made once per isolate — none on one with no C++ heap.
fn template<'s>(scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::FunctionTemplate>> {
    scope.get_cpp_heap()?;
    if let Some(t) = crate::dom::dom(scope).canvas_state_template.clone() {
        return Some(v8::Local::new(scope, t));
    }
    let t = v8::FunctionTemplate::new(scope, construct);
    t.set_class_name(v8::String::new(scope, "CanvasStateBase")?);
    t.instance_template(scope).set_internal_field_count(1);
    let global = v8::Global::new(scope, t);
    crate::dom::dom(scope).canvas_state_template = Some(global);
    Some(t)
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    if let (Some(base), Some(name)) = (template(scope).and_then(|t| t.get_function(scope)), v8::String::new(scope, "CanvasStateBase")) {
        ns.set(scope, name.into(), base.into());
    }
    crate::dom::register(scope, ns, "canvasColorSpace", canvas_color_space);
    crate::dom::register(scope, ns, "canvasContextAttributes", canvas_context_attributes);
    crate::dom::register(scope, ns, "canvasGet", canvas_get);
    crate::dom::register(scope, ns, "canvasSet", canvas_set);
    crate::dom::register(scope, ns, "canvasStack", canvas_stack);
    crate::dom::register(scope, ns, "canvasTransform", canvas_transform);
    crate::dom::register(scope, ns, "canvasLineDash", canvas_line_dash);
    crate::dom::register(scope, ns, "canvasFontFace", canvas_font_face);
    crate::dom::register(scope, ns, "canvasOriginClean", canvas_origin_clean);
    crate::dom::register(scope, ns, "canvasTakeBitmap", canvas_take_bitmap);
    crate::dom::register(scope, ns, "canvasCopyBitmap", canvas_copy_bitmap);
    crate::dom::register(scope, ns, "canvasShownElsewhere", canvas_shown_elsewhere);
    crate::dom::register(scope, ns, "canvasTransferBitmap", canvas_transfer_bitmap);
    crate::dom::register(scope, ns, "canvasResize", canvas_resize);
}

// __dom.canvasTakeBitmap(state) -> the context's bitmap, which it has none of from now on (`transferToImageBitmap`), or
// null where it had none: in its encoded colour space, as an ImageBitmap keeps no linear values.
fn canvas_take_bitmap(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return rv.set_null() };
    let bitmap = h.readable_bitmap(scope);
    if bitmap.is_undefined() {
        return rv.set_null();
    }
    // SAFETY: the main thread writes the reference.
    unsafe { (*h.bitmap.get()).reset(scope, None) };
    h.changed(scope);
    h.encode(bitmap);
    rv.set(bitmap);
}
// __dom.canvasCopyBitmap(state) -> a copy of the context's bitmap, as `canvasTakeBitmap` answers with it: what the
// `<canvas>` that shows it (`canvasShownElsewhere`) is pushed, and so owed no longer.
fn canvas_copy_bitmap(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return rv.set_null() };
    if let Shown::Owed(realm) = h.shown.get() {
        h.shown.set(Shown::AsIs(realm));
    }
    let bitmap = h.readable_bitmap(scope);
    let Some(pixels) = crate::canvas::bytes_mut(bitmap) else { return rv.set_null() };
    let Some(copy) = crate::dom::zeroed_clamped_array(scope, pixels.len()) else { return rv.set_null() };
    if let Some(to) = crate::canvas::bytes_mut(copy) {
        to.copy_from_slice(pixels);
    }
    h.encode(copy);
    rv.set(copy);
}
// __dom.canvasShownElsewhere(state, offscreenCanvas, rtl): the context is that of an OffscreenCanvas whose bitmap a `<canvas>`
// shows, of the directionality `rtl` — owed its bitmap as it stands to begin with.
fn canvas_shown_elsewhere(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let Some(realm) = crate::dom::current_realm(scope) else { return };
    // SAFETY: the main thread writes the reference.
    unsafe { (*h.offscreen.get()).reset(scope, v8::Local::<v8::Object>::try_from(args.get(1)).ok()) };
    h.inherited_rtl.set(args.get(2).is_true());
    h.shown.set(Shown::AsIs(realm));
    h.changed(scope);
}
// __dom.canvasTransferBitmap(state, canvas, bitmap | null, width, height) -> HTML's "set an ImageBitmapRenderingContext's
// output bitmap": to the data of the ImageBitmap of the state `bitmap`, which is detached — false for one that is already —
// or to transparent black of `width` × `height`. A `<canvas>` is laid out by the size of what is transferred: "The natural
// dimensions of the canvas element … are equal to the dimensions of the element's bitmap" (Firefox; Chrome keeps to its
// `width` and `height`).
fn canvas_transfer_bitmap(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return rv.set_bool(false) };
    let given = args.get(2);
    let taken = if given.is_null() { None } else { crate::image_bitmaps::take(scope, given) };
    if taken.is_none() && !given.is_null() {
        return rv.set_bool(false);
    }
    let was = h.transferred_size();
    // SAFETY: the main thread writes the reference.
    unsafe { (*h.bitmap.get()).reset(scope, taken.as_ref().and_then(|t| t.pixels)) };
    let size = taken.as_ref().map_or_else(|| bitmap_size([3, 4].map(|i| args.get(i).number_value(scope).unwrap_or(0.0))), |t| t.size.map(|n| n as usize));
    h.size.set(size);
    h.transferred.set(taken.is_some());
    h.changed(scope);
    h.origin_clean.set(!taken.as_ref().is_some_and(|t| t.tainted));
    h.color_space.set(if taken.is_some_and(|t| t.display_p3) { DISPLAY_P3 } else { h.settings.color_space });
    if h.transferred_size() != was {
        if let Some(canvas) = crate::node_handle::nid_of(scope, args.get(1)) {
            let natural = h.transferred_size().map(|[w, h]| crate::dom::NaturalSize::sized(w as f64, h as f64));
            crate::dom::dom(scope).arena.set_natural_size(canvas, natural);
            crate::dom::dom(scope).arena.replaced_resized(canvas);
        }
    }
    rv.set_bool(true);
}
// __dom.canvasResize(state, width, height): HTML's "set bitmap dimensions": the context reset to its default state, its
// bitmap of the canvas's new size.
fn canvas_resize(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let size = [1, 2].map(|i| args.get(i).number_value(scope).unwrap_or(0.0));
    h.size.set(bitmap_size(size));
    h.reset(scope);
    h.changed(scope);
}

// The handle of a state argument.
pub(crate) fn handle<'h>(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<&'h CanvasStateHandle> {
    // SAFETY: the handle lives while its object, the argument, does — through this op.
    handle_of(scope, value).map(|p| unsafe { &*(p.as_ref() as *const CanvasStateHandle) })
}

fn string<'s>(scope: &mut v8::PinScope<'s, '_>, s: &str) -> v8::Local<'s, v8::Value> {
    v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into)
}

// __dom.canvasColorSpace(state) -> the PredefinedColorSpace its bitmap holds values in.
fn canvas_color_space(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    rv.set(string(scope, COLOR_SPACES[usize::from(h.color_space_code())]));
}

// __dom.canvasContextAttributes(state) -> `getContextAttributes()`: a new dictionary of its settings, its members in
// their name's order, own data properties whatever setters a page put on `Object.prototype`.
fn canvas_context_attributes(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let s = &h.settings;
    // (…`standard` whatever mode is asked for: Chrome's, no engine having the other, `extended`)
    let tone_mapping = v8::Object::new(scope);
    let (mode, standard) = (string(scope, "mode"), string(scope, "standard"));
    if let Ok(mode) = v8::Local::<v8::Name>::try_from(mode) {
        tone_mapping.create_data_property(scope, mode, standard);
    }
    let members: [(&str, v8::Local<'_, v8::Value>); 6] = [
        ("alpha", v8::Boolean::new(scope, s.alpha).into()),
        ("colorSpace", string(scope, s.color_space())),
        ("colorType", string(scope, COLOR_TYPES[s.color_type as usize])),
        ("desynchronized", v8::Boolean::new(scope, s.desynchronized).into()),
        ("toneMapping", tone_mapping.into()),
        ("willReadFrequently", v8::Boolean::new(scope, s.will_read_frequently).into()),
    ];
    let attributes = v8::Object::new(scope);
    for (name, value) in members {
        let name = v8::String::new(scope, name).expect("a short string");
        attributes.create_data_property(scope, name.into(), value);
    }
    rv.set(attributes.into());
}

// __dom.canvasGet(state, attribute) -> the attribute's value (its code: `GLOBAL_ALPHA` …): a number, a boolean, a
// keyword, a serialization — a fill or stroke style that is an object, that object.
fn canvas_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let which = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    // (…a style that is a gradient or a pattern: its interface object, which its paint traces)
    let paint = match which {
        FILL_STYLE => h.object(scope, FILL),
        STROKE_STYLE => h.object(scope, STROKE),
        _ => None,
    };
    if let Some(wrapper) = paint.and_then(|p| crate::canvas_paint::handle(scope, p.into())).and_then(|p| p.wrapper(scope)) {
        return rv.set(wrapper.into());
    }
    let s = h.state();
    let keyword = |list: &[&'static str], i: u8| list.get(i as usize).copied().unwrap_or("");
    let text: String = match which {
        GLOBAL_ALPHA => return rv.set_double(s.alpha),
        SMOOTHING => return rv.set_bool(s.smoothing),
        SHADOW_OFFSET_X => return rv.set_double(s.shadow_x),
        SHADOW_OFFSET_Y => return rv.set_double(s.shadow_y),
        SHADOW_BLUR => return rv.set_double(s.shadow_blur),
        LINE_WIDTH => return rv.set_double(s.line_width),
        MITER_LIMIT => return rv.set_double(s.miter),
        LINE_DASH_OFFSET => return rv.set_double(s.dash_offset),
        COMPOSITE => keyword(&COMPOSITE_OPS, s.composite).into(),
        SMOOTHING_QUALITY => keyword(&QUALITIES, s.smoothing_quality).into(),
        STROKE_STYLE => s.stroke.serialize(),
        FILL_STYLE => s.fill.serialize(),
        SHADOW_COLOR => s.shadow.serialize(),
        FILTER => s.filter.as_ref().map_or_else(|| "none".to_owned(), |f| f.text.clone()),
        LINE_CAP => keyword(&CAPS, s.cap).into(),
        LINE_JOIN => keyword(&JOINS, s.join).into(),
        LANG => s.lang.clone(),
        FONT => s.font.css.clone(),
        TEXT_ALIGN => keyword(&ALIGNS, s.align).into(),
        TEXT_BASELINE => keyword(&BASELINES, s.baseline).into(),
        DIRECTION => keyword(&DIRECTIONS, s.direction).into(),
        LETTER_SPACING => s.letter_spacing.clone(),
        FONT_KERNING => keyword(&KERNINGS, s.kerning).into(),
        FONT_STRETCH => keyword(&STRETCHES, s.stretch).into(),
        FONT_VARIANT_CAPS => keyword(&VARIANT_CAPS, s.variant_caps).into(),
        TEXT_RENDERING => keyword(&RENDERINGS, s.rendering).into(),
        WORD_SPACING => s.word_spacing.clone(),
        _ => return,
    };
    drop(s);
    rv.set(string(scope, &text));
}

// What a context's drawing state reads off its canvas element (HTML §4.12.5.1): the computed style of `canvas` — or,
// `root`, of its node document's root element — "at the time" an attribute is set or a text drawn, as `read` takes it
// with the style engine that computed it and its realm's arena. None where it has none: an OffscreenCanvas, which is no
// element, one not in a document, and a realm with no style engine (a worker's) — the defaults stand for it there.
fn read_style<R>(
    scope: &mut v8::PinScope<'_, '_>,
    canvas: v8::Local<'_, v8::Value>,
    root: bool,
    mut read: impl FnMut(&StyleEngine, &RealmArena, &ComputedValues) -> R,
) -> Option<R> {
    let el = styled_element(scope, canvas, root)?;
    crate::rendered::ask_engine(scope, el, |engine, arena, now| {
        let style = engine.computed_style(arena, el, None, now)?;
        Some(read(engine, arena, &style))
    })
    .flatten()
    .flatten()
}
// …the element whose style that is.
fn styled_element(scope: &mut v8::PinScope<'_, '_>, canvas: v8::Local<'_, v8::Value>, root: bool) -> Option<NodeId> {
    let el = crate::node_handle::nid_of(scope, canvas)?;
    if !root {
        return Some(el);
    }
    let doc = crate::dom::node_document(scope, el)?;
    crate::scroll_boxes::document_element(&crate::dom::dom(scope).arena, doc)
}
// …its `color`, which `currentColor` resolves to: black where it has none ("as when the canvas element is not in a
// document").
fn current_color(scope: &mut v8::PinScope<'_, '_>, canvas: v8::Local<'_, v8::Value>) -> String {
    read_style(scope, canvas, false, |_, _, s| style_traits::ToCss::to_css_string(&s.get_inherited_text().color)).unwrap_or_else(|| "black".into())
}
// …its font, which the relative units of a `font` resolve against (style_fonts.rs `figures`). Where it has none — an
// OffscreenCanvas, an element of no style, and for that its root too — the default font, 10px sans-serif (HTML
// §4.12.5.1.4), measured the same way by the face its text would be drawn in.
pub(crate) fn font_base(scope: &mut v8::PinScope<'_, '_>, canvas: v8::Local<'_, v8::Value>, root: bool) -> FontBase {
    let read = |scope: &mut v8::PinScope<'_, '_>| read_style(scope, canvas, root, |_, arena, style| crate::style_fonts::figures(&arena.faces, style));
    // (…a face the engine has not been told of resolved, as a style flush has them be, and asked again — by the realm the
    // element is of, whose bindings fetch and settle its faces: font_resolve.rs `teach_style_faces`)
    let mut base = read(scope);
    if let (Some(None), Some(el)) = (&base, styled_element(scope, canvas, root)) {
        crate::font_resolve::teach_style_faces_of(scope, el);
        base = read(scope);
    }
    base.flatten().unwrap_or_else(|| default_font_base(scope))
}
// …and the default font's, 10px sans-serif in the face its family resolves to (font_resolve.rs `handle`): CSS
// Values' assumptions where no face can be had (`ex` and `ch` 0.5em, `ic` 1em, a line 1.2em, no cap height).
fn default_font_base(scope: &mut v8::PinScope<'_, '_>) -> FontBase {
    const SIZE: f64 = 10.0;
    let handle = crate::dom::current_realm(scope).map_or(-1, |cid| crate::font_resolve::handle(scope, cid, "sans-serif", crate::font_faces::Styling::REGULAR));
    let measured = crate::font::with_font(handle, |m| {
        let (vertical, _, xh) = m.face([None; 3])?;
        Some(FontBase {
            size: SIZE,
            line: crate::walk::normal_line_height(SIZE, vertical.asc, vertical.desc, vertical.gap),
            ex: if xh > 0.0 { xh * SIZE } else { SIZE * 0.5 },
            ch: m.zero_advance() * SIZE,
            cap: m.cap_height().unwrap_or(vertical.asc) * SIZE,
            ic: m.ideographic_advance().unwrap_or(1.0) * SIZE,
            zoom: 1.0,
        })
    });
    measured.flatten().unwrap_or(FontBase { size: SIZE, line: SIZE * 1.2, ex: SIZE * 0.5, ch: SIZE * 0.5, cap: f64::NAN, ic: SIZE, zoom: 1.0 })
}
// …and whether its direction is right-to-left, which `direction: inherit` takes — an OffscreenCanvas's the one it was given
// (`canvasShownElsewhere`), left-to-right for none, an element's read again only where the element's
// realm, or its generations, have moved since (rendered.rs `ANSWER_KEY`), or its style engine is owed
// the sheets the read would feed it first (cascade.js `styleFeedDue`: a sheet that loaded since moves no generation of
// the key until it is fed). `direction` is not animatable, so no tick of the clock changes it.
pub(crate) fn inherited_rtl(scope: &mut v8::PinScope<'_, '_>, h: &CanvasStateHandle, canvas: v8::Local<'_, v8::Value>) -> bool {
    use crate::dom::{GEN_CASCADE, GEN_STYLE_FED, GEN_STYLE_STALE};
    use style::computed_values::direction::T as Direction;
    let Some(el) = crate::node_handle::nid_of(scope, canvas) else { return h.inherited_rtl.get() };
    // (…none where a feed is owed)
    let key = |scope: &mut v8::PinScope<'_, '_>| {
        let arena = &crate::dom::dom(scope).arena;
        let realm = arena.get(el)?.realm;
        let g = &arena.realm_state(realm)?.generations;
        if g.get(GEN_STYLE_STALE) != 0 || g.get(GEN_STYLE_FED) != g.get(GEN_CASCADE) {
            return None;
        }
        Some((el, realm, crate::rendered::ANSWER_KEY.map(|w| g.get(w))))
    };
    let asked = key(scope);
    if let Some((read, rtl)) = h.direction_read.get()
        && Some(read) == asked
    {
        return rtl;
    }
    let rtl = read_style(scope, canvas, false, |_, _, s| s.get_inherited_box().direction == Direction::Rtl).unwrap_or(false);
    // (…the generations as they stand after the read, whose feed and style flush may move them)
    h.direction_read.set(key(scope).map(|read| (read, rtl)));
    rtl
}
// …and the root's font size, which a `rem` spacing is of — the default font's 10px where there is none, as for an
// OffscreenCanvas (`font_base`).
pub(crate) fn root_font_size(scope: &mut v8::PinScope<'_, '_>, canvas: v8::Local<'_, v8::Value>) -> f64 {
    read_style(scope, canvas, true, |_, _, s| f64::from(s.get_font().font_size.computed_size().px())).unwrap_or(10.0)
}

// …and its viewport's and containers' units, its document's viewport for the container of an element of no style: None for an
// OffscreenCanvas (Firefox; Chrome's are of nothing).
pub(crate) fn area_units(scope: &mut v8::PinScope<'_, '_>, canvas: v8::Local<'_, v8::Value>) -> Option<AreaUnits> {
    let el = styled_element(scope, canvas, false)?;
    let read = |scope: &mut v8::PinScope<'_, '_>| read_style(scope, canvas, false, |engine, arena, style| engine.area_units(arena, el, style));
    // (…its containers as the page is laid out now, and laid out for them where nothing had asked one its size)
    let cid = crate::dom::dom(scope).arena.get(el)?.realm;
    crate::container_queries::settle(scope, cid);
    let mut units = read(scope);
    if crate::container_queries::settle_read(scope, cid) {
        units = read(scope);
    }
    Some(units.unwrap_or_else(|| {
        let [w, h] = crate::viewport::here(scope).map(|px| px / 100.0);
        AreaUnits { viewport: [w, h, w, h], container: [w, h, w, h] }
    }))
}

// A colour of `text` as a canvas style takes it (style.rs `parse_color`), `currentColor` resolving to `current`; None
// for no colour.
pub(crate) fn parse_color(scope: &mut v8::PinScope<'_, '_>, cid: i32, text: &str, current: &str) -> Option<Color> {
    let d = crate::dom::dom(scope);
    let arena = d.arena.enter(cid);
    crate::style::parse_color(d.styles.get(&cid), arena, text, current).map(Color::of)
}

// __dom.canvasSet(state, attribute, value, canvas) — the attribute set, where its setter takes the value (converted as
// its IDL type converts it): a number in its range, one of its keywords, a colour that parses — `currentColor` the
// canvas element's (`current_color`), asked only where the value names it — a fill or stroke style's gradient or
// pattern, its paint (canvas_paint.rs), a `font` that parses — its relative units of the canvas element's font and its
// root's (`font_base`), asked only where it may have one, as each is a style read — a letter or word spacing that is a
// length, a `filter` that parses (canvas_filter.rs); else nothing.
fn canvas_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let which = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let value = args.get(2);
    let canvas = args.get(3);
    // (…a style's paint object: traced, the colour it had kept for a colour set again — one not origin-clean tainting the
    // bitmap as it is set: "If the given value is a CanvasPattern object that is marked as not origin-clean, then set this's
    // origin-clean flag to false.")
    if matches!(which, FILL_STYLE | STROKE_STYLE) && crate::canvas_paint::handle(scope, value).is_some() {
        if crate::canvas_paint::tainted(scope, value) {
            h.taint();
        }
        let object = v8::Local::<v8::Object>::try_from(value).ok();
        h.set_object(scope, if which == FILL_STYLE { FILL } else { STROKE }, object);
        return;
    }
    let text = || value.to_rust_string_lossy(scope);
    let keyword = |list: &[&str], text: &str| list.iter().position(|k| *k == text).map(|i| i as u8);
    match which {
        FILL_STYLE | STROKE_STYLE | SHADOW_COLOR => {
            let text = value.to_rust_string_lossy(scope);
            let current = if text.to_ascii_lowercase().contains("currentcolor") { current_color(scope, canvas) } else { "black".into() };
            let cid = crate::dom::realm_id(scope);
            let Some(color) = parse_color(scope, cid, &text, &current) else { return };
            let mut s = h.state.borrow_mut();
            match which {
                FILL_STYLE => s.fill = color,
                STROKE_STYLE => s.stroke = color,
                _ => s.shadow = color,
            }
            drop(s);
            if which != SHADOW_COLOR {
                h.set_object(scope, if which == FILL_STYLE { FILL } else { STROKE }, None);
            }
        }
        FONT => {
            let text = text();
            let parsed = crate::cssom_decl::canvas_font(text.trim(), || FontBases {
                own: font_base(scope, canvas, false),
                root: font_base(scope, canvas, true),
                area: area_units(scope, canvas),
            });
            if let Some(f) = parsed {
                h.state.borrow_mut().font = Font { css: f.css, px: f.px, weight: f.weight, slant: f.slant, small_caps: f.small_caps, family: f.family };
            }
        }
        LETTER_SPACING | WORD_SPACING => {
            let Some((css, _)) = crate::cssom_decl::canvas_spacing(&text(), f64::NAN, f64::NAN, None) else { return };
            let mut s = h.state.borrow_mut();
            if which == LETTER_SPACING { s.letter_spacing = css } else { s.word_spacing = css }
        }
        FILTER => {
            let px = h.state.borrow().font.px;
            let text = text();
            let canvas = crate::node_handle::nid_of(scope, canvas);
            if let Some(filter) = crate::canvas_filter::CanvasFilter::of(scope, text, px, canvas) {
                h.state.borrow_mut().filter = Some(std::rc::Rc::new(filter));
            }
        }
        LANG => h.state.borrow_mut().lang = text(),
        SMOOTHING => h.state.borrow_mut().smoothing = value.boolean_value(scope),
        _ => {
            // (…converted only here: a style's paint object is no number, and its `valueOf` is the page's)
            let number = value.number_value(scope).unwrap_or(f64::NAN);
            let finite = number.is_finite();
            let code = match which {
                COMPOSITE => keyword(&COMPOSITE_OPS, &text()),
                SMOOTHING_QUALITY => keyword(&QUALITIES, &text()),
                LINE_CAP => keyword(&CAPS, &text()),
                LINE_JOIN => keyword(&JOINS, &text()),
                TEXT_ALIGN => keyword(&ALIGNS, &text()),
                TEXT_BASELINE => keyword(&BASELINES, &text()),
                DIRECTION => keyword(&DIRECTIONS, &text()),
                FONT_KERNING => keyword(&KERNINGS, &text()),
                FONT_STRETCH => keyword(&STRETCHES, &text()),
                FONT_VARIANT_CAPS => keyword(&VARIANT_CAPS, &text()),
                TEXT_RENDERING => keyword(&RENDERINGS, &text()),
                _ => None,
            };
            let mut s = h.state.borrow_mut();
            match (which, code) {
                (COMPOSITE, Some(c)) => s.composite = c,
                (SMOOTHING_QUALITY, Some(c)) => s.smoothing_quality = c,
                (LINE_CAP, Some(c)) => s.cap = c,
                (LINE_JOIN, Some(c)) => s.join = c,
                (TEXT_ALIGN, Some(c)) => s.align = c,
                (TEXT_BASELINE, Some(c)) => s.baseline = c,
                (DIRECTION, Some(c)) => s.direction = c,
                (FONT_KERNING, Some(c)) => s.kerning = c,
                (FONT_STRETCH, Some(c)) => s.stretch = c,
                (FONT_VARIANT_CAPS, Some(c)) => s.variant_caps = c,
                (TEXT_RENDERING, Some(c)) => s.rendering = c,
                (GLOBAL_ALPHA, _) if finite && (0.0..=1.0).contains(&number) => s.alpha = number,
                (SHADOW_BLUR, _) if finite && number >= 0.0 => s.shadow_blur = number,
                (SHADOW_OFFSET_X, _) if finite => s.shadow_x = number,
                (SHADOW_OFFSET_Y, _) if finite => s.shadow_y = number,
                (LINE_WIDTH, _) if finite && number > 0.0 => s.line_width = number,
                (MITER_LIMIT, _) if finite && number > 0.0 => s.miter = number,
                (LINE_DASH_OFFSET, _) if finite => s.dash_offset = number,
                _ => {}
            }
        }
    }
}

// What `canvasStack` does to a state.
const SAVE: u32 = 0;
const RESTORE: u32 = 1;
const RESET: u32 = 2;

// __dom.canvasStack(state, how) — `save()` (`SAVE`), `restore()` (`RESTORE`), or the state reset to its default
// (`RESET`: `reset()`).
fn canvas_stack(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    match args.get(1).uint32_value(scope) {
        Some(SAVE) => h.save(scope),
        Some(RESTORE) => h.restore(scope),
        Some(RESET) => h.reset(scope),
        _ => {}
    }
}

// __dom.canvasOriginClean(state) -> whether the bitmap is origin-clean — false for anything that is no state's object.
fn canvas_origin_clean(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(handle(scope, args.get(0)).is_some_and(|h| h.origin_clean.get()));
}

// What `canvasTransform` does to the current transformation matrix.
const TRANSLATE: u32 = 0;
const SCALE: u32 = 1;
const ROTATE: u32 = 2;
const TRANSFORM: u32 = 3;
const SET: u32 = 4;
const IDENTITY: u32 = 5;
const GET: u32 = 6;

// `a` with `b` appended — `b` applied to a point first, as `transform()` post-multiplies.
pub(crate) fn multiply(a: &[f64; 6], b: &[f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

// __dom.canvasTransform(state, how, a, b, c, d, e, f) -> the matrix after (`[a, b, c, d, e, f]`) for `GET`: the CTM
// translated (`TRANSLATE` by a, b), scaled (`SCALE`), rotated (`ROTATE` by a radians), transformed by (`TRANSFORM`) or
// set to (`SET`) the matrix given, or reset (`IDENTITY`) — each a no-op where an argument it takes is not finite.
fn canvas_transform(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let how = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let v: [f64; 6] = std::array::from_fn(|i| args.get(i as i32 + 2).number_value(scope).unwrap_or(f64::NAN));
    let finite = |n: usize| v[..n].iter().all(|x| x.is_finite());
    let mut s = h.state.borrow_mut();
    match how {
        TRANSLATE if finite(2) => s.m = multiply(&s.m, &[1.0, 0.0, 0.0, 1.0, v[0], v[1]]),
        SCALE if finite(2) => s.m = multiply(&s.m, &[v[0], 0.0, 0.0, v[1], 0.0, 0.0]),
        ROTATE if finite(1) => {
            let (sin, cos) = v[0].sin_cos();
            s.m = multiply(&s.m, &[cos, sin, -sin, cos, 0.0, 0.0]);
        }
        TRANSFORM if finite(6) => s.m = multiply(&s.m, &v),
        SET if finite(6) => s.m = v,
        IDENTITY => s.m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        GET => {
            let m = s.m;
            drop(s);
            return rv.set(crate::dom::f64_array(scope, &m).into());
        }
        _ => {}
    }
}

// __dom.canvasLineDash(state, segments) -> the dash list (a new array) where `segments` is undefined; else
// `setLineDash(segments)` (a Float64Array of them): ignored where one is negative or not finite, an odd list doubled.
fn canvas_line_dash(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let given = args.get(1);
    if given.is_undefined() {
        let dash = h.state().dash.clone();
        let items: Vec<v8::Local<'_, v8::Value>> = dash.iter().map(|&d| v8::Number::new(scope, d).into()).collect();
        return rv.set(v8::Array::new_with_elements(scope, &items).into());
    }
    let segments = crate::dom::f64_arg(given).to_vec();
    if !segments.iter().all(|v| v.is_finite() && *v >= 0.0) {
        return;
    }
    let dash = if segments.len() % 2 == 1 { [segments.clone(), segments].concat() } else { segments };
    h.state.borrow_mut().dash = dash;
}

// __dom.canvasFontFace(state) -> the face a text op is drawn with: the face the computed font's family stack resolves to
// at its weight, its slant and the state's `fontStretch` (font_resolve.rs `handle`; canvas.js `_face`).
fn canvas_font_face(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(h) = handle(scope, args.get(0)) else { return };
    let (font, stretch) = {
        let s = h.state();
        (s.font.clone(), STRETCH_PERCENTS[s.stretch as usize])
    };
    let cid = crate::dom::realm_id(scope);
    rv.set_int32(crate::font_resolve::handle(scope, cid, &font.family, crate::font_faces::Styling::of(font.weight, font.slant, stretch)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_past_any_array_has_a_bitmap_of_no_area() {
        assert_eq!(bitmap_size([300.0, 150.0]), [300, 150]);
        assert_eq!(bitmap_size([0.0, 150.0]), [0, 150]);
        assert_eq!(bitmap_size([32767.0, 32767.0]), [32767, 32767]);
        assert_eq!(bitmap_size([100_000.0, 100_000.0]), [0, 0]);
        assert_eq!(bitmap_size([4_294_967_296.0, 1.0]), [0, 0]);
    }
}

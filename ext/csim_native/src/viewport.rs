// A realm's window viewport (CSSOM View §2: what `innerWidth` / `innerHeight` answer, what its `@media` and its
// `matchMedia` lists evaluate against, and what its document lays out against): the driver's for a top-level window —
// the display it starts filling, `resize_to` moving it — and a frame's its container's content box, which it takes of the
// parent realm's layout before anything asks (layout.js `takeFrameViewport`; none for an unrendered container, whose
// window keeps the size it had). And HTML's "run the resize steps": whether the window is not the size it was at the last ones, a resize
// before any of them included.

use crate::dom::{realm_id, register};

// The display (`screen.width` / `screen.height`): what a top-level window starts out filling, and what `maximize` /
// `fullscreen` restore it to (the Ruby side's `Browser::SCREEN_SIZE`, `Native.screen_size`).
pub(crate) const SCREEN: [f64; 2] = [1024.0, 768.0];
// …and its colour depth, in bits per pixel (`screen.colorDepth` / `pixelDepth`): Chrome's and Firefox's on a desktop.
const SCREEN_COLOR_DEPTH: f64 = 24.0;
// The display's device pixel ratio (`window.devicePixelRatio`): one CSS pixel a device pixel, what a ResizeObserver's
// device-pixel-content-box sizes are in — but in a frame, whose document its container's `zoom` zooms (`pixel_ratio`).
const DEVICE_PIXEL_RATIO: f64 = 1.0;
// …for the host: `[width, height]`.
pub(crate) fn screen_size_for_ruby() -> Vec<i64> {
    SCREEN.map(|v| v as i64).to_vec()
}

// A realm's: its window viewport (None: the display's), the content box its container last handed it — None where
// none has (a top-level window), Some(None) for an unrendered container — the size its last resize steps saw, and whether
// it has moved since, rendered, if only to come back to that size.
#[derive(Default)]
pub(crate) struct Viewport {
    window: Option<[f64; 2]>,
    // …how many of the display's pixels a CSS pixel of its document is (None: as many as the display's)
    ratio: Option<f64>,
    given: Option<Option<[f64; 2]>>,
    // …the parent realm's layout state the content box was handed in (walk_ops.rs `layout_state`), which holds it as long
    // as that does
    given_in: Option<[u32; 3]>,
    resized_at: Option<[f64; 2]>,
    moved: bool,
}

impl Viewport {
    pub(crate) fn size(&self) -> [f64; 2] {
        self.window.unwrap_or(SCREEN)
    }
    fn ratio(&self) -> f64 {
        self.ratio.unwrap_or(DEVICE_PIXEL_RATIO)
    }
    // Whether it is a frame's whose container is not rendered, `display: none` or in what is: nothing of its document is
    // laid out, or drawn, or has a box — its style computed all the same (Chrome; Firefox gives it no style either).
    pub(crate) fn unrendered(&self) -> bool {
        self.given == Some(None)
    }
    // (…the size before a first change, where no resize steps took one: a resize before any rendering update is a resize
    // all the same)
    fn hold_baseline(&mut self) {
        if self.resized_at.is_none() {
            self.resized_at = Some(self.size());
        }
    }
    // The driver moved a top-level window — or, `loading`, gave the size its document is loaded into, which is no resize
    // of it: its resize steps take their first size from there.
    pub(crate) fn set(&mut self, size: [f64; 2], loading: bool) {
        if !loading {
            self.hold_baseline();
            self.moved |= size != self.size();
        }
        self.window = Some(size);
    }
    // A frame's container handed it a content box, or none — the first the size its document loads at, a change of
    // nothing: whether that is not what it last handed it. None, its container not rendered, leaves the window at the
    // size it had — 0x0 for one never rendered (Chrome: a frame hidden after it was shown reads its last size, one made
    // hidden 0; Firefox 0 for both).
    // …at the `ratio` its container's `zoom` makes it, whose change is a resize though the document has as many pixels as before
    // (Chrome and Firefox).
    fn give(&mut self, size: Option<[f64; 2]>, ratio: f64) -> bool {
        let ratio = if size.is_some() { ratio } else { self.ratio.unwrap_or(ratio) };
        if self.given == Some(size) && self.ratio() == ratio {
            return false;
        }
        self.ratio = Some(ratio);
        if let Some(was) = self.given {
            self.hold_baseline();
            // (…a frame shown or hidden is no move of a rendered one: its steps compare its size with the last they saw)
            self.moved |= was.is_some() && size.is_some();
        }
        self.given = Some(size);
        self.window = Some(size.or(self.window).unwrap_or([0.0, 0.0]));
        true
    }
    // The resize steps: whether the window's size has changed since the last ones — taking its size as theirs. It has where
    // it moved and came back (HTML: "has had its width or height changed … since the last time these steps were run";
    // Chrome and Firefox fire one for a frame resized and resized back, read in between). A frame whose container is not
    // rendered has no viewport to have been resized (Chrome and Firefox: no `resize` as one is hidden, one as it is shown
    // again at another size).
    fn resize_steps(&mut self) -> bool {
        if self.unrendered() {
            return false;
        }
        let size = self.size();
        let changed = self.resized_at.replace(size).is_some_and(|was| was != size);
        std::mem::take(&mut self.moved) || changed
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "viewport", viewport_op);
    register(scope, ns, "clientWindow", client_window_op);
    register(scope, ns, "screen", screen_op);
    register(scope, ns, "devicePixelRatio", device_pixel_ratio_op);
    register(scope, ns, "viewportSet", set_op);
    register(scope, ns, "frameViewportStands", stands_op);
    register(scope, ns, "frameViewportGive", give_op);
    register(scope, ns, "resizeSteps", resize_steps_op);
}

// A realm's viewport, `cid`'s — none for one dropped, or a frame's whose navigable is gone (a removed frame's window,
// held on to: Chrome's 0). (A frame's a navigation replaced keeps its own: a page's held `contentWindow` is the Window
// here, not a WindowProxy following the navigable to its new document, whose size it would read.)
pub(crate) fn of(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> [f64; 2] {
    let arena = &crate::dom::dom(scope).arena;
    if arena.is_dropped(cid) || arena.navigables.lost_navigable(cid) {
        return [0.0, 0.0];
    }
    crate::dom::realm(scope, cid).window_viewport.size()
}
// …and the one an op works in: its own realm's.
pub(crate) fn here(scope: &mut v8::PinScope<'_, '_>) -> [f64; 2] {
    let cid = realm_id(scope);
    of(scope, cid)
}

// How many of the display's pixels a CSS pixel of realm `cid`'s document is: the display's ratio, by the `zoom` of each
// container the document is in (Chrome and Firefox).
pub(crate) fn pixel_ratio(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> f64 {
    crate::dom::dom(scope).arena.realm_state(cid).map_or(DEVICE_PIXEL_RATIO, |state| state.window_viewport.ratio())
}
// …and what its document is shown on, for its style.
pub(crate) fn screen(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> crate::style::Screen {
    let [width, height] = of(scope, cid).map(|v| v as f32);
    crate::style::Screen { viewport: (width, height), ratio: pixel_ratio(scope, cid) as f32, touch: crate::dom::dom(scope).touch_input }
}

// Whether frame realm `cid`'s viewport is known to be its container's content box as things stand, with nothing laid out
// to know it — what every style and layout read in a frame asks: each document up the frame tree laid out as it is (its
// own generations, which a write in the frame moves none of), its animations at this clock, and laid out as it was when it
// handed its frame the box. Read off the realms' states, entering none: a read in a frame is a hot path.
fn stands(scope: &mut v8::PinScope<'_, '_>, mut cid: i32) -> bool {
    use crate::walk_ops::layout_state;
    let d = crate::dom::dom(scope);
    while d.arena.live_container(cid).is_some() {
        let Some(given_in) = d.arena.realm_state(cid).and_then(|s| s.window_viewport.given_in) else { return false };
        let Some(parent) = d.arena.parent_realm(cid).filter(|&p| !d.arena.is_dropped(p)) else { return false };
        let now = d.arena.timeline_time(parent);
        let (Some(engine), Some(state)) = (d.styles.get(&parent), d.arena.realm_state(parent)) else { return false };
        let laid = layout_state(state);
        let fed = state.generations.get(crate::dom::GEN_STYLE_STALE) == 0;
        if !(fed && engine.animated_to(now) && state.laid_out_at == Some(laid) && !state.parsed.owed() && given_in == laid) {
            return false;
        }
        cid = parent;
    }
    true
}

// Frame realm `cid` — the current realm — given its container's content box before what reads its viewport is styled or
// laid out, where that may have moved (`stands`): the bindings ask the parent realm's layout for it (layout.js
// `takeFrameViewport`). None of a top-level window's.
pub(crate) fn take(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), crate::font_files::Terminated> {
    if crate::dom::dom(scope).arena.live_container(cid).is_none() || stands(scope, cid) {
        return Ok(());
    }
    let Some(step) = crate::dom::host_step(scope, "takeFrameViewport") else { return Ok(()) };
    let undefined = v8::undefined(scope).into();
    v8::tc_scope!(let tc, scope);
    step.call(tc, undefined, &[]);
    if tc.has_terminated() {
        return Err(crate::font_files::Terminated);
    }
    Ok(())
}

fn size_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, at: i32) -> Option<[f64; 2]> {
    if args.get(at).is_null_or_undefined() {
        return None;
    }
    Some([at, at + 1].map(|i| args.get(i).number_value(scope).unwrap_or(0.0)))
}

// __dom.viewport(axis) -> the realm's viewport width (axis 0) or height (1).
fn viewport_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let axis = usize::from(args.get(0).uint32_value(scope) == Some(1));
    rv.set_double(here(scope)[axis]);
}

// __dom.clientWindow(axis) -> the width (axis 0) or height (1) of the client window the realm's document is shown in
// (CSSOM View's `outerWidth` / `outerHeight`): its top-level traversable's viewport, no window chrome around it — a frame's
// the window's, shown or not (Chrome and Firefox: a 200px frame's 1024) — none for a realm whose navigable is gone.
fn client_window_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let axis = usize::from(args.get(0).uint32_value(scope) == Some(1));
    let mut cid = realm_id(scope);
    let arena = &crate::dom::dom(scope).arena;
    if arena.is_dropped(cid) || arena.navigables.lost_navigable(cid) {
        return rv.set_double(0.0);
    }
    while let Some(parent) = arena.parent_realm(cid).filter(|&p| !arena.is_dropped(p)) {
        cid = parent;
    }
    rv.set_double(of(scope, cid)[axis]);
}

// __dom.screen(field) -> the display's width (`SCREEN_FIELD_WIDTH`), height (`SCREEN_FIELD_HEIGHT`) or colour depth
// (`SCREEN_FIELD_COLOR_DEPTH`).
const SCREEN_FIELD_WIDTH: u32 = 0;
const SCREEN_FIELD_HEIGHT: u32 = 1;
const SCREEN_FIELD_COLOR_DEPTH: u32 = 2;
fn screen_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_double(match args.get(0).uint32_value(scope).unwrap_or(SCREEN_FIELD_WIDTH) {
        SCREEN_FIELD_COLOR_DEPTH => SCREEN_COLOR_DEPTH,
        SCREEN_FIELD_HEIGHT => SCREEN[1],
        _ => SCREEN[0],
    });
}

// __dom.devicePixelRatio() -> the realm's (`pixel_ratio`).
fn device_pixel_ratio_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_double(pixel_ratio(scope, cid));
}

// __dom.viewportSet(width, height, loading): the driver moved the realm's (top-level) window, or loads its document at
// that size.
fn set_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let Some(size) = size_arg(scope, &args, 0) else { return };
    let loading = args.get(2).is_true();
    let realm = crate::dom::realm(scope, cid);
    let was = (realm.window_viewport.size(), realm.window_viewport.ratio());
    realm.window_viewport.set(size, loading);
    media_moved(realm, was);
}
// (…what a media query asks of the realm's screen moved with it, where its size or its ratio did: `GEN_MEDIA`)
fn media_moved(realm: &mut crate::dom::RealmArena, was: ([f64; 2], f64)) {
    if (realm.window_viewport.size(), realm.window_viewport.ratio()) != was {
        realm.generations.bump(crate::dom::GEN_MEDIA);
    }
}

// __dom.frameViewportStands() -> `stands`, of the realm.
fn stands_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let stands = stands(scope, cid);
    rv.set_bool(stands);
}

// __dom.frameViewportGive(width, height, zoom) / (null) -> whether the content box (or none) the realm's (a frame's) container
// hands it, or the container's `zoom`, is not what it last handed it.
fn give_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let size = size_arg(scope, &args, 0);
    let arena = &crate::dom::dom(scope).arena;
    let parent = arena.parent_realm(cid).and_then(|p| arena.realm_state(p));
    let given_in = parent.map(crate::walk_ops::layout_state);
    let ratio = parent.map_or(DEVICE_PIXEL_RATIO, |p| p.window_viewport.ratio()) * args.get(2).number_value(scope).unwrap_or(1.0);
    let realm = crate::dom::realm(scope, cid);
    realm.window_viewport.given_in = given_in;
    let was = (realm.window_viewport.size(), realm.window_viewport.ratio());
    let shown = realm.window_viewport.given.flatten().is_some();
    let moved = realm.window_viewport.give(size, ratio);
    media_moved(realm, was);
    // (…and what is laid out in it, or read of what is rendered there, with any of the two: its size, or that it has none)
    if moved {
        realm.generations.bump(crate::dom::GEN_DIRTY);
        realm.note_felt();
    }
    // (…its animations canceled as it is hidden, whatever is read of it, for new ones to start as it is shown again: Chrome and
    // Firefox. What the flush threw is the script's to see)
    if shown && size.is_none() && crate::dom::flush_style(scope, cid).is_err() {
        return;
    }
    rv.set_bool(moved);
}

// __dom.resizeSteps() -> whether the realm's window is not the size it was at its last resize steps (`resize_steps`).
fn resize_steps_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(crate::dom::realm(scope, cid).window_viewport.resize_steps());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_steps() {
        let mut v = Viewport::default();
        assert_eq!(v.size(), SCREEN);
        assert!(!v.resize_steps());
        v.set([800.0, 600.0], false);
        assert!(v.resize_steps());
        assert!(!v.resize_steps());
        // (…a resize before any steps is one all the same)
        let mut v = Viewport::default();
        v.set([800.0, 600.0], false);
        assert!(v.resize_steps());
        // (…and a document loaded at a size, none)
        let mut v = Viewport::default();
        v.set([800.0, 600.0], true);
        assert!(!v.resize_steps());
    }

    #[test]
    fn frames() {
        let mut v = Viewport::default();
        assert!(v.give(None, 1.0));
        assert_eq!(v.size(), [0.0, 0.0]);
        assert!(!v.resize_steps());
        assert!(v.give(Some([300.0, 150.0]), 1.0));
        assert!(!v.give(Some([300.0, 150.0]), 1.0));
        assert!(v.resize_steps());
        // (…hidden, its size kept, and shown again at it, no resize)
        assert!(v.give(None, 1.0));
        assert_eq!(v.size(), [300.0, 150.0]);
        assert!(!v.resize_steps());
        v.give(Some([300.0, 150.0]), 1.0);
        assert!(!v.resize_steps());
        // (…and resized and resized back between two, one)
        v.give(Some([200.0, 150.0]), 1.0);
        v.give(Some([300.0, 150.0]), 1.0);
        assert!(v.resize_steps());
        assert!(!v.resize_steps());
        // (…and zoomed, one)
        assert!(v.give(Some([300.0, 150.0]), 2.0));
        assert!(v.resize_steps());
        assert!(!v.resize_steps());
    }
}

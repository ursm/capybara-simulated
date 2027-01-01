// The timeline of an SVG document fragment (SVG Animations §5.8), which its outermost `<svg>` pauses and seeks and
// every `<svg>` in it reads: `getCurrentTime()`, `setCurrentTime()`, `animationsPaused()`, `pauseAnimations()`. The
// fragment's animation elements run on it (smil.rs); its time is the event loop's, as every other timeline's is.
//
// An inner `<svg>` "is not the outermost svg element", so what it pauses or seeks does nothing: Firefox's, where Chrome
// gives each its own timeline (measured 2026-12-26). One that has not begun reads 0, and is seeked as it begins:
// Chrome's, where Firefox's forgets the seek.

use crate::dom::{dom, nid_arg, register, NodeId, RealmArena};

#[derive(Default)]
pub(crate) struct SvgTimeline {
    // The event loop's time at its time 0, none until it begins; and the time it stands still at while it is paused.
    zero: Option<f64>,
    paused: Option<f64>,
    // …and the time it is seeked to as it begins.
    seek: f64,
}
impl SvgTimeline {
    fn begin(&mut self, now: f64) {
        if self.zero.is_none() {
            self.zero = Some(now - self.seek);
            self.paused = self.paused.map(|_| self.seek);
        }
    }
    // The time it began at, once it has.
    pub(crate) fn begun_at(&self) -> Option<f64> {
        self.zero.map(|_| self.seek)
    }
    pub(crate) fn is_paused(&self) -> bool {
        self.paused.is_some()
    }
    pub(crate) fn time(&self, now: f64) -> f64 {
        match (self.zero, self.paused) {
            (None, _) => 0.0,
            (_, Some(at)) => at,
            (Some(zero), None) => (now - zero).max(0.0),
        }
    }
    fn pause(&mut self, now: f64) {
        self.paused = Some(self.time(now));
    }
    fn unpause(&mut self, now: f64) {
        if let Some(at) = self.paused.take() {
            self.zero = self.zero.map(|_| now - at);
        }
    }
    fn set(&mut self, time: f64, now: f64) {
        let time = time.max(0.0);
        match (&mut self.zero, &mut self.paused) {
            (None, _) => self.seek = time,
            (_, Some(at)) => *at = time,
            (Some(zero), None) => *zero = now - time,
        }
    }
}

impl RealmArena {
    // The insertion steps of the outermost `<svg>`s `svgs` in a document that has loaded: their timelines begin.
    pub(crate) fn begin_svg_timelines(&mut self, svgs: &[NodeId]) {
        let now = self.event_loop.now();
        for &svg in svgs {
            if self.is_connected(svg) {
                self.svg_timelines.entry(svg).or_default().begin(now);
            }
        }
    }
    // The timeline of the outermost `<svg>` `svg`, begun at its document's load where that is over ("the exact time at
    // which the `svg` element's load event is triggered") — one that came later began as it was inserted.
    pub(crate) fn svg_timeline(&mut self, svg: NodeId) -> &mut SvgTimeline {
        let doc = self.shadow_including_root(svg);
        let loaded = self.get(doc).map(|n| n.realm).filter(|&cid| self.realm_document(cid) == Some(doc)).and_then(|cid| self.realm_state(cid)?.loaded_at);
        let timeline = self.svg_timelines.entry(svg).or_default();
        if let Some(at) = loaded {
            timeline.begin(at);
        }
        timeline
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "svgCurrentTime", current_time_op);
    register(scope, ns, "setSvgCurrentTime", set_current_time_op);
    register(scope, ns, "svgAnimationsPaused", animations_paused_op);
    register(scope, ns, "pauseSvgAnimations", pause_animations_op);
}
// `ask` of the timeline the `<svg>` of argument 0 is on, at the event loop's time.
fn of_fragment<R>(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, ask: impl FnOnce(&mut SvgTimeline, f64) -> R) -> Option<R> {
    let svg = nid_arg(scope, args, 0)?;
    let arena = &mut dom(scope).arena;
    let outermost = crate::svg_geometry::outer_svg(arena, svg).unwrap_or(svg);
    let now = arena.event_loop.now();
    Some(ask(arena.svg_timeline(outermost), now))
}
// …where that `<svg>` is its fragment's outermost, whose animations go by what it does.
fn of_own(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, change: impl FnOnce(&mut SvgTimeline, f64)) {
    let Some(svg) = nid_arg(scope, args, 0) else { return };
    let d = dom(scope);
    if crate::svg_geometry::outer_svg(&d.arena, svg).is_some() {
        return;
    }
    crate::smil::move_timeline(d, svg, |arena| {
        let now = arena.event_loop.now();
        change(arena.svg_timeline(svg), now);
    });
}
// __dom.svgCurrentTime(svg) -> the time of its timeline, a `float` of seconds.
fn current_time_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let time = of_fragment(scope, &args, |timeline, now| timeline.time(now)).unwrap_or(0.0);
    rv.set_double(f64::from((time / 1000.0) as f32));
}
// __dom.setSvgCurrentTime(svg, seconds)
fn set_current_time_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let seconds = args.get(1).number_value(scope).unwrap_or(0.0);
    of_own(scope, &args, |timeline, now| timeline.set(seconds * 1000.0, now));
}
// __dom.svgAnimationsPaused(svg) -> whether its timeline is paused.
fn animations_paused_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(of_fragment(scope, &args, |timeline, _| timeline.is_paused()).unwrap_or(false));
}
// __dom.pauseSvgAnimations(svg, paused)
fn pause_animations_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let pause = args.get(1).is_true();
    of_own(scope, &args, |timeline, now| if pause { timeline.pause(now) } else { timeline.unpause(now) });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timeline_is_paused_and_seeked() {
        let mut t = SvgTimeline::default();
        t.set(5000.0, 10.0);
        assert_eq!(t.time(20.0), 0.0);
        t.begin(100.0);
        assert_eq!(t.time(300.0), 5200.0);
        t.pause(300.0);
        assert_eq!(t.time(900.0), 5200.0);
        t.set(-1.0, 900.0);
        assert_eq!(t.time(950.0), 0.0);
        t.unpause(1000.0);
        assert_eq!(t.time(1100.0), 100.0);
        // (…begun once)
        t.begin(5000.0);
        assert_eq!(t.time(5000.0), 4000.0);
    }

    #[test]
    fn one_paused_before_it_begins_stands_at_its_seek() {
        let mut t = SvgTimeline::default();
        t.pause(1.0);
        t.set(5000.0, 2.0);
        t.begin(100.0);
        assert_eq!(t.time(900.0), 5000.0);
    }
}

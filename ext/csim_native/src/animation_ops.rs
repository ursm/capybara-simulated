// The Web Animations ops (`__dom.anim*`): what a JS `Animation` / `KeyframeEffect` handle asks of the realm's model
// (`animations.rs`, kept by its style engine). A handle holds an id; the model holds everything else, and what the
// handle must do in turn — settle a promise — comes back as signals (`animSignals`); the events it owes wait in the
// document's pending animation event queue (`styleTakeAnimationEvents`).

use crate::numbers::to_js_string;
use style::properties::animated_properties::AnimationValue;
use style::values::specified::animation::TimelineRangeName;
use style_traits::ToCss;

use crate::animations::{
    AnimationError, AnimationId, CompositeOperation, EffectId, EffectTiming, FillMode, Keyframe, Offset, Phase,
    PlayState, PlaybackDirection, ReplaceState, Signal, Target,
};
use crate::css_animations::Overrides;
use crate::dom::{dom, nid_arg, realm_id, realm_succeeded, register, style_op, RealmArena};
use crate::scroll_timelines::{AttachmentRange, Timeline};
use crate::style::{KeyframeText, StyleEngine};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "animationFrameDue", animation_frame_due);
    register(scope, ns, "animEffect", anim_effect);
    register(scope, ns, "animEffectSet", anim_effect_set);
    register(scope, ns, "animNew", anim_new);
    register(scope, ns, "animCall", anim_call);
    register(scope, ns, "animState", anim_state);
    register(scope, ns, "animTiming", anim_timing);
    register(scope, ns, "animTimeline", anim_timeline);
    register(scope, ns, "animRange", anim_range);
    register(scope, ns, "animOverallProgress", anim_overall_progress);
    register(scope, ns, "animTimingCheck", anim_timing_check);
    register(scope, ns, "animSignals", anim_signals);
    register(scope, ns, "animHeld", anim_held);
    register(scope, ns, "animDrop", anim_drop);
    register(scope, ns, "animStrayed", anim_strayed);
    register(scope, ns, "animCommitValues", anim_commit_values);
    register(scope, ns, "animList", anim_list);
    register(scope, ns, "keyframeProperty", keyframe_property_op);
    register(scope, ns, "animAdopt", anim_adopt);
    register(scope, ns, "animEffectTiming", anim_effect_timing);
    register(scope, ns, "animEffectOptions", anim_effect_options);
    register(scope, ns, "animKeyframes", anim_keyframes);
    register(scope, ns, "animReconcile", anim_reconcile);
    register(scope, ns, "timelineNow", timeline_now);
}

// __dom.timelineNow() -> the calling realm's document timeline's time (`RealmArena::timeline_time`): the one its engine
// runs every animation on — null for an inactive one's, its document fully active no more (§4.3.1).
fn timeline_now(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    if realm_succeeded(scope) || !dom(scope).arena.navigables.fully_active(cid) {
        return rv.set_null();
    }
    rv.set_double(crate::dom::realm_clock(scope));
}

// The document timeline at its time (`RealmArena::timeline_time`), before an op reads or moves an animation.
fn at_time(engine: &mut StyleEngine, arena: &RealmArena) {
    engine.timeline_to(arena, arena.timeline_time(arena.cur()));
}

// The time to the next frame an animation the style engine of realm `realm` runs is due one at — waiting on a frame (0),
// or running to an end its events and its finished state fall at, on its document timeline — on the event loop's clock,
// which its timeline may be led ahead of (`EventLoop::now`); none for none, and for a realm the engine styles nothing of.
// (…or to the end of an iteration, where anything listens to one: an endless spinner's, on every page that has one, would
// be rendered for nothing)
pub(crate) fn next_frame_delay_of(scope: &mut v8::PinScope<'_, '_>, realm: i32) -> Option<f64> {
    frame_delay(scope, realm, true)
}
// (…`listened`: whether what listens to an iteration counts)
fn frame_delay(scope: &mut v8::PinScope<'_, '_>, realm: i32, listened: bool) -> Option<f64> {
    let iterations = listened && dom(scope).arena.listener_types.hear_iterations();
    let mut delay = None;
    style_op(scope, realm, |scope| {
        let d = dom(scope);
        let Some(engine) = d.styles.get_mut(&realm) else { return };
        let now = d.arena.timeline_time(realm);
        // (…nearly every page, asked at each read: nothing to run, at the time it was last asked)
        if engine.web_animations.idle_at(now) || d.arena.realm_state(realm).is_none() || d.arena.rendering_held(realm) {
            return;
        }
        let Some(arena) = d.arena.enter_known(realm) else { return };
        engine.timeline_to(arena, now);
        engine.find_skipped_animations(arena);
        delay = engine.web_animations.next_frame_delay(iterations);
    });
    let arena = &dom(scope).arena;
    let event_loop = &arena.event_loop;
    let delay = delay.into_iter().chain(crate::smil::next_frame_delay(arena, realm, listened)).reduce(f64::min);
    delay.map(|delay| if delay > 0.0 { delay + event_loop.now() - event_loop.clock } else { delay })
}
// …whether one is due now (__dom.animationFrameDue() of the calling realm's)…
pub(crate) fn frame_due(scope: &mut v8::PinScope<'_, '_>, realm: i32) -> bool {
    next_frame_delay_of(scope, realm) == Some(0.0)
}
fn animation_frame_due(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_bool(frame_due(scope, cid));
}
// …and whether it needs frames at all: what keeps the driver stepping the page, which an animation with no end doesn't.
pub(crate) fn frames_due(scope: &mut v8::PinScope<'_, '_>, realm: i32) -> bool {
    frame_delay(scope, realm, false).is_some()
}
// The least of `next_frame_delay_of` over the event loop's realms.
pub(crate) fn next_frame_delay(scope: &mut v8::PinScope<'_, '_>) -> Option<f64> {
    let realms = dom(scope).arena.event_loop_realms();
    realms.into_iter().filter_map(|realm| next_frame_delay_of(scope, realm)).reduce(f64::min)
}

// The realm's style engine, for an op to work on, and its arena (none: the page is not styled by the engine, and the
// op does nothing — nor for a page that is gone, whose realm's engine is the next page's: `realm_succeeded`).
fn with_engine(
    scope: &mut v8::PinScope<'_, '_>,
    op: impl FnOnce(&mut v8::PinScope<'_, '_>, &mut StyleEngine, &RealmArena),
) {
    if realm_succeeded(scope) {
        return;
    }
    let cid = realm_id(scope);
    style_op(scope, cid, |scope| {
        let d = dom(scope);
        let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return };
        let (engine, arena): (*mut StyleEngine, *const RealmArena) = (engine, arena);
        // SAFETY: the engine and the arena live in the realm's `Dom` for the length of the op, which touches nothing
        // else there.
        op(scope, unsafe { &mut *engine }, unsafe { &*arena });
    });
}

// …an op that may move what an element shows otherwise than with the clock — an animation made, sought, paused,
// canceled, its effect, timing, target or keyframes changed: each element it touched marked, with its subtree, to be laid
// out again. The restyle the next flush makes marks it too (dom.rs `note_restyled`), but a read that asks first
// whether the element is rendered (rendered.rs `Answered`: `offsetHeight`, `innerText`, `checkVisibility`) answers off
// the generations before any flush — a `display: none` animation canceled read as not rendered still.
fn with_engine_marking(
    scope: &mut v8::PinScope<'_, '_>,
    op: impl FnOnce(&mut v8::PinScope<'_, '_>, &mut StyleEngine, &RealmArena),
) {
    with_engine(scope, |scope, engine, arena| {
        let at = engine.web_animations.touched();
        op(scope, engine, arena);
        let touched = engine.web_animations.touched_since(at);
        if touched > 0 {
            arena.mark_shown(touched);
        }
    });
}

fn string_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<String> {
    (value.is_string()).then(|| value.to_rust_string_lossy(scope))
}

fn number_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<f64> {
    if value.is_null_or_undefined() { None } else { value.number_value(scope) }
}

// An array argument's items, read out as values: a number, a string, or nothing (null, undefined, anything else).
#[derive(Clone, Debug, Default)]
pub(crate) enum Item {
    Number(f64),
    Text(String),
    #[default]
    Nothing,
}

fn array_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Vec<Item> {
    let Ok(array) = v8::Local::<v8::Array>::try_from(value) else { return Vec::new() };
    (0..array.length())
        .map(|i| match array.get_index(scope, i) {
            Some(v) if v.is_string() => Item::Text(v.to_rust_string_lossy(scope)),
            Some(v) if v.is_number() => Item::Number(v.number_value(scope).unwrap_or(0.0)),
            _ => Item::Nothing,
        })
        .collect()
}

impl Item {
    pub(crate) fn number(&self) -> Option<f64> {
        if let Item::Number(n) = self { Some(*n) } else { None }
    }
    pub(crate) fn text(&self) -> Option<&str> {
        if let Item::Text(t) = self { Some(t) } else { None }
    }
    fn value<'s>(&self, scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
        match self {
            Item::Number(n) => v8::Number::new(scope, *n).into(),
            Item::Text(t) => string_value(scope, t),
            Item::Nothing => v8::undefined(scope).into(),
        }
    }
}

// A timing as the bindings read it — EffectTiming's members (`TIMING_MEMBERS`), the page's over the defaults: [delay,
// endDelay, fill, iterationStart, iterations, duration (a number, or `auto`), direction, easing] — checked as Web Animations checks what
// IDL leaves it (§6.5.4 "update the timing properties"): a negative iterationStart, a NaN or negative iteration count,
// a duration neither a non-negative number nor `auto` (a numeric string is no duration), and an easing no
// `<easing-function>` parses are TypeErrors, of the message answered; the easing kept canonical as it was written.
fn timing_arg(engine: &StyleEngine, items: &[Item]) -> Result<EffectTiming, String> {
    let number = |i: usize, default: f64| items.get(i).and_then(Item::number).unwrap_or(default);
    let text = |i: usize| items.get(i).and_then(Item::text);
    let fill = match text(2) {
        Some("none") => FillMode::None,
        Some("forwards") => FillMode::Forwards,
        Some("backwards") => FillMode::Backwards,
        Some("both") => FillMode::Both,
        _ => FillMode::Auto,
    };
    let direction = match text(6) {
        Some("reverse") => PlaybackDirection::Reverse,
        Some("alternate") => PlaybackDirection::Alternate,
        Some("alternate-reverse") => PlaybackDirection::AlternateReverse,
        _ => PlaybackDirection::Normal,
    };
    let iteration_start = number(3, 0.0);
    if iteration_start < 0.0 {
        return Err(format!("iterationStart must be non-negative: {}", to_js_string(iteration_start)));
    }
    let iterations = number(4, 1.0);
    if iterations.is_nan() || iterations < 0.0 {
        return Err(format!("iterations must be non-negative: {}", to_js_string(iterations)));
    }
    let (duration, auto_duration) = match items.get(5) {
        Some(Item::Text(t)) if t == "auto" => (0.0, true),
        Some(Item::Number(n)) if *n >= 0.0 => (*n, false),
        Some(Item::Text(t)) => return Err(format!("duration must be non-negative or auto: {t}")),
        Some(Item::Number(n)) => return Err(format!("duration must be non-negative or auto: {}", to_js_string(*n))),
        _ => (0.0, true),
    };
    let written = text(7).unwrap_or("linear");
    let easing = crate::easing::canonical(written).ok_or_else(|| format!("Invalid easing: {written}"))?;
    Ok(EffectTiming {
        delay: number(0, 0.0),
        end_delay: number(1, 0.0),
        fill,
        iteration_start,
        iterations,
        duration,
        auto_duration,
        direction,
        easing: engine.easing(&easing),
        written_easing: Some(easing.into()),
    })
}

const TIMING_MEMBERS: [&str; 8] = ["delay", "endDelay", "fill", "iterationStart", "iterations", "duration", "direction", "easing"];

// …and the timing an effect has, read out so (`getTiming()`): a script's as it wrote it, a CSS animation's as style keeps
// it.
fn timing_items(t: &EffectTiming) -> [Item; 8] {
    let fill = match t.fill {
        FillMode::None => "none",
        FillMode::Forwards => "forwards",
        FillMode::Backwards => "backwards",
        FillMode::Both => "both",
        FillMode::Auto => "auto",
    };
    let direction = match t.direction {
        PlaybackDirection::Normal => "normal",
        PlaybackDirection::Reverse => "reverse",
        PlaybackDirection::Alternate => "alternate",
        PlaybackDirection::AlternateReverse => "alternate-reverse",
    };
    let easing = t.written_easing.as_deref().map_or_else(|| style_traits::ToCss::to_css_string(&t.easing), str::to_owned);
    let duration = if t.auto_duration { Item::Text("auto".into()) } else { Item::Number(t.duration) };
    [
        Item::Number(t.delay),
        Item::Number(t.end_delay),
        Item::Text(fill.into()),
        Item::Number(t.iteration_start),
        Item::Number(t.iterations),
        duration,
        Item::Text(direction.into()),
        Item::Text(easing),
    ]
}

fn composite_arg(text: Option<&str>) -> Option<CompositeOperation> {
    match text {
        Some("replace") => Some(CompositeOperation::Replace),
        Some("add") => Some(CompositeOperation::Add),
        Some("accumulate") => Some(CompositeOperation::Accumulate),
        _ => None,
    }
}

// Keyframes as the bindings read them (keyframes.rs `process`), processed and made the engine's: each its computed
// offset, its easing and composite, its declarations parsed — and what the page wrote — or why they are none.
fn keyframes_arg(engine: &StyleEngine, arena: &RealmArena, items: &[Item]) -> Result<Vec<Keyframe>, crate::keyframes::Refusal> {
    let frames = crate::keyframes::process(items)?;
    for (name, value) in frames.iter().flat_map(|f| &f.written.declared) {
        arena.note_style(name);
        arena.note_style(value);
    }
    Ok(frames
        .into_iter()
        .map(|f| Keyframe {
            offset: f.written.offset.filter(|o| matches!(o, Offset::Named(..))).unwrap_or(Offset::At(f.computed)),
            easing: f.written.easing.as_deref().map(|e| engine.easing(e)),
            composite: composite_arg(f.written.composite.as_deref()),
            block: engine.keyframe_block(&f.written.declared),
            written: Some(Box::new(f.written)),
        })
        .collect())
}
// …a refusal, as the op answers it: the TypeError's message.
fn refusal_value<'s>(scope: &mut v8::PinScope<'s, '_>, refusal: &crate::keyframes::Refusal) -> v8::Local<'s, v8::Value> {
    string_value(scope, &refusal.message())
}

// A target: an element (its node id, or -1 for none) and its pseudo-element (`::before`, `::marker`, …).
fn target_arg(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    node: i32,
    pseudo: i32,
) -> Option<Target> {
    let node = nid_arg(scope, args, node)?;
    let pseudo = string_arg(scope, args.get(pseudo)).map(|text| crate::style::pseudo_named(text.trim_start_matches(':')));
    Some(Target { node, pseudo })
}

// __dom.animEffect(targetNid | -1, pseudo | null, timing, composite, iterationComposite, keyframes) -> effect id — the
// keyframes as the bindings read them, or the id of the effect whose keyframes it copies (KeyframeEffect's copy
// constructor) — and the timing as the bindings read it; or the message of the TypeError either is refused with, no
// effect made.
fn anim_effect(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, arena| {
        let composite = composite_arg(string_arg(scope, args.get(3)).as_deref()).unwrap_or(CompositeOperation::Replace);
        let accumulate = string_arg(scope, args.get(4)).as_deref() == Some("accumulate");
        // (…the timing checked first, then the keyframes: Web Animations' constructor updates the timing properties
        // before it sets the keyframes)
        let timing = match timing_arg(engine, &array_arg(scope, args.get(2))) {
            Ok(timing) => timing,
            Err(message) => return rv.set(string_value(scope, &message)),
        };
        let source = args.get(5);
        let keyframes = match source.is_number().then(|| source.number_value(scope)).flatten() {
            Some(source) => engine.web_animations.effects.get(&(source as EffectId)).map_or_else(Vec::new, |e| e.keyframes.clone()),
            None => match keyframes_arg(engine, arena, &array_arg(scope, args.get(5))) {
                Ok(keyframes) => keyframes,
                Err(refusal) => return rv.set(refusal_value(scope, &refusal)),
            },
        };
        let target = target_arg(scope, &args, 0, 1);
        let pseudo = string_arg(scope, args.get(1));
        let id = engine.web_animations_op(|model| {
            let id = model.new_effect(timing);
            let effect = model.effects.get_mut(&id).unwrap();
            effect.composite = composite;
            effect.iteration_composite_accumulate = accumulate;
            effect.keyframes = keyframes;
            effect.pseudo_element = pseudo;
            model.set_target(id, target);
            id
        });
        rv.set(v8::Integer::new_from_unsigned(scope, id).into());
    });
}

// __dom.animTimingCheck(timing) -> the message of the TypeError a timing as the bindings read it is refused with, or
// null (`timing_arg`): what a KeyframeEffect's constructor asks before it reads its keyframes.
fn anim_timing_check(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, _arena| match timing_arg(engine, &array_arg(scope, args.get(0))) {
        Ok(_) => rv.set_null(),
        Err(message) => rv.set(string_value(scope, &message)),
    });
}

// __dom.animEffectSet(effect, what, a, b): what an effect's setters change — `timing` (a: timing as the bindings read
// it, b: the members the page set, which `updateTiming()` merges into the effect's — §6.5.4 — and the merged timing
// answered with the TypeError's message where it is refused), `target` (a: node | -1, b: pseudo), `keyframes` (a: keyframes as the bindings read them — answered with
// the TypeError's message where they are none), `composite` / `iterationComposite` (a: the operation). What a page sets of a CSS animation's effect, its style no longer does.
fn anim_effect_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine_marking(scope, |scope, engine, arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as EffectId) else { return };
        match string_arg(scope, args.get(1)).as_deref() {
            Some("timing") => {
                let Some(current) = engine.web_animations.effects.get(&id).map(|e| timing_items(&e.timing)) else { return };
                let mut given = array_arg(scope, args.get(2));
                let set = array_arg(scope, args.get(3));
                let merged = current.into_iter().enumerate().map(|(i, item)| {
                    let named = set.iter().any(|m| m.text() == Some(TIMING_MEMBERS[i]));
                    if named { given.get_mut(i).map_or(Item::Nothing, std::mem::take) } else { item }
                });
                let timing = match timing_arg(engine, &merged.collect::<Vec<_>>()) {
                    // (…Chrome and Firefox, where web-animations-2 has each iteration take none of the timeline)
                    Ok(timing) if timing.iterations.is_infinite() && engine.web_animations.runs_on_progress(id) => {
                        return rv.set(string_value(scope, "iterations cannot be infinite on a progress timeline"));
                    },
                    Ok(timing) => timing,
                    Err(message) => return rv.set(string_value(scope, &message)),
                };
                let overridden = set.iter().filter_map(Item::text).fold(Overrides::empty(), |all, member| {
                    all | match member {
                        "duration" => Overrides::DURATION,
                        "iterations" => Overrides::ITERATIONS,
                        "direction" => Overrides::DIRECTION,
                        "delay" => Overrides::DELAY,
                        "fill" => Overrides::FILL,
                        _ => Overrides::empty(),
                    }
                });
                engine.web_animations_op(|model| {
                    model.override_css(id, overridden);
                    if let Some(effect) = model.effects.get_mut(&id) {
                        effect.timing = timing;
                        if let Some(a) = effect.animation {
                            model.script_timed(a);
                            model.update_finished_state(a, false, false);
                            model.touch(a);
                        }
                    }
                });
            },
            Some("target") => {
                let target = target_arg(scope, &args, 2, 3);
                let pseudo = string_arg(scope, args.get(3));
                engine.web_animations_op(|model| {
                    if let Some(effect) = model.effects.get_mut(&id) {
                        effect.pseudo_element = pseudo;
                    }
                    model.set_target(id, target);
                });
            },
            Some("keyframes") => {
                let keyframes = match keyframes_arg(engine, arena, &array_arg(scope, args.get(2))) {
                    Ok(keyframes) => keyframes,
                    Err(refusal) => return rv.set(refusal_value(scope, &refusal)),
                };
                engine.web_animations_op(|model| {
                    model.override_css(id, Overrides::KEYFRAMES);
                    if let Some(effect) = model.effects.get_mut(&id) {
                        effect.keyframes = keyframes;
                        effect.implicit_easing = None;
                        effect.given = false;
                    }
                    model.keyframes_changed(id);
                    model.properties_changed(id);
                });
            },
            Some(what @ ("composite" | "iterationComposite")) => {
                let text = string_arg(scope, args.get(2));
                let is_composite = what == "composite";
                engine.web_animations_op(|model| {
                    if is_composite {
                        model.override_css(id, Overrides::COMPOSITION);
                    }
                    if let Some(effect) = model.effects.get_mut(&id) {
                        if is_composite {
                            effect.composite = composite_arg(text.as_deref()).unwrap_or(effect.composite);
                        } else {
                            effect.iteration_composite_accumulate = text.as_deref() == Some("accumulate");
                        }
                    }
                    model.keyframes_changed(id);
                });
            },
            _ => {},
        }
    });
}

// A timeline as the bindings name it: a document timeline by its origin time, argument `at`, a progress one by its id, the
// one after it; null and undefined for none.
fn timeline_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, at: i32) -> Option<Timeline> {
    let origin = number_arg(scope, args.get(at)).map(Timeline::Document);
    origin.or_else(|| number_arg(scope, args.get(at + 1)).map(|id| Timeline::Progress(id as crate::scroll_timelines::TimelineId)))
}

// __dom.animNew(effect | 0, timeline…) -> animation id (`timeline_arg`).
fn anim_new(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine_marking(scope, |scope, engine, _arena| {
        let effect = number_arg(scope, args.get(0)).map(|n| n as EffectId).filter(|&e| e != 0);
        let timeline = timeline_arg(scope, &args, 1);
        let id = engine.web_animations_op(|model| model.new_animation(effect, timeline));
        rv.set(v8::Integer::new_from_unsigned(scope, id).into());
    });
}

// __dom.animCall(animation, method, arg…) -> undefined, or the name of the error the method throws
// (`InvalidStateError`, `TypeError`).
fn anim_call(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine_marking(scope, |scope, engine, arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as AnimationId) else { return };
        let method = string_arg(scope, args.get(1)).unwrap_or_default();
        let arg = number_arg(scope, args.get(2));
        let timeline = if method == "timeline" { timeline_arg(scope, &args, 2) } else { None };
        let edge = match method.as_str() {
            "rangeStart" | "rangeEnd" => engine.range_edge(&string_arg(scope, args.get(2)).unwrap_or_default(), method == "rangeStart"),
            _ => None,
        };
        at_time(engine, arena);
        let result = engine.web_animations_op(|model| {
            if !model.animations.contains_key(&id) {
                return Ok(());
            }
            let was_paused = model.play_state(id) == PlayState::Paused;
            let result = match method.as_str() {
                "play" => model.play(id, true),
                "pause" => model.pause(id),
                "finish" => model.finish(id),
                "cancel" => {
                    model.cancel(id);
                    Ok(())
                },
                "reverse" => model.reverse(id),
                "currentTime" => model.set_current_time(id, arg),
                "startTime" => {
                    model.set_start_time(id, arg);
                    Ok(())
                },
                "playbackRate" => {
                    model.set_playback_rate(id, arg.unwrap_or(1.0));
                    Ok(())
                },
                "updatePlaybackRate" => {
                    model.update_playback_rate(id, arg.unwrap_or(1.0));
                    Ok(())
                },
                "effect" => {
                    model.touch(id);
                    model.set_effect(id, arg.map(|n| n as EffectId).filter(|&e| e != 0));
                    model.script_timed(id);
                    // (A CSS animation playing an effect of the page's is the page's to time and fill.)
                    model.override_animation(id, Overrides::all() - Overrides::TIMELINE - Overrides::RANGE_START - Overrides::RANGE_END);
                    Ok(())
                },
                "timeline" => {
                    model.set_timeline(id, timeline);
                    model.override_animation(id, Overrides::TIMELINE);
                    Ok(())
                },
                "rangeStart" | "rangeEnd" => match edge {
                    Some(edge) => {
                        let (start, was) = (method == "rangeStart", model.animations[&id].range.clone());
                        model.override_animation(id, if start { Overrides::RANGE_START } else { Overrides::RANGE_END });
                        model.set_range(id, if start { AttachmentRange { start: edge, ..was } } else { AttachmentRange { end: edge, ..was } });
                        Ok(())
                    },
                    None => Err(AnimationError::Type),
                },
                "finishNotification" => {
                    model.finish_notification(id);
                    Ok(())
                },
                "persist" => {
                    model.animations.get_mut(&id).unwrap().replace_state = ReplaceState::Persisted;
                    Ok(())
                },
                _ => Ok(()),
            };
            if result.is_ok() {
                model.script_played(id, &method, was_paused);
            }
            model.touch(id);
            result
        });
        if let Err(error) = result {
            let name = match error {
                AnimationError::InvalidState => "InvalidStateError",
                AnimationError::Type => "TypeError",
            };
            if let Some(s) = v8::String::new(scope, name) {
                rv.set(s.into());
            }
        }
    });
}

// __dom.animDrop(kind, id): a handle is gone (`animation` / `effect`), and what it held with it.
fn anim_drop(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, _arena| {
        let kind = string_arg(scope, args.get(0));
        let Some(id) = number_arg(scope, args.get(1)).map(|n| n as u32) else { return };
        engine.web_animations_op(|model| match kind.as_deref() {
            Some("animation") => model.drop_animation(id),
            Some("effect") => model.drop_effect(id),
            _ => {},
        });
    });
}

// What `commitStyles()` refuses (§4.4.19): a target that cannot have a style attribute — a pseudo-element, an element
// of a namespace that defines none (CSS Style Attributes: HTML, SVG, MathML) — and one not rendered once the pending
// style changes are applied, as none is of a document that is gone.
const COMMIT_NO_STYLE_ATTRIBUTE: u32 = 1;
const COMMIT_NOT_RENDERED: u32 = 2;
// __dom.animCommitValues(animation, laidOut) -> [property, value, …]: what `commitStyles()` writes (§4.4.19) into its
// target's inline style, the bindings having applied the pending style changes — none for no target — or what refuses
// it (`COMMIT_*`). A transform interpolated as a MATRIX between two mismatched lists is no value a declaration can hold
// until it is resolved against the target's border box (csswg-drafts#2854 leaves the committed form open; Chrome commits
// the matrix) — so where one is among them and the page is not `laidOut`, null: the bindings lay it out and ask again,
// as only then is the box worth a layout. With no box, it comes back as written.
fn anim_commit_values(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = number_arg(scope, args.get(0)).map(|n| n as AnimationId) else { return };
    let laid_out = args.get(1).is_true();
    let cid = realm_id(scope);
    let (mut gone, mut target) = (true, None);
    with_engine(scope, |_, engine, arena| {
        let model = &engine.web_animations;
        let Some(animation) = model.animations.get(&id) else { return };
        let effect = animation.effect.and_then(|e| model.effects.get(&e));
        gone = animation.outlived && effect.is_some();
        let Some(effect) = effect else { return };
        target = effect.target.as_ref().map(|t| {
            let styled = effect.pseudo_element.is_none() && arena.get(t.node).is_some_and(|n| n.is_html() || n.ns == web_atoms::ns!(svg) || n.ns == web_atoms::ns!(mathml));
            (t.node, styled)
        });
    });
    if gone {
        return rv.set_uint32(COMMIT_NOT_RENDERED);
    }
    let Some((node, styled)) = target else { return rv.set(v8::Array::new(scope, 0).into()) };
    if !styled {
        return rv.set_uint32(COMMIT_NO_STYLE_ATTRIBUTE);
    }
    // (…rendered as its own realm's layout says: an effect may target another document's element)
    let realm = dom(scope).arena.get(node).map_or(cid, |n| n.realm);
    if !dom(scope).arena.navigables.fully_active(realm) || crate::rendered::rendered_in(scope, realm, node, true, false) != Some(true) {
        return rv.set_uint32(COMMIT_NOT_RENDERED);
    }
    with_engine(scope, |scope, engine, arena| {
        at_time(engine, arena);
        let values = engine.committed_values(arena, id);
        let as_matrix = values.iter().any(|v| matches!(v, AnimationValue::Transform(t) if mixed_as_matrix(t)));
        if as_matrix && !laid_out {
            return rv.set_null();
        }
        let reference = as_matrix.then(|| reference_size(engine, arena, id)).flatten();
        let mut items: Vec<v8::Local<v8::Value>> = Vec::new();
        for value in values {
            let declaration = value.uncompute();
            let mut css = String::new();
            let resolved = match (&value, reference) {
                (AnimationValue::Transform(transform), Some([w, h])) => resolved_matrix_css(transform, w as f32, h as f32),
                _ => None,
            };
            match resolved {
                Some(text) => css = text,
                None if declaration.to_css(&mut css).is_err() => continue,
                None => {},
            }
            items.push(string_value(scope, &declaration.id().name()));
            items.push(string_value(scope, &css));
        }
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// A transform holding an operation that is interpolated (or accumulated) as a matrix, as the one matrix it is against a
// `width` × `height` reference box; None for any other.
fn resolved_matrix_css(transform: &style::values::computed::Transform, width: f32, height: f32) -> Option<String> {
    use style::values::computed::transform::{Matrix3D, TransformOperation};
    use style::values::computed::Length;
    use style_traits::ToCss;
    if !mixed_as_matrix(transform) {
        return None;
    }
    let reference = euclid::default::Rect::new(euclid::default::Point2D::origin(), euclid::default::Size2D::new(Length::new(width), Length::new(height)));
    let (matrix, is_3d) = transform.to_transform_3d_matrix(Some(&reference)).ok()?;
    let matrix = Matrix3D::from(matrix);
    let op = if is_3d { TransformOperation::Matrix3D(matrix) } else { TransformOperation::Matrix(matrix.into_2d().ok()?) };
    Some(style::values::generics::transform::Transform(vec![op].into()).to_css_string())
}
// …whether `transform` holds one.
fn mixed_as_matrix(transform: &style::values::computed::Transform) -> bool {
    use style::values::computed::transform::TransformOperation;
    transform.0.iter().any(|op| matches!(op, TransformOperation::InterpolateMatrix { .. } | TransformOperation::AccumulateMatrix { .. }))
}
// …and the `[width, height]` of the reference box a percentage in the transform of animation `id`'s target resolves
// against, as the last layout placed it, unzoomed as an animation's lengths are: none where it has no box.
fn reference_size(engine: &StyleEngine, arena: &RealmArena, id: AnimationId) -> Option<[f64; 2]> {
    let model = &engine.web_animations;
    let effect = model.animations.get(&id)?.effect?;
    let target = model.effects.get(&effect)?.target.as_ref()?.node;
    if !crate::rendered::has_own_box(arena, target) {
        return None;
    }
    let style = crate::style::primary_style(arena, target)?;
    let [_, _, w, h] = crate::geometry::reference_box(arena, target, &style)?;
    Some([w, h].map(|side| side / crate::svg_geometry::zoom_of(Some(&style))))
}

fn optional_number<'s>(scope: &mut v8::PinScope<'s, '_>, value: Option<f64>) -> v8::Local<'s, v8::Value> {
    match value {
        Some(n) => v8::Number::new(scope, n).into(),
        None => v8::null(scope).into(),
    }
}

fn string_value<'s>(scope: &mut v8::PinScope<'s, '_>, text: &str) -> v8::Local<'s, v8::Value> {
    v8::String::new(scope, text).map_or_else(|| v8::undefined(scope).into(), Into::into)
}

// __dom.animState(animation) -> [playState, currentTime | null, startTime | null, playbackRate, pending,
// readyGeneration, readySettled, finishedGeneration, finishedSettled, replaceState, finishNotificationQueued, whether its times
// are in percent, of a progress timeline].
fn anim_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as AnimationId) else { return };
        at_time(engine, arena);
        let model = &engine.web_animations;
        let Some(a) = model.animations.get(&id) else { return };
        let play_state = match model.play_state(id) {
            PlayState::Idle => "idle",
            PlayState::Running => "running",
            PlayState::Paused => "paused",
            PlayState::Finished => "finished",
        };
        let replace_state = match a.replace_state {
            ReplaceState::Active => "active",
            ReplaceState::Removed => "removed",
            ReplaceState::Persisted => "persisted",
        };
        let items = [
            string_value(scope, play_state),
            optional_number(scope, model.current_time(id)),
            optional_number(scope, a.start_time),
            v8::Number::new(scope, a.playback_rate).into(),
            v8::Boolean::new(scope, a.pending.is_some()).into(),
            v8::Number::new(scope, a.ready.generation as f64).into(),
            v8::Boolean::new(scope, a.ready.settled).into(),
            v8::Number::new(scope, a.finished.generation as f64).into(),
            v8::Boolean::new(scope, a.finished.settled).into(),
            string_value(scope, replace_state),
            v8::Boolean::new(scope, a.finish_notification_queued).into(),
            v8::Boolean::new(scope, a.on_progress()).into(),
        ];
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// __dom.animTimeline(animation) -> the timeline style has a CSS animation on: a progress timeline's id, -1 for the document's,
// null for none, a name no timeline has among them; undefined for an animation of a page that is gone.
fn anim_timeline(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, _arena| {
        rv.set_null();
        let id = number_arg(scope, args.get(0)).map_or(0, |n| n as AnimationId);
        match engine.web_animations.animations.get(&id).and_then(|a| a.timeline) {
            Some(Timeline::Document(_)) => rv.set_int32(-1),
            Some(Timeline::Progress(id)) if id != 0 => rv.set_uint32(id),
            _ => {},
        }
    });
}

// __dom.animRange(animation) -> what of its timeline it runs along, from and to, each the timeline range it is in — `normal`
// alone, or null for the timeline's own — and the offset there: [range, offset, range, offset]; undefined for one of a page
// that is gone.
fn anim_range(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, _arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as AnimationId) else { return };
        let Some(range) = engine.web_animations.animations.get(&id).map(|a| &a.range) else { return };
        let mut items: Vec<v8::Local<v8::Value>> = Vec::with_capacity(4);
        for edge in [&range.start, &range.end] {
            items.push(match edge.name {
                TimelineRangeName::Normal => string_value(scope, "normal"),
                TimelineRangeName::None => v8::null(scope).into(),
                name => string_value(scope, &name.to_css_string()),
            });
            items.push(string_value(scope, &edge.lp.to_css_string()));
        }
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// __dom.animOverallProgress(animation) -> its overall progress (`Animations::overall_progress`), null for none.
fn anim_overall_progress(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as AnimationId) else { return rv.set_null() };
        at_time(engine, arena);
        match engine.web_animations.overall_progress(id) {
            Some(progress) => rv.set_double(progress),
            None => rv.set_null(),
        }
    });
}
// __dom.animTiming(effect) -> [localTime | null, progress | null, currentIteration | null, activeDuration, endTime,
// phase, duration, fill, percent] — what `getComputedTiming()` adds to the timing, and what it resolves of it: the iteration
// duration (`auto` 0, or on a progress timeline its share of that) and the fill mode (`auto` none, a keyframe effect's — §4.6
// "fill modes") — and whether its times are in percent, of a progress timeline.
fn anim_timing(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as EffectId) else { return };
        at_time(engine, arena);
        let Some(timing) = engine.web_animations.computed_timing(id) else { return };
        let model = &engine.web_animations;
        let Some(effect) = model.effects.get(&id) else { return };
        let given = model.timing_of(effect);
        let percent = effect.animation.and_then(|a| model.animations.get(&a)).is_some_and(|a| a.on_progress());
        let duration = given.duration;
        let fill = match given.fill {
            FillMode::None | FillMode::Auto => "none",
            FillMode::Forwards => "forwards",
            FillMode::Backwards => "backwards",
            FillMode::Both => "both",
        };
        let phase = match timing.phase {
            Phase::Before => "before",
            Phase::Active => "active",
            Phase::After => "after",
            Phase::Idle => "idle",
        };
        let items = [
            optional_number(scope, timing.local_time),
            optional_number(scope, timing.progress),
            optional_number(scope, timing.current_iteration),
            v8::Number::new(scope, timing.active_duration).into(),
            v8::Number::new(scope, timing.end_time).into(),
            string_value(scope, phase),
            v8::Number::new(scope, duration).into(),
            string_value(scope, fill),
            v8::Boolean::new(scope, percent).into(),
        ];
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// __dom.animSignals() -> [kind, animation, generation, …]: what the handles are to do, in order — settle a promise
// (`ready` / `readyReject` / `finished` / `finishedReject`, its generation), queue a microtask for the animation's
// finish notification (`finishNotification`, generation null), or hold the handle an event of which was queued
// (`eventQueued`, generation null).
fn anim_signals(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, _arena| {
        let signals = engine.web_animations.take_signals();
        let mut items: Vec<v8::Local<v8::Value>> = Vec::with_capacity(signals.len() * 3);
        for signal in signals {
            let (kind, animation, generation) = match signal {
                Signal::ReadyResolved { animation, generation } => ("ready", animation, Some(generation as f64)),
                Signal::ReadyRejected { animation, generation } => ("readyReject", animation, Some(generation as f64)),
                Signal::FinishedResolved { animation, generation } => ("finished", animation, Some(generation as f64)),
                Signal::FinishedRejected { animation, generation } => ("finishedReject", animation, Some(generation as f64)),
                Signal::FinishNotificationQueued { animation } => ("finishNotification", animation, None),
                Signal::EventQueued { animation } => ("eventQueued", animation, None),
            };
            items.push(string_value(scope, kind));
            items.push(v8::Number::new(scope, animation as f64).into());
            items.push(optional_number(scope, generation));
        }
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// __dom.animHeld(animation) -> whether its handle is held whatever the page holds of it (`held`).
fn anim_held(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as AnimationId) else { return rv.set_bool(false) };
        at_time(engine, arena);
        rv.set_bool(engine.web_animations.held(id));
    });
}

// __dom.animStrayed() -> [effect, …]: the effects whose target is another realm's now, an adoption having taken it — but a
// CSS animation's or transition's, which goes as its owner's style does.
fn anim_strayed(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    with_engine(scope, |scope, engine, arena| {
        let model = &engine.web_animations;
        let strayed = model.effects.iter().filter(|(_, e)| {
            e.target.as_ref().is_some_and(|t| arena.get(t.node).is_some_and(|n| n.realm != cid))
                && e.animation.and_then(|a| model.animations.get(&a)).is_none_or(|a| a.css.is_none())
        });
        let mut ids: Vec<EffectId> = strayed.map(|(&id, _)| id).collect();
        ids.sort_unstable();
        let items: Vec<v8::Local<v8::Value>> = ids.into_iter().map(|id| v8::Integer::new_from_unsigned(scope, id).into()).collect();
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// __dom.animList(nid, pseudo | null, subtree) -> [animation, …]: what `element.getAnimations({pseudoElement, subtree})` (an element) or a document's
// or shadow root's `getAnimations()` (subtree) reports — the relevant animations, in composite order.
fn anim_list(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, arena| {
        let Some(target) = target_arg(scope, &args, 0, 1) else { return rv.set(v8::Array::new(scope, 0).into()) };
        at_time(engine, arena);
        let subtree = args.get(2).boolean_value(scope);
        let ids = engine.relevant_animations(arena, &target, subtree);
        let items: Vec<v8::Local<v8::Value>> = ids.iter().map(|&id| v8::Number::new(scope, id as f64).into()).collect();
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// __dom.animAdopt(animation) -> [effect | 0, target nid | -1, name | null, kind]: a handle is
// made for an animation the engine made — `animation` (a CSS animation, its `animationName` the name) or `transition`
// (a CSS transition, its `transitionProperty`) — and for its effect: what they signal has somewhere to go from now on.
fn anim_adopt(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, _arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as AnimationId) else { return };
        let model = &mut engine.web_animations;
        let Some(a) = model.animations.get_mut(&id) else { return };
        a.handled = true;
        model.read(id);
        let Some(a) = model.animations.get(&id) else { return };
        let effect = a.effect;
        let (name, kind) = match &a.css {
            Some(css) => (Some(css.name()), if css.transition().is_some() { "transition" } else { "animation" }),
            None => (None, "script"),
        };
        let target = effect.and_then(|e| model.effects.get_mut(&e)).and_then(|e| {
            e.orphaned = false;
            e.target.clone()
        });
        let items = [
            v8::Number::new(scope, effect.unwrap_or(0) as f64).into(),
            v8::Number::new(scope, target.as_ref().map_or(-1.0, |t| t.node.to_f64())).into(),
            match name {
                Some(n) => string_value(scope, &n),
                None => v8::null(scope).into(),
            },
            string_value(scope, kind),
        ];
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// __dom.animEffectOptions(effect) -> [pseudoElement | null, composite, iterationComposite]: what a KeyframeEffect's
// attributes of those names read — its pseudo-element as the page named it, or as style targets it, and its composite
// operations, a CSS animation's as its style keeps them.
fn anim_effect_options(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, _arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as EffectId) else { return };
        let Some(e) = engine.web_animations.effects.get(&id) else { return };
        let pseudo = e.pseudo_element.clone().or_else(|| e.target.as_ref()?.pseudo.as_ref().and_then(crate::style::pseudo_name));
        let composite = match e.composite {
            CompositeOperation::Replace => "replace",
            CompositeOperation::Add => "add",
            CompositeOperation::Accumulate => "accumulate",
        };
        let iteration_composite = if e.iteration_composite_accumulate { "accumulate" } else { "replace" };
        let items = [
            match pseudo {
                Some(p) => string_value(scope, &p),
                None => v8::null(scope).into(),
            },
            string_value(scope, composite),
            string_value(scope, iteration_composite),
        ];
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// __dom.animEffectTiming(effect) -> [delay, endDelay, fill, iterationStart, iterations, duration, direction, easing]:
// an effect's timing as the engine holds it — a CSS animation's, which its style keeps up to date.
fn anim_effect_timing(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, _arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as EffectId) else { return };
        let Some(t) = engine.web_animations.effects.get(&id).map(|e| timing_items(&e.timing)) else { return };
        let items = t.map(|item| item.value(scope));
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// __dom.animKeyframes(effect) -> [count, then per keyframe: the timeline range its offset is in | null, offset — there in percent
// — | null, computed offset | null, easing, composite | null, declaration count, (property, value)…]: an effect's keyframes as
// `getKeyframes()` reports them — a script's as it wrote them, a CSS animation's from its `@keyframes` rule.
fn anim_keyframes(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    with_engine(scope, |scope, engine, arena| {
        let Some(id) = number_arg(scope, args.get(0)).map(|n| n as EffectId) else { return };
        let frames = engine.keyframes_text(arena, id);
        let mut items: Vec<v8::Local<v8::Value>> = vec![v8::Number::new(scope, frames.len() as f64).into()];
        for KeyframeText { offset, computed, easing, composite, declarations } in frames {
            let (range, offset) = match offset {
                Some(Offset::Named(name, share)) => (Some(name), Some((share * 1e12).round() / 1e10)),
                Some(Offset::At(offset)) => (None, Some(offset)),
                None => (None, None),
            };
            items.push(match range {
                Some(name) => string_value(scope, &name.to_css_string()),
                None => v8::null(scope).into(),
            });
            for number in [offset, computed] {
                items.push(number.map_or_else(|| v8::null(scope).into(), |n| v8::Number::new(scope, n).into()));
            }
            items.push(string_value(scope, &easing));
            items.push(match composite {
                Some(c) => string_value(scope, &c),
                None => v8::null(scope).into(),
            });
            items.push(v8::Number::new(scope, declarations.len() as f64).into());
            for (name, value) in declarations {
                items.push(string_value(scope, &name));
                items.push(string_value(scope, &value));
            }
        }
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    });
}

// __dom.animReconcile(nids): what the animations on each element `nids` (a Float64Array) names set, looked at again
// (`StyleEngine::reconcile_animated`) — the rule set's generation moved (`GEN_CASCADE`) where one newly animates a
// property that reaches what is keyed on it.
fn anim_reconcile(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let nids = crate::dom::f64_arg(args.get(0)).to_vec();
    with_engine(scope, |_scope, engine, arena| {
        let ids: Vec<crate::dom::NodeId> = nids.iter().filter_map(|&n| crate::dom::NodeId::from_i64(n as i64).filter(|_| n >= 0.0)).collect();
        if engine.reconcile_animated(arena, &ids).0 {
            arena.generations.bump(crate::dom::GEN_CASCADE);
        }
    });
}

// The order the rendering update dispatches its animation events in (web-animations §4.2 "update animations and send
// events", step 5): each `(scheduled, animation, class, step)` — its scheduled event time, its animation, that
// animation's class (0 a CSS transition, 1 a CSS animation, 2 any other) and where it stands among the animation's own (`event_step`) — stably
// sorted by the time, to the microsecond (float noise in a time computed two ways must not split events due together),
// then those due together by class and the animations' composite order (`rank`: one the engine no longer has — a
// completed transition nothing holds — ahead of the ranked ones of its class), and an animation's by that step; otherwise as
// queued. Answers the events' indices.
pub(crate) fn event_order(events: &[(f64, AnimationId, u8, u8)], rank: &rustc_hash::FxHashMap<AnimationId, usize>) -> Vec<usize> {
    // (…a -0 rounded to the microsecond the 0 it ties with)
    let at = |t: f64| if t.is_finite() { (t * 1000.0).round() + 0.0 } else { t };
    let mut order: Vec<usize> = (0..events.len()).collect();
    order.sort_by(|&x, &y| {
        let (a, b) = (&events[x], &events[y]);
        at(a.0)
            .total_cmp(&at(b.0))
            .then(a.2.cmp(&b.2))
            .then(rank.get(&a.1).map_or(-1, |&r| r as i64).cmp(&rank.get(&b.1).map_or(-1, |&r| r as i64)))
            .then(a.3.cmp(&b.3))
    });
    order
}
// …of the events of one animation due together, its playback event ahead of its CSS ones, which go as queued — but a `cancel`
// of one that was over, `ended` as its last CSS event says, after them (Chrome 159, Firefox 162: `animationend` then `cancel`,
// where its `finished` promise's reaction removes its element).
pub(crate) fn event_step(kind: &str, playback: bool, ended: impl FnOnce() -> bool) -> u8 {
    match (playback, kind) {
        (false, _) => 1,
        (true, "cancel") if ended() => 2,
        (true, _) => 0,
    }
}

// __dom.keyframeProperty(member) -> the CSS name of the property a keyframe member is a keyframe property of, or null
// (keyframes.rs `keyframe_property`).
fn keyframe_property_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let member = args.get(0).to_rust_string_lossy(scope);
    // (…a custom property the member itself, as the page wrote it — a lone surrogate in it kept)
    if member.starts_with("--") {
        return rv.set(args.get(0));
    }
    match crate::keyframes::keyframe_property(&member).and_then(|p| v8::String::new(scope, &p)) {
        Some(p) => rv.set(p.into()),
        None => rv.set_null(),
    }
}
#[cfg(test)]
mod tests {
    use super::{event_order, event_step};

    // By time to the microsecond, then class, composite order (unranked first) and playback before CSS; stable.
    #[test]
    fn events_dispatch_in_the_order_the_update_owes() {
        let rank = [(7, 0), (8, 1)].into_iter().collect();
        let events = [
            (10.0002, 8, 1, event_step("animationend", false, || false)),
            (10.0001, 7, 1, event_step("animationend", false, || false)),
            (10.0, 9, 2, event_step("finish", true, || false)),
            (10.0, 5, 0, event_step("transitionend", false, || false)),
            (f64::NEG_INFINITY, 9, 2, event_step("finish", true, || false)),
            (10.0, 7, 1, event_step("cancel", true, || false)),
            (10.0, 7, 1, event_step("cancel", true, || true)),
        ];
        assert_eq!(event_order(&events, &rank), vec![4, 3, 5, 1, 6, 0, 2]);
        // (…a time just under 0 ties with 0: then its class decides)
        assert_eq!(event_order(&[(-0.0001, 1, 1, 1), (0.0001, 2, 0, 1)], &rank), vec![1, 0]);
    }
}

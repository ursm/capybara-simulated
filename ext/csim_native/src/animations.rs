// The Web Animations model (web-animations-1 §4): the document timeline, animations and their timing, and the timing
// of the effects they play. The engine owns every animation on a page — a script's (`element.animate`) and the ones
// CSS makes of styles — and a JS `Animation` / `KeyframeEffect` is a handle to one of these.
//
// Times are milliseconds, as the API reports them; the document timeline's time is the page's clock — or, of an animation
// on a scroll-driven timeline, percent of it (scroll_timelines.rs). What a script
// waits on — the `ready` and `finished` promises, the `finish` / `cancel` / `remove` events — is kept as state here
// and handed to the handles as `Signal`s: a promise is settled, or an event dispatched, by whoever holds the handle.

use std::borrow::Cow;
use std::cmp::Ordering;
use rustc_hash::FxHashMap;

use style::properties::animated_properties::{AnimationValue, AnimationValueMap};
use style::properties::{ComputedValues, LonghandId, OwnedPropertyDeclarationId, PropertyDeclarationBlock};
use style::selector_parser::PseudoElement;
use style::servo_arc::Arc;
use style::shared_lock::Locked;
use style::values::animated::{Animate, Procedure};
use style::values::computed::easing::ComputedTimingFunction;
use style::values::computed::ContentVisibility;
use style::values::generics::easing::{BeforeFlag, TimingKeyword};
use style::values::specified::animation::TimelineRangeName;
use style::Atom;

use crate::css::{Css, CssEvent, CssKind};
use crate::dom::NodeId;
use crate::scroll_timelines::{AttachmentRange, ProgressTimelines, Timeline, TimelineId};

pub(crate) type AnimationId = u32;
pub(crate) type EffectId = u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FillMode {
    None,
    Forwards,
    Backwards,
    Both,
    Auto,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PlaybackDirection {
    Normal,
    Reverse,
    Alternate,
    AlternateReverse,
}

// An effect's timing properties (§4.5.3 – §4.8): its delays, fill, iterations and their duration, direction and
// easing. A duration of `auto` is 0 for a keyframe effect (§4.9.2), but on a progress timeline (`along_progress`).
#[derive(Clone, Debug)]
pub(crate) struct EffectTiming {
    pub(crate) delay: f64,
    pub(crate) end_delay: f64,
    pub(crate) fill: FillMode,
    pub(crate) iteration_start: f64,
    pub(crate) iterations: f64,
    pub(crate) duration: f64,
    pub(crate) auto_duration: bool,
    pub(crate) direction: PlaybackDirection,
    pub(crate) easing: ComputedTimingFunction,
    // The easing as a script wrote it, canonical at double precision (easing.rs), which the engine's form loses: what
    // `getTiming()` reports. None for a timing style gave.
    pub(crate) written_easing: Option<Box<str>>,
}

impl Default for EffectTiming {
    fn default() -> Self {
        EffectTiming {
            delay: 0.0,
            end_delay: 0.0,
            fill: FillMode::Auto,
            iteration_start: 0.0,
            iterations: 1.0,
            duration: 0.0,
            auto_duration: false,
            direction: PlaybackDirection::Normal,
            easing: ComputedTimingFunction::Keyword(TimingKeyword::Linear),
            written_easing: None,
        }
    }
}

// Where an effect stands against its active interval (§4.8.3), as its local time puts it; `Idle` when it has none.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Phase {
    Before,
    Active,
    After,
    Idle,
}

// An effect's timing at one local time (§4.8 – §4.11), as `getComputedTiming()` reports it and composition reads it:
// its phase, active time, the iteration it is in and its progress through it (eased, and in the direction that
// iteration runs), all unresolved (None) where the effect is not in effect.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct ComputedTiming {
    pub(crate) phase: Phase,
    pub(crate) local_time: Option<f64>,
    pub(crate) active_duration: f64,
    pub(crate) end_time: f64,
    pub(crate) active_time: Option<f64>,
    pub(crate) current_iteration: Option<f64>,
    pub(crate) progress: Option<f64>,
    // css-easing's "before flag", of the effect's step easing and of its keyframes': which side of a jump it is on.
    pub(crate) before_jump: bool,
}

fn eased(easing: &ComputedTimingFunction, progress: f64, before_jump: bool) -> f64 {
    easing.calculate_output(progress, if before_jump { BeforeFlag::Set } else { BeforeFlag::Unset }, 1e-7)
}

impl EffectTiming {
    // The fill a keyframe effect has for `auto` (§4.8.2: none).
    fn fill(&self) -> FillMode {
        if self.fill == FillMode::Auto { FillMode::None } else { self.fill }
    }

    // §4.8.1: zero when either the iteration duration or the count is, whatever the other (0 × ∞ included).
    pub(crate) fn active_duration(&self) -> f64 {
        if self.duration == 0.0 || self.iterations == 0.0 { 0.0 } else { self.duration * self.iterations }
    }

    // §4.5.4.
    pub(crate) fn end_time(&self) -> f64 {
        (self.delay + self.active_duration() + self.end_delay).max(0.0)
    }

    // The timing in percent of a progress timeline (web-animations-2, "convert a time-based animation to a proportional
    // animation"), its delays and iterations sharing `interval` of it as they share their time — an `auto` duration what
    // its iterations share of it alone, "as it is not possible to mix time and proportions", and so an endless one (Chrome and
    // Firefox). (…none where they take no time, or are without end)
    fn along_progress(&self, interval: f64) -> EffectTiming {
        let share = |part: f64, whole: f64| if whole > 0.0 && whole.is_finite() { part / whole * interval } else { 0.0 };
        let [delay, duration, end_delay] = if self.auto_duration || self.duration.is_infinite() {
            [0.0, share(1.0, self.iterations), 0.0]
        } else {
            [self.delay, self.duration, self.end_delay].map(|part| share(part, self.end_time()))
        };
        EffectTiming { delay, duration, end_delay, ..self.clone() }
    }

    // The timing at local time `local_time` of an effect played at `playback_rate` (whose sign is the animation
    // direction the phase boundaries are resolved by, §4.8.3).
    pub(crate) fn computed(&self, local_time: Option<f64>, playback_rate: f64) -> ComputedTiming {
        self.computed_at(local_time, playback_rate, false)
    }
    // …with §4.6.6's ENDPOINT-INCLUSIVE active interval flag: a local time on the boundary the animation is playing
    // towards is in the active interval, not past it — what `commitStyles()` asks (§6.4, "commit computed styles"), so a
    // finished animation's last frame is what it writes, whichever way it played and whatever its fill — and what a progress
    // timeline at 0% or 100% has (web-animations-2 "at timeline boundary").
    pub(crate) fn computed_at(&self, local_time: Option<f64>, playback_rate: f64, endpoint_inclusive: bool) -> ComputedTiming {
        let active_duration = self.active_duration();
        let end_time = self.end_time();
        let mut out = ComputedTiming {
            phase: Phase::Idle,
            local_time,
            active_duration,
            end_time,
            active_time: None,
            current_iteration: None,
            progress: None,
            before_jump: false,
        };
        let Some(local) = local_time else { return out };

        // §4.8.3: the phase, boundaries resolved towards the direction the animation is playing in.
        let backwards = playback_rate < 0.0;
        let before_active = self.delay.min(end_time).max(0.0);
        let active_after = (self.delay + active_duration).min(end_time).max(0.0);
        out.phase = if local < before_active || (backwards && !endpoint_inclusive && local == before_active) {
            Phase::Before
        } else if local > active_after || (!backwards && !endpoint_inclusive && local == active_after) {
            Phase::After
        } else {
            Phase::Active
        };

        // §4.8.4: the active time.
        let fill = self.fill();
        let fills_backwards = matches!(fill, FillMode::Backwards | FillMode::Both);
        let fills_forwards = matches!(fill, FillMode::Forwards | FillMode::Both);
        let active_time = match out.phase {
            Phase::Before if fills_backwards => (local - self.delay).max(0.0),
            Phase::Active => local - self.delay,
            Phase::After if fills_forwards => (local - self.delay).min(active_duration).max(0.0),
            _ => return out,
        };
        out.active_time = Some(active_time);

        // §4.9.1: the overall progress.
        // (…all its iterations as it ends, however a division would round them)
        let overall = if self.duration == 0.0 || active_time == active_duration {
            if out.phase == Phase::Before { 0.0 } else { self.iterations }
        } else {
            active_time / self.duration
        } + self.iteration_start;

        // §4.9.2: the simple iteration progress — the end of an iteration that ends where the active interval does,
        // not the start of the next.
        let mut simple = if overall.is_infinite() { self.iteration_start % 1.0 } else { overall % 1.0 };
        if simple == 0.0
            && matches!(out.phase, Phase::Active | Phase::After)
            && active_time == active_duration
            && self.iterations != 0.0
        {
            simple = 1.0;
        }

        // §4.9.4: the current iteration.
        let current_iteration = if out.phase == Phase::After && self.iterations.is_infinite() {
            f64::INFINITY
        } else if simple == 1.0 {
            overall.floor() - 1.0
        } else {
            overall.floor()
        };
        out.current_iteration = Some(current_iteration);

        // §4.10: the directed progress…
        let forwards = match self.direction {
            PlaybackDirection::Normal => true,
            PlaybackDirection::Reverse => false,
            PlaybackDirection::Alternate | PlaybackDirection::AlternateReverse => {
                let mut d = current_iteration;
                if self.direction == PlaybackDirection::AlternateReverse {
                    d += 1.0;
                }
                d.is_infinite() || d % 2.0 == 0.0
            },
        };
        let directed = if forwards { simple } else { 1.0 - simple };

        // …and §4.11: the transformed progress, eased — a step easing told which side of a jump it is on.
        out.before_jump = (out.phase == Phase::Before && forwards) || (out.phase == Phase::After && !forwards);
        out.progress = Some(eased(&self.easing, directed, out.before_jump));
        out
    }
}

// §5.3.4 / §5.4.4.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CompositeOperation {
    Replace,
    Add,
    Accumulate,
}

// The element (or its pseudo-element) an effect animates.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Target {
    pub(crate) node: NodeId,
    pub(crate) pseudo: Option<PseudoElement>,
}

// Lists by target — the effects of each, or the animations its style owns — an element's own and its pseudo-elements' apart: a
// view transition's tree makes thousands of its document's element.
pub(crate) struct ByTarget<T>(FxHashMap<NodeId, FxHashMap<Option<PseudoElement>, Vec<T>>>);
impl<T> Default for ByTarget<T> {
    fn default() -> Self {
        Self(FxHashMap::default())
    }
}
impl<T: Copy + PartialEq> ByTarget<T> {
    pub(crate) fn add(&mut self, target: &Target, item: T) {
        self.0.entry(target.node).or_default().entry(target.pseudo.clone()).or_default().push(item);
    }
    pub(crate) fn remove(&mut self, target: &Target, item: T) {
        let Some(of_node) = self.0.get_mut(&target.node) else { return };
        let Some(list) = of_node.get_mut(&target.pseudo) else { return };
        list.retain(|&other| other != item);
        if list.is_empty() {
            of_node.remove(&target.pseudo);
        }
        if of_node.is_empty() {
            self.0.remove(&target.node);
        }
    }
    pub(crate) fn of<'a>(&'a self, target: &Target) -> impl Iterator<Item = T> + use<'a, T> {
        self.0.get(&target.node).and_then(|of_node| of_node.get(&target.pseudo)).into_iter().flatten().copied()
    }
    // …of `node` and its pseudo-elements.
    pub(crate) fn of_node(&self, node: NodeId) -> impl Iterator<Item = T> + '_ {
        self.0.get(&node).into_iter().flat_map(|of_node| of_node.values().flatten().copied())
    }
    pub(crate) fn has_node(&self, node: NodeId) -> bool {
        self.0.contains_key(&node)
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(crate) fn iter(&self) -> impl Iterator<Item = T> + '_ {
        self.0.values().flat_map(|of_node| of_node.values().flatten().copied())
    }
}

// Where a keyframe sits: at a share of its effect's iteration, or at one of a named timeline range (scroll-animations-1 §4.2),
// a share of that which its animation's timeline has it at (`Animations::offset_of`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Offset {
    At(f64),
    Named(TimelineRangeName, f64),
}

// A keyframe as the page gave it (§5.3.3): where it sits (its computed offset), the easing to the next one and how
// its values composite (None: the effect's), and its declarations as parsed — shorthands expanded to longhands.
#[derive(Clone, Debug)]
pub(crate) struct Keyframe {
    pub(crate) offset: Offset,
    pub(crate) easing: Option<ComputedTimingFunction>,
    pub(crate) composite: Option<CompositeOperation>,
    pub(crate) block: Arc<Locked<PropertyDeclarationBlock>>,
    // What a script's keyframe was written as (keyframes.rs), which `getKeyframes()` reports — none for a keyframe a
    // style rule or a transition made.
    pub(crate) written: Option<Box<crate::keyframes::Written>>,
}

// A keyframe's value of one property, computed against the target's style (§5.3.3 "computing property values").
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ComputedFrame {
    // Which of the effect's keyframes it is of.
    pub(crate) keyframe: usize,
    pub(crate) offset: Offset,
    pub(crate) easing: Option<ComputedTimingFunction>,
    pub(crate) composite: CompositeOperation,
    pub(crate) value: AnimationValue,
}

// An effect's keyframes as values of the target: per property, the keyframes that set it in offset order, and the
// target's own value of it (its base value, what a neutral keyframe and a non-replace composite stand on when no
// effect below says otherwise).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ComputedKeyframes {
    pub(crate) properties: Vec<(OwnedPropertyDeclarationId, Vec<ComputedFrame>, Option<AnimationValue>)>,
}
impl ComputedKeyframes {
    // The value the effect's keyframe `keyframe` has of `property`.
    pub(crate) fn value_of(&self, keyframe: usize, property: style::properties::PropertyDeclarationId<'_>) -> Option<&AnimationValue> {
        let (_, frames, _) = self.properties.iter().find(|(id, ..)| id.as_borrowed() == property)?;
        frames.iter().find(|frame| frame.keyframe == keyframe).map(|frame| &frame.value)
    }
}

// What an effect's keyframes were computed from: its target's style as it then was, the style it inherits from (the
// base values a neutral keyframe stands on inherit from it, as does anything the keyframes say `inherit` to), whether
// they refer to anything beyond the target's style — that parent's, the root's font (`rem`), the viewport or a container
// (their units), an attribute — which a restyle can move without moving it, whether they are of its font, and the custom
// properties of it their `var()`s name, both of which animations move.
#[derive(Clone, Debug)]
pub(crate) struct KeyframeInputs {
    pub(crate) style: Arc<ComputedValues>,
    pub(crate) parent: Option<Arc<ComputedValues>>,
    pub(crate) contextual: bool,
    pub(crate) font_relative: bool,
    pub(crate) variables: Vec<Atom>,
}

// An effect an animation plays (§4.5, §5.3): its timing, the element it animates, its keyframes and how they
// composite; and those keyframes computed for the target as it was last styled (None until then, or since the target
// or the keyframes changed) — from what, and whether the target was restyled since, which computes them again only
// where what they were computed from moved.
#[derive(Clone, Debug)]
pub(crate) struct Effect {
    pub(crate) timing: EffectTiming,
    pub(crate) animation: Option<AnimationId>,
    pub(crate) target: Option<Target>,
    pub(crate) keyframes: Vec<Keyframe>,
    pub(crate) composite: CompositeOperation,
    pub(crate) iteration_composite_accumulate: bool,
    // Its pseudo-element as a page named it (`KeyframeEffect.pseudoElement`), which its target keeps only where it is one
    // style generates; none for one style made, whose target's is it.
    pub(crate) pseudo_element: Option<String>,
    // The easing out of the keyframe standing in at 0 for a property no keyframe there sets: a CSS animation's
    // `animation-timing-function` (css-animations-1 §3), linear for a script's (a neutral keyframe, web-animations
    // §5.3.4).
    pub(crate) implicit_easing: Option<ComputedTimingFunction>,
    pub(crate) computed: Option<ComputedKeyframes>,
    pub(crate) computed_from: Option<KeyframeInputs>,
    pub(crate) restyled: bool,
    // Its keyframes' values were given rather than declared (a CSS transition's from and to): nothing computes them.
    pub(crate) given: bool,
    // Its handle is gone, and it goes when its animation lets it go.
    pub(crate) orphaned: bool,
}

// When the pending task of an animation in skipped contents is due: as those are shown, neither engine having made it before
// (nor Firefox gone on with one a script has moved since); or, once a script has read it, at the next frame, its time then.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Due {
    Shown,
    Read,
    At(f64),
}

// A task an animation has pending until its timeline's next frame (§4.4.4 – §4.4.10): a play or a pause that takes
// its time from the frame it becomes ready in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PendingTask {
    Play,
    Pause,
}

// The cascade origin an animation's values are declared in (css-cascade-5 §6.1): a CSS transition's its own, above
// the important author declarations; every other animation's the animations origin, below them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AnimationOrigin {
    Animations,
    Transitions,
}

// §4.4.16.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum PlayState {
    Idle,
    Running,
    Paused,
    Finished,
}

// §5.5.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReplaceState {
    Active,
    Removed,
    Persisted,
}

// A promise of an animation, as the model sees it: which one it is now (a promise replaced by a new one is a new
// generation) and whether that one is settled.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct PromiseState {
    pub(crate) generation: u32,
    pub(crate) settled: bool,
}

impl PromiseState {
    fn replace(&mut self, settled: bool) {
        self.generation += 1;
        self.settled = settled;
    }
}

// What a handle is to do for an animation: settle a promise (the generation says which).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Signal {
    ReadyResolved { animation: AnimationId, generation: u32 },
    ReadyRejected { animation: AnimationId, generation: u32 },
    FinishedResolved { animation: AnimationId, generation: u32 },
    FinishedRejected { animation: AnimationId, generation: u32 },
    // A finish notification was queued for the next microtask checkpoint: the handle is to run it then
    // (`finish_notification`).
    FinishNotificationQueued { animation: AnimationId },
    // A playback event of the animation was queued: the handle is to be held until it is dispatched (`held`).
    EventQueued { animation: AnimationId },
}

// A playback event of an animation a handle holds — `finish`, `cancel` or `remove` — in the document's pending
// animation event queue (§4.4.2, §4.4.13, §5.5): `current_time` / `timeline_time` what its `AnimationPlaybackEvent`
// carries, `scheduled` its scheduled event time at the document's time (its timeline's origin time on; negative
// infinity for none), and `class` its animation's class in composite order as it was when it was queued — 0 a CSS
// transition, 1 a CSS animation, 2 any other — which places it where the engine no longer can — and `cancelled` the place of
// a CSS one that it cancels, among those of its class.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct PlaybackEvent {
    pub(crate) animation: AnimationId,
    pub(crate) kind: &'static str,
    pub(crate) current_time: Option<f64>,
    pub(crate) timeline_time: Option<f64>,
    // Whether they are in percent, of a progress timeline.
    pub(crate) percent: bool,
    pub(crate) scheduled: f64,
    pub(crate) class: u8,
    pub(crate) cancelled: Option<crate::css::CssPlace>,
}

// A script-visible error of an animation method (§4.4): a DOMException's name, or a TypeError.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AnimationError {
    InvalidState,
    Type,
}

// An animation (§4.4): what drives an effect along a timeline.
#[derive(Clone, Debug)]
pub(crate) struct Animation {
    pub(crate) effect: Option<EffectId>,
    // Its timeline, None without one.
    pub(crate) timeline: Option<Timeline>,
    // What of a progress timeline it runs along.
    pub(crate) range: AttachmentRange,
    pub(crate) start_time: Option<f64>,
    // Whether its start time is where its progress timeline's start puts it, as a play has it, no script having set one
    // (web-animations-2 "auto-align start time").
    auto_align: bool,
    pub(crate) hold_time: Option<f64>,
    pub(crate) playback_rate: f64,
    pub(crate) pending_playback_rate: Option<f64>,
    pub(crate) pending: Option<PendingTask>,
    // …and when that task is due to have run, of one in skipped contents (`Animations::skipped`).
    due: Due,
    previous_current_time: Option<f64>,
    // A finish notification queued for the next microtask checkpoint (§4.4.15), which `finish_notification` runs.
    pub(crate) finish_notification_queued: bool,
    pub(crate) ready: PromiseState,
    pub(crate) finished: PromiseState,
    pub(crate) replace_state: ReplaceState,
    // Its place in composite order among script animations (§5.4.2): the order they were made in.
    pub(crate) sequence: u64,
    // What it is as a CSS animation, if style made it.
    pub(crate) css: Option<Css>,
    // A JS handle holds it: what it signals has somewhere to go.
    pub(crate) handled: bool,
    // It is of a document its window has gone on from (`Animations::succeeded`).
    pub(crate) outlived: bool,
}

impl Animation {
    pub(crate) fn on_progress(&self) -> bool {
        matches!(self.timeline, Some(Timeline::Progress(_)))
    }
    // An event's scheduled event time, due `at` on its timeline: at the document's time — none on a progress timeline, whose
    // time is no moment (web-animations-1 §4.4.2 has them of "monotonically increasing" timelines alone).
    pub(crate) fn scheduled(&self, at: f64) -> f64 {
        match self.timeline {
            Some(Timeline::Document(origin)) => at + origin,
            Some(Timeline::Progress(_)) => f64::NEG_INFINITY,
            None => at,
        }
    }
}

// The document's animations and effects, and its timeline's time.
#[derive(Default)]
pub(crate) struct Animations {
    pub(crate) animations: FxHashMap<AnimationId, Animation>,
    pub(crate) effects: FxHashMap<EffectId, Effect>,
    // The effects of each target, and the elements an op touched since the last flush.
    by_target: ByTarget<EffectId>,
    dirty_targets: Vec<NodeId>,
    // Whether a rendering update has begun and not yet reached its "update animations and send events": a CSS animation
    // or transition its earlier steps' style flush made — the resize steps', which lay out a frame's container — is the
    // update's own style update's, made after its animation frame callbacks in a browser, which runs no such flush there
    // (`Css::fresh`).
    pub(crate) in_update: bool,
    // The ids last handed out.
    next_animation: AnimationId,
    next_effect: EffectId,
    next_sequence: u64,
    // The document timeline's current time (ms), None before the page has one.
    pub(crate) timeline_time: Option<f64>,
    // …and its progress timelines.
    pub(crate) progress: ProgressTimelines,
    // Whether the document is fully active no more (`document_inactive`).
    inactive: bool,
    pub(crate) signals: Vec<Signal>,
    // The playback events queued since the last rendering update took them (`take_playback_events`), and the animations
    // they are of…
    playback_events: Vec<PlaybackEvent>,
    queued: rustc_hash::FxHashSet<AnimationId>,
    // …and the events the CSS animations owe.
    pub(crate) css_events: Vec<CssEvent>,
    // The place of each pseudo-element of the last view transition's tree in composite order (`ViewTransition::ranks`).
    pub(crate) transition_order: FxHashMap<PseudoElement, usize>,
    // The elements whose animations' properties changed — an effect came or went, or its keyframes changed — since a
    // flush last took them (`take_retargeted`) to look again at what they set (`StyleEngine::reconcile_animated`).
    retargeted: Vec<NodeId>,
    // The CSS animations and transitions of what is in contents the page skips (`StyleEngine::find_skipped_animations`). Time
    // goes on for them, but nothing is told or styled of it until those contents are shown: Chrome and Firefox both, where
    // css-contain-2 §4 has them "not advance in their timeline". One made in them is pending until then (Firefox and the text;
    // Chrome has one a script has read run), and starts as `Animation::due` says.
    pub(crate) skipped: rustc_hash::FxHashSet<AnimationId>,
    // …and those among them whose progress timeline has moved since, which shows once they are shown (Chrome 159 and Firefox 162,
    // 2026-12-31).
    left_behind: rustc_hash::FxHashSet<AnimationId>,
    // The animations given another range to run along since the last update.
    ranged: Vec<AnimationId>,
    // The CSS animations each target owns, which style asks about every restyle.
    pub(crate) css_by_owner: ByTarget<AnimationId>,
    // Style change events that started transitions, counted: a transition's place among its owner's.
    pub(crate) style_changes: u64,
    // The transitions that ran to their end with nothing holding them, by owning element (css_transitions.rs).
    pub(crate) completed_transitions: FxHashMap<NodeId, Vec<crate::css_transitions::CompletedTransition>>,
    // …and those a handle holds that the last rendering update saw end, until the styles are next updated
    // (`transition_state`).
    pub(crate) ended_transitions: Vec<AnimationId>,
}

impl Animations {
    // The document is fully active no more — its frame removed or navigated, its window closed — while a script elsewhere may
    // hold its animations yet: its timeline is inactive from now on (§4.3.1), its time unresolved, its progress
    // timelines stay as the last update had them (Chrome and Firefox), and nothing of it is rendered, which cancels its CSS
    // animations and transitions, with no event, and starts none.
    pub(crate) fn document_inactive(&mut self) {
        let mut owned: Vec<AnimationId> = self.animations.iter().filter(|(_, a)| a.css.as_ref().is_some_and(|css| css.owner.is_some())).map(|(&id, _)| id).collect();
        owned.sort_unstable();
        for id in owned {
            self.unrendered(id);
        }
        self.playback_events.clear();
        self.queued.clear();
        self.css_events.clear();
        self.timeline_time = None;
        self.ranged.clear();
        self.inactive = true;
    }
    // The model of the next document of a window that is kept (CLAUDE.md: v8_runtime.rb `reuse_frame_realm`), whose scripts
    // may hold the animations and effects of the last yet: those stay as they stand in a document that is gone, which shows
    // nothing of them — with no timeline, no target, and no event to come — and their ids are none of the next one's.
    pub(crate) fn succeeded(mut self) -> Animations {
        self.document_inactive();
        self.animations.retain(|_, a| a.handled);
        for a in self.animations.values_mut() {
            a.timeline = None;
            a.outlived = true;
        }
        let animations = &self.animations;
        self.effects.retain(|_, e| {
            e.animation = e.animation.filter(|a| animations.contains_key(a));
            e.target = None;
            e.computed = None;
            e.animation.is_some() || !e.orphaned
        });
        Animations {
            animations: self.animations,
            effects: self.effects,
            signals: self.signals,
            next_animation: self.next_animation,
            next_effect: self.next_effect,
            next_sequence: self.next_sequence,
            ..Animations::default()
        }
    }
    pub(crate) fn is_inactive(&self) -> bool {
        self.inactive
    }
    pub(crate) fn new_effect(&mut self, timing: EffectTiming) -> EffectId {
        self.next_effect += 1;
        let effect = Effect {
            timing,
            animation: None,
            target: None,
            keyframes: Vec::new(),
            composite: CompositeOperation::Replace,
            iteration_composite_accumulate: false,
            pseudo_element: None,
            implicit_easing: None,
            computed: None,
            computed_from: None,
            restyled: false,
            given: false,
            orphaned: false,
        };
        self.effects.insert(self.next_effect, effect);
        self.next_effect
    }

    // An animation's handle is gone (and it was idle or over, or the handle would have been kept): it goes, and its
    // effect with it where the effect's own handle went already — unless style still owns it, which keeps it for a
    // handle made anew.
    pub(crate) fn drop_animation(&mut self, id: AnimationId) {
        let Some(a) = self.animations.get_mut(&id) else { return };
        if a.css.as_ref().is_some_and(|css| css.owner.is_some()) {
            a.handled = false;
            return;
        }
        self.touch(id);
        self.set_effect(id, None);
        self.animations.remove(&id);
    }

    // An effect's handle is gone: it goes now if no animation plays it, else with the animation that does.
    pub(crate) fn drop_effect(&mut self, effect: EffectId) {
        let Some(e) = self.effects.get_mut(&effect) else { return };
        if e.animation.is_some() {
            e.orphaned = true;
            return;
        }
        self.set_target(effect, None);
        self.effects.remove(&effect);
    }

    // An effect's target becomes `target`: its values leave the old one and reach the new one, computed anew.
    pub(crate) fn set_target(&mut self, effect: EffectId, target: Option<Target>) {
        let Some(e) = self.effects.get_mut(&effect) else { return };
        if e.target == target {
            return;
        }
        let old = std::mem::replace(&mut e.target, target.clone());
        e.computed = None;
        if let Some(old) = old {
            self.dirty_targets.push(old.node);
            self.retargeted.push(old.node);
            self.by_target.remove(&old, effect);
        }
        if let Some(t) = target {
            self.dirty_targets.push(t.node);
            self.retargeted.push(t.node);
            self.by_target.add(&t, effect);
        }
    }

    // `node` was restyled: its effects' keyframes are computed again, from the style it has now — where what they were
    // computed from moved.
    pub(crate) fn target_restyled(&mut self, node: NodeId) {
        for effect in self.by_target.of_node(node) {
            if let Some(e) = self.effects.get_mut(&effect) {
                e.restyled = true;
            }
        }
    }
    // …whose `d` is written, which the style under its animations may be of: a neutral keyframe stands on that.
    pub(crate) fn target_rewritten(&mut self, node: NodeId) {
        for effect in self.by_target.of_node(node) {
            if let Some(e) = self.effects.get_mut(&effect) {
                (e.restyled, e.computed_from) = (true, None);
            }
        }
    }

    // Something other than their targets' styles that keyframes are computed from moved: those that were are computed again.
    pub(crate) fn context_moved(&mut self) {
        for effect in self.effects.values_mut().filter(|e| e.computed_from.as_ref().is_some_and(|inputs| inputs.contextual)) {
            effect.restyled = true;
        }
    }

    // …and the registrations of the custom properties, which say what a keyframe's value of one is: all of them are.
    pub(crate) fn registrations_moved(&mut self) {
        for effect in self.effects.values_mut().filter(|e| !e.given) {
            effect.computed_from = None;
            effect.restyled = true;
        }
    }

    // What an effect animates changed (its keyframes, its composite): computed anew, and its target restyled.
    pub(crate) fn keyframes_changed(&mut self, effect: EffectId) {
        let Some(e) = self.effects.get_mut(&effect) else { return };
        e.computed = None;
        if let Some(t) = &e.target {
            self.dirty_targets.push(t.node);
        }
    }

    // …and the properties it sets may be others: its target is reported (`take_retargeted`).
    pub(crate) fn properties_changed(&mut self, effect: EffectId) {
        if let Some(t) = self.effects.get(&effect).and_then(|e| e.target.as_ref()) {
            self.retargeted.push(t.node);
        }
    }

    // The elements whose animations' properties changed since this was last asked.
    pub(crate) fn take_retargeted(&mut self) -> Vec<NodeId> {
        let mut out = std::mem::take(&mut self.retargeted);
        out.sort_unstable_by_key(|n| (n.idx, n.generation));
        out.dedup();
        out
    }

    // What an animation shows moved otherwise than with the clock (a seek, a pause, a change of timing or effect):
    // its target is restyled at the next flush.
    pub(crate) fn touch(&mut self, id: AnimationId) {
        let node = self
            .animations
            .get(&id)
            .and_then(|a| a.effect)
            .and_then(|e| self.effects.get(&e))
            .and_then(|e| e.target.as_ref())
            .map(|t| t.node);
        if let Some(node) = node {
            self.dirty_targets.push(node);
        }
    }

    // How many elements an op touched since the last flush — and of them those since `at` such a count was, each once (a
    // flush between, all of them).
    pub(crate) fn touched(&self) -> usize {
        self.dirty_targets.len()
    }
    pub(crate) fn touched_since(&self, at: usize) -> u32 {
        let mut since: Vec<NodeId> = self.dirty_targets.get(at..).unwrap_or(&self.dirty_targets).to_vec();
        since.sort_unstable_by_key(|n| (n.idx, n.generation));
        since.dedup();
        since.len() as u32
    }

    // `node`'s animated values are to be composed again, whatever became of its animations.
    pub(crate) fn recompose(&mut self, node: NodeId) {
        self.dirty_targets.push(node);
    }

    // The elements whose animated values are to be composed again at this flush: every one a frame moved or an op
    // touched since the last.
    pub(crate) fn take_targets_to_restyle(&mut self) -> Vec<NodeId> {
        let mut out = std::mem::take(&mut self.dirty_targets);
        out.sort_unstable_by_key(|n| (n.idx, n.generation));
        out.dedup();
        out
    }

    // Does any effect animate `node`, or one of its pseudo-elements?
    pub(crate) fn animates(&self, node: NodeId) -> bool {
        self.by_target.has_node(node)
    }

    // …or is one of its CSS animations and transitions, or of theirs, whatever its effect targets by now?
    pub(crate) fn concerns(&self, node: NodeId) -> bool {
        self.animates(node) || self.css_by_owner.has_node(node)
    }

    // Whether the clock alone may change which elements are rendered: a running animation of what decides it.
    pub(crate) fn moves_rendering(&self) -> bool {
        use OwnedPropertyDeclarationId::Longhand;
        let decides = |p: &OwnedPropertyDeclarationId| matches!(p, Longhand(LonghandId::Display | LonghandId::ContentVisibility | LonghandId::Visibility));
        self.effects.values().any(|e| {
            e.computed.as_ref().is_some_and(|computed| computed.properties.iter().any(|(p, ..)| decides(p)))
                && e.animation.is_some_and(|id| self.play_state(id) == PlayState::Running && !self.animations[&id].on_progress())
        })
    }

    // Whether any effect's keyframes refer to more than their target's own style (`KeyframeInputs`).
    pub(crate) fn refers_beyond_targets(&self) -> bool {
        self.effects.values().any(|e| e.computed_from.as_ref().is_some_and(|inputs| inputs.contextual))
    }

    pub(crate) fn effects_targeting<'a>(&'a self, target: &Target) -> impl Iterator<Item = &'a Effect> + use<'a> {
        self.by_target.of(target).filter_map(|id| self.effects.get(&id))
    }

    pub(crate) fn pseudo_rank(&self, pseudo: &Option<PseudoElement>) -> (u8, usize) {
        pseudo_rank(&self.transition_order, pseudo)
    }
    // Whether anything is animated in the tree of `html`'s document's view transition (CSS View Transitions 1 §7.8): an
    // animation of one of its boxes running or paused, or with an event still to be sent.
    pub(crate) fn animates_transition(&self, html: NodeId) -> bool {
        let of_tree = |e: &&Effect| e.target.as_ref().and_then(|t| t.pseudo.as_ref()).is_some_and(crate::style::in_view_transition);
        self.by_target.of_node(html).filter_map(|id| self.effects.get(&id)).filter(of_tree).filter_map(|e| e.animation).any(|id| {
            matches!(self.play_state(id), PlayState::Running | PlayState::Paused)
                || self.css_events.iter().any(|e| e.animation == id)
                || self.playback_events.iter().any(|e| e.animation == id)
        })
    }

    // The effects that show in `target` now, the last in composite order first.
    pub(crate) fn effects_shown(&self, target: &Target, tree_order: &impl Fn(NodeId, NodeId) -> Ordering) -> Vec<&Effect> {
        let mut shown: Vec<(AnimationId, &Effect)> = self
            .effects_targeting(target)
            .filter_map(|e| Some((e.animation?, e)))
            .filter(|(id, _)| self.animations[id].replace_state != ReplaceState::Removed)
            .filter(|(_, e)| self.computed_timing_of(e).is_some_and(|timing| timing.progress.is_some()))
            .collect();
        shown.sort_by(|(x, _), (y, _)| self.composite_order(*y, *x, tree_order));
        shown.into_iter().map(|(_, e)| e).collect()
    }

    // The effect stack of animation `id`'s target up to and including it, its own effect there though it is removed: the
    // partial one whose values `commitStyles()` writes (web-animations §6.4).
    pub(crate) fn stack_up_to(&self, id: AnimationId, tree_order: &impl Fn(NodeId, NodeId) -> Ordering) -> Vec<(EffectId, &Effect)> {
        let Some(target) = self.animations.get(&id).and_then(|a| self.effects.get(&a.effect?)?.target.as_ref()) else { return Vec::new() };
        self.stack(target, None, Some(id), tree_order)
    }
    // …those values: of the properties its effect animates only, each effect's keyframes as `recomputed` has them where it
    // does. Its own phase is ENDPOINT-INCLUSIVE, so that a finished, unfilled animation commits its last frame: that of one
    // below it, whose flag the text sets too, is not (Chrome and Firefox).
    pub(crate) fn committed_values(
        &self,
        id: AnimationId,
        stack: &[(EffectId, &Effect)],
        recomputed: &FxHashMap<EffectId, ComputedKeyframes>,
    ) -> AnimationValueMap {
        let mut values = AnimationValueMap::default();
        for &(at, effect) in stack {
            let Some((animation, computed)) = effect.animation.zip(recomputed.get(&at).or(effect.computed.as_ref())) else { continue };
            self.compose_effect(animation, effect, computed, &mut values, animation == id);
        }
        values
    }

    // Where two animations sort in composite order (web-animations §5.4.2): the CSS transitions first — by owning
    // element in tree order (`tree_order`), its pseudo-elements after it (`::marker`, `::before`, any other, `::after`),
    // then the style change that started each and its property's name (css-transitions-2 §4.1) — then the CSS animations
    // — by owning element as those, then place in `animation-name` (css-animations-2 §3.1) — and every other animation
    // after, in the order it was made (a CSS animation or transition whose owner let it go among them).
    pub(crate) fn composite_order(
        &self,
        x: AnimationId,
        y: AnimationId,
        tree_order: &impl Fn(NodeId, NodeId) -> Ordering,
    ) -> Ordering {
        // (class, owner, place among the owner's, name — or the order it was made in)
        let key = |id: AnimationId| {
            let a = &self.animations[&id];
            let css = a.css.as_ref().filter(|css| css.owner.is_some());
            match css.map(|css| (css.owner.as_ref().unwrap(), &css.kind)) {
                Some((owner, CssKind::Transition(t))) => (0, Some(owner), t.generation, css.unwrap().name()),
                Some((owner, CssKind::Animation(anim))) => (1, Some(owner), anim.position as u64, String::new()),
                None => (2, None, a.sequence, String::new()),
            }
        };
        let ((class_x, owner_x, place_x, name_x), (class_y, owner_y, place_y, name_y)) = (key(x), key(y));
        class_x.cmp(&class_y).then_with(|| match (owner_x, owner_y) {
            (Some(a), Some(b)) => (if a.node == b.node { Ordering::Equal } else { tree_order(a.node, b.node) })
                .then_with(|| self.pseudo_rank(&a.pseudo).cmp(&self.pseudo_rank(&b.pseudo)))
                .then_with(|| place_x.cmp(&place_y))
                .then_with(|| name_x.cmp(&name_y)),
            _ => place_x.cmp(&place_y),
        })
    }

    // Is animation `id` one of the transitions origin (css-cascade-5 §6.1): a CSS transition its owner owns? Every
    // other is of the animations origin.
    fn of_transitions_origin(&self, id: AnimationId) -> bool {
        self.animations[&id].css.as_ref().is_some_and(|css| css.owner.is_some() && css.transition().is_some())
    }

    // Composite `underlying` (what the effects below left, keyed by property) with every effect of `origin` animating
    // `target`, in composite order, at their animations' current times (§5.4.4 "the effect value of a keyframe
    // effect").
    pub(crate) fn compose(
        &self,
        target: &Target,
        origin: AnimationOrigin,
        underlying: &mut AnimationValueMap,
        tree_order: &impl Fn(NodeId, NodeId) -> Ordering,
    ) {
        for (_, effect) in self.stack(target, Some(origin), None, tree_order) {
            if let Some((animation, computed)) = effect.animation.zip(effect.computed.as_ref()) {
                self.compose_effect(animation, effect, computed, underlying, false);
            }
        }
    }

    // The effects animating `target`, in composite order: those of `origin`, or of either — up to and including animation
    // `last`'s.
    fn stack(
        &self,
        target: &Target,
        origin: Option<AnimationOrigin>,
        last: Option<AnimationId>,
        tree_order: &impl Fn(NodeId, NodeId) -> Ordering,
    ) -> Vec<(EffectId, &Effect)> {
        let wanted = |id: AnimationId| match origin {
            Some(AnimationOrigin::Transitions) => self.of_transitions_origin(id),
            Some(AnimationOrigin::Animations) => !self.of_transitions_origin(id),
            None => true,
        };
        let mut ordered: Vec<(AnimationId, (EffectId, &Effect))> = self
            .by_target
            .of(target)
            .filter_map(|id| Some((id, self.effects.get(&id)?)))
            .filter_map(|(id, e)| Some((e.animation?, (id, e))))
            // (…a removed animation's none, but the one committing its styles: §6.4 adds its effect to the stack)
            .filter(|&(id, _)| wanted(id) && (self.animations[&id].replace_state != ReplaceState::Removed || Some(id) == last))
            .collect();
        ordered.sort_by(|(x, _), (y, _)| self.composite_order(*x, *y, tree_order));
        if let Some(last) = last {
            ordered.truncate(ordered.iter().position(|(id, _)| *id == last).map_or(0, |at| at + 1));
        }
        ordered.into_iter().map(|(_, effect)| effect).collect()
    }

    // One effect's values at its animation's current time, its keyframes `computed`, composited over `underlying` — its phase
    // ENDPOINT-INCLUSIVE where `endpoint_inclusive` (`computed_at`).
    fn compose_effect(&self, animation: AnimationId, effect: &Effect, computed: &ComputedKeyframes, underlying: &mut AnimationValueMap, endpoint_inclusive: bool) {
        let a = &self.animations[&animation];
        let timing = self.timing_of(effect).computed_at(self.current_time(animation), a.playback_rate, endpoint_inclusive || self.at_boundary(a));
        let (Some(progress), Some(iteration)) = (timing.progress, timing.current_iteration) else { return };
        let accumulate = if effect.iteration_composite_accumulate { iteration } else { 0.0 };
        let implicit_easing = effect.implicit_easing.as_ref();
        for (id, frames, base) in &computed.properties {
            let below = underlying.get(id).or(base.as_ref());
            // (…a keyframe of a range the timeline has not ignored)
            let mut frames: Vec<(f64, &ComputedFrame)> =
                frames.iter().filter_map(|f| Some((self.offset_of(a, f.offset, false).filter(|o| !o.is_nan())?, f))).collect();
            if frames.iter().any(|(_, f)| matches!(f.offset, Offset::Named(..))) {
                frames.sort_by(|(x, _), (y, _)| x.total_cmp(y));
            }
            if let Some(value) = compose_property(&frames, below, progress, timing.before_jump, accumulate, implicit_easing) {
                underlying.insert(id.clone(), value);
            }
        }
    }

    // Where a keyframe of animation `a`'s effect sits: None at a range the timeline has not — or has not now, but where it `was`
    // last — and not a number where the attachment range it is a share of has no length.
    pub(crate) fn offset_of(&self, a: &Animation, offset: Offset, was: bool) -> Option<f64> {
        match (offset, a.timeline) {
            (Offset::At(offset), _) => Some(offset),
            (Offset::Named(name, share), Some(Timeline::Progress(id))) => self.progress.share(id, &a.range, name, share, was),
            _ => None,
        }
    }

    // The subject of the view progress timeline animation `a` is on.
    pub(crate) fn subject_of(&self, a: &Animation) -> Option<&Target> {
        let Some(Timeline::Progress(id)) = a.timeline else { return None };
        self.progress.follows(id)?.subject()
    }

    // What animation `id` alone shows of `property` now — a running transition's current value (css-transitions-1 §3).
    pub(crate) fn current_value(&self, id: AnimationId, property: &OwnedPropertyDeclarationId) -> Option<AnimationValue> {
        let effect = self.animations.get(&id)?.effect.and_then(|e| self.effects.get(&e))?;
        let mut values = AnimationValueMap::default();
        self.compose_effect(id, effect, effect.computed.as_ref()?, &mut values, false);
        values.get(property).cloned()
    }

    // `new Animation(effect, timeline)` (§4.4 constructor): idle, its ready promise settled.
    pub(crate) fn new_animation(&mut self, effect: Option<EffectId>, timeline: Option<Timeline>) -> AnimationId {
        self.next_animation += 1;
        self.next_sequence += 1;
        let id = self.next_animation;
        self.animations.insert(
            id,
            Animation {
                effect: None,
                timeline,
                range: AttachmentRange::default(),
                start_time: None,
                auto_align: false,
                hold_time: None,
                playback_rate: 1.0,
                pending_playback_rate: None,
                pending: None,
                due: Due::Shown,
                previous_current_time: None,
                finish_notification_queued: false,
                ready: PromiseState { generation: 0, settled: true },
                finished: PromiseState::default(),
                replace_state: ReplaceState::Active,
                sequence: self.next_sequence,
                css: None,
                handled: true,
                outlived: false,
            },
        );
        self.set_effect(id, effect);
        id
    }

    // web-animations-2 "set the timeline of an animation", the page's handle having told the timelines apart: onto a progress
    // timeline it starts where that does, played again — or paused as far as it had come — and off one it goes on as far as it
    // had come. Its hold time is dropped where its start time is resolved, so a finished state is not sticky but follows its
    // current time on the new timeline.
    pub(crate) fn set_timeline(&mut self, id: AnimationId, timeline: Option<Timeline>) {
        if self.animations.get(&id).is_none_or(|a| a.timeline == timeline && a.on_progress()) {
            return;
        }
        let (state, end) = (self.play_state(id), self.effect_end(id));
        let come = self.current_time(id).map(|time| if end == 0.0 { 0.0 } else { time / end });
        let a = self.animations.get_mut(&id).unwrap();
        let was_on_progress = a.on_progress();
        a.timeline = timeline;
        a.due = Due::Shown;
        if a.on_progress() {
            a.auto_align = true;
            a.start_time = None;
            a.hold_time = None;
            self.apply_pending_playback_rate(id);
            match state {
                PlayState::Running | PlayState::Finished => self.await_task(id, PendingTask::Play),
                PlayState::Paused => {
                    let end = self.effect_end(id);
                    self.animations.get_mut(&id).unwrap().hold_time = come.map(|come| come * end);
                },
                PlayState::Idle => {},
            }
        } else if let Some(come) = come.filter(|_| was_on_progress) {
            let end = self.effect_end(id);
            let _ = self.set_current_time(id, Some(come * end));
        } else if was_on_progress && self.animations[&id].pending.is_some() {
            // (…one whose timeline had not started from its own start: Chrome and Firefox, where the text says nothing)
            let start = if self.effective_playback_rate(id) >= 0.0 { 0.0 } else { self.effect_end(id) };
            self.animations.get_mut(&id).unwrap().hold_time = Some(start).filter(|start| start.is_finite());
        }
        let a = self.animations.get_mut(&id).unwrap();
        if a.start_time.is_some() {
            a.hold_time = None;
        }
        self.update_finished_state(id, false, false);
    }

    // §4.4.3 (as far as the effect goes): an effect belongs to one animation at a time, so another's loses it.
    pub(crate) fn set_effect(&mut self, id: AnimationId, effect: Option<EffectId>) {
        let Some(old) = self.animations.get(&id).map(|a| a.effect) else { return };
        if old == effect {
            return;
        }
        if let Some(e) = effect {
            if let Some(previous) = self.effects.get(&e).and_then(|e| e.animation) {
                if let Some(a) = self.animations.get_mut(&previous) {
                    a.effect = None;
                }
            }
            if let Some(e) = self.effects.get_mut(&e) {
                e.animation = Some(id);
            }
        }
        // (What its target's animations set is the properties of the effects an animation plays.)
        for e in [old, effect].into_iter().flatten() {
            self.properties_changed(e);
        }
        if let Some(e) = old.and_then(|e| self.effects.get_mut(&e)) {
            e.animation = None;
            if e.orphaned {
                self.drop_effect(old.unwrap());
            }
        }
        self.animations.get_mut(&id).unwrap().effect = effect;
        self.update_finished_state(id, false, false);
    }

    // An animation's timeline's current time: the document's less its origin time, or its progress timeline's — None without
    // a timeline, and on an inactive one.
    pub(crate) fn timeline_time_of(&self, a: &Animation) -> Option<f64> {
        match a.timeline? {
            Timeline::Document(origin) => self.timeline_time.map(|time| time - origin),
            Timeline::Progress(id) => self.progress.time(id),
        }
    }
    // …whether that is the least or the most of a progress timeline's (web-animations-2 "at timeline boundary": "the maximum
    // timeline time … matches the timeline duration", 100% — Firefox), or where its scroll container can go no farther ("a
    // view-timeline where the subject is aligned with the start or end of the source scroll container" — both), while the
    // animation is within its effect: not one whose range ended before (Chrome and Firefox).
    pub(crate) fn at_boundary(&self, a: &Animation) -> bool {
        let Some(Timeline::Progress(id)) = a.timeline else { return false };
        (matches!(self.timeline_time_of(a), Some(0.0 | 100.0)) || self.progress.at_scroll_end(id))
            && self.current_time_of(a, None).is_some_and(|time| (0.0..=self.end_of(a)).contains(&time))
    }
    // Whether the animation of `effect` is on a progress timeline.
    pub(crate) fn runs_on_progress(&self, effect: EffectId) -> bool {
        self.effects.get(&effect).and_then(|e| self.animations.get(&e.animation?)).is_some_and(Animation::on_progress)
    }
    // `effect`'s timing as its animation runs it: in percent on a progress timeline.
    pub(crate) fn timing_of<'a>(&self, effect: &'a Effect) -> Cow<'a, EffectTiming> {
        match effect.animation.and_then(|id| self.animations.get(&id)).filter(|a| a.on_progress()) {
            Some(a) => {
                let [start, end] = self.attachment_of(a);
                Cow::Owned(effect.timing.along_progress((end - start).max(0.0)))
            },
            None => Cow::Borrowed(&effect.timing),
        }
    }
    // What of its progress timeline an animation runs along, in percent: all of an inactive one.
    fn attachment_of(&self, a: &Animation) -> [f64; 2] {
        match a.timeline {
            Some(Timeline::Progress(id)) => self.progress.attachment(id, &a.range).unwrap_or([0.0, 100.0]),
            _ => [0.0, 100.0],
        }
    }
    // Animation `id` is to run along `range` of its timeline: its effect as long as that at once, and started where that does
    // from the next update on where it has started already (Chrome and Firefox).
    pub(crate) fn set_range(&mut self, id: AnimationId, range: AttachmentRange) {
        let Some(a) = self.animations.get_mut(&id).filter(|a| a.range != range) else { return };
        a.range = range;
        if a.on_progress() && a.start_time.or(a.hold_time).is_some() {
            self.ranged.push(id);
            self.touch(id);
        }
    }
    // Whether an update is owed to look at a progress timeline for the first time, or to start an animation where another range
    // does.
    pub(crate) fn owes_a_look(&self) -> bool {
        self.progress.unseen() || !self.ranged.is_empty()
    }

    // §4.5.4: the end of the animation's effect, 0 without one.
    pub(crate) fn effect_end(&self, id: AnimationId) -> f64 {
        self.animations.get(&id).map_or(0.0, |a| self.end_of(a))
    }
    fn end_of(&self, a: &Animation) -> f64 {
        a.effect.and_then(|e| self.effects.get(&e)).map_or(0.0, |e| self.timing_of(e).end_time())
    }

    // web-animations-2 §4.4.18 "overall progress": its current time over its effect's end, clamped to [0, 1] — 0 or 1 by
    // the sign of the time for an effect that ends at once, 0 for one that never does — None with no effect or no current
    // time.
    pub(crate) fn overall_progress(&self, id: AnimationId) -> Option<f64> {
        let a = self.animations.get(&id)?;
        let end = self.timing_of(self.effects.get(&a.effect?)?).end_time();
        let time = self.current_time_of(a, a.hold_time)?;
        Some(if end == 0.0 {
            if time < 0.0 { 0.0 } else { 1.0 }
        } else if end.is_infinite() {
            0.0
        } else {
            (time / end).clamp(0.0, 1.0)
        })
    }

    // §4.4.4: the current time — the hold time where there is one, else where the timeline's time puts it.
    pub(crate) fn current_time(&self, id: AnimationId) -> Option<f64> {
        let a = self.animations.get(&id)?;
        self.current_time_of(a, a.hold_time)
    }

    fn current_time_of(&self, a: &Animation, hold_time: Option<f64>) -> Option<f64> {
        if hold_time.is_some() {
            return hold_time;
        }
        let timeline = self.timeline_time_of(a)?;
        let time = (timeline - a.start_time?) * a.playback_rate;
        // (…at an end of its effect where only the timeline's time as it is rounded, sixtieths of a second summed up or the shares
        // of a scroller, has it a hair off)
        let end = self.end_of(a);
        Some([0.0, end].into_iter().find(|edge| (time - edge).abs() < 1e-9).unwrap_or(time))
    }

    // §4.4.15: the playback rate a pending change will leave, else the current one.
    pub(crate) fn effective_playback_rate(&self, id: AnimationId) -> f64 {
        self.animations.get(&id).map_or(1.0, |a| a.pending_playback_rate.unwrap_or(a.playback_rate))
    }

    // §4.4.16.
    pub(crate) fn play_state(&self, id: AnimationId) -> PlayState {
        let Some(a) = self.animations.get(&id) else { return PlayState::Idle };
        let current = self.current_time(id);
        if current.is_none() && a.start_time.is_none() && a.pending.is_none() {
            return PlayState::Idle;
        }
        if a.pending == Some(PendingTask::Pause) || (a.start_time.is_none() && a.pending != Some(PendingTask::Play)) {
            return PlayState::Paused;
        }
        let rate = self.effective_playback_rate(id);
        let end = self.effect_end(id);
        match current {
            Some(t) if (rate > 0.0 && t >= end) || (rate < 0.0 && t <= 0.0) => PlayState::Finished,
            _ => PlayState::Running,
        }
    }

    // The effect's local time: the animation's current time (§4.5.1).
    pub(crate) fn computed_timing(&self, effect: EffectId) -> Option<ComputedTiming> {
        self.computed_timing_of(self.effects.get(&effect)?)
    }

    pub(crate) fn computed_timing_of(&self, e: &Effect) -> Option<ComputedTiming> {
        let Some(id) = e.animation else { return Some(e.timing.computed(None, 1.0)) };
        let a = &self.animations[&id];
        Some(self.timing_of(e).computed_at(self.current_time(id), a.playback_rate, self.at_boundary(a)))
    }

    // §4.4.4 "set the current time" without the finished-state update (the silent part).
    fn set_current_time_silently(&mut self, id: AnimationId, seek: Option<f64>) -> Result<(), AnimationError> {
        let timeline = self.timeline_time_of(&self.animations[&id]);
        let a = self.animations.get_mut(&id).unwrap();
        let Some(seek) = seek else {
            // (An unresolved time is only an error where the current time is not unresolved already.)
            return if a.hold_time.is_some() || (timeline.is_some() && a.start_time.is_some()) {
                Err(AnimationError::Type)
            } else {
                Ok(())
            };
        };
        a.auto_align = false;
        if a.hold_time.is_some() || a.start_time.is_none() || timeline.is_none() || a.playback_rate == 0.0 {
            a.hold_time = Some(seek);
        } else {
            a.start_time = Some(timeline.unwrap() - seek / a.playback_rate);
        }
        if timeline.is_none() {
            a.start_time = None;
        }
        a.previous_current_time = None;
        self.script_timed(id);
        Ok(())
    }
    // …a script moved where it stands on its timing: its start time, its current time, its effect or its effect's timing
    // — which, a CSS animation's, no rendering update has looked at since (`Css::seeked`).
    pub(crate) fn script_timed(&mut self, id: AnimationId) {
        let Some(a) = self.animations.get_mut(&id) else { return };
        a.due = Due::Shown;
        if let Some(css) = a.css.as_mut() {
            css.seeked = true;
        }
    }
    // …and a script read it, or a style it is in.
    pub(crate) fn read(&mut self, id: AnimationId) {
        if let Some(a) = self.animations.get_mut(&id).filter(|a| a.pending.is_some() && a.due == Due::Shown) {
            a.due = Due::Read;
        }
    }

    // `animation.currentTime = seek` (§4.4.4).
    pub(crate) fn set_current_time(&mut self, id: AnimationId, seek: Option<f64>) -> Result<(), AnimationError> {
        self.set_current_time_silently(id, seek)?;
        let a = self.animations.get_mut(&id).unwrap();
        if a.pending == Some(PendingTask::Pause) {
            a.hold_time = seek;
            if let Some(rate) = a.pending_playback_rate.take() {
                a.playback_rate = rate;
            }
            a.start_time = None;
            a.pending = None;
            self.resolve_ready(id);
        }
        self.update_finished_state(id, true, false);
        Ok(())
    }

    // `animation.startTime = new_start` (§4.4.5).
    pub(crate) fn set_start_time(&mut self, id: AnimationId, new_start: Option<f64>) {
        let timeline = self.timeline_time_of(&self.animations[&id]);
        let previous = self.current_time(id);
        let a = self.animations.get_mut(&id).unwrap();
        a.auto_align = false;
        if timeline.is_none() && new_start.is_some() {
            a.hold_time = None;
        }
        if let Some(rate) = a.pending_playback_rate.take() {
            a.playback_rate = rate;
        }
        a.start_time = new_start;
        if new_start.is_some() {
            if a.playback_rate != 0.0 {
                a.hold_time = None;
            }
        } else {
            a.hold_time = previous;
        }
        if a.pending.take().is_some() {
            self.resolve_ready(id);
        }
        self.script_timed(id);
        self.update_finished_state(id, true, false);
    }

    // `animation.play()` (§4.4.10), with `auto_rewind` (false for a play `updatePlaybackRate` asks for): on a progress
    // timeline, which rewinds nothing, to start where that does (web-animations-2).
    pub(crate) fn play(&mut self, id: AnimationId, auto_rewind: bool) -> Result<(), AnimationError> {
        let current = self.current_time(id);
        let end = self.effect_end(id);
        let rate = self.effective_playback_rate(id);
        let a = self.animations.get_mut(&id).unwrap();
        let aborted_pause = a.pending == Some(PendingTask::Pause);
        let aligns = a.on_progress() && auto_rewind;
        let rewinds = auto_rewind && !aligns;
        let seek = if rate >= 0.0 && rewinds && current.is_none_or(|t| t < 0.0 || t >= end) {
            Some(0.0)
        } else if rate < 0.0 && rewinds && current.is_none_or(|t| t <= 0.0 || t > end) {
            if end.is_infinite() {
                return Err(AnimationError::InvalidState);
            }
            Some(end)
        } else if rate == 0.0 && current.is_none() {
            Some(0.0)
        } else {
            None
        };
        if seek.is_some() {
            a.hold_time = seek;
        }
        if aligns {
            a.auto_align = true;
            a.hold_time = current;
        }
        if a.hold_time.is_some() {
            a.start_time = None;
        }
        // (…one waiting on its timeline's start waits for no less: Chrome and Firefox, where the text leaves it not pending)
        if a.hold_time.is_none() && !aligns && !aborted_pause && a.pending_playback_rate.is_none() {
            // (…a task it had is none's now)
            a.pending = None;
            return Ok(());
        }
        self.await_task(id, PendingTask::Play);
        self.update_finished_state(id, false, false);
        Ok(())
    }
    // `task` scheduled for when the animation is ready, in the place of the one it has: a promise of its own for it where it
    // has none.
    fn await_task(&mut self, id: AnimationId, task: PendingTask) {
        let a = self.animations.get_mut(&id).unwrap();
        if a.pending.replace(task).is_none() {
            a.ready.replace(false);
        }
        a.due = Due::Shown;
    }

    // `animation.pause()` (§4.4.12).
    pub(crate) fn pause(&mut self, id: AnimationId) -> Result<(), AnimationError> {
        if self.animations[&id].pending == Some(PendingTask::Pause) || self.play_state(id) == PlayState::Paused {
            return Ok(());
        }
        let current = self.current_time(id);
        let end = self.effect_end(id);
        let a = self.animations.get_mut(&id).unwrap();
        let seek = match current {
            Some(_) => None,
            // (…on a progress timeline where that starts, once it does: web-animations-2)
            None if a.on_progress() => {
                a.auto_align = true;
                None
            },
            None if a.playback_rate >= 0.0 => Some(0.0),
            None if end.is_infinite() => return Err(AnimationError::InvalidState),
            None => Some(end),
        };
        if seek.is_some() {
            a.hold_time = seek;
        }
        self.await_task(id, PendingTask::Pause);
        self.update_finished_state(id, false, false);
        Ok(())
    }

    // `animation.finish()` (§4.4.14).
    pub(crate) fn finish(&mut self, id: AnimationId) -> Result<(), AnimationError> {
        let rate = self.effective_playback_rate(id);
        let end = self.effect_end(id);
        if rate == 0.0 || (rate > 0.0 && end.is_infinite()) {
            return Err(AnimationError::InvalidState);
        }
        self.apply_pending_playback_rate(id);
        let limit = if rate > 0.0 { end } else { 0.0 };
        self.set_current_time_silently(id, Some(limit))?;
        let timeline = self.timeline_time_of(&self.animations[&id]);
        let a = self.animations.get_mut(&id).unwrap();
        if a.start_time.is_none() {
            if let Some(t) = timeline {
                a.start_time = Some(t - limit / a.playback_rate);
            }
        }
        let resolved_pending = match a.pending {
            Some(PendingTask::Pause) if a.start_time.is_some() => {
                a.hold_time = None;
                true
            },
            Some(PendingTask::Play) if a.start_time.is_some() => true,
            _ => false,
        };
        if resolved_pending {
            a.pending = None;
            self.resolve_ready(id);
        }
        self.update_finished_state(id, true, true);
        Ok(())
    }

    // `animation.cancel()` (§4.4.13).
    pub(crate) fn cancel(&mut self, id: AnimationId) {
        if self.play_state(id) != PlayState::Idle {
            self.queue_css_events(id, true);
            self.reset_pending_tasks(id);
            let timeline_time = self.timeline_time_of(&self.animations[&id]);
            let a = self.animations.get_mut(&id).unwrap();
            if !a.finished.settled {
                self.signals.push(Signal::FinishedRejected { animation: id, generation: a.finished.generation });
            }
            a.finished.replace(false);
            a.finish_notification_queued = false;
            self.queue_playback_event(id, "cancel", None, timeline_time, timeline_time);
        }
        let a = self.animations.get_mut(&id).unwrap();
        a.hold_time = None;
        a.start_time = None;
    }

    // `animation.reverse()` (§4.4.18).
    pub(crate) fn reverse(&mut self, id: AnimationId) -> Result<(), AnimationError> {
        if self.timeline_time_of(&self.animations[&id]).is_none() {
            return Err(AnimationError::InvalidState);
        }
        let original = self.animations[&id].pending_playback_rate;
        // (…a rate of 0 staying 0, not the -0 a page would read of it)
        let rate = 0.0 - self.effective_playback_rate(id);
        self.animations.get_mut(&id).unwrap().pending_playback_rate = Some(rate);
        let played = self.play(id, true);
        if played.is_err() {
            self.animations.get_mut(&id).unwrap().pending_playback_rate = original;
        }
        played
    }

    // `animation.playbackRate = rate` (§4.4.15.1): at once, the current time kept — or, on a progress timeline, the start time,
    // which goes to the other end of the effect as the animation turns round.
    pub(crate) fn set_playback_rate(&mut self, id: AnimationId, rate: f64) {
        let (previous, end) = (self.current_time(id), self.effect_end(id));
        let a = self.animations.get_mut(&id).unwrap();
        let turns = (a.playback_rate < 0.0) != (rate < 0.0);
        a.pending_playback_rate = None;
        a.playback_rate = rate;
        if a.on_progress() {
            if turns {
                a.start_time = a.start_time.map(|start| end - start);
            }
            self.touch(id);
        } else if previous.is_some() {
            let _ = self.set_current_time(id, previous);
        }
    }

    // `animation.updatePlaybackRate(rate)` (§4.4.15.2): at the next frame, without a jump.
    pub(crate) fn update_playback_rate(&mut self, id: AnimationId, rate: f64) {
        let previous_state = self.play_state(id);
        let unconstrained = {
            let a = &self.animations[&id];
            self.current_time_of(a, None)
        };
        let timeline = self.timeline_time_of(&self.animations[&id]);
        let current = self.current_time(id);
        let a = self.animations.get_mut(&id).unwrap();
        a.pending_playback_rate = Some(rate);
        a.due = Due::Shown;
        if self.animations[&id].pending.is_some() {
            return;
        }
        match previous_state {
            PlayState::Idle | PlayState::Paused => self.apply_pending_playback_rate(id),
            // (…running on no timeline, that is: one whose document is gone plays, and stays pending — Chrome and Firefox)
            _ if current.is_none() && self.animations[&id].timeline.is_none() => self.apply_pending_playback_rate(id),
            PlayState::Finished => {
                let a = self.animations.get_mut(&id).unwrap();
                // (…as it was where its document, and with it its timeline, is gone: finished still, as in Chrome and Firefox)
                a.start_time = match (unconstrained, timeline) {
                    (Some(u), Some(t)) if rate != 0.0 => Some(t - u / rate),
                    (_, t) => t.or(a.start_time),
                };
                self.apply_pending_playback_rate(id);
                self.update_finished_state(id, false, false);
            },
            PlayState::Running => {
                let _ = self.play(id, false);
            },
        }
    }

    fn apply_pending_playback_rate(&mut self, id: AnimationId) {
        let a = self.animations.get_mut(&id).unwrap();
        if let Some(rate) = a.pending_playback_rate.take() {
            a.playback_rate = rate;
        }
    }

    // §4.4.13 "reset an animation's pending tasks": the ready promise rejected and replaced by a settled one.
    fn reset_pending_tasks(&mut self, id: AnimationId) {
        if self.animations[&id].pending.is_none() {
            return;
        }
        self.apply_pending_playback_rate(id);
        let a = self.animations.get_mut(&id).unwrap();
        a.pending = None;
        self.signals.push(Signal::ReadyRejected { animation: id, generation: a.ready.generation });
        a.ready.replace(true);
    }

    fn resolve_ready(&mut self, id: AnimationId) {
        let a = self.animations.get_mut(&id).unwrap();
        if !a.ready.settled {
            a.ready.settled = true;
            self.signals.push(Signal::ReadyResolved { animation: id, generation: a.ready.generation });
        }
    }

    // §4.4.2 "update an animation's finished state": a time past the end is held there (unless it was sought), and
    // the finished promise follows whether the animation is finished — its notification now (`synchronously`) or at
    // the next microtask checkpoint.
    pub(crate) fn update_finished_state(&mut self, id: AnimationId, did_seek: bool, synchronously: bool) {
        let end = self.effect_end(id);
        let timeline = self.timeline_time_of(&self.animations[&id]);
        let unconstrained = {
            let a = &self.animations[&id];
            if did_seek { self.current_time_of(a, a.hold_time) } else { self.current_time_of(a, None) }
        };
        let a = self.animations.get_mut(&id).unwrap();
        if let (Some(t), Some(_), None) = (unconstrained, a.start_time, a.pending) {
            if a.playback_rate > 0.0 && t >= end {
                a.hold_time = Some(if did_seek { t } else { a.previous_current_time.map_or(end, |p| p.max(end)) });
            } else if a.playback_rate < 0.0 && t <= 0.0 {
                a.hold_time = Some(if did_seek { t } else { a.previous_current_time.map_or(0.0, |p| p.min(0.0)) });
            } else if a.playback_rate != 0.0 && timeline.is_some() {
                if let (true, Some(hold)) = (did_seek, a.hold_time) {
                    a.start_time = Some(timeline.unwrap() - hold / a.playback_rate);
                }
                a.hold_time = None;
            }
        }
        let current = self.current_time(id);
        self.animations.get_mut(&id).unwrap().previous_current_time = current;
        let finished = self.play_state(id) == PlayState::Finished;
        let a = self.animations.get_mut(&id).unwrap();
        if finished && !a.finished.settled {
            // (…at once where no handle is to run it: one made later finds the promise as the notification left it.)
            if synchronously || !a.handled {
                a.finish_notification_queued = false;
                self.finish_notification(id);
            } else if !a.finish_notification_queued {
                a.finish_notification_queued = true;
                self.signals.push(Signal::FinishNotificationQueued { animation: id });
            }
        } else if !finished && a.finished.settled {
            a.finished.replace(false);
        }
    }

    // The finish notification steps (§4.4.2), queued by `update_finished_state` for a microtask: the finished promise
    // is resolved and a `finish` event dispatched — if the animation is still finished by then.
    pub(crate) fn finish_notification(&mut self, id: AnimationId) {
        let Some(a) = self.animations.get_mut(&id) else { return };
        a.finish_notification_queued = false;
        if self.play_state(id) != PlayState::Finished {
            return;
        }
        let timeline_time = self.timeline_time_of(&self.animations[&id]);
        let current_time = self.current_time(id);
        let scheduled = self.end_on_timeline(id).or(timeline_time);
        let a = self.animations.get_mut(&id).unwrap();
        if a.finished.settled {
            return;
        }
        a.finished.settled = true;
        self.signals.push(Signal::FinishedResolved { animation: id, generation: a.finished.generation });
        // (…scheduled where the effect END is on the timeline, §4.4.15 — which a later event of the same update, a
        // `remove`, follows)
        self.queue_playback_event(id, "finish", current_time, timeline_time, scheduled);
    }

    // A frame of the document timeline (§4.2 "update animations and send events", its animation part): the timeline
    // moves to `now` — what is pending stays so, for the update's commit (`commit_pending`) — and each animation's
    // finished state follows — and each CSS animation not waiting on a task owes the events of where its
    // phase moved since the last frame (css-animations-2 §4.2).
    pub(crate) fn tick(&mut self, now: f64) {
        self.set_timeline_time(now);
        let mut ids: Vec<(u64, AnimationId)> = self.animations.iter().map(|(&id, a)| (a.sequence, id)).collect();
        ids.sort_unstable();
        let ids: Vec<AnimationId> = ids.into_iter().map(|(_, id)| id).collect();
        for &id in &ids {
            let a = &self.animations[&id];
            let pending = a.pending;
            if pending.is_none() && a.start_time.is_none() && a.hold_time.is_none() {
                continue;
            }
            // (…a pending task left to the update's commit, after its animation frame callbacks — `commit_pending`)
            if pending.is_none() && !self.skipped.contains(&id) {
                if self.runs_on(&self.animations[&id]) {
                    self.touch(id);
                }
                self.update_finished_state(id, false, false);
            }
        }
        // (…a CSS transition still pending too, in its pending phase: its `transitionrun` this update's — `css_phase` —
        // but for one this update's own earlier steps made: `Css::fresh`)
        self.in_update = false;
        for &id in &ids {
            // (…one in skipped contents once those are shown, or as it loses its timeline)
            let owes = self.animations.get(&id).filter(|a| a.timeline.is_none() || !self.skipped.contains(&id)).is_some_and(|a| {
                a.css.as_ref().is_some_and(|c| {
                    a.pending.is_none() || (matches!(c.kind, crate::css::CssKind::Transition(_)) && !c.fresh)
                })
            });
            if owes {
                self.queue_css_events(id, false);
            }
        }
        self.retire_completed_transitions(&ids);
    }

    // …and the pending tasks alone run at `now`, the timeline's time — what a rendering update commits as it renders the
    // frame the animations were made in, after its animation frame callbacks (WPT web-animations start-time-compat: an
    // animation started in an animation frame callback, or by the style that update made, starts at its timeline time).
    // The only place they run: one made by a task between two updates — a class a timer set — started at the next
    // update's "update animations and send events" before its animation frame callbacks, its `animationstart` ahead of
    // them, where Chrome and Firefox send it the update after (`P-raf F-raf P-start F-start`). The CSS events it owes
    // queued for that next update to send (a `cancel()` in its `ready` reaction owes an `animationcancel` from there).
    pub(crate) fn commit_pending(&mut self, now: f64) {
        self.set_timeline_time(now);
        let mut ids: Vec<(u64, AnimationId)> = self.animations.iter().filter(|(_, a)| a.pending.is_some()).map(|(&id, a)| (a.sequence, id)).collect();
        ids.sort_unstable();
        for (_, id) in ids {
            let a = &self.animations[&id];
            let Some((task, now)) = a.pending.zip(self.timeline_time_of(a)) else { continue };
            if a.start_time.or(a.hold_time).is_none() && !a.auto_align {
                continue;
            }
            let due = a.due;
            if self.skipped.contains(&id) {
                if due == Due::Read {
                    self.animations.get_mut(&id).unwrap().due = Due::At(now);
                }
                continue;
            }
            let ready = if let Due::At(time) = due { time } else { now };
            self.align_start(id);
            match task {
                PendingTask::Play => self.run_pending_play(id, ready),
                PendingTask::Pause => self.run_pending_pause(id, ready),
            }
            self.touch(id);
            if let Some(css) = self.animations.get_mut(&id).and_then(|a| a.css.as_mut()) {
                css.fresh = false;
            }
            if self.animations.get(&id).is_some_and(|a| a.css.is_some() && a.pending.is_none()) {
                self.queue_css_events(id, false);
            }
        }
    }

    // The document timeline's time becomes `now` — the page's clock, read whenever an animation is asked about or
    // composed (a frame of this engine's clock is a tenth of a second, where a browser's is a sixtieth: between two,
    // a page reading an animation reads the clock). What runs moves with it.
    // (…but an inactive one's, which has none.)
    pub(crate) fn set_timeline_time(&mut self, now: f64) {
        if self.inactive || self.timeline_time == Some(now) {
            return;
        }
        self.timeline_time = Some(now);
        // (…every animation whose current time the timeline's carries: a start time and no hold — one that has just
        // run past its end included — and whose finished state follows, as a frame's would: held at its end.)
        // (In composite order: what each queues — a finish notification — goes out in it.)
        let mut moving: Vec<(u64, AnimationId)> = self
            .animations
            .iter()
            .filter(|(id, a)| a.start_time.is_some() && a.hold_time.is_none() && a.pending.is_none() && !a.on_progress() && !self.skipped.contains(id))
            .map(|(&id, a)| (a.sequence, id))
            .collect();
        moving.sort_unstable();
        let moving = moving.into_iter().map(|(_, id)| id);
        for id in moving {
            self.update_finished_state(id, false, false);
            self.touch(id);
        }
    }

    // The progress timelines `timelines` have another time, and animations another range: each animation on one starts where that
    // does now, and is as far on as it is.
    pub(crate) fn progress_moved(&mut self, timelines: &[TimelineId]) {
        let ranged = std::mem::take(&mut self.ranged);
        let on = |a: &Animation| matches!(a.timeline, Some(Timeline::Progress(id)) if timelines.binary_search(&id).is_ok());
        let moves = |id: &AnimationId, a: &Animation| on(a) || a.on_progress() && ranged.contains(id);
        let mut moved: Vec<(u64, AnimationId)> = self.animations.iter().filter(|(id, a)| moves(id, a)).map(|(&id, a)| (a.sequence, id)).collect();
        moved.sort_unstable();
        for (_, id) in moved {
            if self.skipped.contains(&id) {
                self.left_behind.insert(id);
            } else {
                self.realign(id);
            }
        }
    }
    // The CSS animations and transitions of what the page skips are `skipped` now.
    pub(crate) fn set_skipped(&mut self, skipped: rustc_hash::FxHashSet<AnimationId>) {
        self.skipped = skipped;
        let shown: Vec<AnimationId> = self.left_behind.difference(&self.skipped).copied().collect();
        self.left_behind.retain(|id| self.skipped.contains(id));
        for id in shown {
            if self.animations.get(&id).is_some_and(Animation::on_progress) {
                self.realign(id);
            }
        }
    }
    // What animation `id` runs along moved, or how far on that is.
    fn realign(&mut self, id: AnimationId) {
        self.align_start(id);
        if self.animations[&id].pending.is_none() && !self.skipped.contains(&id) {
            self.update_finished_state(id, false, false);
        }
        self.touch(id);
    }
    // web-animations-2 "calculate an auto-aligned start time": an animation that starts where its progress timeline does —
    // or, playing backwards, ends — or its attachment range of it, given that start, while the timeline is active, but for a
    // paused one that is held.
    fn align_start(&mut self, id: AnimationId) {
        let a = &self.animations[&id];
        let paused = a.hold_time.is_some() && self.play_state(id) == PlayState::Paused;
        if !a.auto_align || !a.on_progress() || paused || self.timeline_time_of(a).is_none() || self.play_state(id) == PlayState::Idle {
            return;
        }
        let [start, end] = self.attachment_of(a);
        let start = if self.effective_playback_rate(id) >= 0.0 { start } else { end };
        self.apply_pending_playback_rate(id);
        let a = self.animations.get_mut(&id).unwrap();
        a.start_time = Some(start);
        a.hold_time = None;
        // (…no time gone by, which its finished state would hold it at)
        a.previous_current_time = None;
    }

    // §4.4.10, the pending play task at `ready_time`.
    fn run_pending_play(&mut self, id: AnimationId, ready_time: f64) {
        let a = self.animations.get_mut(&id).unwrap();
        a.pending = None;
        if let Some(hold) = a.hold_time {
            if let Some(rate) = a.pending_playback_rate.take() {
                a.playback_rate = rate;
            }
            if a.playback_rate == 0.0 {
                a.start_time = Some(ready_time);
            } else {
                a.start_time = Some(ready_time - hold / a.playback_rate);
                a.hold_time = None;
            }
        } else if let (Some(start), Some(rate)) = (a.start_time, a.pending_playback_rate) {
            let current_to_match = (ready_time - start) * a.playback_rate;
            a.playback_rate = rate;
            a.pending_playback_rate = None;
            if rate == 0.0 {
                a.hold_time = Some(current_to_match);
                a.start_time = Some(ready_time);
            } else {
                a.start_time = Some(ready_time - current_to_match / rate);
            }
        }
        self.resolve_ready(id);
        self.update_finished_state(id, false, false);
    }

    // §4.4.12, the pending pause task at `ready_time`.
    fn run_pending_pause(&mut self, id: AnimationId, ready_time: f64) {
        let a = self.animations.get_mut(&id).unwrap();
        a.pending = None;
        if let (Some(start), None) = (a.start_time, a.hold_time) {
            a.hold_time = Some((ready_time - start) * a.playback_rate);
        }
        if let Some(rate) = a.pending_playback_rate.take() {
            a.playback_rate = rate;
        }
        a.start_time = None;
        self.resolve_ready(id);
        self.update_finished_state(id, false, false);
    }

    // Whether `a`, held at an end of its effect on a progress timeline, is short of the end it runs to by its start time — a script
    // gave it another playback rate, or another range: the next rendering update's to see (Chrome and Firefox), which holds it
    // no more (`update_finished_state`).
    fn runs_on(&self, a: &Animation) -> bool {
        a.on_progress()
            && a.pending.is_none()
            && a.start_time.is_some()
            && a.hold_time.is_some()
            && self.current_time_of(a, None).is_some_and(|time| a.playback_rate > 0.0 && time < self.end_of(a) || a.playback_rate < 0.0 && time > 0.0)
    }

    // How long (ms) until an animation next needs a frame: at once for one waiting on one (a pending task), and at
    // the end a running one reaches next (its effect's end going forwards, zero going backwards) — the moment its
    // finished state moves — or, of a CSS animation or transition, where its active interval begins or ends on the way, its
    // start and end events there, or, `iterations`, the iteration it is in: what the page's event loop is to reach rather
    // than fast-forward past. None: nothing runs — nor what a progress timeline has where it stands, which no clock moves.
    pub(crate) fn next_frame_delay(&self, iterations: bool) -> Option<f64> {
        if self.owes_a_frame() || self.owes_a_look() {
            return Some(0.0);
        }
        let mut best: Option<f64> = None;
        for (&id, a) in &self.animations {
            let due = if a.timeline.is_none() || a.on_progress() && self.timeline_time_of(a).is_none() {
                None
            } else if self.skipped.contains(&id) {
                (a.pending.is_some() && a.due == Due::Read).then_some(0.0)
            } else if a.pending.is_some() || a.hold_time.is_none() && self.play_state(id) == PlayState::Finished || self.runs_on(a) {
                // (…one that ended in skipped contents now shown, its finished state yet to follow)
                Some(0.0)
            } else if self.play_state(id) == PlayState::Running && a.playback_rate != 0.0 && !a.on_progress() {
                let current = self.current_time(id).unwrap_or(0.0);
                let until = self.next_boundary(a, id, current, iterations) - current;
                Some(until / a.playback_rate).filter(|d| d.is_finite())
            } else {
                None
            };
            if let Some(d) = due.map(|d| d.max(0.0)) {
                best = Some(best.map_or(d, |b: f64| b.min(d)));
            }
        }
        best
    }

    // …at once where events are queued for the next rendering update to send — a script's `cancel()` of the last animation
    // running leaves no other frame to send them in: Web Animations "update animations and send events" — and where
    // something is still to be told its handle: a promise settled, a finish to notify, of an animation whose end the
    // timeline passed as something else moved it.
    fn owes_a_frame(&self) -> bool {
        !self.playback_events.is_empty() || !self.css_events.is_empty() || !self.signals.is_empty()
    }
    // …and whether it is at `now` with none to ask for, no animation there to run.
    pub(crate) fn idle_at(&self, now: f64) -> bool {
        self.timeline_time == Some(now) && self.animations.is_empty() && !self.owes_a_frame()
    }

    // …the time of animation `id`, `a`, that it is to reach from `current`, whichever way it goes.
    fn next_boundary(&self, a: &Animation, id: AnimationId, current: f64, iterations: bool) -> f64 {
        let backwards = a.playback_rate < 0.0;
        let end = if backwards { 0.0 } else { self.effect_end(id) };
        let Some(timing) = a.css.as_ref().and(a.effect).and_then(|e| self.effects.get(&e)).map(|e| &e.timing) else { return end };
        let iterations = iterations && timing.duration > 0.0;
        // (…which iteration it is in, and where one starts)
        let iteration = ((current - timing.delay) / timing.duration + timing.iteration_start).floor();
        let start_of = |iteration: f64| timing.delay + (iteration - timing.iteration_start) * timing.duration;
        if !backwards {
            return match current {
                _ if current < timing.delay => timing.delay,
                _ if iterations => end.min(start_of(iteration + 1.0)),
                _ => end,
            };
        }
        let active_end = (timing.delay + timing.active_duration()).min(timing.end_time());
        let boundary = match current {
            _ if current > active_end => active_end,
            _ if current <= timing.delay => end,
            // (…past the start of the iteration, which is in it: the least step back into the one before)
            _ if iterations => timing.delay.max(start_of(iteration) - 0.001),
            _ => timing.delay,
        };
        boundary.max(end)
    }

    // Is animation `id` one `getAnimations()` reports (§5.3 "relevant")? Not idle, and current or in effect: before its
    // active interval going forwards (after it going backwards), in it, or filling — by its playback rate, not one that is
    // pending yet.
    pub(crate) fn relevant(&self, id: AnimationId) -> bool {
        if self.play_state(id) == PlayState::Idle {
            return false;
        }
        let a = &self.animations[&id];
        // (…on a progress timeline whatever its phase, as that may go back to any: web-animations-2 "current")
        if a.on_progress() {
            return a.effect.is_some();
        }
        let Some(timing) = a.effect.and_then(|e| self.computed_timing(e)) else { return false };
        // (…one still running as its document went, too, though it has no current time any more: Chrome and Firefox)
        if self.inactive && a.start_time.is_some() && timing.local_time.is_none() {
            return true;
        }
        // (…and one that has run on past its end in contents the page skips, until they are shown: both again)
        if self.skipped.contains(&id) && timing.local_time.is_some() && a.start_time.is_some() && a.hold_time.is_none() {
            return true;
        }
        timing.progress.is_some()
            || match timing.phase {
                Phase::Active => true,
                Phase::Before => a.playback_rate > 0.0,
                Phase::After => a.playback_rate < 0.0,
                Phase::Idle => false,
            }
    }

    // The relevant animations whose effect targets what `targets` accepts, in composite order.
    pub(crate) fn relevant_animations(
        &self,
        targets: impl Fn(&Target) -> bool,
        tree_order: &impl Fn(NodeId, NodeId) -> Ordering,
    ) -> Vec<AnimationId> {
        // (…but a CSS animation or transition of a picker or a `<details>`'s content, which no page sees: Chrome, Firefox)
        let unseen = |a: &Animation, target: &Target| a.css.is_some() && target.pseudo.as_ref().is_some_and(crate::style::is_unheard);
        let mut out: Vec<AnimationId> = self
            .animations
            .iter()
            .filter(|(_, a)| {
                let target = a.effect.and_then(|e| self.effects.get(&e)).and_then(|e| e.target.as_ref());
                target.is_some_and(|target| targets(target) && !unseen(a, target))
            })
            .map(|(&id, _)| id)
            .filter(|&id| self.relevant(id) && self.animations[&id].replace_state != ReplaceState::Removed)
            .collect();
        out.sort_by(|&x, &y| self.composite_order(x, y, tree_order));
        out
    }

    // Where on its timeline animation `id` reaches its effect's end — its start going forwards, playing backwards: its
    // animation time `end` (or 0) as timeline time (§4.4.15 "convert an animation time to timeline time"), None where
    // that is unresolved (no start time, a zero rate, an infinite end).
    fn end_on_timeline(&self, id: AnimationId) -> Option<f64> {
        let a = &self.animations[&id];
        let rate = a.playback_rate;
        let time = if rate > 0.0 { self.effect_end(id) } else { 0.0 };
        (rate != 0.0 && time.is_finite()).then_some(())?;
        Some(time / rate + a.start_time?)
    }

    // Is animation `id` REPLACEABLE (§5.5.2)? Not prescribed by markup — no CSS animation or transition its owner owns —
    // finished, not removed, on a (monotonically increasing) document timeline, and its effect in effect and targeting
    // something.
    fn replaceable(&self, id: AnimationId) -> bool {
        let a = &self.animations[&id];
        let markup = a.css.as_ref().is_some_and(|css| css.owner.is_some());
        let Some(effect) = a.effect.and_then(|e| self.effects.get(&e)) else { return false };
        !markup
            && a.replace_state != ReplaceState::Removed
            && matches!(a.timeline, Some(Timeline::Document(_)))
            && effect.target.is_some()
            && self.play_state(id) == PlayState::Finished
            && self.computed_timing_of(effect).is_some_and(|t| t.progress.is_some())
    }

    // §5.5.2 "remove replaced animations": every replaceable, active animation each of whose target properties a
    // replaceable animation of the same target later in composite order includes too is REMOVED — out of its effect
    // stack — and owes a `remove` event (its current time, its timeline's), in composite order. Whether any was.
    pub(crate) fn remove_replaced(&mut self, tree_order: &impl Fn(NodeId, NodeId) -> Ordering) -> bool {
        // (…by target: only one with two or more replaceable animations can lose one — the common "fade in, then hold"
        // page has one each, and is asked nothing more)
        let mut by_target: FxHashMap<NodeId, Vec<AnimationId>> = FxHashMap::default();
        for &id in self.animations.keys() {
            if self.replaceable(id) {
                let target = self.animations[&id].effect.and_then(|e| self.effects.get(&e)).and_then(|e| e.target.as_ref());
                if let Some(target) = target {
                    by_target.entry(target.node).or_default().push(id);
                }
            }
        }
        let mut removed = Vec::new();
        for (_, mut group) in by_target.into_iter().filter(|(_, g)| g.len() > 1) {
            group.sort_by(|&x, &y| self.composite_order(x, y, tree_order));
            // (…from the top of the stack down, the properties of the replaceable animations above each, per target)
            let mut above: Vec<(&Target, Vec<&OwnedPropertyDeclarationId>)> = Vec::new();
            for &id in group.iter().rev() {
                let Some(effect) = self.animations[&id].effect.and_then(|e| self.effects.get(&e)) else { continue };
                let (Some(target), Some(computed)) = (effect.target.as_ref(), effect.computed.as_ref()) else { continue };
                let mine: Vec<&OwnedPropertyDeclarationId> = computed.properties.iter().map(|(p, ..)| p).collect();
                let covered = |p: &&OwnedPropertyDeclarationId| above.iter().any(|(t, theirs)| *t == target && theirs.contains(p));
                if self.animations[&id].replace_state == ReplaceState::Active && mine.iter().all(covered) {
                    removed.push(id);
                }
                match above.iter_mut().find(|(t, _)| *t == target) {
                    Some((_, theirs)) => theirs.extend(mine),
                    None => above.push((target, mine)),
                }
            }
        }
        removed.sort_by(|&x, &y| self.composite_order(x, y, tree_order));
        let any = !removed.is_empty();
        for id in removed {
            let current_time = self.current_time(id);
            let timeline_time = self.timeline_time_of(&self.animations[&id]);
            self.animations.get_mut(&id).unwrap().replace_state = ReplaceState::Removed;
            self.touch(id);
            self.queue_playback_event(id, "remove", current_time, timeline_time, timeline_time);
        }
        any
    }

    pub(crate) fn take_signals(&mut self) -> Vec<Signal> {
        std::mem::take(&mut self.signals)
    }

    // A playback event of `id`, scheduled `at` on its timeline, where a handle is to dispatch it.
    fn queue_playback_event(&mut self, id: AnimationId, kind: &'static str, current_time: Option<f64>, timeline_time: Option<f64>, at: Option<f64>) {
        let a = &self.animations[&id];
        if !a.handled || a.outlived {
            return;
        }
        let class = match a.css.as_ref().map(|css| css.transition().is_some()) {
            Some(true) => 0,
            Some(false) => 1,
            None => 2,
        };
        let scheduled = at.map_or(f64::NEG_INFINITY, |at| a.scheduled(at));
        let percent = a.on_progress();
        let cancelled = a.css.as_ref().filter(|_| kind == "cancel").and_then(Css::place);
        self.playback_events.push(PlaybackEvent { animation: id, kind, current_time, timeline_time, percent, scheduled, class, cancelled });
        if self.queued.insert(id) {
            self.signals.push(Signal::EventQueued { animation: id });
        }
    }
    pub(crate) fn take_playback_events(&mut self) -> Vec<PlaybackEvent> {
        self.queued.clear();
        std::mem::take(&mut self.playback_events)
    }

    // Whether animation `id`'s handle is held, whatever the page holds of it: by the pending animation event queue while
    // an event of it waits there — the handle told so as the first is queued (`EventQueued`), the engine's animation
    // gone or not — and by its timeline while it plays — not idle, and not over without a fill — so a page that let go
    // of it still finds it in `getAnimations()`, its promises and events still reaching their listeners.
    pub(crate) fn held(&self, id: AnimationId) -> bool {
        if self.queued.contains(&id) {
            return true;
        }
        let Some(a) = self.animations.get(&id) else { return false };
        a.timeline.is_some()
            && match self.play_state(id) {
                PlayState::Idle => false,
                // (…one a progress timeline carried past its end it may carry back)
                PlayState::Finished if a.on_progress() => true,
                PlayState::Finished => a.effect.and_then(|e| self.computed_timing(e)).is_some_and(|t| t.progress.is_some()),
                _ => true,
            }
    }
}

// A pseudo-element's place after its element in composite and event order (css-animations-2 §3.1): `::marker`,
// `::before`, any other — those of a view transition's tree in the order `transition` has them — and `::after`.
fn pseudo_rank(transition: &FxHashMap<PseudoElement, usize>, pseudo: &Option<PseudoElement>) -> (u8, usize) {
    match pseudo {
        None => (0, 0),
        Some(PseudoElement::Marker) => (1, 0),
        Some(PseudoElement::Before) => (2, 0),
        Some(PseudoElement::After) => (4, 0),
        Some(other) => (3, transition.get(other).copied().unwrap_or(0)),
    }
}

// One property's value at `progress` through an effect's iteration (§5.4.4): between the two of its keyframes `frames`, each at
// its offset, about it — a neutral one standing in at 0 and 1 where the page gave none there or beyond, whose value is the
// underlying one (and whose easing out of 0 is `implicit_easing`) — each composited with `underlying` as it says, and
// `accumulate` iterations of the last keyframe's value added on (an iteration composite of accumulate); None where a value it
// needs is missing.
fn compose_property(
    frames: &[(f64, &ComputedFrame)],
    underlying: Option<&AnimationValue>,
    progress: f64,
    before_jump: bool,
    accumulate: f64,
    implicit_easing: Option<&ComputedTimingFunction>,
) -> Option<AnimationValue> {
    // (…none of a property all of whose keyframes are of ranges the timeline has not)
    let (first, last) = (frames.first()?.0, frames.last()?.0);
    // (A neutral keyframe is the underlying value composited `add`: the underlying value.)
    let mut keys: Vec<(f64, Option<&ComputedFrame>)> = Vec::with_capacity(frames.len() + 2);
    if first > 0.0 {
        keys.push((0.0, None));
    }
    keys.extend(frames.iter().map(|&(offset, frame)| (offset, Some(frame))));
    if last < 1.0 {
        keys.push((1.0, None));
    }
    let value_of = |(_, k): &(f64, Option<&ComputedFrame>)| -> Option<AnimationValue> {
        let Some(frame) = k else { return underlying.cloned() };
        let mut value = match (frame.composite, underlying) {
            (CompositeOperation::Replace, _) | (_, None) => frame.value.clone(),
            (CompositeOperation::Add, Some(u)) => u.animate(&frame.value, Procedure::Add).unwrap_or(frame.value.clone()),
            (CompositeOperation::Accumulate, Some(u)) => {
                u.animate(&frame.value, Procedure::Accumulate { count: 1 }).unwrap_or(frame.value.clone())
            },
        };
        // (…the last keyframe's value, or the underlying one for a neutral last keyframe, added `accumulate` times
        // to this one: `last × count + value`.)
        if accumulate > 0.0 {
            let last = match keys.last() {
                Some((_, Some(frame))) => Some(&frame.value),
                _ => underlying,
            };
            let count = accumulate.min(u32::MAX as f64) as u64;
            if let Some(Ok(v)) = last.map(|last| last.animate(&value, Procedure::Accumulate { count })) {
                value = v;
            }
        }
        Some(value)
    };
    let count = |offset: f64| keys.iter().filter(|(o, _)| *o == offset).count();
    if progress < 0.0 && count(0.0) > 1 {
        return value_of(&keys[0]);
    }
    if progress >= 1.0 && count(1.0) > 1 {
        return value_of(keys.last()?);
    }
    let start = keys.iter().rposition(|&(o, _)| o <= progress && o < 1.0).or_else(|| keys.iter().rposition(|&(o, _)| o <= 0.0))?;
    let end = start + 1;
    if end >= keys.len() {
        return value_of(&keys[start]);
    }
    let (from, to) = (value_of(&keys[start])?, value_of(&keys[end])?);
    let (start_offset, end_offset) = (keys[start].0, keys[end].0);
    let distance = if end_offset > start_offset { (progress - start_offset) / (end_offset - start_offset) } else { 0.0 };
    let easing = match keys[start].1 {
        Some(frame) => frame.easing.as_ref(),
        None => implicit_easing,
    };
    let eased = match easing {
        Some(easing) => eased(easing, distance, before_jump),
        None => distance,
    };
    // (…a pair of `content-visibility` hidden at the hidden end alone: CSS Contain 3 "Animating and interpolating content-visibility")
    if let (AnimationValue::ContentVisibility(a), AnimationValue::ContentVisibility(b)) = (&from, &to) {
        match (a, b) {
            (ContentVisibility::Hidden, _) => return Some(if eased > 0.0 { to } else { from }),
            (_, ContentVisibility::Hidden) => return Some(if eased < 1.0 { from } else { to }),
            _ => {},
        }
    }
    // (A pair that does not interpolate flips half way: discrete.)
    Some(from.animate(&to, Procedure::Interpolate { progress: eased }).unwrap_or(if eased < 0.5 { from } else { to }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(duration: f64) -> EffectTiming {
        EffectTiming { duration, ..EffectTiming::default() }
    }

    // A rendering update at `now`: its "update animations and send events", then its commit of what is pending.
    fn frame(model: &mut Animations, now: f64) {
        model.tick(now);
        model.commit_pending(now);
    }

    fn playing(model: &mut Animations, duration: f64) -> AnimationId {
        let effect = model.new_effect(timing(duration));
        let id = model.new_animation(Some(effect), Some(Timeline::Document(0.0)));
        model.play(id, true).unwrap();
        id
    }

    // web-animations-2 §4.4.18: the current time over the effect's end, clamped; by the sign for an effect that ends at
    // once, 0 for one that never ends, none without a current time.
    #[test]
    fn overall_progress_is_the_current_time_over_the_end() {
        let mut model = Animations::default();
        let id = playing(&mut model, 1000.0);
        model.set_current_time(id, Some(250.0)).unwrap();
        assert_eq!(model.overall_progress(id), Some(0.25));
        model.set_current_time(id, Some(5000.0)).unwrap();
        assert_eq!(model.overall_progress(id), Some(1.0));
        let instant = playing(&mut model, 0.0);
        model.set_current_time(instant, Some(-10.0)).unwrap();
        assert_eq!(model.overall_progress(instant), Some(0.0));
        let endless = playing(&mut model, f64::INFINITY);
        model.set_current_time(endless, Some(10.0)).unwrap();
        assert_eq!(model.overall_progress(endless), Some(0.0));
        let idle = model.new_animation(None, Some(Timeline::Document(0.0)));
        assert_eq!(model.overall_progress(idle), None);
    }

    #[test]
    fn computed_timing_follows_the_phases() {
        let t = EffectTiming { delay: 100.0, duration: 1000.0, iterations: 2.0, ..EffectTiming::default() };
        assert_eq!(t.computed(Some(50.0), 1.0).phase, Phase::Before);
        assert_eq!(t.computed(Some(50.0), 1.0).progress, None);
        let active = t.computed(Some(600.0), 1.0);
        assert_eq!((active.phase, active.current_iteration, active.progress), (Phase::Active, Some(0.0), Some(0.5)));
        let second = t.computed(Some(1600.0), 1.0);
        assert_eq!((second.current_iteration, second.progress), (Some(1.0), Some(0.5)));
        assert_eq!(t.computed(Some(2100.0), 1.0).phase, Phase::After);
        assert_eq!(t.computed(None, 1.0).phase, Phase::Idle);
    }

    // §4.6.6: on the boundary it is playing towards, an effect is past it — unless the interval is endpoint-inclusive
    // (`commitStyles()`), where it is active and at that end.
    #[test]
    fn an_endpoint_inclusive_boundary_is_active() {
        let t = EffectTiming { duration: 1000.0, ..EffectTiming::default() };
        assert_eq!(t.computed(Some(1000.0), 1.0).phase, Phase::After);
        assert_eq!(t.computed(Some(0.0), -1.0).phase, Phase::Before);
        let end = t.computed_at(Some(1000.0), 1.0, true);
        assert_eq!((end.phase, end.progress), (Phase::Active, Some(1.0)));
        let start = t.computed_at(Some(0.0), -1.0, true);
        assert_eq!((start.phase, start.progress), (Phase::Active, Some(0.0)));
    }

    #[test]
    fn a_fill_holds_the_end_of_the_last_iteration() {
        let t = EffectTiming { duration: 1000.0, iterations: 2.0, fill: FillMode::Forwards, ..EffectTiming::default() };
        let after = t.computed(Some(5000.0), 1.0);
        assert_eq!((after.current_iteration, after.progress), (Some(1.0), Some(1.0)));
        let fractional = EffectTiming { iterations: 2.5, ..t };
        assert_eq!(fractional.computed(Some(5000.0), 1.0).progress, Some(0.5));
    }

    #[test]
    fn alternate_runs_odd_iterations_backwards() {
        let t = EffectTiming {
            duration: 1000.0,
            iterations: 3.0,
            direction: PlaybackDirection::Alternate,
            ..EffectTiming::default()
        };
        assert_eq!(t.computed(Some(1250.0), 1.0).progress, Some(0.75));
        assert_eq!(t.computed(Some(2250.0), 1.0).progress, Some(0.25));
    }

    #[test]
    fn a_zero_duration_is_at_its_end_the_instant_it_starts() {
        let t = EffectTiming { fill: FillMode::Both, iterations: f64::INFINITY, ..EffectTiming::default() };
        assert_eq!(t.active_duration(), 0.0);
        let after = t.computed(Some(0.0), 1.0);
        assert_eq!((after.phase, after.progress), (Phase::After, Some(1.0)));
        assert_eq!(after.current_iteration, Some(f64::INFINITY));
    }

    #[test]
    fn play_waits_for_a_frame_and_starts_there() {
        let mut model = Animations { timeline_time: Some(100.0), ..Animations::default() };
        let id = playing(&mut model, 1000.0);
        assert_eq!(model.animations[&id].pending, Some(PendingTask::Play));
        assert_eq!(model.current_time(id), Some(0.0));
        assert_eq!(model.play_state(id), PlayState::Running);
        frame(&mut model, 150.0);
        assert_eq!(model.animations[&id].start_time, Some(150.0));
        assert!(model.take_signals().contains(&Signal::ReadyResolved { animation: id, generation: 1 }));
        frame(&mut model, 650.0);
        assert_eq!(model.current_time(id), Some(500.0));
    }

    #[test]
    fn a_finished_animation_holds_at_its_end_and_notifies() {
        let mut model = Animations { timeline_time: Some(0.0), ..Animations::default() };
        let id = playing(&mut model, 1000.0);
        frame(&mut model, 0.0);
        frame(&mut model, 1500.0);
        assert_eq!(model.play_state(id), PlayState::Finished);
        assert_eq!(model.current_time(id), Some(1000.0));
        assert!(model.animations[&id].finish_notification_queued);
        model.finish_notification(id);
        let signals = model.take_signals();
        assert!(signals.contains(&Signal::FinishedResolved { animation: id, generation: 0 }));
        assert_eq!(
            model.take_playback_events(),
            [PlaybackEvent { animation: id, kind: "finish", current_time: Some(1000.0), timeline_time: Some(1500.0), percent: false, scheduled: 1000.0, class: 2, cancelled: None }]
        );
        // …and playing it again rewinds it, with a new finished promise.
        model.play(id, true).unwrap();
        assert_eq!(model.current_time(id), Some(0.0));
        assert_eq!(model.animations[&id].finished, PromiseState { generation: 1, settled: false });
    }

    #[test]
    fn pause_takes_its_time_from_the_frame() {
        let mut model = Animations { timeline_time: Some(0.0), ..Animations::default() };
        let id = playing(&mut model, 1000.0);
        frame(&mut model, 0.0);
        frame(&mut model, 300.0);
        model.pause(id).unwrap();
        assert_eq!(model.play_state(id), PlayState::Paused);
        frame(&mut model, 400.0);
        assert_eq!((model.animations[&id].start_time, model.current_time(id)), (None, Some(400.0)));
        frame(&mut model, 900.0);
        assert_eq!(model.current_time(id), Some(400.0));
    }

    #[test]
    fn finish_and_cancel() {
        let mut model = Animations { timeline_time: Some(0.0), ..Animations::default() };
        let id = playing(&mut model, 1000.0);
        model.finish(id).unwrap();
        assert_eq!((model.play_state(id), model.current_time(id)), (PlayState::Finished, Some(1000.0)));
        assert!(model.take_playback_events().iter().any(|e| e.kind == "finish"));
        model.cancel(id);
        assert_eq!((model.play_state(id), model.current_time(id)), (PlayState::Idle, None));
        assert!(model.take_playback_events().iter().any(|e| e.kind == "cancel"));
        let infinite = model.new_effect(EffectTiming { iterations: f64::INFINITY, ..timing(1000.0) });
        let forever = model.new_animation(Some(infinite), Some(Timeline::Document(0.0)));
        assert_eq!(model.finish(forever), Err(AnimationError::InvalidState));
    }

    #[test]
    fn seeking_and_playback_rate() {
        let mut model = Animations { timeline_time: Some(0.0), ..Animations::default() };
        let id = playing(&mut model, 1000.0);
        frame(&mut model, 0.0);
        model.set_current_time(id, Some(250.0)).unwrap();
        assert_eq!(model.current_time(id), Some(250.0));
        model.set_playback_rate(id, 2.0);
        frame(&mut model, 100.0);
        assert_eq!(model.current_time(id), Some(450.0));
        // (A reversal takes effect at the frame it becomes ready in — 650 by then — and runs back from there.)
        model.reverse(id).unwrap();
        frame(&mut model, 200.0);
        assert_eq!(model.current_time(id), Some(650.0));
        frame(&mut model, 300.0);
        assert_eq!(model.current_time(id), Some(450.0));
    }
}

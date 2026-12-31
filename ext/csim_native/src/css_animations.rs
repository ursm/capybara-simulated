// CSS animations as the Web Animations model runs them (css-animations-2 §3 – §4): an animation style made and owns,
// which its owning element's style keeps up to date — what the style says of it where a script has not said otherwise
// since — and which owes `animationstart` / `animationiteration` / `animationend` / `animationcancel` as its phase
// moves. The style engine reads an element's style into `CssAnimationStyle`s (`style.rs`); the model does the rest,
// as Gecko's `nsAnimationManager` and `CSSAnimation` do.

use bitflags::bitflags;
use style::servo_arc::Arc;
use style::shared_lock::SharedRwLockReadGuard;
use style::values::computed::easing::ComputedTimingFunction;
use style::values::specified::animation::TimelineName;

use crate::animations::{AnimationId, Animations, CompositeOperation, EffectTiming, Keyframe, PlayState, Target};
use crate::css::CssKind;
use crate::scroll_timelines::{AttachmentRange, Defined, Follows, RangeEdge, Timeline};

bitflags! {
    // What of a CSS animation a script has set, and its style therefore no longer sets (css-animations-2 §4.1; Gecko's
    // `CSSAnimationProperties`).
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct Overrides: u16 {
        const KEYFRAMES = 1 << 0;
        const DURATION = 1 << 1;
        const ITERATIONS = 1 << 2;
        const DIRECTION = 1 << 3;
        const DELAY = 1 << 4;
        const FILL = 1 << 5;
        const COMPOSITION = 1 << 6;
        const PLAY_STATE = 1 << 7;
        const TIMELINE = 1 << 8;
        const RANGE_START = 1 << 9;
        const RANGE_END = 1 << 10;
    }
}

// What a CSS animation is besides an animation and its owner (css.rs): the `@keyframes` name it runs and its place in
// its owner's `animation-name`; what of it a script has set; whether `animation-play-state` paused it, and which timeline's name
// `animation-timeline` has it on, as the style last said.
#[derive(Clone, Debug)]
pub(crate) struct CssAnimation {
    pub(crate) name: String,
    pub(crate) position: usize,
    pub(crate) overridden: Overrides,
    style_paused: bool,
    timeline_name: Option<TimelineName>,
}

// What an element's style says of one of its CSS animations (css-animations-1 §3): the name, its effect's timing,
// keyframes (from the `@keyframes` rule, each keyframe's easing the one it declares or `animation-timing-function`) and
// composite, the easing out of a keyframe standing in at 0, whether `animation-play-state` pauses it, its timeline, and what of
// that it runs along.
pub(crate) struct CssAnimationStyle {
    pub(crate) name: String,
    pub(crate) timing: EffectTiming,
    pub(crate) keyframes: Vec<Keyframe>,
    pub(crate) implicit_easing: ComputedTimingFunction,
    pub(crate) composite: CompositeOperation,
    pub(crate) paused: bool,
    pub(crate) timeline: StyledTimeline,
    pub(crate) range: AttachmentRange,
}
// …which `animation-timeline` has it on (css-animations-2 §4.9): the document's, none, or a scroll-driven one.
pub(crate) enum StyledTimeline {
    Auto,
    None,
    Follows(Follows),
    // …the one of a name, which is looked up once the document is styled (`renamed`).
    Named(TimelineName),
}
impl StyledTimeline {
    fn name(&self) -> Option<TimelineName> {
        match self {
            StyledTimeline::Named(name) => Some(name.clone()),
            _ => None,
        }
    }
}
// No timeline of the document's: one a name that no element defines is of, never active, which is not to have none
// (csswg-drafts#9256).
const UNKNOWN: Timeline = Timeline::Progress(0);

impl Animations {
    // The CSS animations `owner`'s style made and still lists, in `animation-name` order.
    pub(crate) fn css_animations_of(&self, owner: &Target) -> Vec<AnimationId> {
        let mut out: Vec<(usize, AnimationId)> = self
            .owned_by(owner)
            .filter_map(|id| Some((self.css_animation(id)?.position, id)))
            .collect();
        out.sort_unstable();
        out.into_iter().map(|(_, id)| id).collect()
    }

    pub(crate) fn has_css_animations(&self, owner: &Target) -> bool {
        self.owned_by(owner).any(|id| self.css_animation(id).is_some())
    }

    fn css_animation(&self, id: AnimationId) -> Option<&CssAnimation> {
        self.animations.get(&id)?.css.as_ref()?.animation()
    }

    fn css_animation_mut(&mut self, id: AnimationId) -> Option<&mut CssAnimation> {
        self.animations.get_mut(&id)?.css.as_mut()?.animation_mut()
    }

    // The CSS animations `owner`'s style now lists (css-animations-2 §3; Gecko's `BuildAnimations`): each takes over
    // the one by its name it ran before — matched from the end of both lists — and a new one is made where there is
    // none; one the style no longer lists is canceled and let go.
    pub(crate) fn update_css_animations(&mut self, owner: &Target, styles: Vec<CssAnimationStyle>, guard: &SharedRwLockReadGuard) {
        if self.is_inactive() {
            return;
        }
        let mut old = self.css_animations_of(owner);
        for (position, style) in styles.into_iter().enumerate().rev() {
            let same_name = old.iter().rposition(|&id| self.css_animation(id).is_some_and(|a| a.name == style.name));
            match same_name {
                Some(at) => {
                    let id = old.remove(at);
                    self.restyle_css_animation(id, style, position, guard);
                },
                None => {
                    self.new_css_animation(owner, style, position);
                },
            }
        }
        for id in old {
            self.cancel_from_style(id);
        }
    }

    // A CSS animation made of a style: its effect targeting the owner, played — or paused, where its play state says.
    // Neither has a handle until a script asks for one.
    fn new_css_animation(&mut self, owner: &Target, style: CssAnimationStyle, position: usize) -> AnimationId {
        let effect = self.new_effect(style.timing);
        let e = self.effects.get_mut(&effect).unwrap();
        e.keyframes = style.keyframes;
        e.composite = style.composite;
        e.implicit_easing = Some(style.implicit_easing);
        self.set_target(effect, Some(owner.clone()));
        let timeline_name = style.timeline.name();
        let timeline = self.styled_timeline(style.timeline, Some(UNKNOWN));
        let id = self.new_animation(Some(effect), timeline);
        self.set_range(id, style.range);
        let animation =
            CssAnimation { name: style.name, position, overridden: Overrides::empty(), style_paused: style.paused, timeline_name };
        self.own(id, owner, CssKind::Animation(animation));
        let _ = if style.paused { self.pause(id) } else { self.play(id, true) };
        id
    }

    // The timeline `styled` names, which is `was` where that is the same: each `scroll()` and `view()` of a style is a timeline of
    // its own.
    fn styled_timeline(&mut self, styled: StyledTimeline, was: Option<Timeline>) -> Option<Timeline> {
        match styled {
            StyledTimeline::Auto => Some(Timeline::Document(0.0)),
            StyledTimeline::None => None,
            StyledTimeline::Named(_) => was.filter(|was| matches!(was, Timeline::Progress(_))).or(Some(UNKNOWN)),
            StyledTimeline::Follows(follows) => Some(match was {
                Some(Timeline::Progress(id)) if self.progress.follows(id) == Some(&follows) => Timeline::Progress(id),
                _ => Timeline::Progress(self.progress.add(follows)),
            }),
        }
    }

    // The CSS animations on a timeline by its name, each with its owner and that.
    pub(crate) fn on_named_timelines(&self) -> Vec<(AnimationId, Target, TimelineName)> {
        let named = |id: AnimationId| {
            let css = self.css_animation(id).filter(|css| !css.overridden.contains(Overrides::TIMELINE))?;
            Some((id, self.animations[&id].css.as_ref()?.owner.clone()?, css.timeline_name.clone()?))
        };
        self.css_by_owner.iter().filter_map(named).collect()
    }
    // …animation `id`'s name is of the timeline `found`, or of none.
    pub(crate) fn renamed(&mut self, id: AnimationId, found: Option<(Defined, Follows)>) {
        let timeline = Some(found.map_or(UNKNOWN, |(defined, follows)| Timeline::Progress(self.progress.named(defined, follows))));
        if self.animations[&id].timeline != timeline {
            self.set_timeline(id, timeline);
            self.touch(id);
        }
    }

    // A CSS animation its owner's new style still lists: what the style says of it where a script has not said
    // otherwise (Gecko's `UpdateOldAnimationPropertiesWithNew`), and a change of its play state followed — unless it
    // is idle, which a change of `animation-play-state` does not restart.
    fn restyle_css_animation(&mut self, id: AnimationId, style: CssAnimationStyle, position: usize, guard: &SharedRwLockReadGuard) {
        let css = self.css_animation_mut(id).unwrap();
        css.position = position;
        let overridden = css.overridden;
        let was_style_paused = std::mem::replace(&mut css.style_paused, style.paused);
        css.timeline_name = style.timeline.name();
        let mut keyframes_changed = false;
        if let Some(e) = self.animations[&id].effect.and_then(|e| self.effects.get_mut(&e)) {
            let (to, from) = (&mut e.timing, &style.timing);
            if !overridden.contains(Overrides::DURATION) {
                to.duration = from.duration;
                to.auto_duration = from.auto_duration;
            }
            if !overridden.contains(Overrides::ITERATIONS) {
                to.iterations = from.iterations;
            }
            if !overridden.contains(Overrides::DIRECTION) {
                to.direction = from.direction;
            }
            if !overridden.contains(Overrides::DELAY) {
                to.delay = from.delay;
            }
            if !overridden.contains(Overrides::FILL) {
                to.fill = from.fill;
            }
            // (…its keyframes and composite only where they changed: a restyle that leaves them — every `color` change
            // on an animated element — computes them again anyway, and a change is the JS side's to hear of.)
            let implicit_easing = Some(style.implicit_easing);
            if !overridden.contains(Overrides::KEYFRAMES)
                && (!same_keyframes(&e.keyframes, &style.keyframes, guard) || e.implicit_easing != implicit_easing)
            {
                e.keyframes = style.keyframes;
                e.implicit_easing = implicit_easing;
                keyframes_changed = true;
            }
            if !overridden.contains(Overrides::COMPOSITION) && e.composite != style.composite {
                e.composite = style.composite;
                keyframes_changed = true;
            }
        }
        if let Some(effect) = self.animations[&id].effect.filter(|_| keyframes_changed) {
            self.keyframes_changed(effect);
            self.properties_changed(effect);
        }
        if !overridden.contains(Overrides::TIMELINE) {
            let was = self.animations[&id].timeline;
            let timeline = self.styled_timeline(style.timeline, was);
            if timeline != was {
                self.set_timeline(id, timeline);
            }
        }
        let was = &self.animations[&id].range;
        let kept = |what, was: &RangeEdge, is| if overridden.contains(what) { was.clone() } else { is };
        let range = AttachmentRange {
            start: kept(Overrides::RANGE_START, &was.start, style.range.start),
            end: kept(Overrides::RANGE_END, &was.end, style.range.end),
        };
        self.update_finished_state(id, false, false);
        self.touch(id);
        self.set_range(id, range);
        if overridden.contains(Overrides::PLAY_STATE) || self.play_state(id) == PlayState::Idle {
            return;
        }
        // (A style that starts it again continues it where it was: no rewind.)
        let _ = match (was_style_paused, style.paused) {
            (false, true) => self.pause(id),
            (true, false) => self.play(id, false),
            _ => Ok(()),
        };
    }

    // A script's call that played or paused CSS animation `id` (`method`, done), which was paused or not before it: its
    // play state is the script's from now on — for `play()` and `pause()` whatever they did, for `reverse()` and a
    // start time where they turned it from paused to running or back (css-animations-2 §4.1).
    pub(crate) fn script_played(&mut self, id: AnimationId, method: &str, was_paused: bool) {
        let paused = self.play_state(id) == PlayState::Paused;
        let takes_over = match method {
            "play" | "pause" => true,
            "reverse" | "startTime" => paused != was_paused,
            _ => false,
        };
        if let Some(css) = self.css_animation_mut(id).filter(|_| takes_over) {
            css.overridden |= Overrides::PLAY_STATE;
        }
    }

    // A script set `what` of the CSS animation playing `effect`: its style no longer does.
    pub(crate) fn override_css(&mut self, effect: crate::animations::EffectId, what: Overrides) {
        if let Some(animation) = self.effects.get(&effect).and_then(|e| e.animation) {
            self.override_animation(animation, what);
        }
    }
    // …of animation `id`, where it is one.
    pub(crate) fn override_animation(&mut self, id: AnimationId, what: Overrides) {
        if let Some(css) = self.css_animation_mut(id) {
            css.overridden |= what;
        }
    }
}

// Whether two keyframe lists are the same: the same blocks — a `@keyframes` rule's, or ones made alike of several of its
// (style.rs `grouped_keyframes`) — at the same offsets, easing and compositing alike.
fn same_keyframes(a: &[Keyframe], b: &[Keyframe], guard: &SharedRwLockReadGuard) -> bool {
    let same_block = |x: &Keyframe, y: &Keyframe| Arc::ptr_eq(&x.block, &y.block) || x.block.read_with(guard) == y.block.read_with(guard);
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.offset == y.offset && x.easing == y.easing && x.composite == y.composite && same_block(x, y)
        })
}

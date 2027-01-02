// What an animation style made is besides an animation (css-animations-2 §3, css-transitions-2 §4): a CSS animation's or
// a CSS transition's own state (css_animations.rs, css_transitions.rs), and what the two share — the element (or
// pseudo-element) whose style owns it, none once that style lets it go; the index of owners style asks about every
// restyle; and the events it owes as its phase moves from one frame to the next, told from where it stood at the last.

use crate::animations::{AnimationId, Animations, Phase, PlayState, Target};
use crate::css_animations::CssAnimation;
use crate::css_transitions::CssTransition;

#[derive(Clone, Debug)]
pub(crate) struct Css {
    pub(crate) owner: Option<Target>,
    pub(crate) kind: CssKind,
    previous: (Phase, Option<f64>),
    // Made by a rendering update's steps before its "update animations and send events" (`Animations::in_update`): that
    // update does not look at it — its events are the next update's, from its commit — where one a task's style flush
    // made is looked at pending, its `transitionrun` sent ahead of the animation frame callbacks (Chrome, Firefox).
    pub(crate) fresh: bool,
    // A script moved it on its timing (`finish()`, `currentTime`, `startTime`, `effect`, `updateTiming()`:
    // `script_timed`) since a rendering update last looked at its phase: where that finished it, it ended unseen
    // (css_transitions.rs `transition_state`).
    pub(crate) seeked: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum CssKind {
    Animation(CssAnimation),
    Transition(CssTransition),
}

impl Css {
    pub(crate) fn new(owner: &Target, kind: CssKind) -> Css {
        Css { owner: Some(owner.clone()), kind, previous: (Phase::Idle, None), fresh: false, seeked: false }
    }

    pub(crate) fn animation(&self) -> Option<&CssAnimation> {
        if let CssKind::Animation(a) = &self.kind { Some(a) } else { None }
    }

    pub(crate) fn animation_mut(&mut self) -> Option<&mut CssAnimation> {
        if let CssKind::Animation(a) = &mut self.kind { Some(a) } else { None }
    }

    // Where it stands among those of its class, while it has an owner.
    pub(crate) fn place(&self) -> Option<CssPlace> {
        let (transition, order) = match &self.kind {
            CssKind::Animation(animation) => (false, animation.position as u64),
            CssKind::Transition(transition) => (true, transition.generation),
        };
        Some(CssPlace { owner: self.owner.clone()?, transition, order, name: self.name() })
    }

    pub(crate) fn transition(&self) -> Option<&CssTransition> {
        if let CssKind::Transition(t) = &self.kind { Some(t) } else { None }
    }

    // The phase it stood in at the last frame, whose events it owed then.
    pub(crate) fn last_phase(&self) -> Phase {
        self.previous.0
    }

    // What its events and `getAnimations()` name it by: an animation's `@keyframes` name, a transition's property.
    pub(crate) fn name(&self) -> String {
        match &self.kind {
            CssKind::Animation(a) => a.name.clone(),
            CssKind::Transition(t) => t.property.as_borrowed().name().into_owned(),
        }
    }
}

// Where a CSS animation or transition stands among the others of its class: the element (and pseudo-element) it is of, and
// its place among the owner's (`animation-name` position, or the style change that started a transition) and its name.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct CssPlace {
    pub(crate) owner: Target,
    pub(crate) transition: bool,
    pub(crate) order: u64,
    pub(crate) name: String,
}

// An event a CSS animation or transition owes (css-animations-2 §4.2, css-transitions-2 §6.1): its type and
// `elapsedTime` (`queue_css_events`); the place the animation or transition had when it was queued; and when it was due on the
// timeline (ms) — which, then the composite order, is the order a rendering update dispatches them in.
#[derive(Clone, Debug)]
pub(crate) struct CssEvent {
    pub(crate) animation: AnimationId,
    pub(crate) kind: &'static str,
    pub(crate) elapsed: f64,
    pub(crate) place: CssPlace,
    pub(crate) scheduled: f64,
}

impl Animations {
    // The animations and transitions `owner`'s style made and still owns.
    pub(crate) fn owned_by(&self, owner: &Target) -> impl Iterator<Item = AnimationId> + '_ {
        self.css_by_owner.of(owner)
    }

    // Animation `id` is `owner`'s from now on: a new CSS animation or transition, which has no handle until a script
    // asks for one, and whose effect none either.
    pub(crate) fn own(&mut self, id: AnimationId, owner: &Target, kind: CssKind) {
        self.css_by_owner.add(owner, id);
        let a = self.animations.get_mut(&id).unwrap();
        a.handled = false;
        let mut css = Css::new(owner, kind);
        css.fresh = self.in_update;
        a.css = Some(css);
        if let Some(e) = a.effect.and_then(|e| self.effects.get_mut(&e)) {
            e.orphaned = true;
        }
    }

    // A CSS animation or transition its owner's style no longer lists (or no longer renders): canceled while it is
    // still the owner's — its `…cancel` event is the owner's — and let go.
    pub(crate) fn cancel_from_style(&mut self, id: AnimationId) {
        self.cancel(id);
        self.touch(id);
        self.let_go(id);
    }

    // …or its owner is no longer rendered: a CSS animation canceled; a transition canceled while it runs, and let go
    // when it is over (css-transitions-1 §3: an element that is not rendered has no style to change).
    pub(crate) fn unrendered(&mut self, id: AnimationId) {
        let transition = self.animations[&id].css.as_ref().is_some_and(|css| css.transition().is_some());
        let state = if transition { self.transition_state(id) } else { self.play_state(id) };
        match state {
            PlayState::Finished | PlayState::Idle if transition => self.let_go(id),
            _ => self.cancel_from_style(id),
        }
    }

    // …or let go without canceling (a completed transition, which is over anyway): what a script holding it makes of
    // it from now on, and gone if nothing does. (…the events it owes its owner queued first: its end may have passed with no
    // rendering update since, a busy worker's message having led the timeline past it — timers.rs `EventLoop::led`)
    pub(crate) fn let_go(&mut self, id: AnimationId) {
        self.queue_css_events(id, false);
        let a = self.animations.get_mut(&id).unwrap();
        if let Some(owner) = a.css.as_mut().and_then(|css| css.owner.take()) {
            self.css_by_owner.remove(&owner, id);
        }
        if !self.animations[&id].handled {
            self.drop_animation(id);
        }
    }

    // The events CSS animation or transition `id` owes for where its phase moved since it was last looked at — at the
    // last frame, or `canceling` it, from where it stands to idle, which is looked at now — while its owner owns it.
    // Each is due when its `elapsedTime` falls on its own clock; a cancellation, now.
    pub(crate) fn queue_css_events(&mut self, id: AnimationId, canceling: bool) {
        if let Some(css) = self.animations.get_mut(&id).and_then(|a| a.css.as_mut()) {
            css.seeked = false;
        }
        let Some(a) = self.animations.get(&id) else { return };
        let Some(css) = a.css.as_ref() else { return };
        let Some(place) = css.place() else { return };
        let timing = a.effect.and_then(|e| self.effects.get(&e)).map(|e| self.timing_of(e).into_owned());
        let current = self.current_time(id);
        let (phase, iteration) = self.css_phase(id, canceling);
        let (was, was_iteration) = css.previous;
        if (was, was_iteration) == (phase, iteration) {
            return;
        }
        let timing = timing.unwrap_or_default();
        let active_duration = timing.active_duration();
        // (The interval its events report, a negative delay having run part of it before it started.)
        let start = (-timing.delay).min(active_duration).max(0.0);
        let end = (timing.end_time() - timing.delay).min(active_duration).max(0.0);
        let ran = current.map_or(0.0, |t| (t - timing.delay).clamp(0.0, active_duration));
        let transition = place.transition;
        let events = if transition {
            transition_events(was, phase, start, end, ran)
        } else {
            // (…where the iteration it is in begins, or, going back to it, ends)
            let iteration = iteration.unwrap_or(0.0);
            let boundary = if was_iteration.is_some_and(|was| was > iteration) { iteration + 1.0 } else { iteration };
            animation_events(was, phase, start, end, (boundary - timing.iteration_start).max(0.0) * timing.duration, ran)
        };
        let timeline = self.timeline_time_of(a).unwrap_or(0.0);
        let due = |kind: &str, elapsed: f64| match (a.start_time, a.playback_rate) {
            (Some(start), rate) if rate != 0.0 && !kind.ends_with("cancel") => start + (timing.delay + elapsed) / rate,
            _ => timeline,
        };
        // (…in seconds, or, along a progress timeline, in percent: what Firefox 162 reports, of a time the draft has in
        // milliseconds alone; Chrome 159 has a 100% be 6.4ms)
        let unit = if a.on_progress() { 1.0 } else { 1000.0 };
        let queued: Vec<CssEvent> = events
            .iter()
            // (…an interval end that is no number — an infinite iteration count's, its animation set iterating again
            // after it ended (After → Active) — reported as the time it has run: an event's `elapsedTime` is a finite
            // double, the AnimationEventInit conversion throws on any other)
            .map(|&(kind, elapsed)| (kind, if elapsed.is_finite() { elapsed } else { ran }))
            .map(|(kind, elapsed)| CssEvent {
                animation: id,
                kind,
                elapsed: elapsed / unit,
                place: place.clone(),
                // (…each due at a time of its timeline, scheduled at the document's — the time every animation's events are
                // sorted by, whichever timeline it is on)
                scheduled: a.scheduled(due(kind, elapsed)),
            })
            .collect();
        self.css_events.extend(queued);
        let a = self.animations.get_mut(&id).unwrap();
        a.css.as_mut().unwrap().previous = (phase, iteration);
        if transition && phase == Phase::After && a.handled {
            self.ended_transitions.push(id);
        }
    }

    // Of `ids`, the transitions that have just ended finished at once, their `finished` resolved and their `finish` sent: what
    // hides their owner, a `display` that ended with them, is to cancel them (Chrome).
    pub(crate) fn finish_ended_transitions(&mut self, ids: &[AnimationId]) {
        for &id in ids.iter().filter(|id| self.ended_transitions.contains(id)).collect::<Vec<_>>() {
            self.finish_notification(id);
        }
    }

    // CSS animation or transition `id`'s phase and iteration now — idle, `canceling` it. A transition with its play task
    // pending is in the pending phase (css-transitions-2), owing `transitionrun` from idle and `transitionstart` only once
    // its start time commits, after the animation frame callbacks of the update that saw it (`commit_pending`) — the
    // before phase's events, which are a pending one's: from its hold time it read as running, its `transitionstart` sent
    // ahead of the callbacks. (…one that has started and is pending again, paused or reversed, is where its hold time has it:
    // it ends once, Chrome 159 and Firefox 162, 2026-12-28.) A cancel from it owes `transitionrun` then `transitioncancel`, as
    // Firefox sends them. One a script took the effect from is over while it has a current time, one before its start too, which
    // css-animations-2 §4.2 and css-transitions-2 §6.1 have in the before phase (Chrome 159, Firefox 162).
    fn css_phase(&self, id: AnimationId, canceling: bool) -> (Phase, Option<f64>) {
        let Some(a) = self.animations.get(&id) else { return (Phase::Idle, None) };
        let starting = a.css.as_ref().is_some_and(|c| matches!(c.kind, CssKind::Transition(_)) && matches!(c.previous.0, Phase::Idle | Phase::Before));
        if !canceling && starting && a.pending.is_some() {
            return (Phase::Before, None);
        }
        let Some(current) = self.current_time(id).filter(|_| !canceling) else { return (Phase::Idle, None) };
        match a.effect.and_then(|e| self.effects.get(&e)) {
            Some(effect) => {
                let computed = self.timing_of(effect).computed_at(Some(current), a.playback_rate, self.at_boundary(a));
                (computed.phase, computed.current_iteration)
            },
            None => (Phase::After, None),
        }
    }

    pub(crate) fn take_css_events(&mut self) -> Vec<CssEvent> {
        std::mem::take(&mut self.css_events)
    }
}

// The events an animation moving from phase `was` to `now` owes, with their elapsed times (css-animations-2 §4.2): the
// interval it reports runs from `start` to `end`, `iteration` is where the last iteration boundary it crossed is, and `ran` the
// time it had run, which a cancellation reports.
fn animation_events(was: Phase, now: Phase, start: f64, end: f64, iteration: f64, ran: f64) -> Vec<(&'static str, f64)> {
    use Phase::*;
    match (was, now) {
        (Idle | Before, Active) => vec![("animationstart", start)],
        (Idle | Before, After) => vec![("animationstart", start), ("animationend", end)],
        (Active, Before) => vec![("animationend", start)],
        (Active, Active) => vec![("animationiteration", iteration)],
        (Active, After) => vec![("animationend", end)],
        (After, Active) => vec![("animationstart", end)],
        (After, Before) => vec![("animationstart", end), ("animationend", start)],
        (Before | Active, Idle) => vec![("animationcancel", ran)],
        _ => Vec::new(),
    }
}

// …and a transition's (css-transitions-2 §6.1), `transitionrun` first once it exists at all.
fn transition_events(was: Phase, now: Phase, start: f64, end: f64, ran: f64) -> Vec<(&'static str, f64)> {
    use Phase::*;
    match (was, now) {
        (Idle, Before) => vec![("transitionrun", start)],
        (Idle, Active) => vec![("transitionrun", start), ("transitionstart", start)],
        (Idle, After) => vec![("transitionrun", start), ("transitionstart", start), ("transitionend", end)],
        (Before, Active) => vec![("transitionstart", start)],
        (Before, After) => vec![("transitionstart", start), ("transitionend", end)],
        (Active, After) => vec![("transitionend", end)],
        (Active, Before) => vec![("transitionend", start)],
        (After, Active) => vec![("transitionstart", end)],
        (After, Before) => vec![("transitionstart", end), ("transitionend", start)],
        (Before | Active, Idle) => vec![("transitioncancel", ran)],
        _ => Vec::new(),
    }
}

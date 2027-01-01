// The timing of SVG's animation elements: SMIL Animation's timing model (§3), which SVG Animations takes whole. An
// element has the begin and end conditions of its attributes, the instance times these give, and the intervals the
// instance times make, each found as the one before it is over ("Evaluation of begin and end time lists").
//
// The instance times of an offset and of a syncbase are asked for as an interval is looked for, of the base's intervals as
// they stand, so a base that changes its mind leaves nothing to take back. Those of an event, of a repeat and of
// `beginElement()` are kept, until the timeline is seeked back ("Resetting element state").

use crate::dom::NodeId;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

// A time or a duration of a timeline, in microseconds: sums are exact, so two elements timed to meet do.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub(crate) struct Time(i64);
impl Time {
    pub(crate) const ZERO: Time = Time(0);
    pub(crate) const INDEFINITE: Time = Time(i64::MAX);
    const LAST: i64 = i64::MAX / 4;

    pub(crate) fn from_ms(ms: f64) -> Time {
        Time::finite((ms * 1000.0).round() as i64)
    }
    fn finite(us: i64) -> Time {
        Time(us.clamp(-Time::LAST, Time::LAST))
    }
    pub(crate) fn is_definite(self) -> bool {
        self != Time::INDEFINITE
    }
    pub(crate) fn ms(self) -> f64 {
        self.0 as f64 / 1000.0
    }
    pub(crate) fn plus(self, other: Time) -> Time {
        match self.is_definite() && other.is_definite() {
            true => Time::finite(self.0 + other.0),
            false => Time::INDEFINITE,
        }
    }
    fn since(self, other: Time) -> Time {
        self.plus(Time(-other.0))
    }
    fn times(self, count: f64) -> Time {
        match self.is_definite() && count.is_finite() {
            true => Time::finite((self.0 as f64 * count).round() as i64),
            false => Time::INDEFINITE,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Edge {
    Begin,
    End,
}

// One condition of a begin or end list.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Condition {
    Offset(Time),
    Sync { base: String, edge: Edge, offset: Time },
    // An event of the element `base` names, or of the animation's target.
    Event { base: Option<String>, name: String, offset: Time },
    Repeat { base: String, count: u64, offset: Time },
    // …which begins nothing, and as an end is after every other.
    Indefinite,
}

fn digits(s: &str) -> Option<f64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}
// "12" or "12.5"; and ".5", which the grammar has not and both engines take.
fn decimal(s: &str) -> Option<f64> {
    match s.split_once('.') {
        None => digits(s),
        Some((whole, part)) => {
            digits(part)?;
            (whole.is_empty() || digits(whole).is_some()).then(|| s.parse().ok()).flatten()
        }
    }
}
// A `Clock-value`: "02:30:03", "50:00.10", "3.2h", "45min", "30s", "5ms", "12.467".
pub(crate) fn clock_value(s: &str) -> Option<Time> {
    let ms = if s.contains(':') {
        let below_60 = |s: &str| digits(s).filter(|&n| s.len() == 2 && n < 60.0);
        let seconds = |s: &str| {
            let (whole, part) = s.split_at_checked(2)?;
            let part = if part.is_empty() { 0.0 } else { digits(part.strip_prefix('.')?).and_then(|_| part.parse().ok())? };
            Some(below_60(whole)? + part)
        };
        let fields: Vec<&str> = s.split(':').collect();
        let all = match fields[..] {
            [h, m, s] => (digits(h)? * 60.0 + below_60(m)?) * 60.0 + seconds(s)?,
            [m, s] => below_60(m)? * 60.0 + seconds(s)?,
            _ => return None,
        };
        all * 1000.0
    } else {
        let number = s.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let unit = match &s[number.len()..] {
            "h" => 3_600_000.0,
            "min" => 60_000.0,
            "" | "s" => 1000.0,
            "ms" => 1.0,
            _ => return None,
        };
        decimal(number)? * unit
    };
    Some(Time::from_ms(ms))
}
const SPACE: [char; 5] = [' ', '\t', '\n', '\r', '\x0c'];
// An `Offset-value`: a clock value and a sign, with white space round it.
fn signed_clock_value(s: &str) -> Option<Time> {
    let s = s.trim_matches(SPACE);
    match s.strip_prefix('-') {
        Some(rest) => clock_value(rest.trim_start_matches(SPACE)).map(|t| Time(-t.0)),
        None => clock_value(s.strip_prefix('+').unwrap_or(s).trim_start_matches(SPACE)),
    }
}
// What a name runs to: the first character of `stops` no backslash escapes, the name without its backslashes.
fn name_until<'a>(s: &'a str, stops: &[char]) -> (String, &'a str) {
    let mut name = String::new();
    let mut chars = s.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => name.extend(chars.next().map(|(_, c)| c)),
            _ if stops.contains(&c) || SPACE.contains(&c) => return (name, &s[at..]),
            _ => name.push(c),
        }
    }
    (name, "")
}
fn condition(s: &str) -> Option<Condition> {
    let s = s.trim_matches(SPACE);
    if s.starts_with(|c: char| c.is_ascii_digit() || "+-.".contains(c)) {
        return signed_clock_value(s).map(Condition::Offset);
    }
    let (first, rest) = name_until(s, &['.', '+', '-', '(']);
    let (base, name, rest) = match rest.strip_prefix('.') {
        Some(rest) => {
            let (name, rest) = name_until(rest, &['.', '+', '-', '(']);
            (Some(first), name, rest)
        }
        None => (None, first, rest),
    };
    if name.is_empty() || base.as_ref().is_some_and(String::is_empty) {
        return None;
    }
    let (argument, rest) = match rest.strip_prefix('(').map(|rest| rest.split_once(')')) {
        Some(split) => split.map(|(argument, rest)| (Some(argument), rest))?,
        None => (None, rest),
    };
    let offset = match rest.trim_start_matches(SPACE) {
        "" => Time::ZERO,
        rest if rest.starts_with(['+', '-']) => signed_clock_value(rest)?,
        _ => return None,
    };
    match (base, name.as_str(), argument) {
        (Some(base), "begin", None) => Some(Condition::Sync { base, edge: Edge::Begin, offset }),
        (Some(base), "end", None) => Some(Condition::Sync { base, edge: Edge::End, offset }),
        (Some(base), "repeat", Some(n)) => Some(Condition::Repeat { base, count: digits(n)? as u64, offset }),
        (None, "indefinite", None) => Some(Condition::Indefinite),
        (base, _, None) => Some(Condition::Event { base, name, offset }),
        _ => None,
    }
}
// The conditions of a begin or end list; one that does not parse is left out alone, as in both engines.
pub(crate) fn conditions(list: &str) -> Vec<Condition> {
    list.split(';').filter_map(condition).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Restart {
    #[default]
    Always,
    WhenNotActive,
    Never,
}

// What an element's timing attributes say.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Spec {
    pub(crate) begin: Vec<Condition>,
    pub(crate) end: Vec<Condition>,
    pub(crate) has_end: bool,
    pub(crate) dur: Time,
    min: Time,
    max: Time,
    // None where the attribute is not there: a simple duration is then played once.
    repeat_count: Option<f64>,
    repeat_dur: Option<Time>,
    pub(crate) restart: Restart,
    pub(crate) freeze: bool,
}
impl Spec {
    pub(crate) fn parse<'a>(attr: impl Fn(&str) -> Option<&'a str>) -> Spec {
        let trimmed = |name: &str| attr(name).map(|v| v.trim_matches(SPACE));
        let clock = |name: &str| trimmed(name).and_then(|v| if v == "indefinite" { Some(Time::INDEFINITE) } else { clock_value(v) });
        let above_0 = |name: &str| clock(name).filter(|&t| t > Time::ZERO);
        let (min, max) = (clock("min").filter(|t| t.is_definite()).unwrap_or_default(), above_0("max").unwrap_or(Time::INDEFINITE));
        // "If … the min attribute value is greater than the max …, then both are ignored."
        let (min, max) = if min > max { (Time::ZERO, Time::INDEFINITE) } else { (min, max) };
        Spec {
            begin: attr("begin").map_or(vec![Condition::Offset(Time::ZERO)], conditions),
            end: attr("end").map_or(Vec::new(), conditions),
            has_end: attr("end").is_some_and(|v| !v.trim_matches(SPACE).is_empty()),
            dur: above_0("dur").unwrap_or(Time::INDEFINITE),
            min,
            max,
            repeat_count: trimmed("repeatCount").and_then(|v| if v == "indefinite" { Some(f64::INFINITY) } else { decimal(v).filter(|&n| n > 0.0 && n.is_finite()) }),
            repeat_dur: clock("repeatDur"),
            restart: match trimmed("restart") {
                Some("whenNotActive") => Restart::WhenNotActive,
                Some("never") => Restart::Never,
                _ => Restart::Always,
            },
            freeze: trimmed("fill") == Some("freeze"),
        }
    }
    // "Computing the active duration", before an end, `min` and `max` have their say.
    fn repeat_duration(&self) -> Time {
        match (self.repeat_count, self.repeat_dur) {
            (None, None) => self.dur,
            (count, repeat_dur) => count.map_or(Time::INDEFINITE, |n| self.dur.times(n)).min(repeat_dur.unwrap_or(Time::INDEFINITE)),
        }
    }
    fn active_end(&self, begin: Time, end: Time) -> Time {
        let active = if end.is_definite() { self.repeat_duration().min(end.since(begin)) } else { self.repeat_duration() };
        begin.plus(active.max(self.min).min(self.max))
    }
    // The iteration `active` into an interval, and how far through it that is, 1 at the end of one; `runs`, with time to go on.
    fn place(&self, active: Time, runs: bool) -> (u64, f64) {
        if !self.dur.is_definite() {
            return (0, 0.0);
        }
        let active = active.min(self.repeat_duration()).max(Time::ZERO);
        let (iteration, simple) = ((active.0 / self.dur.0) as u64, active.0 % self.dur.0);
        match simple == 0 && iteration > 0 && !runs {
            true => (iteration - 1, 1.0),
            false => (iteration, simple as f64 / self.dur.0 as f64),
        }
    }
    fn has_events_to_end(&self) -> bool {
        self.end.iter().any(|c| matches!(c, Condition::Event { .. } | Condition::Repeat { .. }))
    }
    pub(crate) fn event_names(&self) -> impl Iterator<Item = &str> {
        self.begin.iter().chain(&self.end).filter_map(|c| if let Condition::Event { name, .. } = c { Some(name.as_str()) } else { None })
    }
    pub(crate) fn named_bases(&self) -> impl Iterator<Item = &str> {
        self.begin.iter().chain(&self.end).filter_map(|c| match c {
            Condition::Sync { base, .. } | Condition::Repeat { base, .. } => Some(base.as_str()),
            Condition::Event { base, .. } => base.as_deref(),
            Condition::Offset(_) | Condition::Indefinite => None,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Interval {
    serial: u64,
    begin: Time,
    end: Time,
}
// An instance time, with the edge of the interval it was made of where that is a syncbase's.
#[derive(Clone, Copy, Debug)]
struct Instance {
    time: Time,
    of: Option<(u64, Edge)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum State {
    // Never looked at: its first interval is not known.
    #[default]
    Fresh,
    // Its current interval is to begin, or under way.
    Waiting,
    Active,
    // It has none.
    Over,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Happening {
    Begin,
    End,
    Repeat(u64),
}

// The intervals and the kept instance times an element goes by at most: what a loop of short ones leaves behind.
const KEPT: usize = 100;
// How many times an element's interval may change in answer to one change, in a cycle of syncbases ("a cyclic dependency … should be
// broken").
const ANSWERS: u32 = 20;
// The begins, ends and iterations one update goes through, those that go round and round taken on to the time it is halfway: what two
// that begin one another, a microsecond long, would make of an hour.
const STEPS: u32 = 50_000;

// Instance times that came from without: events, repeats, `beginElement()`.
#[derive(Default)]
struct Told {
    begins: Vec<Time>,
    ends: Vec<Time>,
}
impl Told {
    fn add(&mut self, edge: Edge, time: Time) {
        let list = if edge == Edge::Begin { &mut self.begins } else { &mut self.ends };
        if list.len() == KEPT {
            list.remove(0);
        }
        list.push(time);
    }
}

pub(crate) struct Timed {
    pub(crate) spec: Spec,
    // The elements `spec` names, by the name, and the timeline (an outermost `<svg>`) it is on.
    pub(crate) bases: Vec<(String, NodeId)>,
    pub(crate) timeline: NodeId,
    told: Told,
    past: Vec<Interval>,
    // …and the place the last of them ended at, where it stays frozen whatever `dur` has come to be (Firefox; Chrome plays it anew).
    ended_at: (u64, f64),
    current: Option<Interval>,
    state: State,
    // The iterations of the current interval that have been told of.
    iteration: u64,
}
impl Timed {
    pub(crate) fn new(spec: Spec, bases: Vec<(String, NodeId)>, timeline: NodeId) -> Timed {
        Timed { spec, bases, timeline, told: Told::default(), past: Vec::new(), ended_at: (0, 0.0), current: None, state: State::Fresh, iteration: 0 }
    }
    pub(crate) fn base(&self, name: &str) -> Option<NodeId> {
        self.bases.iter().find(|(n, _)| n == name).map(|&(_, id)| id)
    }
    // Its timeline seeked back to `now`: SMIL 3's "Resetting element state" clears what came from without, but for the begin of
    // the interval it is in — which it isn't, seeked to before that.
    fn starts_over(&mut self, now: Time) {
        let kept = self.played().map(|i| i.begin).filter(|&begin| begin <= now);
        self.told.begins.retain(|&time| Some(time) == kept);
        self.told.ends.clear();
        self.past.clear();
        self.current = None;
        self.state = State::Fresh;
        self.iteration = 0;
    }
    // When its next iteration begins, if it is active and has one.
    fn next_iteration(&self) -> Option<Time> {
        let current = self.current.filter(|_| self.state == State::Active && self.spec.dur.is_definite())?;
        let gone = self.spec.dur.times((self.iteration + 1) as f64);
        Some(current.begin.plus(gone)).filter(|&at| at < current.end && gone < self.spec.repeat_duration())
    }
    // It is in the iteration of `now`, with nobody told of those before.
    fn pass_iterations(&mut self, now: Time) {
        if let Some(current) = self.current.filter(|_| self.state == State::Active && self.spec.dur.is_definite()) {
            self.iteration = (now.since(current.begin).0.max(0) / self.spec.dur.0) as u64;
        }
    }
    // The elements whose intervals or iterations begin it, or the events of them.
    fn begun_by(&self) -> impl Iterator<Item = NodeId> {
        self.spec.begin.iter().filter_map(|c| match c {
            Condition::Sync { base, .. } | Condition::Repeat { base, .. } => self.base(base),
            Condition::Event { base: Some(base), name, .. } if matches!(&**name, "beginEvent" | "endEvent" | "repeatEvent") => self.base(base),
            _ => None,
        })
    }
    // Whether it has never been, and is to be by an iteration of `base` after `iteration`.
    fn awaits_repeat_of(&self, base: NodeId, iteration: u64) -> bool {
        let awaits = |c: &Condition| matches!(c, Condition::Repeat { base: name, count, .. } if *count > iteration && self.base(name) == Some(base));
        self.past.is_empty() && if self.state == State::Active { self.spec.end.iter().any(awaits) } else { self.spec.begin.iter().any(awaits) }
    }
    // The interval under way, or the last one.
    fn played(&self) -> Option<Interval> {
        if self.state == State::Active { self.current } else { self.past.last().copied() }
    }
}

// What an element shows at a time: `simple` of an iteration into its simple duration `dur`, or the end of it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Sample {
    // …of the interval that began at, which ranks it.
    pub(crate) begin: Time,
    pub(crate) iteration: u64,
    // How far through the simple duration, 1 at the end of one.
    pub(crate) progress: f64,
    // …and whether it moves on with the time.
    pub(crate) runs: bool,
}

type Filed = BTreeMap<NodeId, BTreeSet<NodeId>>;
fn unfile_from(filed: &mut Filed, under: NodeId, id: NodeId) {
    if let Some(ids) = filed.get_mut(&under) {
        ids.remove(&id);
        if ids.is_empty() {
            filed.remove(&under);
        }
    }
}

// The animation elements of an arena.
#[derive(Default)]
pub(crate) struct Timing {
    elements: BTreeMap<NodeId, Timed>,
    // What those in no document were told, which they start over from as they are put back, on whichever timeline (Chrome and
    // Firefox).
    out: BTreeMap<NodeId, Told>,
    // …by the timeline they are on, and by each element they are timed by.
    on: Filed,
    timed_by: Filed,
    // Those that go round for ever, each begun by the last, and those a round begins (`endless`).
    rounds: OnceCell<BTreeSet<NodeId>>,
    serials: u64,
}
impl Timing {
    pub(crate) fn get(&self, id: NodeId) -> Option<&Timed> {
        self.elements.get(&id)
    }
    // The timelines the elements are on.
    pub(crate) fn timelines(&self) -> impl Iterator<Item = NodeId> {
        self.on.keys().copied()
    }
    pub(crate) fn is_timeline(&self, id: NodeId) -> bool {
        self.on.contains_key(&id)
    }
    // The elements on `timeline`.
    fn on(&self, timeline: NodeId) -> impl Iterator<Item = (NodeId, &Timed)> {
        self.on.get(&timeline).into_iter().flatten().filter_map(|&id| Some((id, self.elements.get(&id)?)))
    }
    fn active_on(&self, timeline: NodeId) -> Vec<NodeId> {
        self.on(timeline).filter(|(_, t)| t.state == State::Active).map(|(id, _)| id).collect()
    }
    // …and those timed by `base`.
    fn timed_by(&self, base: NodeId) -> impl Iterator<Item = (NodeId, &Timed)> {
        self.timed_by.get(&base).into_iter().flatten().filter_map(|&id| Some((id, self.elements.get(&id)?)))
    }
    fn file(&mut self, id: NodeId) {
        self.rounds.take();
        let Some(timed) = self.elements.get(&id) else { return };
        self.on.entry(timed.timeline).or_default().insert(id);
        for &(_, base) in &timed.bases {
            self.timed_by.entry(base).or_default().insert(id);
        }
    }
    fn unfile(&mut self, id: NodeId) {
        self.rounds.take();
        let Some(timed) = self.elements.get(&id) else { return };
        unfile_from(&mut self.on, timed.timeline, id);
        for &(_, base) in &timed.bases {
            unfile_from(&mut self.timed_by, base, id);
        }
    }
    // The element `id` as its attributes and its document now have it; one that was here goes on with its intervals.
    pub(crate) fn put(&mut self, id: NodeId, spec: Spec, bases: Vec<(String, NodeId)>, timeline: NodeId) {
        match self.elements.get_mut(&id) {
            Some(timed) if timed.timeline == timeline => {
                if timed.spec == spec && timed.bases == bases {
                    return;
                }
                self.unfile(id);
                if let Some(timed) = self.elements.get_mut(&id) {
                    (timed.spec, timed.bases) = (spec, bases);
                }
                self.file(id);
                self.settle([id].into());
            }
            _ => {
                self.take_out(id);
                let told = self.out.remove(&id).unwrap_or_default();
                self.elements.insert(id, Timed { told, ..Timed::new(spec, bases, timeline) });
                self.file(id);
            }
        }
    }
    pub(crate) fn remove(&mut self, id: NodeId) {
        if self.take_out(id) {
            self.tell(id);
        }
    }
    fn take_out(&mut self, id: NodeId) -> bool {
        self.unfile(id);
        let Some(timed) = self.elements.remove(&id) else { return false };
        if !timed.told.begins.is_empty() || !timed.told.ends.is_empty() {
            self.out.insert(id, timed.told);
        }
        true
    }
    // Those out of the document that `is` no more are forgotten.
    pub(crate) fn forget(&mut self, is: impl Fn(NodeId) -> bool) {
        self.out.retain(|&id, _| is(id));
    }

    fn instances(&self, timed: &Timed, edge: Edge) -> Vec<Instance> {
        let (conditions, kept) = if edge == Edge::Begin { (&timed.spec.begin, &timed.told.begins) } else { (&timed.spec.end, &timed.told.ends) };
        let mut out: Vec<Instance> = kept.iter().map(|&time| Instance { time, of: None }).collect();
        for condition in conditions {
            match condition {
                Condition::Offset(time) => out.push(Instance { time: *time, of: None }),
                Condition::Sync { base, edge, offset } => {
                    let Some(base) = timed.base(base).and_then(|id| self.elements.get(&id)) else { continue };
                    // (…a base of another fragment's by its own timeline, as Chrome has it: the text has no word on it, and Firefox
                    // converts what is a time of the one to one of the other, by when each was paused)
                    let intervals = base.past.iter().chain(&base.current);
                    out.extend(intervals.filter_map(|i| {
                        let time = if *edge == Edge::Begin { i.begin } else { i.end };
                        time.is_definite().then(|| Instance { time: time.plus(*offset), of: Some((i.serial, *edge)) })
                    }));
                }
                Condition::Indefinite if edge == Edge::End => out.push(Instance { time: Time::INDEFINITE, of: None }),
                Condition::Event { .. } | Condition::Repeat { .. } | Condition::Indefinite => {}
            }
        }
        out.sort_by_key(|i| i.time);
        out
    }
    // The interval after `prev`, in place of `replaced`, from `fixed` where it is under way.
    fn next_interval(&self, timed: &Timed, prev: Option<Interval>, replaced: Option<Interval>, fixed: Option<Time>) -> Option<(Time, Time)> {
        let spec = &timed.spec;
        if spec.restart == Restart::Never && prev.is_some() {
            return None;
        }
        let begins = self.instances(timed, Edge::Begin);
        let ends = self.instances(timed, Edge::End);
        // What the interval it replaces gave is not what makes the next.
        let of_replaced = |i: &Instance, edge: Edge| replaced.is_some_and(|r| i.of == Some((r.serial, edge)));
        let mut after = prev.map_or(Time(i64::MIN), |p| p.end);
        let mut after_a_point = prev.is_some_and(|p| p.begin == p.end);
        loop {
            let begin = match fixed {
                Some(begin) => (begin >= after).then_some(begin)?,
                None => begins.iter().find(|i| i.time >= after && !of_replaced(i, Edge::Begin))?.time,
            };
            // "Two consecutive zero-duration intervals" are not both had of one time.
            let end = ends.iter().find(|i| i.time >= begin && !of_replaced(i, Edge::End) && !(after_a_point && i.time == after)).map(|i| i.time);
            // With every end before the begin there is no interval, unless one may still come of an event.
            if end.is_none() && spec.has_end && !spec.has_events_to_end() && ends.iter().any(|i| !of_replaced(i, Edge::End)) {
                return None;
            }
            let end = spec.active_end(begin, end.unwrap_or(Time::INDEFINITE));
            // "The first interval … must end after the document begin."
            if end > Time::ZERO || (begin == Time::ZERO && end == Time::ZERO) {
                return Some((begin, end));
            }
            if fixed.is_some() {
                return None;
            }
            // (…past this begin, whose interval is a point where it ends as it begins)
            after_a_point = begin == end;
            after = if after_a_point && after == end { Time(end.0 + 1) } else { end };
        }
    }
    // The current intervals of the elements `due`, whose instance times have changed, found again, and of those timed by the ones that
    // this changes.
    fn settle(&mut self, mut due: VecDeque<NodeId>) {
        let mut answers: BTreeMap<NodeId, u32> = BTreeMap::new();
        while let Some(id) = due.pop_front() {
            if answers.get(&id).is_some_and(|&n| n == ANSWERS) || !self.found_again(id) {
                continue;
            }
            *answers.entry(id).or_default() += 1;
            due.extend(self.timed_by(id).map(|(id, _)| id));
        }
    }
    // …that of `id`: whether it is another.
    fn found_again(&mut self, id: NodeId) -> bool {
        let Some(timed) = self.elements.get(&id).filter(|t| t.state != State::Fresh) else { return false };
        let fixed = (timed.state == State::Active).then(|| timed.current.map(|c| c.begin)).flatten();
        let found = self.next_interval(timed, timed.past.last().copied(), timed.current, fixed);
        if found == timed.current.map(|c| (c.begin, c.end)) {
            return false;
        }
        let serial = self.serial();
        let Some(timed) = self.elements.get_mut(&id) else { return false };
        match (found, &mut timed.current) {
            (Some((begin, end)), Some(current)) => (current.begin, current.end) = (begin, end),
            (Some((begin, end)), None) => {
                timed.current = Some(Interval { serial, begin, end });
                timed.state = State::Waiting;
            }
            (None, _) => {
                timed.current = None;
                timed.state = State::Over;
            }
        }
        true
    }
    fn serial(&mut self) -> u64 {
        self.serials += 1;
        self.serials
    }
    // Those timed by `id`'s intervals look at theirs again.
    fn tell(&mut self, id: NodeId) {
        self.settle(self.timed_by(id).map(|(id, _)| id).collect());
    }

    // `id` is given an instance time from without: an event's, a repeat's, `beginElement()`'s.
    pub(crate) fn add_instance(&mut self, id: NodeId, edge: Edge, time: Time) {
        if let Some(timed) = self.elements.get_mut(&id) {
            timed.told.add(edge, time);
            self.settle([id].into());
        } else {
            self.out.entry(id).or_default().add(edge, time);
        }
    }
    // …by a method, at `now`: an end does nothing to one that is not active, if only as of now (Chrome and Firefox; the text has any
    // call make an instance time, and the engines part where the one that begins it is of the same turn).
    pub(crate) fn told_to(&mut self, id: NodeId, edge: Edge, time: Time, now: Time) {
        let active = |t: &Timed| t.state == State::Active || t.current.is_some_and(|c| c.begin <= now);
        if edge == Edge::Begin || self.elements.get(&id).is_some_and(active) {
            self.add_instance(id, edge, time);
        }
    }
    // An event whose instance times are `time` after the conditions' offsets: "event-sensitivity" has a begin do nothing
    // while the element is active, but where it may restart, and an end while it isn't.
    pub(crate) fn hear(&mut self, id: NodeId, edge: Edge, time: Time) {
        let listens = self.elements.get(&id).is_some_and(|t| match edge {
            Edge::Begin => t.state != State::Active || t.spec.restart == Restart::Always,
            Edge::End => t.state == State::Active,
        });
        if listens {
            self.add_instance(id, edge, time);
        }
    }

    // When something next happens to `timed`: its interval begins or ends, or another takes its place.
    fn next_step(timed: &Timed, begins: impl FnOnce() -> Vec<Instance>) -> Option<(Time, Edge)> {
        let current = timed.current?;
        match timed.state {
            State::Waiting => Some((current.begin, Edge::Begin)),
            State::Active => {
                let restarts = (timed.spec.restart == Restart::Always).then(|| begins().into_iter().map(|i| i.time).find(|&t| t > current.begin)).flatten();
                Some((restarts.map_or(current.end, |t| t.min(current.end)), Edge::End))
            }
            State::Fresh | State::Over => None,
        }
    }
    fn step_of(&self, timed: &Timed) -> Option<(Time, Edge)> {
        Timing::next_step(timed, || self.instances(timed, Edge::Begin)).filter(|(time, _)| time.is_definite())
    }
    // When something next happens on `timeline` — to those that are `endless`, once they have been round, only where that counts.
    pub(crate) fn next_time(&self, timeline: NodeId, endless: bool) -> Option<Time> {
        let awaited = self.on(timeline).filter(|(id, t)| endless || t.past.is_empty() || !self.endless().contains(id));
        let times = awaited.flat_map(|(id, t)| {
            // (…an iteration that one that has never been is to begin or end by, too)
            let repeat = t.next_iteration().filter(|_| self.timed_by(id).any(|(_, by)| by.awaits_repeat_of(id, t.iteration)));
            self.step_of(t).map(|(time, _)| time).into_iter().chain(repeat)
        });
        times.min()
    }
    // The elements a round of one another begins again and again, those in it and those after it: what is left once each begun by none
    // that is left is taken out.
    fn endless(&self) -> &BTreeSet<NodeId> {
        self.rounds.get_or_init(|| {
            let begun_by = |id: &NodeId| self.elements.get(id).into_iter().flat_map(Timed::begun_by);
            let mut left: BTreeSet<NodeId> = self.elements.keys().copied().collect();
            let mut due: VecDeque<NodeId> = left.iter().copied().collect();
            while let Some(id) = due.pop_front() {
                if left.contains(&id) && !begun_by(&id).any(|base| left.contains(&base)) {
                    left.remove(&id);
                    due.extend(self.timed_by(id).map(|(id, _)| id));
                }
            }
            left
        })
    }
    // What next happens on `timeline`, up to `now`. Ends come before the begins of the same time, so that a begin has all the ends to
    // go by.
    fn due(&self, timeline: NodeId, now: Time) -> Option<(NodeId, (Time, Edge))> {
        let steps = self.on(timeline).filter_map(|(id, t)| self.step_of(t).map(|s| (id, s)));
        steps.filter(|(_, (time, _))| *time <= now).min_by_key(|&(_, (time, edge))| (time, edge == Edge::Begin))
    }
    // The elements on `timeline` that go round and round and are behind `now` are on from there.
    fn take_on(&mut self, timeline: NodeId, now: Time) {
        let Some((_, (from, _))) = self.due(timeline, now) else { return };
        let behind: Vec<NodeId> = self.on(timeline).filter(|&(id, t)| self.step_of(t).is_some_and(|(time, _)| time <= now) && self.endless().contains(&id)).map(|(id, _)| id).collect();
        for id in behind {
            if let Some(current) = self.elements.get_mut(&id).and_then(|t| t.current.as_mut()) {
                (current.begin, current.end) = (current.begin.plus(now.since(from)), current.end.plus(now.since(from)));
            }
        }
    }
    fn take_step(&mut self, id: NodeId, (time, edge): (Time, Edge), told: &mut Vec<(NodeId, Happening)>) {
        let serial = self.serial();
        let Some(timed) = self.elements.get_mut(&id) else { return };
        let Some(mut current) = timed.current else { return };
        match edge {
            Edge::Begin => {
                timed.state = State::Active;
                timed.iteration = 0;
                told.push((id, Happening::Begin));
            }
            Edge::End => {
                current.end = time.max(current.begin);
                if timed.past.len() == KEPT {
                    timed.past.remove(0);
                }
                timed.past.push(current);
                timed.ended_at = timed.spec.place(current.end.since(current.begin), false);
                timed.current = None;
                timed.state = State::Over;
                told.push((id, Happening::End));
                let next = self.elements.get(&id).and_then(|t| self.next_interval(t, Some(current), None, None));
                if let (Some((begin, end)), Some(timed)) = (next, self.elements.get_mut(&id)) {
                    timed.current = Some(Interval { serial, begin, end });
                    timed.state = State::Waiting;
                }
                self.tell(id);
            }
        }
    }
    // The first intervals of the elements on `timeline` that have none yet; those of one whose timeline is at `now`
    // already are played to there with nobody told but of the one under way.
    fn resolve(&mut self, timeline: NodeId, now: Option<Time>, told: &mut Vec<(NodeId, Happening)>) {
        let fresh: Vec<NodeId> = self.on(timeline).filter(|(_, t)| t.state == State::Fresh).map(|(id, _)| id).collect();
        for &id in &fresh {
            let serial = self.serial();
            let first = self.elements.get(&id).and_then(|t| self.next_interval(t, None, None, None));
            let Some(timed) = self.elements.get_mut(&id) else { continue };
            timed.current = first.map(|(begin, end)| Interval { serial, begin, end });
            timed.state = if first.is_some() { State::Waiting } else { State::Over };
            self.tell(id);
        }
        if let Some(now) = now {
            let mut quiet = Vec::new();
            for &id in &fresh {
                for _ in 0..STEPS {
                    let Some(step) = self.elements.get(&id).and_then(|t| self.step_of(t)).filter(|s| s.0 <= now) else { break };
                    self.take_step(id, step, &mut quiet);
                }
            }
            told.extend(fresh.into_iter().filter(|&id| self.is_active(id)).map(|id| (id, Happening::Begin)));
        }
    }
    // Everything that happens on `timeline` up to `now`, in order; `before` is the time it was at, none as it begins.
    pub(crate) fn advance(&mut self, timeline: NodeId, before: Option<Time>, now: Time) -> Vec<(NodeId, Happening)> {
        let mut told = Vec::new();
        self.resolve(timeline, before, &mut told);
        if let Some(before) = before {
            self.pass_iterations(timeline, before);
        }
        for gone in 0..STEPS {
            if gone == STEPS / 2 {
                self.take_on(timeline, now);
                self.pass_iterations(timeline, now);
            }
            let (step, repeat) = (self.due(timeline, now), self.next_repeat(timeline).filter(|&(time, _)| time <= now));
            match (step, repeat) {
                (step, Some((time, id))) if step.is_none_or(|(_, (begins_or_ends, _))| time < begins_or_ends) => self.repeat(id, time, &mut told),
                (Some((id, step)), _) => {
                    self.take_step(id, step, &mut told);
                    // (…begun in the past: nobody is told of what was gone through by then)
                    if let (Some(timed), Some(before)) = (self.elements.get_mut(&id), before) {
                        timed.pass_iterations(before);
                    }
                }
                _ => break,
            }
        }
        told
    }
    // An iteration but the first of `base` begins at `time`: each is told of, and gives those that wait for it an instance time.
    fn repeat(&mut self, base: NodeId, time: Time, told: &mut Vec<(NodeId, Happening)>) {
        let Some(timed) = self.elements.get_mut(&base) else { return };
        timed.iteration += 1;
        let iteration = timed.iteration;
        told.push((base, Happening::Repeat(iteration)));
        let mut made = Vec::new();
        for (id, timed) in self.timed_by(base) {
            for (edge, conditions) in [(Edge::Begin, &timed.spec.begin), (Edge::End, &timed.spec.end)] {
                made.extend(conditions.iter().filter_map(|c| match c {
                    Condition::Repeat { base: name, count, offset } if timed.base(name) == Some(base) && *count == iteration => Some((id, edge, time.plus(*offset))),
                    _ => None,
                }));
            }
        }
        for (id, edge, time) in made {
            self.hear(id, edge, time);
        }
    }
    fn pass_iterations(&mut self, timeline: NodeId, now: Time) {
        for id in self.active_on(timeline) {
            if let Some(timed) = self.elements.get_mut(&id) {
                timed.pass_iterations(now);
            }
        }
    }
    // `timeline` is seeked from `before` to `now`: what was gone through on the way is told of by what it changed.
    pub(crate) fn seek(&mut self, timeline: NodeId, before: Time, now: Time) -> Vec<(NodeId, Happening)> {
        let on: Vec<NodeId> = self.on(timeline).map(|(id, _)| id).collect();
        let active = |timing: &Timing, id: NodeId| timing.get(id).filter(|t| t.state == State::Active).and_then(|t| t.current).map(|c| c.begin);
        let was: Vec<Option<Time>> = on.iter().map(|&id| active(self, id)).collect();
        if now < before {
            for id in &on {
                if let Some(timed) = self.elements.get_mut(id) {
                    timed.starts_over(now);
                }
            }
        }
        self.resolve(timeline, None, &mut Vec::new());
        self.pass_over(timeline, now);
        let mut told: Vec<(NodeId, Happening)> = Vec::new();
        let is: Vec<Option<Time>> = on.iter().map(|&id| active(self, id)).collect();
        for (edge, what) in [(&was, Happening::End), (&is, Happening::Begin)] {
            let changed = on.iter().enumerate().filter(|&(i, _)| was[i] != is[i]);
            let mut these: Vec<(Time, NodeId)> = changed.filter_map(|(i, &id)| edge[i].map(|begin| (begin, id))).collect();
            these.sort();
            told.extend(these.into_iter().map(|(_, id)| (id, what)));
        }
        told
    }
    // The begins and ends up to `now`, and the iterations as they are there, with nobody told.
    fn pass_over(&mut self, timeline: NodeId, now: Time) {
        for gone in 0..STEPS {
            if gone == STEPS / 2 {
                self.take_on(timeline, now);
            }
            let Some((id, step)) = self.due(timeline, now) else { break };
            self.take_step(id, step, &mut Vec::new());
        }
        self.pass_iterations(timeline, now);
    }

    // When an iteration but the first next begins on `timeline`, and of which element.
    pub(crate) fn next_repeat(&self, timeline: NodeId) -> Option<(Time, NodeId)> {
        self.on(timeline).filter_map(|(id, t)| t.next_iteration().map(|time| (time, id))).min()
    }
    // The elements the begin or the end of `id` hangs on, through whatever is between them: itself, where they go round.
    pub(crate) fn led_by(&self, id: NodeId) -> BTreeSet<NodeId> {
        let (mut led_by, mut left) = (BTreeSet::new(), vec![id]);
        while let Some(at) = left.pop() {
            let bases = self.get(at).into_iter().flat_map(|t| &t.bases).map(|&(_, base)| base);
            left.extend(bases.filter(|&base| led_by.insert(base)));
        }
        led_by
    }

    pub(crate) fn is_active(&self, id: NodeId) -> bool {
        self.get(id).is_some_and(|t| t.state == State::Active)
    }
    // `getStartTime()`: the begin of the interval under way or to come.
    pub(crate) fn start_time(&self, id: NodeId) -> Option<Time> {
        self.get(id)?.current.map(|c| c.begin)
    }
    // What `id` shows at `now`, if anything.
    pub(crate) fn sample(&self, id: NodeId, now: Time) -> Option<Sample> {
        let timed = self.get(id)?;
        let begin = timed.played()?.begin;
        let active = now.since(begin);
        // (One that `min` keeps active past its last iteration is frozen, or not, for that time.)
        let runs = timed.state == State::Active && active < timed.spec.repeat_duration();
        if !runs && !timed.spec.freeze {
            return None;
        }
        let (iteration, progress) = if timed.state == State::Active { timed.spec.place(active, runs) } else { timed.ended_at };
        Some(Sample { begin, iteration, progress, runs: runs && timed.spec.dur.is_definite() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: NodeId = NodeId { idx: 0, generation: 0 };
    fn id(n: u32) -> NodeId {
        NodeId { idx: n, generation: 0 }
    }
    fn s(seconds: f64) -> Time {
        Time::from_ms(seconds * 1000.0)
    }
    // The elements `a`, `b`, … of the attributes given, `name=value` between `|`s.
    fn timing(elements: &[&str]) -> Timing {
        let mut timing = Timing::default();
        for (n, attrs) in elements.iter().enumerate() {
            let attrs: Vec<(&str, &str)> = attrs.split('|').filter_map(|a| a.split_once('=')).collect();
            let spec = Spec::parse(|name| attrs.iter().find(|a| a.0 == name).map(|a| a.1));
            let bases = spec.named_bases().map(|b| (b.to_string(), id(u32::from(b.as_bytes()[0] - b'a') + 1))).collect();
            timing.put(id(n as u32 + 1), spec, bases, SVG);
        }
        timing
    }
    fn letter(told: Vec<(NodeId, Happening)>) -> String {
        let one = |(id, what): (NodeId, Happening)| {
            let name = (b'a' + id.idx as u8 - 1) as char;
            match what {
                Happening::Begin => format!("{name}("),
                Happening::End => format!("{name})"),
                Happening::Repeat(n) => format!("{name}{n}"),
            }
        };
        told.into_iter().map(one).collect::<Vec<_>>().join(" ")
    }
    // Whether an element shows anything at each half second.
    fn shown(attrs: &str) -> String {
        let mut t = timing(&[attrs]);
        let mut before = None;
        let at = |n: i32| {
            let now = s(f64::from(n) / 2.0);
            t.advance(SVG, before.replace(now), now);
            if t.sample(id(1), now).is_some() { '1' } else { '0' }
        };
        (0..16).map(at).collect()
    }

    #[test]
    fn clock_values_are_the_grammars() {
        let ms = |v: &str| clock_value(v).map(Time::ms);
        for (value, expected) in [("2s", 2000.0), ("1.5", 1500.0), (".5s", 500.0), ("2min", 120_000.0), ("2h", 7_200_000.0), ("2ms", 2.0)] {
            assert_eq!(ms(value), Some(expected), "{value}");
        }
        assert_eq!((ms("01:02"), ms("00:01:02.5"), ms("100:00:00")), (Some(62_000.0), Some(62_500.0), Some(360_000_000.0)));
        for value in ["", "3.", "2 s", "2S", "2e1s", "1:02", "01:60", "01:99:01", "00:59:.9", "00:59:009", ":30:01", "01::01", "00:59:59.", "é:é1"] {
            assert_eq!(ms(value), None, "{value}");
        }
    }

    #[test]
    fn conditions_are_parsed_one_by_one() {
        assert_eq!(
            conditions("foo bar; 3s;+ 1s; -1s;1s 2s;indefinite;"),
            [Condition::Offset(s(3.0)), Condition::Offset(s(1.0)), Condition::Offset(s(-1.0)), Condition::Indefinite]
        );
        assert_eq!(
            conditions("a.end + 1s;a\\-b\\.c.begin;a-b.end"),
            [Condition::Sync { base: "a".into(), edge: Edge::End, offset: s(1.0) }, Condition::Sync { base: "a-b.c".into(), edge: Edge::Begin, offset: s(0.0) }]
        );
        assert_eq!(
            conditions("click-1s;a.repeat(2);a.focus;accessKey(a);wallclock(2020-01-01);repeat(1);a . end"),
            [
                Condition::Event { base: None, name: "click".into(), offset: s(-1.0) },
                Condition::Repeat { base: "a".into(), count: 2, offset: s(0.0) },
                Condition::Event { base: Some("a".into()), name: "focus".into(), offset: s(0.0) }
            ]
        );
    }

    // (Each as measured in Firefox 162, and in Chrome 159 but where said.)
    #[test]
    fn active_durations() {
        for (attrs, expected) in [
            ("dur=2s|repeatCount=2", "1111111100000000"),
            ("dur=2s|repeatCount=0", "1111000000000000"),
            ("dur=2s|repeatCount=1.5", "1111110000000000"),
            ("dur=2s|repeatDur=3s", "1111110000000000"),
            ("dur=2s|repeatCount=indefinite", "1111111111111111"),
            ("dur=2s|max=1s", "1100000000000000"),
            ("dur=2s|min=4s", "1111000000000000"),
            ("dur=2s|min=4s|max=3s", "1111000000000000"),
            ("dur=2s|max=0s", "1111000000000000"),
            // (Chrome's shows on.)
            ("repeatDur=3s", "1111110000000000"),
            ("repeatCount=3", "1111111111111111"),
            ("dur=2s|end=1s", "1100000000000000"),
            ("dur=2s|begin=3s|end=1s", "0000000000000000"),
            ("dur=2s|begin=0s;1s", "1111110000000000"),
            ("dur=2s|begin=0s;1s|restart=never", "1111000000000000"),
            ("dur=2s|begin=0s;1s;4s|restart=whenNotActive", "1111000011110000"),
            ("dur=2s|begin=0s;1s;4s|restart=foo", "1111110011110000"),
            ("dur=2s|end=foo", "1111000000000000"),
            ("dur=2s|end=click", "1111000000000000"),
            ("dur=2s|repeatCount=indefinite|end=3s;click", "1111110000000000"),
            ("begin=-1s|dur=2s", "1100000000000000"),
            ("begin=-3s|dur=2s|fill=freeze", "0000000000000000"),
            ("begin=-3s;2s|dur=2s|fill=freeze", "0000111111111111"),
            ("dur=1s|begin=0s;1s|end=1s", "1100000000000000"),
            ("begin=0s;3s|dur=2s|end=0s", "0000000000000000"),
            // (Chrome's shows nothing.)
            ("begin=0s|end=0s|dur=2s|fill=freeze", "1111111111111111"),
            ("begin=indefinite|dur=2s", "0000000000000000"),
        ] {
            assert_eq!(shown(attrs), expected, "{attrs}");
        }
    }

    #[test]
    fn a_syncbase_moves_what_hangs_on_it() {
        let mut t = timing(&["begin=1s|dur=2s", "begin=a.end|dur=1s", "begin=b.end+1s;a.begin|dur=1s"]);
        assert_eq!(letter(t.advance(SVG, None, s(10.0))), "a( c( c) a) b( b) c( c)");
        let mut t = timing(&["begin=1s|dur=2s", "begin=a.end|dur=1s"]);
        t.advance(SVG, None, s(2.0));
        assert_eq!(t.start_time(id(2)), Some(s(3.0)));
        t.add_instance(id(1), Edge::End, s(2.0));
        assert_eq!(t.start_time(id(2)), Some(s(2.0)));
        assert_eq!(letter(t.advance(SVG, Some(s(2.0)), s(2.0))), "a) b(");
        // An interval under way keeps the begin it had of a base that is gone.
        t.remove(id(1));
        assert_eq!(letter(t.advance(SVG, Some(s(2.0)), s(3.0))), "b)");
    }

    #[test]
    fn a_cycle_of_syncbases_goes_round() {
        let mut t = timing(&["begin=0s;b.end|dur=1s", "begin=a.end|dur=1s"]);
        assert_eq!(letter(t.advance(SVG, None, s(3.5))), "a( a) b( b) a( a) b(");
        // …and one with no time to go round in does no more than it may.
        let mut t = timing(&["begin=0s;b.end|dur=0.001ms", "begin=a.end|dur=0.001ms"]);
        t.advance(SVG, None, s(1e9));
        let mut t = timing(&["begin=a.begin;0s|dur=1s", "begin=b.end;1s|dur=1s"]);
        assert_eq!(letter(t.advance(SVG, None, s(3.5))), "a( a) b( b) b( b) b(");
    }

    #[test]
    fn repeats_are_told_of_and_give_a_time() {
        let mut t = timing(&["dur=1s|repeatCount=5", "begin=a.repeat(2)|dur=1s"]);
        assert_eq!(letter(t.advance(SVG, None, s(0.5))), "a(");
        assert_eq!(letter(t.advance(SVG, Some(s(0.5)), s(2.25))), "a1 a2 b(");
        assert_eq!(t.start_time(id(2)), Some(s(2.0)));
        assert_eq!(letter(t.advance(SVG, Some(s(2.25)), s(9.0))), "b) a3 a4 a)");
    }

    #[test]
    fn a_seek_tells_of_what_it_changed() {
        let mut t = timing(&["begin=1s|dur=2s", "begin=a.end|dur=2s"]);
        t.advance(SVG, None, s(0.0));
        assert_eq!(letter(t.seek(SVG, s(0.0), s(2.0))), "a(");
        assert_eq!(letter(t.seek(SVG, s(2.0), s(2.5))), "");
        assert_eq!(letter(t.seek(SVG, s(2.5), s(4.0))), "a) b(");
        assert_eq!(letter(t.seek(SVG, s(4.0), s(1.5))), "b) a(");
        assert_eq!(letter(t.seek(SVG, s(1.5), s(9.0))), "a)");
        assert_eq!(letter(t.seek(SVG, s(9.0), s(0.0))), "");
        // What came from without stays for as long as the time is in the interval it began.
        let mut t = timing(&["begin=indefinite|dur=2s"]);
        t.advance(SVG, None, s(2.0));
        t.add_instance(id(1), Edge::Begin, s(2.0));
        t.advance(SVG, Some(s(2.0)), s(3.0));
        t.seek(SVG, s(3.0), s(2.5));
        assert_eq!(t.start_time(id(1)), Some(s(2.0)));
        t.seek(SVG, s(2.5), s(0.0));
        assert_eq!(t.start_time(id(1)), None);
    }

    #[test]
    fn what_goes_round_too_fast_to_follow_is_taken_on() {
        let mut t = timing(&["begin=0s;b.end|dur=1ms", "begin=a.end|dur=1ms", "begin=40s"]);
        t.advance(SVG, None, s(0.0));
        t.seek(SVG, s(0.0), s(36000.0));
        assert!(t.start_time(id(1)).or(t.start_time(id(2))).is_some_and(|time| time > s(35999.0)));
        assert_eq!(t.start_time(id(3)), Some(s(40.0)));
    }

    #[test]
    fn a_long_chain_of_syncbases_is_followed_whichever_way_it_goes() {
        let specs: Vec<String> = (0..26).map(|i| if i == 25 { "begin=0s".to_owned() } else { format!("begin={}.begin", char::from(b'b' + i)) }).collect();
        let mut t = timing(&specs.iter().map(String::as_str).collect::<Vec<_>>());
        t.advance(SVG, None, s(0.0));
        assert!((1..=26).all(|i| t.is_active(id(i))));
    }

    #[test]
    fn one_that_comes_late_is_where_it_would_be() {
        let mut t = timing(&["dur=1s"]);
        t.advance(SVG, None, s(5.0));
        t.put(id(2), Spec::parse(|n| (n == "dur").then_some("6s")), Vec::new(), SVG);
        t.put(id(3), Spec::parse(|n| (n == "dur").then_some("2s")), Vec::new(), SVG);
        assert_eq!(letter(t.advance(SVG, Some(s(5.0)), s(5.0))), "b(");
        assert_eq!(t.sample(id(2), s(5.0)).map(|s| s.begin), Some(Time::ZERO));
    }

    #[test]
    fn events_are_heard_as_the_element_may_restart() {
        let mut t = timing(&["begin=click|end=click|dur=9s|restart=whenNotActive"]);
        t.advance(SVG, None, s(1.0));
        t.hear(id(1), Edge::End, s(1.0));
        t.hear(id(1), Edge::Begin, s(1.0));
        assert_eq!(letter(t.advance(SVG, Some(s(1.0)), s(1.0))), "a(");
        t.hear(id(1), Edge::Begin, s(2.0));
        t.hear(id(1), Edge::End, s(2.0));
        assert_eq!(letter(t.advance(SVG, Some(s(1.0)), s(5.0))), "a)");
    }

    #[test]
    fn a_frozen_one_ends_on_its_last_value() {
        let mut t = timing(&["dur=2s|repeatCount=2|fill=freeze", "dur=2s|repeatCount=1.5|fill=freeze"]);
        t.advance(SVG, None, s(9.0));
        assert_eq!(t.sample(id(1), s(9.0)), Some(Sample { begin: s(0.0), iteration: 1, progress: 1.0, runs: false }));
        assert_eq!(t.sample(id(2), s(9.0)), Some(Sample { begin: s(0.0), iteration: 1, progress: 0.5, runs: false }));
        t.seek(SVG, s(9.0), s(2.0));
        assert_eq!(t.sample(id(1), s(2.0)), Some(Sample { begin: s(0.0), iteration: 1, progress: 0.0, runs: true }));
    }
}

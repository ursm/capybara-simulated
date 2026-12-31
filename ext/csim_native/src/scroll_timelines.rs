// Scroll-driven animations' timelines (scroll-animations-1): a SCROLL PROGRESS timeline, whose time is how far a scroll
// container is scrolled, and a VIEW PROGRESS one, whose time is how far a box is on its way through its scrollport — in
// percent, 0 to 100 for the whole of it.
//
// A timeline has a time of its own only as a rendering update takes it (`update`): "timelines … update their current time
// once" as it updates its animations, and one made since — by the style the update itself made — once more when the page
// is laid out, "stale timelines" (§5.1). Between two updates it stays as it was however the page is scrolled and laid out:
// what a script reads after a scroll is the last frame's. So a page that stands still asks for no frame: the timelines are
// looked at where the page scrolled, or its layout moved (observations.rs `TIMELINES`).

use style::values::computed::{Length, ViewTimelineInset};
use style::values::generics::length::GenericLengthPercentageOrAuto;
use style::values::specified::animation::ScrollAxis;

use crate::animations::{Animations, Target};
use crate::dom::{dom, NodeId, RealmArena, RealmState};
use crate::geometry;
use crate::observations::TIMELINES;
use crate::style::target_box as box_of;
use crate::walk::Side;

pub(crate) type TimelineId = u32;

// What an animation's time comes of (web-animations-1 §4.3).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Timeline {
    // A document timeline, by its origin time: its own is the document's less it.
    Document(f64),
    // A progress timeline of the document's.
    Progress(TimelineId),
}

// Which scroll container a scroll progress timeline is of (§2.2 `<scroller>`).
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Scroller {
    // The nearest one around a box that scrolls in the axis.
    Nearest(Target),
    // The document's viewport.
    Root,
    // An element's own box, None for one that has none (a pseudo-element's, which no page can scroll).
    Itself(Option<NodeId>),
}

// What a progress timeline follows.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Follows {
    Scroll { scroller: Scroller, axis: ScrollAxis },
    View { subject: Target, axis: ScrollAxis, inset: ViewTimelineInset },
}

// Where the last look at it found a timeline that was active: in pixels from the scroll origin on.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Place {
    offset: f64,
    // The offsets its time is 0% and 100% at, and the endmost there is.
    range: [f64; 2],
    endmost: f64,
}
impl Place {
    fn progress(&self) -> Option<f64> {
        let [start, end] = self.range;
        (end > start).then(|| (self.offset - start) / (end - start) * 100.0)
    }
    fn extent(&self) -> ([f64; 2], f64) {
        (self.range, self.endmost)
    }
}

#[derive(Clone, Debug)]
struct ProgressTimeline {
    follows: Follows,
    place: Option<Place>,
    // Whether a rendering update has looked at it yet.
    seen: bool,
}

// A document's progress timelines.
#[derive(Default, Debug)]
pub(crate) struct ProgressTimelines {
    timelines: rustc_hash::FxHashMap<TimelineId, ProgressTimeline>,
    last: TimelineId,
}
impl ProgressTimelines {
    pub(crate) fn is_empty(&self) -> bool {
        self.timelines.is_empty()
    }
    pub(crate) fn add(&mut self, follows: Follows) -> TimelineId {
        self.last += 1;
        self.timelines.insert(self.last, ProgressTimeline { follows, place: None, seen: false });
        self.last
    }
    // Timeline `id`'s time in percent: None for an inactive one.
    pub(crate) fn time(&self, id: TimelineId) -> Option<f64> {
        self.timelines.get(&id)?.place?.progress()
    }
    pub(crate) fn follows(&self, id: TimelineId) -> Option<&Follows> {
        self.timelines.get(&id).map(|t| &t.follows)
    }
    // Whether a rendering update is owed to look at one for the first time.
    pub(crate) fn unseen(&self) -> bool {
        self.timelines.values().any(|t| !t.seen)
    }
    // Whether `id`'s time is the least or the most there is of it (web-animations-2 "at timeline boundary": its minimum and
    // its maximum are the ends of the scroll range).
    pub(crate) fn at_boundary(&self, id: TimelineId) -> bool {
        self.timelines.get(&id).and_then(|t| t.place).is_some_and(|p| p.offset <= 0.0 || p.offset >= p.endmost)
    }
    // …those no animation of `used` is on gone.
    fn retain_used(&mut self, used: impl Fn(TimelineId) -> bool) {
        self.timelines.retain(|&id, _| used(id));
    }
    // Every timeline — or, `stale`, those alone no update has looked at, or whose range another layout moved — placed where the
    // page has it now: those whose time is another for it, and whether one was left where it was.
    fn look(&mut self, arena: &RealmArena, stale: bool) -> (Vec<TimelineId>, bool) {
        let (mut moved, mut left) = (Vec::new(), false);
        for (&id, timeline) in &mut self.timelines {
            let place = place_of(arena, &timeline.follows);
            if timeline.seen && timeline.place == place {
                continue;
            }
            if stale && timeline.seen && timeline.place.map(|p| p.extent()) == place.map(|p| p.extent()) {
                left = true;
                continue;
            }
            timeline.place = place;
            timeline.seen = true;
            moved.push(id);
        }
        moved.sort_unstable();
        (moved, left)
    }
}

// The physical axis of `axis` in its scroll container's own terms: 0 across the page, 1 down it.
fn physical(arena: &RealmArena, scroller: NodeId, axis: ScrollAxis) -> Option<usize> {
    let logical = match axis {
        ScrollAxis::X => return Some(0),
        ScrollAxis::Y => return Some(1),
        ScrollAxis::Block => 0,
        ScrollAxis::Inline => 2,
    };
    let style = if arena.layout_root == Some(scroller) { crate::walk::principal_style(arena, scroller) } else { geometry::box_style(arena, scroller) }?;
    Some(usize::from(matches!(crate::walk::flow_sides(&style)[logical], Side::Top | Side::Bottom)))
}

// The scroll container nearest around box `id` that scrolls along `axis`, up the boxes whose scrolling carries it: the
// viewport's, the root's box, where no other does.
fn nearest(arena: &RealmArena, id: NodeId, axis: ScrollAxis) -> Option<NodeId> {
    let scrolls = |p: NodeId| {
        physical(arena, p, axis).zip(geometry::box_style(arena, p)).is_some_and(|(axis, style)| {
            let b = style.get_box();
            [b.overflow_x, b.overflow_y][axis].is_scrollable()
        })
    };
    let around = std::iter::successors(geometry::scroller_around(arena, id), |&p| geometry::scroller_around(arena, p));
    around.take_while(|&p| Some(p) != arena.layout_root).find(|&p| scrolls(p)).or(arena.layout_root)
}

impl Follows {
    // The scroll container it is of as the page is laid out: the root for the viewport.
    fn source(&self, arena: &RealmArena) -> Option<NodeId> {
        match self {
            Follows::Scroll { scroller: Scroller::Root, .. } => arena.layout_root,
            &Follows::Scroll { scroller: Scroller::Itself(id), .. } => id,
            Follows::Scroll { scroller: Scroller::Nearest(of), axis } => nearest(arena, box_of(arena, of)?, *axis),
            Follows::View { subject, axis, .. } => nearest(arena, box_of(arena, subject)?, *axis),
        }
    }
}

// Where the page has the timeline that follows `follows`: None for an inactive one — its container has no box, or does not
// scroll along the axis (§2.4, §3.3).
fn place_of(arena: &RealmArena, follows: &Follows) -> Option<Place> {
    let source = follows.source(arena).filter(|&id| geometry::has_offset(arena, id))?;
    let (Follows::Scroll { axis, .. } | Follows::View { axis, .. }) = *follows;
    let axis = physical(arena, source, axis)?;
    let [min, max] = geometry::scroll_range(arena, source)?[axis];
    if max <= min {
        return None;
    }
    // (…from the scroll origin on: from the right in a right-to-left scroller, from the bottom in one of a `column-reverse`
    // flex container — §2.2 "Progress is in reference to the scroll origin, which can flip depending on writing mode, even when
    // x or y is specified")
    let reversed = min < 0.0;
    let at = arena.get(source)?.scroll[axis];
    let offset = if reversed { max - at } else { at - min };
    let range = match follows {
        Follows::Scroll { .. } => [0.0, max - min],
        Follows::View { subject, inset, .. } => View::of(arena, box_of(arena, subject)?, source, axis, reversed, [min, max], inset)?.cover(),
    };
    Some(Place { offset, range, endmost: max - min })
}

// A box on its way through the scrollport of its scroll container along one axis: the offsets, in pixels from the scroll
// origin on, that put an edge of it on one of its view progress visibility range (§3.1) — the first and the last that do,
// for a sticky box that stays there a while.
struct View {
    start_at_end: [f64; 2],
    end_at_start: [f64; 2],
}
impl View {
    fn of(arena: &RealmArena, subject: NodeId, source: NodeId, axis: usize, reversed: bool, [min, max]: [f64; 2], inset: &ViewTimelineInset) -> Option<View> {
        let (rect, port) = (geometry::subject_box(arena, subject)?, geometry::port_laid_out(arena, source)?);
        let (from, size, port_from, port_size) = (rect[axis], rect[axis + 2], port[axis], port[axis + 2]);
        // (…how far from the scrollport's start it begins, with nothing scrolled)
        let at = if reversed { port_from + port_size - from - size + max } else { from - port_from - min };
        // (…an `auto` one the scroll container's `scroll-padding`, §3.4.3)
        let padding = crate::scroll_into_view::scroll_padding(arena, source, [port[2], port[3]]);
        let [near, far] = if axis == 0 { [padding[3], padding[1]] } else { [padding[0], padding[2]] };
        let auto = if reversed { [far, near] } else { [near, far] };
        let [start, end] = [(&inset.start, auto[0]), (&inset.end, auto[1])].map(|(inset, auto)| match inset {
            GenericLengthPercentageOrAuto::LengthPercentage(lp) => f64::from(lp.resolve(Length::new(port_size as f32)).px()),
            GenericLengthPercentageOrAuto::Auto => auto,
        });
        let sticky = geometry::sticky_boxes(arena, subject, source);
        // Its start is `start_from` past where it began, and an offset of as much puts it there — but for how far it has stuck
        // at that offset, which only grows with it, and by no more: the offsets are those on either side of where it comes there.
        let meets = |start_from: f64| {
            if sticky.is_empty() {
                return [start_from; 2];
            }
            let stuck = |offset: f64| {
                let by = geometry::stuck_at(arena, &sticky, source, axis, if reversed { max - offset } else { min + offset });
                offset - if reversed { -by } else { by }
            };
            let reach = max - min + 2.0 * (port_size + size) + 1.0;
            let within = |mut below: f64, mut above: f64, past: &dyn Fn(f64) -> bool| {
                while above - below > 1e-7 {
                    let middle = (below + above) / 2.0;
                    if past(middle) { above = middle } else { below = middle }
                }
                // (…at a whole layout unit where it is within reach of one, as what sticks a box is)
                let units = (above * 64.0).round() / 64.0;
                if (units - above).abs() < 1e-6 { units } else { above }
            };
            let (least, most) = (start_from - reach, start_from + reach);
            [within(least, most, &|o| stuck(o) >= start_from - 1e-9), within(least, most, &|o| stuck(o) > start_from + 1e-9)]
        };
        Some(View { start_at_end: meets(at - port_size + end), end_at_start: meets(at + size - start) })
    }
    // The offsets its `cover` range is from and to: "the latest position at which the start border edge … coincides with the end
    // edge", and "the earliest position at which the end border edge … coincides with the start edge".
    fn cover(&self) -> [f64; 2] {
        [self.start_at_end[1], self.end_at_start[0]]
    }
}

// The progress timelines of realm `cid`'s document at a rendering update's "update animations and send events" — or, `stale`,
// after its style and layout: those the update's own style made, and those whose range it moved (§5.1) — each at the time the
// page as it is now has it, and what is on it with it.
pub(crate) fn update(scope: &mut v8::PinScope<'_, '_>, cid: i32, stale: bool) {
    if !in_use(scope, cid) {
        return;
    }
    let d = dom(scope);
    if let (Some(engine), Some(st)) = (d.styles.get_mut(&cid), d.arena.realm_state(cid)) {
        engine.web_animations.drop_unused_timelines();
        note(&engine.web_animations, st);
    }
    let unseen = dom(scope).styles.get(&cid).is_some_and(|engine| engine.web_animations.progress.unseen());
    let moved = crate::observations::due(scope, cid, TIMELINES, |st| &mut st.timelines_looked);
    if !unseen && !moved || crate::walk_ops::lay_out_realm(scope, cid).is_err() {
        return;
    }
    let d = dom(scope);
    let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return };
    let (moved, left) = engine.web_animations.progress.look(arena, stale);
    if !moved.is_empty() {
        engine.web_animations_op(|animations| animations.progress_moved(&moved));
    }
    // (…one scrolled since the update began the next one's to look at)
    if left {
        crate::observations::owe(scope, cid, TIMELINES);
    }
}
pub(crate) fn in_use(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    dom(scope).styles.get(&cid).is_some_and(|engine| !engine.web_animations.progress.is_empty())
}

// Whether the document has any is told the realm as that changes: what may move them is to ask for the update that looks.
pub(crate) fn note(animations: &Animations, st: &RealmState) {
    let any = !animations.progress.is_empty();
    if st.follows_scrolls.replace(any) != any {
        st.note_observers();
        st.owe_observations(TIMELINES);
    }
}

// __dom.updateTimelines(): …as the resize observers' callbacks left the page.
fn update_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    update(scope, cid, true);
}
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "updateTimelines", update_op);
}

impl Animations {
    // The progress timelines no animation is on any more gone.
    pub(crate) fn drop_unused_timelines(&mut self) {
        if self.progress.is_empty() {
            return;
        }
        let used: rustc_hash::FxHashSet<TimelineId> = self
            .animations
            .values()
            .filter_map(|a| if let Some(Timeline::Progress(id)) = a.timeline { Some(id) } else { None })
            .collect();
        self.progress.retain_used(|id| used.contains(&id));
    }
}

// Scroll-driven animations' timelines (scroll-animations-1): a SCROLL PROGRESS timeline, whose time is how far a scroll
// container is scrolled, and a VIEW PROGRESS one, whose time is how far a box is on its way through its scrollport — in
// percent, 0 to 100 for the whole of it.
//
// A timeline has a time of its own only as a rendering update takes it (`update`): "timelines … update their current time
// once" as it updates its animations, and one made since — by the style the update itself made — once more when the page
// is laid out, "stale timelines" (§5.1). Between two updates it stays as it was however the page is scrolled and laid out:
// what a script reads after a scroll is the last frame's. So a page that stands still asks for no frame: the timelines are
// looked at where the page scrolled, or its layout moved (observations.rs `TIMELINES`).

use std::cell::{Cell, RefCell};

use cssparser::{Parser, ParserInput, Token};
use rustc_hash::{FxHashMap, FxHashSet};
use style::parser::{Parse, ParserContext};
use style::properties::{style_structs, ComputedValues};
use style::selector_parser::PseudoElement;
use style::servo_arc::Arc;
use style::stylesheets::CssRuleType;
use style::values::computed::animation::{AnimationRangeEnd, AnimationRangeStart};
use style::values::computed::{Context, Length, LengthPercentage, ToComputedValue, ViewTimelineInset};
use style::values::generics::animation::AnimationRangeValue;
use style::values::generics::length::GenericLengthPercentageOrAuto;
use style::values::specified::animation::{ScrollAxis, TimelineIdent, TimelineName, TimelineRangeName};
use style_traits::ParseError;

use crate::animations::{Animations, Target};
use crate::content_visibility::Contents;
use crate::dom::{dom, NodeId, RealmArena, RealmState};
use crate::geometry;
use crate::observations::TIMELINES;
use crate::style::{target_box as box_of, StyleEngine};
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
    // The box of an element or a pseudo-element, None for a timeline a script made of no element.
    Itself(Option<Target>),
}

// What a progress timeline follows.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Follows {
    Scroll { scroller: Scroller, axis: ScrollAxis },
    View { subject: Target, axis: ScrollAxis, inset: ViewTimelineInset },
}

// What of its timeline an animation runs along, its animation attachment range (§4.1): `animation-range-start` and `-end`, or
// a script's.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct AttachmentRange {
    pub(crate) start: RangeEdge,
    pub(crate) end: RangeEdge,
}
pub(crate) type RangeEdge = AnimationRangeValue<LengthPercentage>;
impl Default for AttachmentRange {
    fn default() -> Self {
        AttachmentRange { start: AnimationRangeStart::normal().0, end: AnimationRangeEnd::normal().0 }
    }
}

// Which timeline a name is of: the element or the pseudo-element that defines it, as a scroll or as a view progress timeline,
// and the name.
pub(crate) type Defined = (Target, bool, TimelineIdent);

// Where the last look at it found a timeline that was active: in pixels from the scroll origin on.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Place {
    offset: f64,
    // The offsets its time is 0% and 100% at, and the endmost there is.
    range: [f64; 2],
    endmost: f64,
    // …and those of its named ranges, a view progress timeline's.
    view: Option<View>,
}
impl Place {
    fn progress(&self) -> Option<f64> {
        let [start, end] = self.range;
        (end > start).then(|| (self.offset - start) / (end - start) * 100.0)
    }
    // Whether `other` is the same — to a thousandth of a pixel, which the layouts of a page whose animations lay it out, and
    // with those what its scroll anchoring scrolls it by, come to differ by no more than.
    fn same(&self, other: &Place) -> bool {
        near(&[self.offset], &[other.offset]) && self.same_extent(other)
    }
    // …but for how far it is scrolled.
    fn same_extent(&self, other: &Place) -> bool {
        let views = match (&self.view, &other.view) {
            (Some(a), Some(b)) => a.edges().iter().zip(&b.edges()).all(|(a, b)| near(a, b)),
            (a, b) => a.is_none() && b.is_none(),
        };
        views && near(&self.range, &other.range) && near(&[self.endmost], &[other.endmost])
    }
    // The time at `offset`, in percent.
    fn percent(&self, offset: f64) -> f64 {
        (offset - self.range[0]) / (self.range[1] - self.range[0]) * 100.0
    }
    // The offsets the timeline range `name` is from and to (§3.1); None for one of a view progress timeline's that this is not.
    fn named(&self, name: TimelineRangeName) -> Option<[f64; 2]> {
        let view = self.view.as_ref()?;
        let (cover, contain) = (view.cover(), view.contain());
        Some(match name {
            TimelineRangeName::Normal | TimelineRangeName::None | TimelineRangeName::Cover => cover,
            TimelineRangeName::Contain => contain,
            TimelineRangeName::Entry => [cover[0], contain[0]],
            TimelineRangeName::Exit => [contain[1], cover[1]],
            TimelineRangeName::EntryCrossing => [view.start_at_end[1], view.end_at_end[0]],
            TimelineRangeName::ExitCrossing => [view.start_at_start[1], view.end_at_start[0]],
            TimelineRangeName::Scroll => [0.0, self.endmost],
        })
    }
    // Where an edge of an attachment range is, in percent, `normal` for that — of the whole of a scroll progress timeline, the
    // name of a range of a view's aside (Chrome and Firefox).
    fn edge(&self, edge: &RangeEdge, normal: f64) -> f64 {
        let [from, to] = match edge.name {
            TimelineRangeName::Normal => return normal,
            TimelineRangeName::None => self.range,
            name => self.named(name).unwrap_or(self.range),
        };
        self.percent(from + f64::from(edge.lp.resolve(Length::new((to - from) as f32)).px()))
    }
    fn attachment(&self, range: &AttachmentRange) -> [f64; 2] {
        [self.edge(&range.start, 0.0), self.edge(&range.end, 100.0)]
    }
    // Which share of the attachment range `range` the point `share` of the timeline range `name` is at: none on a timeline
    // without that, not a number where the attachment range has no length.
    fn share(&self, range: &AttachmentRange, name: TimelineRangeName, share: f64) -> Option<f64> {
        let ([from, to], [start, end]) = (self.named(name)?, self.attachment(range));
        Some(if end > start { (self.percent(from + share * (to - from)) - start) / (end - start) } else { f64::NAN })
    }
}

#[derive(Clone, Debug)]
struct ProgressTimeline {
    follows: Follows,
    place: Option<Place>,
    // …and the last of them there was.
    last_place: Option<Place>,
    // Whether a rendering update has looked at it yet.
    seen: bool,
    // …and whether the last one has found it stale: once an update, however its own animations go on to lay the page out.
    refreshed: bool,
    // Where the start of the last update moved it, and how many in a row have found it stale after moving it there: its own
    // animations lay the page out by turns in two ways, and it stays as the second of them left it.
    turns: Option<(Place, u32)>,
    // The realm of the timeline it is a copy of, and as which it stays as it was once that realm's document is gone.
    copy_of: Option<i32>,
    // Whether a script holds it: a `ScrollTimeline` or a `ViewTimeline` (scroll-timelines.js).
    handled: bool,
}

// A document's progress timelines.
#[derive(Default, Debug)]
pub(crate) struct ProgressTimelines {
    timelines: FxHashMap<TimelineId, ProgressTimeline>,
    named: Vec<(Defined, TimelineId)>,
    last: TimelineId,
}
impl ProgressTimelines {
    pub(crate) fn is_empty(&self) -> bool {
        self.timelines.is_empty()
    }
    pub(crate) fn add(&mut self, follows: Follows) -> TimelineId {
        self.last += 1;
        self.timelines.insert(self.last, ProgressTimeline { follows, place: None, last_place: None, seen: false, refreshed: false, turns: None, copy_of: None, handled: false });
        self.last
    }
    // The timeline `defined`, one whatever is on it, following `follows` from now on.
    pub(crate) fn named(&mut self, defined: Defined, follows: Follows) -> TimelineId {
        let Some(id) = self.named.iter().find(|(d, _)| *d == defined).map(|&(_, id)| id) else {
            let id = self.add(follows);
            self.named.push((defined, id));
            return id;
        };
        if let Some(timeline) = self.timelines.get_mut(&id).filter(|t| t.follows != follows) {
            timeline.follows = follows;
            timeline.seen = false;
        }
        id
    }
    // Timeline `id`'s time in percent: None for an inactive one.
    pub(crate) fn time(&self, id: TimelineId) -> Option<f64> {
        self.timelines.get(&id)?.place?.progress()
    }
    // …what of it an animation of the attachment range `range` runs along, in percent: as the timeline was last, of an inactive
    // one.
    pub(crate) fn attachment(&self, id: TimelineId, range: &AttachmentRange) -> Option<[f64; 2]> {
        let timeline = self.timelines.get(&id)?;
        let place = [timeline.place, timeline.last_place].into_iter().flatten().find(|place| place.progress().is_some())?;
        Some(place.attachment(range))
    }
    // …and the share of that a keyframe at `share` of the timeline range `name` is at (`Place::share`): as the timeline is, or,
    // of an inactive one, `was` last.
    pub(crate) fn share(&self, id: TimelineId, range: &AttachmentRange, name: TimelineRangeName, share: f64, was: bool) -> Option<f64> {
        let timeline = self.timelines.get(&id)?;
        timeline.place.or(timeline.last_place.filter(|_| was))?.share(range, name, share)
    }
    // Whether timeline `id`'s scroll container is at an end of its scroll range.
    pub(crate) fn at_scroll_end(&self, id: TimelineId) -> bool {
        self.timelines.get(&id).and_then(|t| t.place).is_some_and(|p| p.offset <= 0.0 || p.offset >= p.endmost)
    }
    pub(crate) fn follows(&self, id: TimelineId) -> Option<&Follows> {
        self.timelines.get(&id).map(|t| &t.follows)
    }
    // Whether a rendering update is owed to look at one for the first time.
    pub(crate) fn unseen(&self) -> bool {
        self.timelines.values().any(|t| !t.seen)
    }
    // …timeline `id` alone, one a script has just made: its first look the next update's still to follow what moves by then.
    fn look_at(&mut self, arena: &mut RealmArena, home: i32, id: TimelineId) {
        if let Some(timeline) = self.timelines.get_mut(&id) {
            timeline.place = timeline.follows.place(arena, home);
        }
    }
    // …those no animation of `used` is on, and no script holds, gone.
    fn retain_used(&mut self, used: impl Fn(TimelineId) -> bool) {
        self.timelines.retain(|&id, t| t.handled || used(id));
        self.named.retain(|(_, id)| self.timelines.contains_key(id));
    }
    // A script holds timeline `id`, or lets go of it.
    pub(crate) fn handle(&mut self, id: TimelineId, handled: bool) {
        if let Some(timeline) = self.timelines.get_mut(&id) {
            timeline.handled = handled;
        }
    }
    // The realms of the nodes its timelines follow, but for `home`, their document's.
    fn foreign_realms(&self, arena: &RealmArena, home: i32) -> Vec<i32> {
        let mut realms: Vec<i32> = self.timelines.values().filter_map(|t| t.follows.realm(arena)).filter(|&realm| realm != home).collect();
        realms.sort_unstable();
        realms.dedup();
        realms
    }
    // The nodes those follow.
    fn followed(&self) -> Vec<NodeId> {
        self.timelines.values().filter_map(|t| t.follows.node()).collect()
    }
    // Every timeline of realm `home`'s document — or, `stale`, those alone no update has looked at, or whose range another
    // layout moved — placed where the page has it now: those whose time is another for it, and whether one was left where it was.
    fn look(&mut self, arena: &mut RealmArena, home: i32, stale: bool) -> (Vec<TimelineId>, bool) {
        let (mut moved, mut left) = (Vec::new(), false);
        for (&id, timeline) in &mut self.timelines {
            if timeline.copy_of.is_some_and(|realm| arena.context_gone(realm)) {
                timeline.seen = true;
                continue;
            }
            let place = timeline.follows.place(arena, home);
            timeline.refreshed &= stale;
            let stays = |was: Option<Place>| was.zip(place).map_or_else(|| was.is_none() && place.is_none(), |(was, is)| was.same(&is));
            let turning = timeline.turns.filter(|&(turn, _)| stays(Some(turn)));
            if timeline.seen && (stays(timeline.place) || turning.is_some_and(|(_, times)| times >= TURNS)) {
                continue;
            }
            if !stale {
                timeline.turns = turning.or(place.map(|place| (place, 0)));
            } else if timeline.seen {
                if timeline.refreshed || timeline.place.zip(place).is_some_and(|(was, is)| was.same_extent(&is)) {
                    left = true;
                    continue;
                }
                timeline.refreshed = true;
                if let Some((turn, times)) = &mut timeline.turns {
                    *times = if timeline.place.is_some_and(|was| was.same(turn)) { *times + 1 } else { 0 };
                }
            }
            timeline.place = place;
            timeline.last_place = place.or(timeline.last_place);
            timeline.seen = true;
            moved.push(id);
        }
        moved.sort_unstable();
        (moved, left)
    }
}

fn near(a: &[f64], b: &[f64]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
}

// The updates in a row that show a timeline to go back and forth between two places, for good.
const TURNS: u32 = 3;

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
            Follows::Scroll { scroller: Scroller::Itself(of), .. } => box_of(arena, of.as_ref()?),
            Follows::Scroll { scroller: Scroller::Nearest(inner), axis } | Follows::View { subject: inner, axis, .. } => {
                let inner = box_of(arena, inner).filter(|&id| geometry::subject_box(arena, id).is_some())?;
                nearest(arena, inner, *axis)
            },
        }
    }
    // The element it is told by, None for the viewport of its own document.
    fn node(&self) -> Option<NodeId> {
        match self {
            Follows::Scroll { scroller: Scroller::Root, .. } => None,
            Follows::Scroll { scroller: Scroller::Itself(of), .. } => of.as_ref().map(|of| of.node),
            Follows::Scroll { scroller: Scroller::Nearest(target), .. } | Follows::View { subject: target, .. } => Some(target.node),
        }
    }
    pub(crate) fn subject(&self) -> Option<&Target> {
        if let Follows::View { subject, .. } = self { Some(subject) } else { None }
    }
    // …and that one's realm, a script's own to choose.
    fn realm(&self, arena: &RealmArena) -> Option<i32> {
        Some(arena.get(self.node()?)?.realm)
    }
    fn place(&self, arena: &mut RealmArena, home: i32) -> Option<Place> {
        let realm = self.realm(arena).unwrap_or(home);
        // (…of a document that is gone, none)
        if realm != home && arena.context_gone(realm) {
            return None;
        }
        place_of(arena.enter_known(realm)?, self)
    }
}

// Where the page has the timeline that follows `follows`: None for an inactive one — its container has no box, or, of a scroll
// progress timeline, nowhere to scroll to along the axis (§2.4, §3.3).
fn place_of(arena: &RealmArena, follows: &Follows) -> Option<Place> {
    let source = follows.source(arena).filter(|&id| geometry::has_offset(arena, id))?;
    let (Follows::Scroll { axis, .. } | Follows::View { axis, .. }) = *follows;
    let axis = physical(arena, source, axis)?;
    let [min, max] = geometry::scroll_range(arena, source)?[axis];
    if max <= min && matches!(follows, Follows::Scroll { .. }) {
        return None;
    }
    // (…from the scroll origin on: from the right in a right-to-left scroller, from the bottom in one of a `column-reverse`
    // flex container — §2.2 "Progress is in reference to the scroll origin, which can flip depending on writing mode, even when
    // x or y is specified")
    let reversed = min < 0.0;
    let at = arena.get(source)?.scroll[axis];
    let offset = if reversed { max - at } else { at - min };
    let view = match follows {
        Follows::Scroll { .. } => None,
        Follows::View { subject, inset, .. } => Some(View::of(arena, box_of(arena, subject)?, source, axis, reversed, [min, max], inset)?),
    };
    if let Some(view) = view {
        return Some(Place { offset, range: view.cover(), endmost: max - min, view: Some(view) });
    }
    // (…of as far as the content reaches, which the whole pixels a scroller goes to are up to a half of one off
    // (`scroll_range`): all of it where those end)
    let reach = geometry::scroll_reach(arena, source)?[axis];
    let offset = if offset >= max - min { reach } else { offset.min(reach) };
    Some(Place { offset, range: [0.0, reach], endmost: reach, view: None })
}

// A box on its way through the scrollport of its scroll container along one axis: the offsets, in pixels from the scroll
// origin on, that put an edge of it on one of its view progress visibility range (§3.1) — the first and the last that do,
// for a sticky box that stays there a while.
#[derive(Clone, Copy, PartialEq, Debug)]
struct View {
    start_at_end: [f64; 2],
    end_at_end: [f64; 2],
    start_at_start: [f64; 2],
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
        let sticky = geometry::sticky_boxes(arena, subject, source, axis);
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
                    // (…as near as numbers that large come)
                    if middle <= below || middle >= above {
                        break;
                    }
                    if past(middle) { above = middle } else { below = middle }
                }
                // (…at a whole layout unit where it is within reach of one, as what sticks a box is)
                let units = (above * 64.0).round() / 64.0;
                if (units - above).abs() < 1e-6 { units } else { above }
            };
            let (least, most) = (start_from - reach, start_from + reach);
            [within(least, most, &|o| stuck(o) >= start_from - 1e-9), within(least, most, &|o| stuck(o) > start_from + 1e-9)]
        };
        Some(View {
            start_at_end: meets(at - port_size + end),
            end_at_end: meets(at + size - port_size + end),
            start_at_start: meets(at - start),
            end_at_start: meets(at + size - start),
        })
    }
    fn edges(&self) -> [[f64; 2]; 4] {
        [self.start_at_end, self.end_at_end, self.start_at_start, self.end_at_start]
    }
    // The offsets its `cover` range is from and to: "the latest position at which the start border edge … coincides with the end
    // edge", and "the earliest position at which the end border edge … coincides with the start edge".
    fn cover(&self) -> [f64; 2] {
        [self.start_at_end[1], self.end_at_start[0]]
    }
    // …and its `contain` range: "the earliest" and "the latest position at which either" its start edges or its end ones
    // coincide.
    fn contain(&self) -> [f64; 2] {
        [self.start_at_start[0].min(self.end_at_end[0]), self.start_at_start[1].max(self.end_at_end[1])]
    }
}

// The progress timelines of realm `cid`'s document at a rendering update's "update animations and send events" — or, `stale`,
// after its style and layout: those the update's own style made, and those whose range it moved (§5.1) — each at the time the
// page as it is now has it, and what is on it with it.
pub(crate) fn update(scope: &mut v8::PinScope<'_, '_>, cid: i32, stale: bool) {
    // (…a document with none may owe an animation on no timeline there is another range)
    let owes = dom(scope).styles.get(&cid).is_some_and(|engine| engine.web_animations.owes_a_look());
    if !owes && !in_use(scope, cid) {
        return;
    }
    let d = dom(scope);
    if let (Some(engine), Some(st)) = (d.styles.get_mut(&cid), d.arena.realm_state(cid)) {
        engine.web_animations.drop_unused_timelines();
        note(&engine.web_animations, st);
    }
    if !stale {
        let now = crate::dom::realm_clock(scope);
        let d = dom(scope);
        if let (Some(engine), Some(arena)) = (d.styles.get(&cid), d.arena.enter_known(cid)) {
            let progress = &engine.web_animations.progress;
            crate::scroll_anchoring::rest(arena, now, |arena, s| progress.timelines.values().any(|t| t.follows.source(arena) == Some(s)));
        }
    }
    let unseen = dom(scope).styles.get(&cid).is_some_and(|engine| engine.web_animations.owes_a_look());
    let moved = crate::observations::due(scope, cid, TIMELINES, |st| &mut st.timelines_looked);
    if !unseen && !moved || !laid_out(scope, cid) {
        return;
    }
    let d = dom(scope);
    let Some(engine) = d.styles.get_mut(&cid) else { return };
    let (moved, left) = engine.web_animations.progress.look(&mut d.arena, cid, stale);
    d.arena.enter_known(cid);
    if !moved.is_empty() || engine.web_animations.owes_a_look() {
        // (…one the style just made in contents the page skips among them)
        engine.find_skipped_animations(&d.arena);
        engine.web_animations_op(|animations| animations.progress_moved(&moved));
    }
    // (…one scrolled since the update began the next one's to look at)
    if left {
        crate::observations::owe(scope, cid, TIMELINES);
    }
}
// Whether realm `cid`'s page, and those its timelines follow the elements of, are laid out.
fn laid_out(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    let d = dom(scope);
    let foreign = d.styles.get(&cid).map_or_else(Vec::new, |engine| engine.web_animations.progress.foreign_realms(&d.arena, cid));
    d.arena.note_foreign(cid, crate::foreign_observations::TIMELINES, !foreign.is_empty());
    d.arena.foreign_observations_ran(cid);
    let foreign = foreign.into_iter().filter(|&realm| !dom(scope).arena.is_dropped(realm)).collect::<Vec<_>>();
    let followed = dom(scope).styles.get(&cid).map_or_else(Vec::new, |engine| engine.web_animations.progress.followed());
    foreign.into_iter().chain([cid]).all(|realm| crate::walk_ops::lay_out_with(scope, realm, Contents::Scrollers(&followed)).is_ok())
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
    crate::dom::register(scope, ns, "timelineNew", new_op);
    crate::dom::register(scope, ns, "timelineCopy", copy_op);
    crate::dom::register(scope, ns, "timelineHeld", held_op);
    crate::dom::register(scope, ns, "timelineFollows", follows_op);
    crate::dom::register(scope, ns, "timelineSource", source_op);
    crate::dom::register(scope, ns, "timelinePlace", place_op);
}

// ── The timelines a script has (scroll-timelines.js) ──

const AXES: [(&str, ScrollAxis); 4] = [("block", ScrollAxis::Block), ("inline", ScrollAxis::Inline), ("x", ScrollAxis::X), ("y", ScrollAxis::Y)];

fn id_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> TimelineId {
    args.get(0).uint32_value(scope).unwrap_or(0)
}
// The timeline `follows` is of made in the calling realm's document, held by the script that asked for it, and looked at at
// once: "source and currentTime … are both computed when either is requested or updated".
fn make(scope: &mut v8::PinScope<'_, '_>, follows: Follows) -> TimelineId {
    let cid = crate::dom::realm_id(scope);
    let d = dom(scope);
    let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return 0 };
    let progress = &mut engine.web_animations.progress;
    let id = progress.add(follows);
    progress.handle(id, true);
    note(&engine.web_animations, arena);
    if !laid_out(scope, cid) {
        return id;
    }
    let d = dom(scope);
    if let Some(engine) = d.styles.get_mut(&cid) {
        engine.web_animations.progress.look_at(&mut d.arena, cid, id);
    }
    d.arena.enter_known(cid);
    id
}
// __dom.timelineNew(kind, node | -1, axis, inset) -> the id of a `scroll` timeline of a scroll container, or of a `view` one of
// a subject, its insets as `view-timeline-inset` has them; null where that is none, or is in units that are an element's to
// say (csswg-drafts#13852).
fn new_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let [kind, axis, inset] = [0, 2, 3].map(|i| args.get(i).to_rust_string_lossy(scope));
    let node = crate::dom::nid_arg(scope, &args, 1);
    let axis = AXES.iter().find(|(name, _)| *name == axis).map_or(ScrollAxis::Block, |&(_, axis)| axis);
    let follows = match node {
        Some(subject) if kind == "view" => {
            let cid = crate::dom::realm_id(scope);
            let Some(inset) = dom(scope).styles.get(&cid).and_then(|engine| engine.timeline_inset(&inset)) else { return rv.set_null() };
            Follows::View { subject: Target { node: subject, pseudo: None }, axis, inset }
        },
        source => {
            let source = source.and_then(|id| crate::scroll_boxes::kept_on(scope, id));
            Follows::Scroll { scroller: Scroller::Itself(source.map(|node| Target { node, pseudo: None })), axis }
        },
    };
    let id = make(scope, follows);
    rv.set_uint32(id);
}
// __dom.timelineCopy(realm, id) -> the id of a timeline of the calling realm's that follows what `realm`'s timeline `id` does:
// what an animation of this realm's engine on another's timeline is on.
fn copy_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let [realm, id] = [0, 1].map(|i| args.get(i).int32_value(scope).unwrap_or(0));
    let d = dom(scope);
    let Some(original) = d.styles.get(&realm).and_then(|engine| engine.web_animations.progress.timelines.get(&(id as TimelineId))).cloned() else {
        return rv.set_uint32(0);
    };
    let mut follows = original.follows;
    // (…a viewport by its document's root)
    if let Follows::Scroll { scroller: scroller @ Scroller::Root, .. } = &mut follows {
        let root = d.arena.enter_known(realm).and_then(|arena| arena.layout_root);
        *scroller = Scroller::Itself(root.map(|node| Target { node, pseudo: None }));
    }
    let id = make(scope, follows);
    let cid = crate::dom::realm_id(scope);
    let d = dom(scope);
    let gone = d.arena.context_gone(realm);
    if let Some(copy) = d.styles.get_mut(&cid).and_then(|engine| engine.web_animations.progress.timelines.get_mut(&id)) {
        copy.copy_of = Some(realm);
        if gone {
            copy.place = original.place;
        }
    }
    rv.set_uint32(id);
}
// __dom.timelineHeld(id, held): a script holds the timeline, or let go of it.
fn held_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (cid, id, held) = (crate::dom::realm_id(scope), id_arg(scope, &args), args.get(1).is_true());
    if let Some(engine) = dom(scope).styles.get_mut(&cid) {
        engine.web_animations.progress.handle(id, held);
    }
}
// __dom.timelineFollows(id) -> [subject | null, axis]: what of a timeline does not move; undefined for none.
fn follows_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (cid, id) = (crate::dom::realm_id(scope), id_arg(scope, &args));
    let Some(follows) = dom(scope).styles.get(&cid).and_then(|engine| engine.web_animations.progress.follows(id)) else { return };
    let (subject, axis) = match follows {
        Follows::Scroll { axis, .. } => (None, *axis),
        Follows::View { subject, axis, .. } => (Some(subject.node), *axis),
    };
    let name = AXES.iter().find(|(_, a)| *a == axis).map_or("", |(name, _)| name);
    let subject = crate::dom::node_value(scope, subject);
    let axis = v8::String::new(scope, name).map_or_else(|| v8::undefined(scope).into(), Into::into);
    rv.set(v8::Array::new_with_elements(scope, &[subject, axis]).into());
}
// __dom.timelineSource(id) -> the element its scroll container is of as the page is laid out now, the root for a viewport; null
// for none.
fn source_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (cid, id) = (crate::dom::realm_id(scope), id_arg(scope, &args));
    if !laid_out(scope, cid) {
        return rv.set_null();
    }
    let d = dom(scope);
    let source = d.styles.get(&cid).and_then(|engine| engine.web_animations.progress.follows(id)).and_then(|follows| {
        let realm = follows.realm(&d.arena).unwrap_or(cid);
        if d.arena.context_gone(realm) {
            return None;
        }
        let arena = d.arena.enter_known(realm)?;
        // (…a pseudo-element's box by its element)
        follows.source(arena).map(|id| geometry::originating_element(arena, id))
    });
    d.arena.enter_known(cid);
    rv.set(crate::dom::node_value(scope, source));
}
// __dom.timelinePlace(id) -> [time in percent, startOffset, endOffset], as it was last looked at; null for an inactive one.
fn place_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (cid, id) = (crate::dom::realm_id(scope), id_arg(scope, &args));
    let place = dom(scope).styles.get(&cid).and_then(|engine| engine.web_animations.progress.timelines.get(&id)?.place);
    let Some((place, time)) = place.and_then(|place| Some((place, place.progress()?))) else { return rv.set_null() };
    let items = [time, place.range[0], place.range[1]].map(|n| v8::Number::new(scope, n).into());
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

impl StyleEngine {
    // `text` as `view-timeline-inset` has it, for a timeline no element declares.
    fn timeline_inset(&self, text: &str) -> Option<ViewTimelineInset> {
        self.of_no_element(text, style::values::specified::ViewTimelineInset::parse)
    }
    // …and as `animation-range-start` or, not `start`, `-end` does, for a script's animation.
    pub(crate) fn range_edge(&self, text: &str, start: bool) -> Option<RangeEdge> {
        use style::values::specified::animation::{AnimationRangeEnd, AnimationRangeStart};
        if start {
            self.of_no_element(text, AnimationRangeStart::parse).map(|range| range.0)
        } else {
            self.of_no_element(text, AnimationRangeEnd::parse).map(|range| range.0)
        }
    }
    // The computed value of `text`: None where it does not parse, or is in units that ask an element.
    fn of_no_element<T: ToComputedValue>(
        &self,
        text: &str,
        parse: impl for<'i, 't> FnOnce(&ParserContext, &mut Parser<'i, 't>) -> Result<T, ParseError<'i>>,
    ) -> Option<T::ComputedValue> {
        if !no_element_asked(&mut Parser::new(&mut ParserInput::new(text))) {
            return None;
        }
        let context = crate::cssom_decl::rule_context(&self.url, CssRuleType::Style, false);
        let mut input = ParserInput::new(text);
        let value = Parser::new(&mut input).parse_entirely(|input| parse(&context, input)).ok()?;
        let device = self.stylist.device();
        Some(Context::for_media_query_evaluation(device, device.quirks_mode(), |context| value.to_computed_value(context)))
    }
}
// Whether every length in `input` is absolute: neither a font's, a viewport's nor a container's.
fn no_element_asked(input: &mut Parser<'_, '_>) -> bool {
    while let Ok(token) = input.next() {
        let absolute = match token {
            Token::Dimension { unit, .. } => ["px", "cm", "mm", "q", "in", "pc", "pt"].iter().any(|u| unit.eq_ignore_ascii_case(u)),
            Token::Function(_) | Token::ParenthesisBlock => input.parse_nested_block(|input| Ok::<_, cssparser::ParseError<'_, ()>>(no_element_asked(input))).unwrap_or(false),
            _ => true,
        };
        if !absolute {
            return false;
        }
    }
    true
}

impl Animations {
    // The progress timelines no animation is on any more gone.
    pub(crate) fn drop_unused_timelines(&mut self) {
        if self.progress.is_empty() {
            return;
        }
        let used: FxHashSet<TimelineId> = self
            .animations
            .values()
            .filter_map(|a| if let Some(Timeline::Progress(id)) = a.timeline { Some(id) } else { None })
            .collect();
        self.progress.retain_used(|id| used.contains(&id));
    }
}

// ── names (§5, appendix B) ──
// The elements that name timelines, as they were last styled: a page with none pays a look at an empty set.
#[derive(Default)]
pub(crate) struct TimelineNames {
    // Those of a `scroll-timeline-name` or a `view-timeline-name`, their own or their `::before`'s or `::after`'s.
    named: RefCell<FxHashSet<NodeId>>,
    // Whether any was styled with a `timeline-scope`, once ever.
    scoped: Cell<bool>,
}
impl TimelineNames {
    // (…`initial` the struct of a style that sets none of its properties, most elements')
    pub(crate) fn note_styled<'s>(&self, id: NodeId, initial: &style_structs::UI, styles: impl Iterator<Item = &'s Arc<ComputedValues>>) {
        for ui in styles.map(|style| style.get_ui()).filter(|&ui| !std::ptr::eq(ui, initial)) {
            if names_timelines(ui) {
                self.named.borrow_mut().insert(id);
            }
            if !ui.timeline_scope.is_none() {
                self.scoped.set(true);
            }
        }
    }
    pub(crate) fn forget(&mut self, id: NodeId) {
        if !self.named.get_mut().is_empty() {
            self.named.get_mut().remove(&id);
        }
    }
}
fn names_timelines(ui: &style_structs::UI) -> bool {
    ui.scroll_timeline_name_iter().chain(ui.view_timeline_name_iter()).any(|name| !name.value.is_none())
}

// The CSS animations on a timeline by its name put on the one their name is of as the page is styled now.
pub(crate) fn rename(engine: &mut StyleEngine, arena: &RealmArena) {
    let animations = engine.web_animations.on_named_timelines();
    if animations.is_empty() {
        return;
    }
    let finder = Finder::new(engine, arena);
    let found: Vec<_> = animations.iter().map(|(id, owner, name)| (*id, finder.find(owner, name))).collect();
    for (id, found) in found {
        engine.web_animations.renamed(id, found);
    }
}

// A look for the timelines names are of (§5 "target timeline").
struct Finder<'a> {
    engine: &'a StyleEngine,
    arena: &'a RealmArena,
    definitions: Vec<Definition>,
    // Which of them each element has, its pseudo-elements' too, …
    by_element: FxHashMap<NodeId, Vec<usize>>,
    // …and which a name has in the scope an element, or None the document, makes of it, in flat tree order.
    by_scope: FxHashMap<(TimelineIdent, Option<NodeId>), Vec<usize>>,
}
// A timeline an element or pseudo-element names, and the shadow tree its name is of, None for the document's.
struct Definition {
    defined: Defined,
    tree: Option<NodeId>,
    follows: Follows,
}
impl<'a> Finder<'a> {
    fn new(engine: &'a StyleEngine, arena: &'a RealmArena) -> Self {
        let mut finder = Finder { engine, arena, definitions: Vec::new(), by_element: FxHashMap::default(), by_scope: FxHashMap::default() };
        let mut named = std::mem::take(&mut *arena.timeline_names.named.borrow_mut());
        named.retain(|&node| {
            let before = finder.definitions.len();
            for pseudo in [None, Some(PseudoElement::Before), Some(PseudoElement::After)] {
                finder.add_those_of(&Target { node, pseudo });
            }
            let any = finder.definitions.len() > before;
            if any {
                finder.by_element.insert(node, (before..finder.definitions.len()).collect());
            }
            any
        });
        *arena.timeline_names.named.borrow_mut() = named;
        let definitions = &finder.definitions;
        for (_, among) in finder.by_scope.iter_mut().filter(|(_, among)| among.len() > 1) {
            among.sort_by_cached_key(|&at| tree_path(arena, &definitions[at].defined.0));
        }
        finder
    }
    // (…a scroll progress timeline after a view one, and the later in a list after the earlier: the last of a name has it)
    fn add_those_of(&mut self, target: &Target) {
        let Some(style) = self.engine.style_of(self.arena, target) else { return };
        let ui = style.get_ui();
        if !names_timelines(ui) {
            return;
        }
        let view = |i| Follows::View { subject: target.clone(), axis: ui.view_timeline_axis_mod(i), inset: ui.view_timeline_inset_mod(i).clone() };
        let views = ui.view_timeline_name_iter().enumerate().map(|(i, name)| (name.clone(), false, view(i)));
        let scrolls = ui.scroll_timeline_name_iter().enumerate();
        let scrolls = scrolls.map(|(i, name)| (name.clone(), true, Follows::Scroll { scroller: Scroller::Itself(Some(target.clone())), axis: ui.scroll_timeline_axis_mod(i) }));
        for (name, scroll, follows) in views.chain(scrolls).filter(|(name, ..)| !name.value.is_none()) {
            let tree = self.engine.scope_root(self.arena, target.node, name.scope);
            let at = self.definitions.len();
            // (…one a pseudo-element's own scope ends at is of no other's)
            match self.scope_around(target, &name.value, tree) {
                Some(Target { pseudo: Some(_), .. }) => {},
                scope => self.by_scope.entry((name.value.clone(), scope.map(|scope| scope.node))).or_default().push(at),
            }
            self.definitions.push(Definition { defined: (target.clone(), scroll, name.value), tree, follows });
        }
    }
    // The nearest from `target` up whose `timeline-scope` ends the scope of the name `name` of the tree `tree`.
    fn scope_around(&self, target: &Target, name: &TimelineIdent, tree: Option<NodeId>) -> Option<Target> {
        if !self.arena.timeline_names.scoped.get() {
            return None;
        }
        std::iter::successors(Some(target.clone()), |at| self.around(at)).find(|at| self.scopes(at, name, &[tree]))
    }
    fn around(&self, target: &Target) -> Option<Target> {
        let node = if target.pseudo.is_some() { Some(target.node) } else { geometry::flat_parent(self.arena, target.node) };
        node.map(|node| Target { node, pseudo: None })
    }
    // Whether `target` has the name `name` in its `timeline-scope`, as one of the trees `trees`.
    fn scopes(&self, target: &Target, name: &TimelineIdent, trees: &[Option<NodeId>]) -> bool {
        let Some(style) = self.engine.style_of(self.arena, target) else { return false };
        let scope = &style.get_ui().timeline_scope;
        !scope.is_none() && scope.value.contains(&name.0.0) && trees.contains(&self.engine.scope_root(self.arena, target.node, scope.scope))
    }
    // The timeline `name` is of, used on `user`: one of the tree it is written in, or of a tree around that.
    fn find(&self, user: &Target, name: &TimelineName) -> Option<(Defined, Follows)> {
        if self.definitions.is_empty() {
            return None;
        }
        let around = |tree: &Option<NodeId>| {
            let host = self.arena.get((*tree)?)?.host?;
            Some(crate::slots::enclosing_shadow_root(self.arena, host))
        };
        let trees: Vec<Option<NodeId>> = std::iter::successors(Some(self.engine.scope_root(self.arena, user.node, name.scope)), around).collect();
        let last = |among: Option<&Vec<usize>>, of: Option<&Target>| {
            let among = among?.iter().map(|&at| &self.definitions[at]);
            let found = among.rev().find(|d| d.defined.2 == name.value && trees.contains(&d.tree) && of.is_none_or(|of| d.defined.0 == *of))?;
            Some((found.defined.clone(), found.follows.clone()))
        };
        let mut at = Some(user.clone());
        while let Some(here) = at {
            if let Some(found) = last(self.by_element.get(&here.node), Some(&here)) {
                return Some(found);
            }
            if self.arena.timeline_names.scoped.get() && self.scopes(&here, &name.value, &trees) {
                let scope = here.pseudo.is_none().then(|| (name.value.clone(), Some(here.node)))?;
                return last(self.by_scope.get(&scope), None);
            }
            at = self.around(&here);
        }
        last(self.by_scope.get(&(name.value.clone(), None)), None)
    }
}
// Where an element or a pseudo-element is in flat tree order.
fn tree_path(arena: &RealmArena, target: &Target) -> Vec<usize> {
    let mut path = crate::anchors::flat_path(arena, target.node);
    path.extend(target.pseudo.as_ref().map(|pseudo| if *pseudo == PseudoElement::After { usize::MAX } else { 0 }));
    path
}

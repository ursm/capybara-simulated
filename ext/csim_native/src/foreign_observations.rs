// The realms whose ResizeObservers or IntersectionObservers observe another realm's node — a page's of a frame's
// element, a frame's of the page's, one frame's of a sibling's, a target adopted into another document since it was
// observed — or, against the implicit root, observe a frame's through the documents it is nested in: whose updates a
// change in ANY realm may owe a report, though it moves none of their own generations. A realm joins as one of its
// observers observes such a target, or a gather finds one (an adoption since), and leaves as its gathers, unobserves
// and disconnects leave none; it is asked once — its observations owed (observations.rs `observationsChanged`) — until
// its update runs. Every realm's bindings read whether there are any with no call (`__dom.foreignObserved`), so a page
// with none pays a load of the word per change.

use crate::dom::{NodeId, RealmArena};

// Which kind of observer holds the foreign target, a bit each.
pub(crate) const RESIZE: u8 = 1;
pub(crate) const INTERSECTION: u8 = 2;
// …or, no observer, that its boxes are near the viewport through the documents it is nested in (content_visibility.rs).
pub(crate) const CONTENT_VISIBILITY: u8 = 4;
// …or that one of its progress timelines follows it (scroll_timelines.rs).
pub(crate) const TIMELINES: u8 = 8;

#[derive(Default)]
pub(crate) struct ForeignObservations {
    // Each such realm, with the kinds of its observers that do.
    realms: Vec<(i32, u8)>,
    // The ones asked since their update last ran.
    asked: Vec<i32>,
}

impl RealmArena {
    // Realm `cid`'s observers of `kind` hold `target`: another realm's node makes it one of them.
    pub(crate) fn note_observed(&mut self, cid: i32, kind: u8, target: NodeId) {
        if self.get(target).is_some_and(|n| n.realm != cid) {
            self.note_foreign(cid, kind, true);
        }
    }
    // …or a gather of them found whether any of their targets is another realm's.
    pub(crate) fn note_foreign(&mut self, cid: i32, kind: u8, any: bool) {
        let realms = &mut self.foreign_observations.realms;
        match (realms.iter().position(|&(r, _)| r == cid), any) {
            (Some(at), true) => realms[at].1 |= kind,
            (None, true) => realms.push((cid, kind)),
            (Some(at), false) => {
                realms[at].1 &= !kind;
                if realms[at].1 == 0 {
                    realms.remove(at);
                }
            }
            (None, false) => {}
        }
        let any = !self.foreign_observations.realms.is_empty();
        self.foreign_observed.set(u32::from(any));
    }
    // Realm `cid` gone — its context disposed or dropped — or the page begun anew (`None`): none of its observers left.
    pub(crate) fn forget_foreign_observations(&mut self, cid: Option<i32>) {
        let fo = &mut self.foreign_observations;
        match cid {
            Some(cid) => {
                fo.realms.retain(|&(r, _)| r != cid);
                fo.asked.retain(|&r| r != cid);
            }
            None => *fo = ForeignObservations::default(),
        }
        let any = !self.foreign_observations.realms.is_empty();
        self.foreign_observed.set(u32::from(any));
    }
}

impl RealmArena {
    // The realms other than `cid` whose observers observe another realm's node and were not asked since their update
    // last ran — each of them asked now.
    pub(crate) fn foreign_observers_to_ask(&mut self, cid: i32) -> Vec<i32> {
        let fo = &mut self.foreign_observations;
        let ask: Vec<i32> = fo.realms.iter().map(|&(r, _)| r).filter(|&r| r != cid && !fo.asked.contains(&r)).collect();
        fo.asked.extend(&ask);
        ask
    }
    // …and those that do by where it is in the viewport, or scrolled to.
    pub(crate) fn foreign_viewport_observers(&self) -> Vec<i32> {
        self.foreign_observations.realms.iter().filter(|&&(_, kinds)| kinds & (INTERSECTION | CONTENT_VISIBILITY | TIMELINES) != 0).map(|&(r, _)| r).collect()
    }
    // …realm `cid`'s update ran: a change after it asks it again.
    pub(crate) fn foreign_observations_ran(&mut self, cid: i32) {
        self.foreign_observations.asked.retain(|&r| r != cid);
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    let word = crate::dom::dom(scope).arena.foreign_observed.store();
    crate::dom::view_word(scope, ns, "foreignObserved", word);
}

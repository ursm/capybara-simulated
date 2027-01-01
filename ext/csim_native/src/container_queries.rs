// CSS Conditional 5's CONTAINER QUERIES: stylo matches a `@container` rule and resolves a container length unit
// (`cqw`, `cqi`, …) against the size this side answers for the container (`TElement::query_container_size`) — the content
// box the LAST LAYOUT gave it, none where it gave it none — and lays nothing out to do it. So a style read of a page that
// asks one is settled first (`settle`): styled, laid out, and what a container that came out at another size than its
// answer holds styled again, until none does. A container takes no size of its contents in the axes it answers (size
// containment), so each level of containers is right once the ones around it are.
//
// A page that asks nothing pays one word read per style read (dom.rs `GEN_CONTAINERS`): set where a style sheet or a
// `style` attribute whose text can ask is parsed or written (`asks`), and where the engine was asked all the same.

use std::cell::{Cell, RefCell};
use rustc_hash::{FxHashMap, FxHashSet};

use app_units::Au;
use euclid::default::Size2D;
use style::properties::ComputedValues;
use style::context::UpdateAnimationsTasks;
use style::values::computed::ContainerType;
use style::LocalName;
use style::values::specified::Display;

use crate::animations::Target;
use crate::content_visibility::Contents;
use crate::dom::{dom, realm, NodeId, RealmArena, GEN_CONTAINERS};
use crate::style::{AnimationTask, StyleEngine};
use crate::svg_geometry::Axis;

// A container's size as its queries were answered it.
type Answer = Size2D<Option<Au>>;

#[derive(Default)]
pub(crate) struct Containers {
    // What each element was answered with since it last came out another size — None where what it answers changed
    // (`styled`): whatever it was answered, its contents are to be styled again. (…any element a lookup passed, a
    // container or not: what it is says its style, which a traversal may be writing as it asks.)
    answered: RefCell<FxHashMap<NodeId, Option<Answer>>>,
    // Whether a style computed as it was read — under a `display: none`, of a `::placeholder` — asked a container the
    // document was not laid out to answer, none of its traversal's styles having asked one (`settle_read`).
    unanswered: Cell<bool>,
    // Whether the document is being settled (`settle`), whose own steps' reads ask for no settling; and whether the styles
    // a flush makes are INTERIM ones, which start, update and cancel no animation until they are settled.
    busy: bool,
    pub(crate) settling: bool,
    // …and the targets first styled in it, by this flush and by those before it: what they go from there is no style
    // they ever had, and starts no transition.
    fresh: RefCell<FxHashSet<Target>>,
    interim: FxHashSet<Target>,
    // Whether a flush left what its styles make of the animations undone.
    pub(crate) owes_animations: Cell<bool>,
    // The arena and the clock the document was last settled at: while neither moves, nor the layout, it is settled.
    settled_at: Option<(u64, f64)>,
    // The attributes a `style()` query has asked a container for (`attr()`), as the sheets spell them: as few as they name
    // for as long as the engine lives, a page's document. One no sheet names any more is kept, there being no telling which
    // styles still in use asked for it; it costs a look at the elements a named container styles as it changes.
    attributes: RefCell<FxHashSet<LocalName>>,
}

impl Containers {
    pub(crate) fn note_attributes<'n>(&self, names: impl Iterator<Item = &'n LocalName>) {
        self.attributes.borrow_mut().extend(names.cloned());
    }
    pub(crate) fn asks_attribute(&self, name: &str) -> bool {
        self.attributes.borrow().iter().any(|asked| str::eq_ignore_ascii_case(&asked.0, name))
    }
    pub(crate) fn size_of(&self, arena: &RealmArena, id: NodeId, display: &Display) -> Answer {
        let size = content_size(arena, id, display);
        // (…two answers no one size stands for: whatever it comes to, one of them was another)
        self.answered.borrow_mut().entry(id).and_modify(|a| *a = a.filter(|a| *a == size)).or_insert(Some(size));
        arena.generations.set(GEN_CONTAINERS, 1);
        if !self.busy && self.settled_at.is_none() {
            self.unanswered.set(true);
        }
        size
    }

    // `id` styled, from `before` to `after`: its contents ask it again where it is a container of other queries now — one
    // of another name or type: the lookups that passed it over have nothing of it — or one that answers them otherwise: in
    // another writing mode, or with another font size, an `em` in their conditions.
    pub(crate) fn styled(&self, arena: &RealmArena, id: NodeId, before: Option<&ComputedValues>, after: Option<&ComputedValues>) {
        let Some(after) = after else { return };
        if self.settling && before.is_none() {
            self.fresh.borrow_mut().insert(Target { node: id, pseudo: None });
        }
        let Some(before) = before.filter(|_| arena.generations.get(GEN_CONTAINERS) != 0) else { return };
        let (was, is) = (before.get_box(), after.get_box());
        let otherwise = || {
            before.writing_mode != after.writing_mode || before.get_font().font_size.computed_size() != after.get_font().font_size.computed_size()
        };
        if was.container_type != is.container_type || was.container_name != is.container_name || (after.get_box().container_type != ContainerType::NORMAL && otherwise()) {
            self.answered.borrow_mut().insert(id, None);
        }
    }
    pub(crate) fn pseudo_styled(&self, target: Target) {
        if self.settling {
            self.fresh.borrow_mut().insert(target);
        }
    }

    // What a traversal leaves the animations to do for a target first styled by an earlier flush of this settling: no
    // transition from there.
    pub(crate) fn interim_task(&self, mut task: AnimationTask) -> AnimationTask {
        if self.settling && self.interim.contains(&task.target()) {
            task.tasks.remove(UpdateAnimationsTasks::CSS_TRANSITIONS);
            task.before_change_style = None;
        }
        task
    }

    // The containers now another size than the answers their contents were styled with, which they are answered from here
    // on, and those whose contents are to ask anew — and those gone, or no container of sizes, forgotten.
    fn moved(&mut self, arena: &RealmArena) -> Vec<NodeId> {
        self.interim.extend(self.fresh.borrow_mut().drain());
        let mut moved = Vec::new();
        self.answered.borrow_mut().retain(|&id, answer| {
            let Some(style) = crate::style::primary_style(arena, id) else { return false };
            if !is_container(&style) {
                moved.extend(answer.is_none().then_some(id));
                return false;
            }
            let size = content_size(arena, id, &style.get_box().clone_display());
            if *answer != Some(size) {
                *answer = Some(size);
                moved.push(id);
            }
            true
        });
        moved
    }

    // A container's contents are to be styled again: the document is settled no more.
    pub(crate) fn unsettle(&mut self) {
        self.settled_at = None;
    }

    fn settled(&mut self) {
        self.settling = false;
        self.fresh.borrow_mut().clear();
        self.interim.clear();
    }
}

// `tasks` as one change of style each: a target's before-change style the first one's, its after-change style the last's.
pub(crate) fn joined(tasks: Vec<AnimationTask>) -> Vec<AnimationTask> {
    let mut at: FxHashMap<Target, usize> = FxHashMap::default();
    let mut out: Vec<AnimationTask> = Vec::with_capacity(tasks.len());
    for task in tasks {
        match at.entry(task.target()) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(out.len());
                out.push(task);
            }
            std::collections::hash_map::Entry::Occupied(e) => {
                let kept = &mut out[*e.get()];
                kept.tasks |= task.tasks;
                kept.after_change_style = task.after_change_style.or(kept.after_change_style.take());
                kept.before_change_style = kept.before_change_style.take().or(task.before_change_style);
            }
        }
    }
    out
}

fn is_container(style: &ComputedValues) -> bool {
    style.get_box().container_type.intersects(ContainerType::SIZE | ContainerType::INLINE_SIZE)
}

// The content box the last layout gave `id` — of one broken over columns its own, as wide as a piece of it — where a box of
// `display` can take size containment: one that can't is no container of size queries, which find its size unknown (CSS
// Conditional 5 §4.1).
fn content_size(arena: &RealmArena, id: NodeId, display: &Display) -> Answer {
    if !crate::geometry::takes_size_containment(arena, id, display) {
        return Answer::default();
    }
    let Some([_, _, w, h]) = crate::geometry::own_content_box(arena, id) else { return Answer::default() };
    Size2D::new(Some(Au::from_f64_px(w)), Some(Au::from_f64_px(h)))
}

// The size along `axis` of the nearest query container of one from `from` up, as the last layout has it, in px without its zoom: what
// an SVG attribute's `cqw` is of, which no style asks for.
pub(crate) fn size_around(arena: &RealmArena, from: Option<NodeId>, axis: Axis) -> Option<f64> {
    std::iter::successors(from, |&id| crate::geometry::flat_parent(arena, id)).find_map(|id| {
        let style = crate::style::primary_style(arena, id)?;
        let kind = style.get_box().container_type;
        let along = matches!(axis, Axis::Vertical) == style.writing_mode.is_vertical();
        if !(kind.intersects(ContainerType::SIZE) || along && kind.intersects(ContainerType::INLINE_SIZE)) {
            return None;
        }
        let size = content_size(arena, id, &style.get_box().clone_display());
        let size = if matches!(axis, Axis::Vertical) { size.height } else { size.width };
        Some(f64::from(style.effective_zoom.unzoom(size?.to_f32_px())))
    })
}

// Whether the escape in `css` whose backslash is before `at` is of an ASCII letter.
pub(crate) fn spells_letter(css: &[u8], at: usize) -> bool {
    let digits = css[at..].iter().take(6).take_while(|c| c.is_ascii_hexdigit()).count();
    match std::str::from_utf8(&css[at..at + digits]).ok().and_then(|hex| u32::from_str_radix(hex, 16).ok()) {
        Some(code) => u8::try_from(code).is_ok_and(|c| c.is_ascii_alphabetic()),
        None => css.get(at).is_some_and(u8::is_ascii_alphabetic),
    }
}
// Whether the style text `css` can ask a container its size: an `@container` rule, or a number in a container length unit
// (`cqw`, `cqh`, `cqi`, `cqb`, `cqmin`, `cqmax`), whatever else they are part of — or an escape that spells a letter, which
// either may be written with (`10c\71w`), and nothing else is.
pub(crate) fn asks(css: &str) -> bool {
    const RULE: &[u8] = b"@container";
    let css = css.as_bytes();
    let unit = |at: usize| {
        let tail = &css[at + 2..];
        at > 0
            && css[at - 1].is_ascii_digit()
            && (tail.first().is_some_and(|c| b"whib".contains(&c.to_ascii_lowercase()))
                || tail.get(..3).is_some_and(|t| t.eq_ignore_ascii_case(b"min") || t.eq_ignore_ascii_case(b"max")))
    };
    css.iter().enumerate().any(|(at, c)| match c {
        b'@' => css.get(at..at + RULE.len()).is_some_and(|t| t.eq_ignore_ascii_case(RULE)),
        b'c' | b'C' => css.get(at + 1).is_some_and(|q| q.eq_ignore_ascii_case(&b'q')) && unit(at),
        b'\\' => spells_letter(css, at + 1),
        _ => false,
    })
}

// Realm `cid`'s document settled, where anything in it may ask a container its size: styled as the layout leaves every
// container it asks — the layouts made on the way asking for no settling themselves.
pub(crate) fn settle(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    if realm(scope, cid).generations.get(GEN_CONTAINERS) == 0 {
        return;
    }
    let state = |scope: &mut v8::PinScope<'_, '_>| {
        let arena = &mut dom(scope).arena;
        let clock = arena.timeline_time(cid);
        arena.enter_known(cid).map(|realm| (realm.mutations, clock)).filter(|_| crate::walk_ops::laid_out(arena))
    };
    let now = state(scope);
    match dom(scope).styles.get_mut(&cid) {
        Some(engine) if now.is_some() && engine.containers.settled_at == now => return,
        Some(engine) if !engine.containers.busy => engine.containers.busy = true,
        _ => return,
    }
    // (…again where what the settled styles make of the animations moves a container: an animation of its size starting)
    for _ in 0..ANIMATED_ROUNDS {
        if !settle_styles(scope, cid) || !restyle_moved(scope, cid) {
            break;
        }
    }
    let now = state(scope);
    with_engine(scope, cid, |engine, _| (engine.containers.busy, engine.containers.settled_at) = (false, now));
}
const ANIMATED_ROUNDS: u32 = 4;

// Realm `cid`'s document settled for the style just read, where that asked what nothing had laid it out to answer:
// whether it did, and is to be read again.
pub(crate) fn settle_read(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    let unanswered = dom(scope).styles.get(&cid).is_some_and(|engine| engine.containers.unanswered.take());
    if unanswered {
        settle(scope, cid);
    }
    unanswered
}

// The document styled and laid out until no container comes out another size than its contents were styled with, then what
// that makes of its animations: whether anything asked a container its size.
fn settle_styles(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    with_engine(scope, cid, |engine, _| engine.containers.settling = true);
    if crate::dom::flush_style(scope, cid).is_err() {
        with_engine(scope, cid, |engine, _| engine.containers.settled());
        return false;
    }
    // (…each round settles the containers inside the last's, so there are no more of them than containers)
    let asked = |scope: &mut v8::PinScope<'_, '_>| with_engine(scope, cid, |engine, _| engine.containers.answered.borrow().len()).unwrap_or(0);
    let rounds = asked(scope);
    if rounds > 0 {
        for _ in 0..rounds + 2 {
            if lay_out(scope, cid).is_err() {
                // (…what the layout threw is the reader's, and nothing else runs over it)
                with_engine(scope, cid, |engine, _| engine.containers.settled());
                return false;
            }
            if !restyle_moved(scope, cid) {
                break;
            }
        }
    }
    with_engine(scope, cid, |engine, _| engine.containers.settled());
    crate::dom::flush_style(scope, cid).is_ok() && asked(scope) > 0 && lay_out(scope, cid).is_ok()
}
// …laid out with the containers that were asked, wherever they are.
fn lay_out(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), crate::font_files::Terminated> {
    let containers = with_engine(scope, cid, |engine, arena| {
        let answered = engine.containers.answered.borrow();
        answered.keys().copied().filter(|&id| crate::style::primary_style(arena, id).is_some_and(|style| is_container(&style))).collect::<Vec<_>>()
    });
    crate::walk_ops::lay_out_with(scope, cid, Contents::Around(&containers.unwrap_or_default()))
}
// The contents of the containers the layout left at another size marked to be styled again: whether any is.
pub(crate) fn restyle_moved(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    with_engine(scope, cid, |engine, arena| restyle_moved_in(engine, arena))
    .unwrap_or(false)
}
// …of the document `arena` holds. (…each round of an SVG image's own settling, too: svg_image.rs)
pub(crate) fn restyle_moved_in(engine: &mut StyleEngine, arena: &RealmArena) -> bool {
    let moved = engine.containers.moved(arena);
    engine.containers_moved(arena, &moved);
    !moved.is_empty()
}
fn with_engine<R>(scope: &mut v8::PinScope<'_, '_>, cid: i32, f: impl FnOnce(&mut StyleEngine, &RealmArena) -> R) -> Option<R> {
    let d = dom(scope);
    Some(f(d.styles.get_mut(&cid)?, d.arena.enter_known(cid)?))
}

#[cfg(test)]
mod tests {
    use super::asks;

    #[test]
    fn a_text_that_can_ask_a_container_its_size_is_found() {
        assert!(asks("@container (width > 1px) { a { color: red } }"));
        assert!(asks("a{}@CONTAINER x (width){}"));
        assert!(asks("width: 10cqw"));
        assert!(asks("width: calc(.5CQMIN + 2px)"));
        assert!(asks("font-size:clamp(1rem,2.5cqi,2rem)"));
        assert!(asks("width: 10c\\71w"));
        assert!(asks("width: 10c\\qw"));
        assert!(asks("@\\43 ontainer (width){}"));
        assert!(!asks(".md\\:w-1\\/2, .\\31 0 { content: '\\e900\\a' } \\"));
        assert!(!asks(".container { container: a / size }"));
        assert!(!asks("src: url(data:x;base64,9cqz0cq) .cqw"));
        assert!(!asks("a 5cq"));
        assert!(!asks("cq"));
    }
}

// SVG's animation elements (SVG Animations; SMIL Animation): `<animate>`, `<set>`, `<animateTransform>` and
// `<animateMotion>`, each realm's own (`RealmState::smil`). When each is active and what it says is smil_timing.rs's and
// smil_values.rs's; here the two are kept to the document and to its clock, and what the ones on an element come to is put on it:
// an attribute's value over the one it has (`NodeData::shown_attr`), a CSS property's as a rule of the cascade
// (smil_style.rs), a motion as a transform about its own (svg_geometry.rs `declared_transform`).
//
// All of it as the styles are flushed (`sync`), so a page is as its clock says whenever it is asked; the events of what
// happened wait for the rendering update (`smilTakeEvents`).

use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::dom::{dom, nid_arg, realm_id, register, NodeId, RealmArena};
use crate::hints::Hint;
use crate::smil_timing::{Condition, Edge, Happening, Sample, Spec, Time, Timing};
use crate::smil_values::{fractions, kind, Attribute, Calc, Domain, Function, Kind, TransformKind, Value};
use crate::style::StyleEngine;
use crate::svg_geometry::{Affine, Axis, MotionPath, TransformFunction};
use crate::svg_lengths::{Lengths, UNITS};

pub(crate) fn is_animation_element(n: &crate::dom::NodeData) -> bool {
    crate::svg_geometry::is_svg(n) && matches!(&*n.local_name, "animate" | "set" | "animateTransform" | "animateMotion")
}

// What the animations on an element show of it, over its attributes; and where they move it to.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct Shown {
    pub(crate) attributes: Vec<(String, String)>,
    // …the names of a `class` among them.
    pub(crate) classes: Option<Vec<stylo_atoms::Atom>>,
    pub(crate) motion: Option<Affine>,
}
impl Shown {
    #[cold]
    pub(crate) fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }
}
// …and of its style: the values of the attributes that are its CSS properties too, and for each other property the functions
// that make its value of the one below them, the lowest first.
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct StyledBy {
    pub(crate) attributes: Vec<Hint>,
    pub(crate) properties: Vec<(&'static str, Vec<(Rc<Function>, Sample)>)>,
}

// What animations come to on an element; and on its copy in the instance a `<use>` makes of any of some elements it is in, where that
// is something else: a copy has the animations that were copied with it, and a font and a viewport of its own (Chrome and Firefox).
#[derive(Clone, PartialEq, Debug, Default)]
pub(crate) struct WithCopies<T> {
    pub(crate) own: T,
    pub(crate) copies: Vec<(Vec<NodeId>, T)>,
}
impl<T> WithCopies<T> {
    // …the one that is asked about: a copy's while its `<use>`'s instance is taken.
    #[cold]
    pub(crate) fn here(&self) -> &T {
        let root = if self.copies.is_empty() { None } else { crate::svg_geometry::copied_from() };
        root.and_then(|root| self.copies.iter().find(|(roots, _)| roots.contains(&root))).map_or(&self.own, |(_, copy)| copy)
    }
    pub(crate) fn all(&self, mut is: impl FnMut(&T) -> bool) -> bool {
        is(&self.own) && self.copies.iter().all(|(_, copy)| is(copy))
    }
    pub(crate) fn map<'a, U>(&'a self, mut f: impl FnMut(&'a T) -> U) -> WithCopies<U> {
        WithCopies { own: f(&self.own), copies: self.copies.iter().map(|(roots, copy)| (roots.clone(), f(copy))).collect() }
    }
}

struct Element {
    id: NodeId,
    // Its attributes as they were last read, and what they say.
    attributes: Vec<(String, String)>,
    along_path: bool,
    spec: Spec,
    function: Option<Rc<Function>>,
    target: Option<NodeId>,
    // Whether all it is in was processed (SVG 2 §5.6) as it was inserted: Chrome and Firefox look no more.
    processed: bool,
}

#[derive(Default)]
pub(crate) struct Smil {
    // The animation elements of the realm's document, in tree order — and any inserted since they were last looked at,
    // wherever they are.
    elements: Vec<Element>,
    timing: Timing,
    // The document, whether it had loaded, and the time they were last brought up to.
    synced: Option<(u64, bool, f64)>,
    // …and whether some percentage had nothing laid out to be of, which is looked at again.
    unresolved: std::cell::Cell<bool>,
    // …and how much a unit was of each length that is added to one of another, which a frame looks at again: whether it is to, once
    // the page is next laid out.
    measures: std::cell::RefCell<Vec<Measure>>,
    look_again: std::cell::Cell<bool>,
    // The time each timeline was played to.
    played: FxHashMap<NodeId, Time>,
    events: Vec<(NodeId, Happening)>,
    // The elements that show something of an animation, and the styles some have by one.
    shown: FxHashSet<NodeId>,
    styled: FxHashMap<NodeId, WithCopies<StyledBy>>,
}

// How many user units one of the unit `unit` was for a length along `axis` of the element `of`.
struct Measure {
    of: NodeId,
    axis: Axis,
    unit: usize,
    px: Option<f64>,
}
impl Measure {
    fn px(arena: &RealmArena, lengths: &Lengths<'_>, of: NodeId, axis: Axis, unit: usize) -> Option<f64> {
        match UNITS[unit] {
            "%" => crate::svg_geometry::viewport_of(arena, of).and_then(|_| crate::svg_geometry::percent_in(arena, of, axis)),
            unit => lengths.of(arena.get(of)?).unit(unit),
        }
    }
    fn stands(&self, arena: &RealmArena) -> bool {
        let style = crate::style::primary_style(arena, self.of);
        Measure::px(arena, &Lengths::new(arena, style.as_deref()), self.of, self.axis, self.unit) == self.px
    }
}

// Whether `name`, as the animation element `id` names an attribute, is XLink's `href`.
fn names_xlink_href(arena: &RealmArena, id: NodeId, name: &str) -> bool {
    name.split_once(':').is_some_and(|(prefix, local)| {
        let prefix: Vec<u16> = prefix.encode_utf16().collect();
        local == "href" && crate::namespaces::locate_namespace(arena, id, Some(&prefix)).is_some_and(|ns| ns.iter().copied().eq(crate::dom::XLINK_NS.encode_utf16()))
    })
}

// The element an animation element is of (SVG Animations §4.2): the one its `href` names, or, with none, its parent. (One it names
// that is no SVG element is none: Chrome and Firefox.)
fn target_of(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    let n = arena.get(id)?;
    let target = match n.svg_href() {
        Some(href) => crate::svg_geometry::referenced(arena, id, href)?,
        None => n.parent?,
    };
    arena.get(target).filter(|n| crate::svg_geometry::is_svg(n)).map(|_| target)
}

impl Smil {
    // An animation element inserted: its intervals begin anew where it had any (Firefox's and Chrome's).
    fn insert(&mut self, id: NodeId, processed: bool) {
        self.timing.remove(id);
        self.elements.retain(|e| e.id != id);
        self.elements.push(Element { id, attributes: Vec::new(), along_path: false, spec: Spec::parse(|_| None), function: None, target: None, processed });
        self.synced = None;
    }
    pub(crate) fn styled(&self) -> &FxHashMap<NodeId, WithCopies<StyledBy>> {
        &self.styled
    }
    // Everything looked at again as `sync` next comes: a timeline was paused, seeked, or given an instance time.
    fn stale(&mut self) {
        self.synced = None;
    }

    // The elements as the document has them now.
    fn refresh(&mut self, arena: &mut RealmArena) {
        self.elements.retain_mut(|element| {
            let id = element.id;
            // (…in a fragment of the realm's own document, with its conditions met: Chrome and Firefox)
            let runs = |n: &&crate::dom::NodeData| element.processed && n.realm == arena.cur() && crate::svg_geometry::tests_true(n);
            let doc = arena.realm_document(arena.cur());
            let here = arena.get(id).filter(runs).filter(|_| Some(arena.shadow_including_root(id)) == doc && arena.is_connected(id));
            let Some((n, timeline)) = here.zip(crate::svg_geometry::outer_svg(arena, id)) else {
                self.timing.remove(id);
                return arena.is_connected(id);
            };
            let along_path = is_along_path(arena, id);
            let moved = self.timing.get(id).is_none() || element.attributes != n.attributes || element.along_path != along_path;
            element.target = target_of(arena, id);
            if moved {
                element.attributes.clone_from(&n.attributes);
                element.along_path = along_path;
                let attr = |name: &str| n.plain_attr(name);
                element.function = Function::parse(&n.local_name, along_path, attr).map(Rc::new);
                element.spec = Spec::parse(attr);
            }
            let root = arena.root_of(id);
            let mut bases: Vec<(String, NodeId)> = Vec::new();
            for name in element.spec.named_bases() {
                if let Some(base) = arena.element_by_id(root, &name.encode_utf16().collect::<Vec<u16>>()) {
                    bases.push((name.to_owned(), base));
                }
            }
            self.timing.put(id, element.spec.clone(), bases, timeline);
            true
        });
        self.timing.forget(|id| arena.get(id).is_some());
        self.played.retain(|&id, _| self.timing.is_timeline(id));
        self.elements.sort_by(|a, b| arena.tree_order(a.id, b.id).unwrap_or(std::cmp::Ordering::Equal));
    }

    // The timelines played to `now`, and what the elements come to there put on their targets. (`engine`: where there is one to
    // hear of a class.)
    fn sync(&mut self, arena: &mut RealmArena, engine: Option<&mut StyleEngine>, now: f64) {
        let loaded = arena.loaded_at.is_some();
        if self.synced == Some((arena.mutations, loaded, now)) && !self.unresolved.get() {
            return;
        }
        let moved = self.synced.is_none_or(|(mutations, ..)| mutations != arena.mutations);
        if moved {
            self.refresh(arena);
        }
        for timeline in self.timing.timelines().collect::<Vec<_>>() {
            self.play(arena, timeline, now);
        }
        self.compose(arena, engine);
        // (…a font's unit measured in the styles of before the document moved, looked at again in those of after)
        if moved && self.measures.borrow().iter().any(|measure| UNITS[measure.unit] != "%") {
            self.look_again.set(true);
        }
        self.synced = Some((arena.mutations, loaded, now));
    }
    fn play(&mut self, arena: &mut RealmArena, timeline: NodeId, now: f64) {
        let svg = arena.svg_timeline(timeline);
        let Some(begun_at) = svg.begun_at() else { return };
        let time = Time::from_ms(svg.time(now));
        let mut told = match self.played.insert(timeline, time) {
            Some(before) if time < before => self.timing.seek(timeline, before, time),
            Some(before) => self.timing.advance(timeline, Some(before), time),
            // (…one that is seeked as it begins from there on)
            None => {
                let mut told = self.timing.advance(timeline, None, Time::ZERO);
                let begun_at = Time::from_ms(begun_at).min(time);
                if begun_at > Time::ZERO {
                    told.extend(self.timing.seek(timeline, Time::ZERO, begun_at));
                }
                told.extend(self.timing.advance(timeline, Some(begun_at), time));
                told
            }
        };
        self.tell(arena, &mut told);
    }
    // What time `timeline` was played to: 0 for one that has not begun.
    fn time_on(&self, timeline: NodeId) -> Time {
        self.played.get(&timeline).copied().unwrap_or_default()
    }
    fn tell(&mut self, arena: &RealmArena, told: &mut Vec<(NodeId, Happening)>) {
        told.retain(|(_, what)| arena.listener_types.heard(event_type(*what)));
        self.events.append(told);
    }
    // `timeline`, whose time was `before`, is at another.
    fn seek(&mut self, arena: &mut RealmArena, timeline: NodeId, now: f64) {
        let time = Time::from_ms(arena.svg_timeline(timeline).time(now));
        if let Some(was) = self.played.get_mut(&timeline).map(|at| std::mem::replace(at, time)) {
            let mut told = self.timing.seek(timeline, was, time);
            self.tell(arena, &mut told);
        }
        self.stale();
    }

    // The sandwich (SMIL Animation §3.5): the active and the frozen elements of each target and what they animate of it, the one that
    // began last on top — of two that began together the one timed by the other, or the later in the document.
    fn compose(&mut self, arena: &mut RealmArena, mut engine: Option<&mut StyleEngine>) {
        self.unresolved.set(false);
        self.measures.borrow_mut().clear();
        let mut targets: FxHashMap<NodeId, Vec<(usize, Sample)>> = FxHashMap::default();
        for (at, element) in self.elements.iter().enumerate() {
            let time = self.timing.get(element.id).and_then(|t| self.played.get(&t.timeline).copied());
            if let (Some(target), Some(sample)) = (element.function.as_ref().and(element.target), time.and_then(|time| self.timing.sample(element.id, time))) {
                targets.entry(target).or_default().push((at, sample));
            }
        }
        let mut styled = FxHashMap::default();
        let mut shown = FxHashSet::default();
        for (target, mut layers) in targets {
            self.stack(&mut layers);
            let measured = self.measures.borrow().len();
            let own = self.shown_on(arena, target, &layers, false);
            let copies = self.copied_layers(arena, target, &layers, self.measures.borrow().len() > measured);
            let copies = copies.into_iter().map(|(roots, layers)| (roots, self.shown_on(arena, target, &layers, true))).collect();
            let on = WithCopies { own, copies };
            let (shows, by) = (on.map(|(shows, _)| shows.clone()), on.map(|(_, by)| by.clone()));
            if by.own != StyledBy::default() {
                styled.insert(target, by);
            }
            if shows.own != Shown::default() {
                shown.insert(target);
                arena.show_animated(engine.as_deref_mut(), target, Some(shows));
            }
        }
        for id in std::mem::take(&mut self.shown) {
            if !shown.contains(&id) {
                arena.show_animated(engine.as_deref_mut(), id, None);
            }
        }
        self.shown = shown;
        if self.styled != styled {
            self.styled = styled;
            arena.mutations += 1;
        }
    }
    // …those of them that are in each element round `target`, which a `<use>` may copy: of the ones not all are in, or, `all`, of every
    // one.
    fn copied_layers(&self, arena: &RealmArena, target: NodeId, layers: &[(usize, Sample)], all: bool) -> Vec<(Vec<NodeId>, Vec<(usize, Sample)>)> {
        let around = |id: NodeId| std::iter::successors(Some(id), |&id| arena.get(id)?.parent);
        let inside = |&(at, _): &(usize, Sample)| arena.get(self.elements[at].id).is_some_and(|n| n.parent == Some(target));
        if !all && layers.iter().all(inside) {
            return Vec::new();
        }
        let roots: Vec<NodeId> = around(target).collect();
        // (…the innermost that each is in: as many out of the target as the two have elements round them in common)
        let innermost = |(at, _): &(usize, Sample)| {
            let own: Vec<NodeId> = around(self.elements[*at].id).collect();
            roots.len() - roots.iter().rev().zip(own.iter().rev()).take_while(|(a, b)| a == b).count()
        };
        let layers: Vec<(usize, (usize, Sample))> = layers.iter().map(|layer| (innermost(layer), *layer)).collect();
        let mut bounds: Vec<usize> = layers.iter().map(|&(from, _)| from).chain([0]).chain(all.then_some(roots.len())).collect();
        bounds.sort_unstable();
        bounds.dedup();
        let copied = |from: usize| layers.iter().filter(|(innermost, _)| *innermost <= from).map(|(_, layer)| *layer).collect();
        bounds.windows(2).map(|span| (roots[span[0]..span[1]].to_vec(), copied(span[0]))).collect()
    }
    // The layers of a target, in the document's order, put in the sandwich's.
    fn stack(&self, layers: &mut [(usize, Sample)]) {
        layers.sort_by_key(|(_, sample)| sample.begin);
        for together in layers.chunk_by_mut(|(_, a), (_, b)| a.begin == b.begin) {
            let id = |(at, _): &(usize, Sample)| self.elements[*at].id;
            let mut led_by: Vec<_> = together.iter().map(|layer| self.timing.led_by(id(layer))).collect();
            if led_by.iter().all(|led_by| led_by.is_empty()) {
                continue;
            }
            // (…the first that is timed by none of those left, or the first of a ring of them)
            for at in 0..together.len() {
                let free = |&i: &usize| !(at..together.len()).any(|other| other != i && led_by[i].contains(&id(&together[other])));
                let next = (at..together.len()).find(free).unwrap_or(at);
                together[at..=next].rotate_right(1);
                led_by[at..=next].rotate_right(1);
            }
        }
    }
    // How many user units one of a unit is, as `compose` goes by it throughout.
    fn measure(&self, arena: &RealmArena, lengths: &Lengths<'_>, of: NodeId, axis: Axis, unit: usize) -> Option<f64> {
        let mut measures = self.measures.borrow_mut();
        let known = measures.iter().rev().take_while(|m| m.of == of).find(|m| m.axis == axis && m.unit == unit).map(|m| m.px);
        known.unwrap_or_else(|| {
            let px = Measure::px(arena, lengths, of, axis, unit);
            self.unresolved.set(self.unresolved.get() || UNITS[unit] == "%" && px.is_none());
            measures.push(Measure { of, axis, unit, px });
            px
        })
    }
    // A rendering update, by which what was added up of two units goes by the page as it is: looked at now, or, where that is not laid
    // out, once something has it so.
    fn render(&self, arena: &RealmArena) {
        if !self.measures.borrow().is_empty() {
            self.look_again.set(true);
            if crate::walk_ops::laid_out(arena) {
                self.look(arena);
            }
        }
    }
    // The page is laid out: whether what a rendering update was to look at again has moved, for the next `sync` to put right.
    pub(crate) fn look(&self, arena: &RealmArena) -> bool {
        let moved = self.look_again.take() && !self.measures.borrow().iter().all(|measure| measure.stands(arena));
        self.unresolved.set(self.unresolved.get() || moved);
        moved
    }
    // Whether the style of `id` waits for that.
    pub(crate) fn awaits_look(&self, id: NodeId) -> bool {
        self.look_again.get() && self.styled.contains_key(&id)
    }
    // What `layers` come to on `target`, or, `copied`, on a copy of it.
    fn shown_on(&self, arena: &RealmArena, target: NodeId, layers: &[(usize, Sample)], copied: bool) -> (Shown, StyledBy) {
        let (mut shown, mut styled) = (Shown::default(), StyledBy::default());
        let Some(n) = arena.get(target) else { return (shown, styled) };
        let tag = &*n.local_name;
        let transform = crate::svg_geometry::transform_attribute(tag);
        let mut transforms: Option<Vec<TransformFunction>> = None;
        let mut values: Vec<(String, Kind, Option<Value>, bool)> = Vec::new();
        let style = crate::style::primary_style(arena, target);
        let lengths = Lengths::new(arena, style.as_deref());
        let outermost = tag == "svg" && crate::svg_geometry::outer_svg(arena, target).is_none();
        for (at, sample) in layers {
            let element = &self.elements[*at];
            let (Some(function), Some(animation)) = (&element.function, arena.get(element.id)) else { continue };
            let name = match animation.plain_attr("attributeName").unwrap_or("") {
                prefixed if prefixed.contains(':') => if names_xlink_href(arena, element.id, prefixed) { "xlink:href" } else { "" },
                name => name,
            };
            match &*animation.local_name {
                "animateMotion" => shown.motion = moved(arena, element.id, function, sample, shown.motion).or(shown.motion),
                "animateTransform" => {
                    let Some(of) = TransformKind::of(animation.plain_attr("type")).filter(|_| transform == Some(name)) else { continue };
                    let base = || n.plain_attr(name).and_then(crate::svg_geometry::transform_functions).unwrap_or_default();
                    let mut list = transforms.clone().unwrap_or_else(base);
                    let Some(own) = function.own(&of, sample, || Some(of.numbers(list.last()))) else { continue };
                    if !function.adds() {
                        list.clear();
                    }
                    list.push(of.function(&own));
                    transforms = Some(list);
                }
                _ if transform == Some(name) => {}
                _ => match (kind(tag, name), crate::hints::animated_property(arena, n, name)) {
                    (Some((kind, initial)), _) => {
                        let axis = match kind {
                            Kind::Length(axis) | Kind::Lengths(axis) => axis,
                            _ => Axis::Horizontal,
                        };
                        // (The box of an outermost `<svg>` is sized as any of the page's: by percentages of its containing block, which
                        // the layout is to say — Firefox; Chrome has them of the box itself, as `SVGLength` does.)
                        let boxed = outermost && crate::hints::geometry_property(arena, n, name).is_some();
                        let px = |number: f64, unit: usize| match UNITS[unit] {
                            "" => Some(number),
                            "%" if boxed => None,
                            _ => self.measure(arena, &lengths, target, axis, unit).map(|px| number * px),
                        };
                        let domain = Attribute { kind, px: &px, apart: copied };
                        let at = values.iter().position(|(of, ..)| of == name).unwrap_or_else(|| {
                            let own = if matches!(name, "href" | "xlink:href") { n.svg_href() } else { n.plain_attr(name) };
                            values.push((name.to_owned(), kind, own.and_then(|own| domain.parse(own)).or_else(|| domain.parse(initial)), false));
                            values.len() - 1
                        });
                        if let Some(value) = function.show(&domain, sample, values[at].2.as_ref()) {
                            (values[at].2, values[at].3) = (Some(value), true);
                        }
                    }
                    (None, Some(property)) => {
                        let at = styled.properties.iter().position(|(of, _)| *of == property).unwrap_or_else(|| {
                            styled.properties.push((property, Vec::new()));
                            styled.properties.len() - 1
                        });
                        styled.properties[at].1.push((function.clone(), *sample));
                    }
                    (None, None) => {}
                },
            }
        }
        for (name, kind, value, _) in values.into_iter().filter(|(.., animated)| *animated) {
            let Some(value) = value else { continue };
            let text = Attribute { kind, px: &|_, _| None, apart: false }.text(&value);
            if let Some(property) = crate::hints::geometry_property(arena, n, &name) {
                styled.attributes.push((property, text.clone()));
            }
            if name == "class" {
                shown.classes = Some(text.split_ascii_whitespace().map(stylo_atoms::Atom::from).collect());
            }
            shown.attributes.push((name, text));
        }
        if let Some((name, list)) = transform.zip(transforms) {
            styled.attributes.push(("transform", list.iter().map(TransformFunction::css).collect::<Vec<_>>().join(" ")));
            shown.attributes.push((name.to_owned(), list.iter().map(TransformFunction::text).collect::<Vec<_>>().join(" ")));
        }
        (shown, styled)
    }

    // The time to what next happens on its timelines, for which a frame is due: nobody waits for one that goes round for ever once it has
    // been round, nor for an iteration, but where, `rounds`, something hears of it.
    fn next_frame_delay(&self, arena: &RealmArena, rounds: bool) -> Option<f64> {
        let now = arena.event_loop.now();
        let begun = |timeline: &NodeId| arena.svg_timelines.get(timeline).filter(|svg| svg.begun_at().is_some());
        if !self.events.is_empty() {
            return Some(0.0);
        }
        // (…one not looked at yet, the fragment it may be in rendered)
        if self.synced.is_none() && arena.loaded_at.is_some() {
            return Some(0.0);
        }
        let heard = |what| rounds && arena.listener_types.heard(event_type(what));
        let (endless, repeats) = (heard(Happening::Begin) || heard(Happening::End), heard(Happening::Repeat(0)));
        let delay = |timeline: NodeId| {
            let svg = begun(&timeline)?;
            if !self.played.contains_key(&timeline) {
                return Some(0.0);
            }
            let repeat = if repeats { self.timing.next_repeat(timeline) } else { None };
            let next = self.timing.next_time(timeline, endless).into_iter().chain(repeat.map(|(time, _)| time)).min()?;
            (!svg.is_paused()).then(|| (next.ms() - svg.time(now)).max(0.0))
        };
        self.timing.timelines().filter_map(delay).reduce(f64::min)
    }

    // An event of the type `ty` was heard by the elements `path`.
    fn hear(&mut self, ty: &str, path: &[NodeId]) {
        let mut heard = Vec::new();
        for element in &self.elements {
            let Some(timed) = self.timing.get(element.id) else { continue };
            let time = self.time_on(timed.timeline);
            for (edge, conditions) in [(Edge::Begin, &timed.spec.begin), (Edge::End, &timed.spec.end)] {
                heard.extend(conditions.iter().filter_map(|c| match c {
                    Condition::Event { base, name, offset } if name == ty => {
                        let of = base.as_ref().map_or(element.target, |base| timed.base(base))?;
                        path.contains(&of).then(|| (element.id, edge, time.plus(*offset)))
                    }
                    _ => None,
                }));
            }
        }
        // (…which shows as of the next frame, that is due at once: Chrome and Firefox)
        for (id, edge, time) in heard {
            self.timing.hear(id, edge, time);
        }
    }
}

fn event_type(what: Happening) -> &'static str {
    match what {
        Happening::Begin => "beginEvent",
        Happening::End => "endEvent",
        Happening::Repeat(_) => "repeatEvent",
    }
}

// The path an `<animateMotion>` has: that of the shape its `<mpath>` names, else its own `path`'s — none (the inner) of one that
// is none.
fn motion_path(arena: &RealmArena, id: NodeId) -> Option<Option<MotionPath>> {
    let n = arena.get(id)?;
    let mpath = n.children.iter().copied().find(|&c| arena.get(c).is_some_and(|c| crate::svg_geometry::is_svg(c) && &*c.local_name == "mpath"));
    match mpath {
        Some(mpath) => {
            let shape = arena.get(mpath)?.svg_href().and_then(|href| crate::svg_geometry::referenced(arena, mpath, href));
            Some(shape.and_then(|shape| MotionPath::of_shape(arena, shape)))
        }
        None => n.plain_attr("path").map(MotionPath::of_data),
    }
}
fn is_along_path(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| &*n.local_name == "animateMotion") && motion_path(arena, id).is_some()
}
// The points of an `<animateMotion>`'s `values`, `from`, `to` and `by`.
struct Points;
impl Domain for Points {
    type Value = [f64; 2];
    fn parse(&self, text: &str) -> Option<[f64; 2]> {
        crate::svg_geometry::number_list(text)?.try_into().ok()
    }
    fn mix(&self, from: &[f64; 2], to: &[f64; 2], at: f64) -> Option<[f64; 2]> {
        Some([0, 1].map(|i| from[i] + (to[i] - from[i]) * at))
    }
    fn sum(&self, a: &[f64; 2], b: &[f64; 2]) -> Option<[f64; 2]> {
        Some([a[0] + b[0], a[1] + b[1]])
    }
    fn times(&self, value: &[f64; 2], count: f64) -> Option<[f64; 2]> {
        Some(value.map(|v| v * count))
    }
    fn distance(&self, a: &[f64; 2], b: &[f64; 2]) -> Option<f64> {
        Some((b[0] - a[0]).hypot(b[1] - a[1]))
    }
}
// Where the `<animateMotion>` `id` puts its target at `sample` (SVG Animations §4.4), `under` what those below it do.
fn moved(arena: &RealmArena, id: NodeId, function: &Function, sample: &Sample, under: Option<Affine>) -> Option<Affine> {
    let n = arena.get(id)?;
    // (…its values one path of lines, that they are gone along as any)
    let path = match motion_path(arena, id) {
        Some(path) => path?,
        None => {
            let points = function.values(&Points, || Some(under.map_or([0.0; 2], |m| [m[4], m[5]])))?;
            let data: Vec<String> = points.iter().enumerate().map(|(i, [x, y])| format!("{}{x} {y}", if i == 0 { 'M' } else { 'L' })).collect();
            MotionPath::of_data(&data.join(""))?
        }
    };
    let track = &path.track;
    let discrete = function.calc == Calc::Discrete;
    // ("…keyPoints …: how far along the motion path the object shall move at the moment in time specified by corresponding keyTimes")
    let key_points = match n.plain_attr("keyPoints") {
        Some(list) => Some(fractions(list)?.into_iter().map(|part| part * track.length).collect::<Vec<f64>>()),
        None => None,
    };
    let stops: Vec<f64> = match &key_points {
        Some(points) => points.clone(),
        // (…a move past the first jumped to, not gone to)
        None => path.stops.iter().enumerate().filter(|&(i, &(.., moves))| discrete || i == 0 || !moves).map(|(_, &(_, along, _))| along).collect(),
    };
    if stops.is_empty() || !function.fits(stops.len()) || key_points.is_some() && function.calc != Calc::Paced && !function.has_key_times() {
        return None;
    }
    let ([x, y], [along_x, along_y]) = if discrete {
        let at = function.step(stops.len(), sample.progress);
        let (point, along) = track.at(stops[at]);
        (if key_points.is_some() { point } else { path.stops[at].0 }, along)
    } else {
        let distances = || Some(stops.windows(2).map(|pair| (pair[1] - pair[0]).abs()).collect());
        let (at, t) = function.between(stops.len(), sample.progress, distances);
        track.at(if stops.len() == 1 { stops[0] } else { stops[at] + (stops[at + 1] - stops[at]) * t })
    };
    let turned = match n.plain_attr("rotate").map(str::trim_ascii) {
        _ if track.length == 0.0 && !matches!(n.plain_attr("rotate"), Some(angle) if crate::svg_lengths::number(angle).is_some()) => 0.0,
        Some("auto") => along_y.atan2(along_x),
        Some("auto-reverse") => along_y.atan2(along_x) + std::f64::consts::PI,
        angle => angle.and_then(crate::svg_lengths::number).unwrap_or(0.0).to_radians(),
    };
    let [before_x, before_y] = function.accumulated(sample.iteration).map_or([0.0; 2], |count| track.end().map(|v| v * count));
    let (sin, cos) = turned.sin_cos();
    let own = [cos, sin, -sin, cos, x + before_x, y + before_y];
    Some(match under.filter(|_| function.adds()) {
        Some(under) => crate::svg_geometry::then(&under, &own),
        None => own,
    })
}

// The realm the arena is in brought up to `now`, on its event loop's clock.
pub(crate) fn sync(arena: &mut RealmArena, engine: Option<&mut StyleEngine>) {
    if arena.smil.elements.is_empty() {
        return;
    }
    let now = arena.event_loop.now();
    with(arena, |smil, arena| smil.sync(arena, engine, now));
}
fn with<R>(arena: &mut RealmArena, ask: impl FnOnce(&mut Smil, &mut RealmArena) -> R) -> R {
    let mut smil = std::mem::take(&mut arena.smil);
    let answer = ask(&mut smil, arena);
    arena.smil = smil;
    answer
}
// …realm `cid`, its style engine told.
pub(crate) fn sync_realm(d: &mut crate::dom::Dom, cid: i32) {
    if d.arena.realm_state(cid).is_none_or(|s| s.smil.elements.is_empty()) {
        return;
    }
    if let Some(arena) = d.arena.enter_known(cid) {
        sync(arena, d.styles.get_mut(&cid));
    }
}
// The time to realm `realm`'s next frame for what its animation elements do.
pub(crate) fn next_frame_delay(arena: &RealmArena, realm: i32, rounds: bool) -> Option<f64> {
    let smil = &arena.realm_state(realm)?.smil;
    if smil.elements.is_empty() || arena.rendering_held(realm) { None } else { smil.next_frame_delay(arena, rounds) }
}
// The timeline `timeline` moved otherwise than by the clock, by `change`.
pub(crate) fn move_timeline<R>(d: &mut crate::dom::Dom, timeline: NodeId, change: impl FnOnce(&mut RealmArena) -> R) -> Option<R> {
    let cid = d.arena.get(timeline)?.realm;
    sync_realm(d, cid);
    let now = d.arena.event_loop.now();
    let arena = d.arena.enter_known(cid)?;
    let answer = change(arena);
    if !arena.smil.elements.is_empty() {
        with(arena, |smil, arena| smil.seek(arena, timeline, now));
        // (…and looked at as it is there at once: Chrome and Firefox — what asks for no update, `matches()`, too)
        sync_realm(d, cid);
    }
    Some(answer)
}

impl RealmArena {
    // The insertion steps of the animation element `id`.
    pub(crate) fn insert_animation(&mut self, id: NodeId) {
        let processed = crate::svg_geometry::processed_around(self, id);
        self.smil.insert(id, processed);
        // (…a timeline that has run with no animation on it, played to where this one comes to it)
        let now = self.event_loop.now();
        let svg = crate::svg_geometry::outer_svg(self, id).and_then(|svg| Some((svg, self.svg_timelines.get(&svg).filter(|t| t.begun_at().is_some())?.time(now))));
        if let Some((svg, time)) = svg {
            self.smil.played.entry(svg).or_insert(Time::from_ms(time));
        }
        self.smil_timing_steps(id);
    }
    // A document is gone: a dispatch tells of no event once no other has an animation element.
    pub(crate) fn forget_timing_events(&mut self) {
        if !self.timing_events.is_empty() && self.realm_states_mut().all(|state| state.smil.elements.is_empty()) {
            self.timing_events.clear();
            self.events_timing.set(0);
        }
    }
    // The events that `id`, where it is an animation element, is timed by, as its `begin` or its `end` is given: a dispatch tells of
    // one (`smilHear`), listened to or not.
    pub(crate) fn smil_timing_steps(&mut self, id: NodeId) {
        let Some(n) = self.get(id).filter(|n| is_animation_element(n)) else { return };
        let spec = Spec::parse(|name| n.plain_attr(name));
        for ty in spec.event_names() {
            self.listener_types.note(ty);
            self.events_timing.set(1);
            self.timing_events.insert(ty.to_owned());
        }
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "smilTarget", target_op);
    register(scope, ns, "smilStartTime", start_time_op);
    register(scope, ns, "smilSimpleDuration", simple_duration_op);
    register(scope, ns, "smilCurrentTime", current_time_op);
    register(scope, ns, "smilAddInstance", add_instance_op);
    register(scope, ns, "smilTakeEvents", take_events_op);
    register(scope, ns, "smilHear", hear_op);
    register(scope, ns, "smilShown", shown_op);
    let word = dom(scope).arena.events_timing.store();
    crate::dom::view_word(scope, ns, "eventsTiming", word);
}

// `ask` of the animation element of argument 0, its realm up to date: none for one that is in no fragment of a document's.
fn of_element<R>(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, ask: impl FnOnce(&mut Smil, NodeId, NodeId) -> R) -> Option<R> {
    let id = nid_arg(scope, args, 0)?;
    let d = dom(scope);
    let cid = d.arena.get(id)?.realm;
    sync_realm(d, cid);
    let smil = &mut d.arena.enter_known(cid)?.smil;
    let timeline = smil.timing.get(id)?.timeline;
    Some(ask(smil, id, timeline))
}
// __dom.smilTarget(animation) -> the element it animates, or null.
fn target_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let target = nid_arg(scope, &args, 0).and_then(|id| target_of(&dom(scope).arena, id));
    rv.set(crate::dom::node_value(scope, target));
}
// __dom.smilStartTime(animation) -> the begin of its interval under way or to come, in seconds; null for none.
fn start_time_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    match of_element(scope, &args, |smil, id, _| smil.timing.start_time(id)).flatten() {
        Some(time) => rv.set_double(seconds(time)),
        None => rv.set_null(),
    }
}
// (…a `float`)
fn seconds(time: Time) -> f64 {
    f64::from((time.ms() / 1000.0) as f32)
}
// __dom.smilSimpleDuration(animation) -> its simple duration, in seconds; null for one that has none.
fn simple_duration_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let dur = nid_arg(scope, &args, 0).and_then(|id| dom(scope).arena.get(id)).map(|n| Spec::parse(|name| n.plain_attr(name)).dur);
    match dur.filter(|dur| dur.is_definite()) {
        Some(dur) => rv.set_double(seconds(dur)),
        None => rv.set_null(),
    }
}
// __dom.smilCurrentTime(animation) -> its timeline's time, in seconds.
fn current_time_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_double(0.0) };
    let arena = &mut dom(scope).arena;
    let now = arena.event_loop.now();
    let time = crate::svg_geometry::outer_svg(arena, id).filter(|&svg| arena.is_connected(svg)).map_or(0.0, |svg| arena.svg_timeline(svg).time(now));
    rv.set_double(seconds(Time::from_ms(time)));
}
// __dom.smilAddInstance(animation, end, offset) -> `beginElement()` or, `end`, `endElement()`, `offset` seconds from now.
fn add_instance_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let edge = if args.get(1).is_true() { Edge::End } else { Edge::Begin };
    let offset = args.get(2).number_value(scope).unwrap_or(0.0);
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let d = dom(scope);
    let Some(cid) = d.arena.get(id).map(|n| n.realm) else { return };
    sync_realm(d, cid);
    let Some(arena) = d.arena.enter_known(cid) else { return };
    let smil = &mut arena.smil;
    // (…of one in no document fragment 0, as `getCurrentTime()` is: Chrome; Firefox throws, where the text has no exception)
    let now = smil.timing.get(id).map_or(Time::ZERO, |timed| smil.time_on(timed.timeline));
    smil.timing.told_to(id, edge, now.plus(Time::from_ms(offset * 1000.0)), now);
    smil.stale();
    // (…an instance time "for the current time", as SVG Animations has it, at which it is looked at, as `move_timeline` has a seek's:
    // Firefox, Chrome waiting for the next frame)
    sync_realm(d, cid);
}
// __dom.smilTakeEvents() -> [element, type, iteration, …]: what the calling realm's animation elements are owed, in order, as its
// rendering update asks.
fn take_events_op(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let Some(arena) = dom(scope).arena.enter_known(cid) else { return };
    arena.smil.render(arena);
    if arena.smil.events.is_empty() {
        return;
    }
    let events = std::mem::take(&mut arena.smil.events);
    let mut items: Vec<v8::Local<v8::Value>> = Vec::with_capacity(events.len() * 3);
    for (id, what) in events {
        let target = crate::dom::node_value(scope, Some(id));
        if crate::dom::factory_threw(scope) {
            return;
        }
        if target.is_null() {
            continue;
        }
        items.push(target);
        items.push(v8::String::new(scope, event_type(what)).map_or_else(|| v8::undefined(scope).into(), Into::into));
        items.push(v8::Number::new(scope, if let Happening::Repeat(n) = what { n as f64 } else { 0.0 }).into());
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.smilHear(type, path, count) -> an event of the type `type` heard by the first `count` objects of `path`, which may
// begin or end what is timed by it.
fn hear_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let ty = args.get(0).to_rust_string_lossy(scope);
    if !dom(scope).arena.timing_events.contains(&ty) {
        return;
    }
    let Ok(path) = v8::Local::<v8::Array>::try_from(args.get(1)) else { return };
    let count = args.get(2).uint32_value(scope).unwrap_or(0).min(path.length());
    let mut nodes = Vec::new();
    for i in 0..count {
        let node = path.get_index(scope, i).and_then(|v| crate::node_handle::node_arg(scope, v));
        nodes.extend(node);
    }
    let Some(cid) = nodes.first().and_then(|&id| dom(scope).arena.get(id)).map(|n| n.realm) else { return };
    let d = dom(scope);
    sync_realm(d, cid);
    if let Some(arena) = d.arena.enter_known(cid) {
        arena.smil.hear(&ty, &nodes);
    }
}
// __dom.smilShown(element, attribute) -> the value an animation has the attribute show, or null where none does.
fn shown_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(id) = crate::node_handle::node_arg(scope, args.get(0)) else { return };
    let Some(cid) = dom(scope).arena.get(id).map(|n| n.realm) else { return };
    sync_realm(dom(scope), cid);
    if dom(scope).arena.realm_state(cid).is_some_and(|s| s.smil.unresolved.get() || s.smil.look_again.get()) {
        if crate::walk_ops::lay_out_around(scope, cid, id).is_err() {
            return;
        }
        sync_realm(dom(scope), cid);
    }
    let d = dom(scope);
    let Some(shown) = d.arena.get(id).and_then(|n| n.shown().cloned()) else { return };
    let name = args.get(1).to_rust_string_lossy(scope);
    if let Some(text) = shown.attribute(&name).and_then(|text| v8::String::new(scope, text)) {
        rv.set(text.into());
    }
}

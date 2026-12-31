// The text generated content draws from the document around it: a counter's value (CSS Lists 3 §4) — a `counter()` /
// `counters()` in a `content`, and the `list-item` counter a list item's marker writes — and the quote depth an
// `open-quote` / `close-quote` picks its marks by (CSS Generated Content 3 §2.3). Both are TREE-ORDER state: what an
// element shows depends on every box before it, so the walk, which reads one subtree at a time and splices back the
// ones that did not change, cannot keep it. One pass over the flat tree does, for the pages that need one — a page whose
// generated content all writes as it is (a `disc` list, a string `content`) never makes it — and its answer is kept
// until a change is stamped anywhere in the tree (`NodeData::stamp`).
//
// The counters are a stack of instances in tree order: an instance a box makes is in scope for it, its descendants and
// its following siblings and theirs (§4.3), so it is dropped when the walk leaves its parent; one made where a previous
// sibling's (or its own) instance of the name is innermost replaces it (§4.4.2); each box's `counter-reset`, then
// `counter-increment` (a list item's implicit `list-item` one among them, §4.6), then `counter-set` apply in that order,
// an increment or set of a name with no instance making one at 0. A box that is not generated — `display: none`, a
// pseudo-element whose `content` makes none — touches no counter (§4.5).
//
// A box under STYLE CONTAINMENT (CSS Contain 2 §3.4: `contain: style`, or turned on by a size container type, CSS
// Conditional 5 §2.1, or a `content-visibility` other than `visible`, Contain 2 §4) keeps its subtree's increments and
// sets and its quote depth changes to itself: an increment or set of an instance from outside it "create[s] a new
// counter" in it, at 0 as any counter an increment makes is (Firefox; Chrome starts it at the outer one's value), and
// the quote depth is put back as the pass leaves it.
use std::rc::Rc;

use rustc_hash::FxHashMap;
use style::counter_style::CounterStyle;
use style::properties::{ComputedValues, LonghandId};
use style::servo_arc::Arc;
use style::values::generics::counters::{GenericContent, GenericContentItem as Item};
use style::Atom;

use crate::content_images::Contents;
use crate::counter_styles::Names;
use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeId, NodeKind, RealmArena, AFTER, BEFORE, CHECKMARK, MARKER, PICKER_ICON};
use crate::style::StyleEngine;


// The texts of a pass over the tree: each generated box whose text reads a counter or the quote depth, by its element and
// which box — and the walk epoch it was made at, which it stands for as long as nothing in the tree is stamped later.
#[derive(Default)]
pub(crate) struct Counted {
    pub(crate) walked: u64,
    pub(crate) texts: FxHashMap<(NodeId, usize), Contents>,
}

// Does a `content` read the document around it — a counter, or the quote depth?
pub(crate) fn reads_tree<I>(content: &GenericContent<I>) -> bool {
    let GenericContent::Items(items) = content else { return false };
    items.items[..items.alt_start.min(items.items.len())]
        .iter()
        .any(|i| matches!(i, Item::Counter(..) | Item::Counters(..) | Item::OpenQuote | Item::CloseQuote | Item::NoOpenQuote | Item::NoCloseQuote))
}

// What a list item's marker is (CSS Lists 3 §3.1): its `::marker`'s `content`, the `list-style-type`'s representation
// of its `list-item` counter, or none at all — or its `list-style-image`, in place of that type where it is an image: one
// that has not loaded, or cannot be, is none (§3.2).
pub(crate) enum Marker<'s> {
    None,
    Image,
    Content(Arc<ComputedValues>),
    Type(&'s CounterStyle),
}
// (…its `::marker` style asked for only where a page's rule styles one: else its `content` is `normal`)
pub(crate) fn marker_of<'s>(arena: &RealmArena, engine: Option<&StyleEngine>, item_id: NodeId, item: &'s ComputedValues, walked: u64) -> Marker<'s> {
    if engine.is_some_and(StyleEngine::marker_ruled) {
        let marker = marker_style(arena, engine, item_id, walked);
        match marker.as_ref().map(|m| &m.get_counters().content) {
            Some(GenericContent::None) => return Marker::None,
            Some(GenericContent::Items(_)) => return Marker::Content(marker.unwrap()),
            _ => {}
        }
    }
    let image = &item.get_list().list_style_image;
    if !matches!(image, style::values::computed::Image::None) && crate::paint::natural_size(arena, image).is_some() {
        return Marker::Image;
    }
    match &item.get_list().list_style_type.0 {
        CounterStyle::None => Marker::None,
        style => Marker::Type(style),
    }
}
impl Marker<'_> {
    // Does what it writes read the document around it — a counter (the `list-item` one, for a counter style that writes
    // its value), or the quote depth?
    pub(crate) fn reads_tree(&self, names: &Names) -> bool {
        match self {
            Marker::None | Marker::Image => false,
            Marker::Content(m) => reads_tree(&m.get_counters().content),
            Marker::Type(style) => crate::counter_styles::depends_on_value(style, names),
        }
    }
}
// The counter styles the names of `longhand` name, `style`'s — the element's own or its generated box's
// (`StyleEngine::counter_styles_named`).
pub(crate) fn names<'e>(arena: &RealmArena, engine: Option<&'e StyleEngine>, element: NodeId, style: &ComputedValues, longhand: LonghandId) -> Names<'e> {
    engine.map_or_else(Names::default, |engine| engine.counter_styles_named(arena, element, style, longhand))
}
// What a marker of a counter style writes for its item's `list-item` counter at `value`, its suffix included.
pub(crate) fn type_text(style: &CounterStyle, item: &ComputedValues, value: i64, names: &Names) -> Vec<u16> {
    let rtl = !item.writing_mode.is_bidi_ltr();
    crate::counter_styles::marker_text(style, value, rtl, names).encode_utf16().collect()
}
// A list item's `::marker` style: the one a walk computed at or after the item's last stamp (`RealmArena::marker_styles`),
// else computed now and kept with the epoch of the walk that asks — the style engine keeps none of a marker no rule
// styles, and computing one is a cascade of its own.
pub(crate) fn marker_style(arena: &RealmArena, engine: Option<&StyleEngine>, item: NodeId, walked: u64) -> Option<Arc<ComputedValues>> {
    let stamp = arena.get(item).map_or(u64::MAX, |n| n.stamp.get());
    if let Some((_, style)) = arena.marker_styles.borrow().get(&item).filter(|(at, _)| stamp <= *at) {
        return style.clone();
    }
    let style = engine.and_then(|engine| engine.marker_style(arena, item));
    arena.marker_styles.borrow_mut().insert(item, (walked, style.clone()));
    style
}
// Is the box under style containment (CSS Contain 2 §3.4)?
fn style_contained(style: &ComputedValues) -> bool {
    use style::computed_values::content_visibility::T as ContentVisibility;
    use style::values::computed::{Contain, ContainerType};
    let b = style.get_box();
    b.contain.contains(Contain::STYLE) || b.container_type.intersects(ContainerType::SIZE | ContainerType::INLINE_SIZE) || b.content_visibility != ContentVisibility::Visible
}

// A counter instance: its name, the depth of the box that made it (its siblings share it), its value, and whether it is
// reversed.
struct Instance {
    name: Atom,
    depth: u32,
    value: i64,
    reversed: bool,
}

struct Pass<'a> {
    arena: &'a RealmArena,
    engine: Option<&'a StyleEngine>,
    walked: u64,
    counters: Vec<Instance>,
    // (…the depths of the boxes under style containment the pass is inside, innermost last)
    contained: Vec<u32>,
    quote_depth: u32,
    texts: FxHashMap<(NodeId, usize), Contents>,
}

// The texts of the generated boxes under `root`, the page's: those of the pass made before, where nothing in the tree has been
// stamped since (`Counted::walked`), else of one made now, at the epoch `walked` gives.
pub(crate) fn counted(arena: &RealmArena, engine: Option<&StyleEngine>, root: NodeId, walked: impl FnOnce() -> u64) -> Rc<Counted> {
    let stamp = arena.get(root).map_or(u64::MAX, |n| n.stamp.get());
    if let Some(kept) = arena.counted.borrow().as_ref().filter(|c| stamp <= c.walked) {
        return kept.clone();
    }
    let made = count(arena, engine, root, walked());
    *arena.counted.borrow_mut() = Some(made.clone());
    made
}
// The texts of every generated box under `root` that reads the tree (`Counted`), made by one pass over it in tree order.
fn count(arena: &RealmArena, engine: Option<&StyleEngine>, root: NodeId, walked: u64) -> Rc<Counted> {
    let mut pass = Pass { arena, engine, walked, counters: Vec::new(), contained: Vec::new(), quote_depth: 0, texts: FxHashMap::default() };
    pass.element(root, 0);
    Rc::new(Counted { walked, texts: pass.texts })
}

impl Pass<'_> {
    fn element(&mut self, id: NodeId, depth: u32) {
        let Some(style) = crate::style::primary_style(self.arena, id) else { return };
        let display = style.get_box().clone_display();
        if display.is_none() {
            return;
        }
        let list_item = crate::walk::is_list_item(self.arena, id, &style);
        let contained = style_contained(&style).then(|| {
            self.contained.push(depth);
            self.quote_depth
        });
        self.apply(&style, depth, list_item, Some(id));
        // (…then what it holds, in tree order: its `::checkmark`, its `::marker`, its `::before`, its children, its
        // `::after`, its `::picker-icon`)
        let generates = crate::walk::generates_content(self.arena, id);
        if generates && !self.arena.part_styles.borrow().is_empty() {
            self.pseudo(id, CHECKMARK, depth + 1);
        }
        if list_item && generates {
            self.marker(id, &style, depth + 1);
        }
        if generates {
            self.pseudo(id, BEFORE, depth + 1);
        }
        // (…a replaced element or a control lays out none of its children: a `<video>`'s fallback content counts nothing,
        // an `<object>`'s it renders does, and an `<svg>`'s `<foreignObject>`s)
        if let Some(node) = self.arena.get(id).filter(|n| !crate::walk::replaced_or_control(self.arena, id, n)) {
            for &c in crate::geometry::flat_children(self.arena, node) {
                if self.arena.get(c).is_some_and(|n| n.kind == NodeKind::Element) {
                    on_deep_stack(|| self.element(c, depth + 1));
                }
            }
        } else if self.arena.get(id).is_some_and(crate::svg_geometry::is_viewport) {
            for object in crate::svg_geometry::foreign_objects(self.arena, id) {
                on_deep_stack(|| self.element(object, depth + 1));
            }
        }
        if generates {
            self.pseudo(id, AFTER, depth + 1);
            if !self.arena.part_styles.borrow().is_empty() {
                self.pseudo(id, PICKER_ICON, depth + 1);
            }
        }
        // (…and the instances its children made go out of scope with it)
        self.counters.retain(|c| c.depth <= depth);
        if let Some(quote_depth) = contained {
            self.contained.pop();
            self.quote_depth = quote_depth;
        }
    }

    fn pseudo(&mut self, id: NodeId, which: usize, depth: u32) {
        let Some(style) = crate::style::generated_style(self.arena, id, which) else { return };
        if !matches!(style.get_counters().content, GenericContent::Items(_)) || style.get_box().clone_display().is_none() {
            return;
        }
        self.apply(&style, depth, false, None);
        if reads_tree(&style.get_counters().content) {
            let text = self.contents(&style, id);
            self.texts.insert((id, which), text);
        }
    }

    fn marker(&mut self, id: NodeId, item: &ComputedValues, depth: u32) {
        let marker = marker_of(self.arena, self.engine, id, item, self.walked);
        if matches!(marker, Marker::None) {
            return;
        }
        // (…its own counter properties, which only a page's rule gives it)
        if self.engine.is_some_and(StyleEngine::marker_ruled) {
            if let Some(m) = marker_style(self.arena, self.engine, id, self.walked) {
                self.apply(&m, depth, false, None);
            }
        }
        let names = names(self.arena, self.engine, id, item, LonghandId::ListStyleType);
        if !marker.reads_tree(&names) {
            return;
        }
        let text = match marker {
            Marker::Content(m) => self.contents(&m, id),
            Marker::Type(style) => Contents::text(type_text(style, item, self.innermost("list-item").map_or(0, |c| c.value), &names)),
            Marker::None | Marker::Image => return,
        };
        self.texts.insert((id, MARKER), text);
    }

    // A box's counter properties applied (§4.4): its resets, its increments — a list item's implicit `list-item` one where
    // it names none (§4.6) — and its sets. `element` the element it is, none for a pseudo-element.
    fn apply(&mut self, style: &ComputedValues, depth: u32, list_item: bool, element: Option<NodeId>) {
        let counters = style.get_counters();
        let resets = &counters.counter_reset[..];
        // (…of a name reset twice, only the last: §4.2)
        for (k, pair) in resets.iter().enumerate() {
            if resets[k + 1..].iter().any(|p| p.name == pair.name) {
                continue;
            }
            let value = match (pair.is_reversed && pair.value == i32::MIN, element) {
                (false, _) => i64::from(pair.value),
                (true, Some(id)) => self.reversed_initial(&pair.name.0, id),
                (true, None) => 0,
            };
            self.instantiate(&pair.name.0, depth, value, pair.is_reversed);
        }
        let increments = &counters.counter_increment[..];
        for pair in increments.iter() {
            self.increment(&pair.name.0, depth, i64::from(pair.value));
        }
        if list_item && !increments.iter().any(|p| &*p.name.0 == "list-item") {
            let by = if self.innermost("list-item").is_some_and(|c| c.reversed) { -1 } else { 1 };
            self.increment(&Atom::from("list-item"), depth, by);
        }
        for pair in counters.counter_set.iter() {
            let at = self.instance(&pair.name.0, depth);
            self.counters[at].value = i64::from(pair.value);
        }
    }

    fn innermost(&self, name: &str) -> Option<&Instance> {
        self.counters.iter().rev().find(|c| &*c.name == name)
    }
    // The innermost instance of `name` an increment or set at `depth` changes: made at 0 where there is none (§4.2), and
    // inside the innermost box under style containment where it is outside it.
    fn instance(&mut self, name: &Atom, depth: u32) -> usize {
        // (…the depth of the contained box's children: what the pass drops as it leaves the box)
        let floor = self.contained.last().map_or(0, |&c| c + 1);
        let at = self.counters.iter().rposition(|c| c.name == *name);
        match at {
            Some(at) if self.counters[at].depth >= floor => at,
            _ => {
                self.counters.push(Instance { name: name.clone(), depth: depth.max(floor), value: 0, reversed: false });
                self.counters.len() - 1
            }
        }
    }
    fn increment(&mut self, name: &Atom, depth: u32, by: i64) {
        let at = self.instance(name, depth);
        self.counters[at].value = self.counters[at].value.saturating_add(by);
    }
    // §4.4.2: a new instance, replacing one a previous sibling (or the box itself) made. It is made BEFORE the box's own
    // increment applies, so its value is the one before it.
    fn instantiate(&mut self, name: &Atom, depth: u32, value: i64, reversed: bool) {
        if let Some(at) = self.counters.iter().rposition(|c| c.name == *name).filter(|&at| self.counters[at].depth == depth) {
            self.counters.remove(at);
        }
        self.counters.push(Instance { name: name.clone(), depth, value, reversed });
    }

    // The initial value of a reversed counter `id` makes with none of its own (§4.4.2): the increments of the boxes in its
    // scope, in tree order, negated and summed up to the first that sets it (its value counted instead), and the last of
    // them that was not zero once more — so an `<ol reversed>` of three items counts 3, 2, 1. Its scope is `id`, its
    // following siblings and their descendants, up to a box that makes an instance of the name itself, which takes the
    // rest of its own siblings with it.
    fn reversed_initial(&self, name: &Atom, id: NodeId) -> i64 {
        let mut sum = Sum { num: 0, last: 0 };
        let siblings = match crate::geometry::flat_parent(self.arena, id).and_then(|p| self.arena.get(p)) {
            Some(parent) => crate::geometry::flat_children(self.arena, parent),
            None => std::slice::from_ref(&id),
        };
        let from = siblings.iter().position(|&s| s == id).unwrap_or(0);
        let _ = self.scope_sum(name, &siblings[from..], Some(id), &mut sum);
        sum.num.saturating_add(sum.last)
    }
    // …over a run of siblings: Err where a box set the counter, which ends the count.
    fn scope_sum(&self, name: &Atom, siblings: &[NodeId], maker: Option<NodeId>, sum: &mut Sum) -> Result<(), ()> {
        for &s in siblings {
            if self.arena.get(s).is_none_or(|n| n.kind != NodeKind::Element) {
                continue;
            }
            let Some(style) = crate::style::primary_style(self.arena, s) else { continue };
            let display = style.get_box().clone_display();
            if display.is_none() {
                continue;
            }
            let counters = style.get_counters();
            if Some(s) != maker && counters.counter_reset.iter().any(|p| p.name.0 == *name) {
                return Ok(());
            }
            let explicit: Vec<i64> = counters.counter_increment.iter().filter(|p| p.name.0 == *name).map(|p| i64::from(p.value)).collect();
            let increment = if explicit.is_empty() && crate::walk::is_list_item(self.arena, s, &style) && &**name == "list-item" { -1 } else { explicit.iter().sum() };
            sum.add(-increment, counters.counter_set.iter().rev().find(|p| p.name.0 == *name).map(|p| i64::from(p.value)))?;
            if let Some(node) = self.arena.get(s) {
                on_deep_stack(|| self.scope_sum(name, crate::geometry::flat_children(self.arena, node), None, sum))?;
            }
        }
        Ok(())
    }
    // A `content`'s text: its strings, `attr()`s, counters and quote marks — none for the alternative text past `/`.
    fn contents(&mut self, style: &ComputedValues, element: NodeId) -> Contents {
        let GenericContent::Items(items) = &style.get_counters().content else { return Contents::default() };
        let names = names(self.arena, self.engine, element, style, LonghandId::Content);
        let mut out = Contents::default();
        for (at, item) in items.items[..items.alt_start.min(items.items.len())].iter().enumerate() {
            match item {
                Item::Counter(name, cs) => {
                    let value = self.innermost(&name.0).map_or(0, |c| c.value);
                    out.write(&crate::counter_styles::counter_text(cs, value, &names));
                }
                Item::Counters(name, separator, cs) => {
                    let values: Vec<i64> = self.counters.iter().filter(|c| c.name == name.0).map(|c| c.value).collect();
                    let values = if values.is_empty() { vec![0] } else { values };
                    let written: Vec<String> = values.iter().map(|&v| crate::counter_styles::counter_text(cs, v, &names)).collect();
                    out.write(&written.join(&**separator));
                }
                Item::OpenQuote => {
                    out.write(&quote(style, self.quote_depth, true));
                    self.quote_depth += 1;
                }
                Item::CloseQuote => {
                    if self.quote_depth > 0 {
                        self.quote_depth -= 1;
                        out.write(&quote(style, self.quote_depth, false));
                    }
                }
                Item::NoOpenQuote => self.quote_depth += 1,
                Item::NoCloseQuote => self.quote_depth = self.quote_depth.saturating_sub(1),
                _ => plain_contents(at, item, self.arena, element, &mut out),
            }
        }
        out
    }
}

// What the `content` item `at` is, one that reads nothing of the tree: a string, an `attr()` of `element` (its fallback where
// the element has none), or an image.
pub(crate) fn plain_contents<I>(at: usize, item: &Item<I>, arena: &RealmArena, element: NodeId, out: &mut Contents) {
    match item {
        Item::Image(_) => out.image(at),
        Item::String(s) => out.write(s),
        Item::Attr(attr) => out.write(sheet_attr(arena, element, &attr.attribute).unwrap_or(&attr.fallback)),
        _ => {}
    }
}

// The attribute of `element` that an `attr()` names `name`: in lower case for an HTML element of an HTML document, as a selector's.
pub(crate) fn sheet_attr<'a>(arena: &'a RealmArena, element: NodeId, name: &str) -> Option<&'a str> {
    let node = arena.get(element)?;
    let folds = name.bytes().any(|b| b.is_ascii_uppercase()) && node.is_html() && arena.document_mode(Some(arena.shadow_including_root(element))).1;
    if folds { node.plain_attr(&name.to_ascii_lowercase()) } else { node.plain_attr(name) }
}

// The quote mark `quotes` gives at `depth` (CSS Generated Content 3 §2.3): its pair at that depth, its last past the
// end — `auto` English's, double then single.
pub(crate) fn quote(style: &ComputedValues, depth: u32, open: bool) -> String {
    use style::values::specified::list::Quotes;
    match &style.get_list().quotes {
        Quotes::Auto => match (depth == 0, open) {
            (true, true) => "\u{201C}",
            (true, false) => "\u{201D}",
            (false, true) => "\u{2018}",
            (false, false) => "\u{2019}",
        }
        .to_owned(),
        Quotes::QuoteList(list) => list.0.get((depth as usize).min(list.0.len().saturating_sub(1))).map_or_else(String::new, |q| (if open { &q.opening } else { &q.closing }).to_string()),
    }
}

// The running count `reversed_initial` makes.
struct Sum {
    num: i64,
    last: i64,
}
impl Sum {
    fn add(&mut self, negated: i64, set: Option<i64>) -> Result<(), ()> {
        if negated != 0 {
            self.last = negated;
        }
        if let Some(v) = set {
            self.num = self.num.saturating_add(v);
            return Err(());
        }
        self.num = self.num.saturating_add(negated);
        Ok(())
    }
}

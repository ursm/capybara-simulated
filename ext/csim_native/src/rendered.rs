// What of a document is RENDERED, and the text it renders: whether a node is shown at all (the question every visibility
// filter, geometry read and `checkVisibility()` asks), and HTML's rendered text collection — `innerText`, and the visible
// text a driver reads off a node. Both read the style engine's values over the arena; neither lays anything out.

use rustc_hash::FxHashMap;

use crate::casing::{cased_text, text_ends_in_word, Language};
use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};
use crate::sprites::AskedFor;
use crate::style::{primary_style, StyleEngine};
use crate::subresource_plan::{J_CSS_IMAGE, J_CSS_MASK};
use crate::walk::WalkDisplay;
use style::properties::{ComputedValues, LonghandId};
use style::rule_tree::CascadeOrigin;
use style::values::computed::text::TextTransform;
use style::values::specified::box_::{Display, DisplayInside, DisplayOutside};

// Elements whose child content is FALLBACK, shown only by a browser that cannot render the element itself, which this
// one can: their children generate no boxes and contribute no text — the element is all of it, drawing its own bitmap
// or widget (the layout walk lays each out as a leaf: walk.rs `replaced_or_control`). `<object>` joins them only while it
// is not showing its fallback (`renders_object_fallback`).
// (…and the children a script put in an `<img>`, an `<input>` or a `<wbr>`)
const FALLBACK_ONLY_TAGS: [&str; 11] = ["canvas", "iframe", "frame", "embed", "video", "audio", "progress", "meter", "img", "input", "wbr"];
// Block-shaped tags, which the caret and the editing commands ask about (the rendered text asks an element's display).
const BLOCK_TAGS: [&str; 32] = [
    "address", "article", "aside", "blockquote", "dd", "div", "dl", "dt", "figcaption", "figure", "footer", "form", "h1",
    "h2", "h3", "h4", "h5", "h6", "header", "hr", "li", "main", "nav", "ol", "p", "pre", "section", "table", "tbody",
    "tfoot", "thead", "tr",
];
// …and "ul", which the array above has no room for in its fixed size: asked beside it.
// A REPLACED inline (or a control) is one box of its own, so it does not join the collapsible white space on either side
// of it into one run: `abc <img> def` keeps both spaces (Chrome), where `abc <span></span> def` keeps one.
const REPLACED_INLINE_TAGS: [&str; 15] = [
    "img", "video", "canvas", "iframe", "embed", "object", "input", "select", "textarea", "button", "audio", "svg", "math", "progress", "meter",
];

fn tag(n: &NodeData) -> &str {
    &n.local_name
}
pub(crate) fn is_block_tag(t: &str) -> bool {
    BLOCK_TAGS.contains(&t) || t == "ul"
}

// …an element whose content is fallback: one of `FALLBACK_ONLY_TAGS`, or an `<object>` not showing its own — or replaced by
// the image its `content` is (content_images.rs).
fn has_fallback_only_content(arena: &RealmArena, n: &NodeData) -> bool {
    FALLBACK_ONLY_TAGS.contains(&tag(n)) || (tag(n) == "object" && !renders_object_fallback(arena, n)) || n.shows_image.get()
}
fn is_replaced_inline(n: &NodeData) -> bool {
    REPLACED_INLINE_TAGS.contains(&tag(n)) || n.shows_image.get()
}
// Whether an `<object>` shows its fallback content (HTML's object processing model): it has no resource of its own —
// no `data`, or an empty one — or its resource failed to load (`STATE_OBJECT_FALLBACK`).
pub(crate) fn object_shows_fallback(n: &NodeData) -> bool {
    n.plain_attr("data").is_none_or(str::is_empty) || n.state & crate::dom::STATE_OBJECT_FALLBACK != 0
}
// …and renders its CHILDREN — any element, or text that is not CSS white space (an NBSP or an em space is fallback
// content): one with no fallback content to show is a replaced box still.
pub(crate) fn renders_object_fallback(arena: &RealmArena, n: &NodeData) -> bool {
    if !object_shows_fallback(n) {
        return false;
    }
    n.children.iter().filter_map(|&c| arena.get(c)).any(|c| {
        c.kind == NodeKind::Element || (c.kind == NodeKind::Text && c.data.iter().any(|&u| !matches!(u, 0x20 | 0x09 | 0x0A | 0x0D | 0x0C)))
    })
}
// Elements no UA renders, whatever the page declares: a hidden `<input>`, an `<audio>` with no controls, and an `<embed>`
// of nothing (dom.rs `embeds_nothing`).
fn ua_not_rendered(n: &NodeData) -> bool {
    match tag(n) {
        "input" => n.plain_attr("type").is_some_and(|t| t.eq_ignore_ascii_case("hidden")),
        "audio" => n.plain_attr("controls").is_none(),
        "embed" => n.embeds_nothing(),
        _ => false,
    }
}

// What is SKIPPED (CSS Contain 2 §4, "skips its contents"): laid out and measured, but neither painted nor hit nor found —
// the contents of a box whose `content-visibility` hides them (a `hidden=until-found`'s and those of a closed `<details>`'s
// `::details-content` among them), or is `auto` away from the viewport (content_visibility.rs). Chrome paints none of either and
// measures both. Each node's answer kept for as long as one pass asks.
#[derive(Default)]
pub(crate) struct Skipped {
    boxes: FxHashMap<NodeId, bool>,
    contents: FxHashMap<NodeId, bool>,
    // …and whether each box is one an ellipsis takes the place of, or in one (`elide`): empty where there is none.
    elided: FxHashMap<NodeId, bool>,
}

impl RealmArena {
    // Whether box `id` is hidden, and all it holds, whatever its `visibility` says: by its `position-visibility`, or as a ruby
    // annotation that is.
    pub(crate) fn hides(&self, id: NodeId) -> bool {
        self.anchors.hides(id) || self.get(id).and_then(|n| crate::geometry::laid(self, n)).is_some_and(|b| b.hidden)
    }
}
impl Skipped {
    // An ellipsis takes the place of box `id`, and of what it holds but the boxes placed by one it is in (Chrome and Firefox).
    pub(crate) fn elide(&mut self, id: NodeId) {
        self.elided.insert(id, true);
    }
    fn is_elided(&mut self, arena: &RealmArena, id: NodeId) -> bool {
        if self.elided.is_empty() {
            return false;
        }
        if let Some(&elided) = self.elided.get(&id) {
            return elided;
        }
        let placed = arena.get(id).filter(|n| crate::geometry::laid(arena, n).is_some_and(|b| b.out_of_flow != 0));
        let around = placed.map_or_else(|| crate::geometry::flat_parent(arena, id), |n| n.containing_block);
        let elided = around.is_some_and(|around| on_deep_stack(|| self.is_elided(arena, around)));
        self.elided.insert(id, elided);
        elided
    }
    // Whether `id` — an element, a generated box, a text — is in skipped contents, or a box hidden for where its anchor is.
    pub(crate) fn node(&mut self, arena: &RealmArena, id: NodeId) -> bool {
        self.is_hidden(arena, id) || self.is_elided(arena, id)
    }
    fn is_hidden(&mut self, arena: &RealmArena, id: NodeId) -> bool {
        if let Some(&hidden) = self.boxes.get(&id) {
            return hidden;
        }
        let hidden = arena.hides(id) || crate::geometry::flat_parent(arena, id).is_some_and(|p| skips(arena, p) || on_deep_stack(|| self.is_hidden(arena, p)));
        self.boxes.insert(id, hidden);
        hidden
    }
    // …and whether what `el` holds of its own — its text, its runs — is: where it skips its contents, or is skipped.
    pub(crate) fn contents_of(&mut self, arena: &RealmArena, el: NodeId) -> bool {
        if let Some(&skipped) = self.contents.get(&el) {
            return skipped;
        }
        let skipped = skips(arena, el) || self.node(arena, el);
        self.contents.insert(el, skipped);
        skipped
    }
}
// Whether `el` skips its contents (content_visibility.rs)…
pub(crate) fn skips(arena: &RealmArena, el: NodeId) -> bool {
    primary_style(arena, el).is_some_and(|style| crate::content_visibility::skips(arena, el, &style))
}
// …or hides them, wherever the user looks.
pub(crate) fn hides_contents(arena: &RealmArena, el: NodeId) -> bool {
    primary_style(arena, el).is_some_and(|style| crate::content_visibility::hides(arena, el, &style))
}

// Is `id` RENDERED — an element of a connected document with a box: in no frame that has none, no `display: none` up its
// flat tree (the engine's `shown`), no fallback-content ancestor, no slot that does not take it; with
// `honour_skips`, not SKIPPED either (`Skipped`: laid out, but `checkVisibility()` false); and unless
// `ignore_visibility`, not hidden by `visibility`. `rendered_at`: a node the caller already reached through rendered
// ancestors, where the walk stops.
pub(crate) fn rendered(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, ignore_visibility: bool, honour_skips: bool, rendered_at: Option<NodeId>, now: f64) -> bool {
    !arena.window_viewport.unrendered() && rendered_in_document(engine, arena, id, ignore_visibility, honour_skips, rendered_at, now)
}
// …as far as its document says, whatever frame that is in: what a driver reads the text of an element by, as it asks
// whether one is displayed (displayed.rs) — Chrome's atoms tell a frame hidden since it was switched to no other way.
fn rendered_in_document(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, ignore_visibility: bool, honour_skips: bool, rendered_at: Option<NodeId>, now: f64) -> bool {
    let Some(el) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { return false };
    if ua_not_rendered(el) {
        return false;
    }
    let shown = engine.shown(arena, id, now);
    if shown == 0 {
        return false;
    }
    let mut cur = id;
    let connected = loop {
        if Some(cur) == rendered_at {
            return true;
        }
        let Some(n) = arena.get(cur) else { return false };
        match n.kind {
            NodeKind::Document => break true,
            NodeKind::Element => {
                if cur != id && has_fallback_only_content(arena, n) {
                    return false;
                }
                // (…nor in SVG content its conditional processing excludes, an `<svg>` whose `display` computes to `none`, or
                // what is never drawn where it is; nor in the top layer from contents that are hidden)
                if crate::svg_geometry::unrendered(arena, n)
                    || crate::content_visibility::hidden_from_top_layer(arena, cur)
                    || crate::svg_geometry::is_svg(n) && crate::svg_geometry::undisplayed(arena, cur, n, primary_style(arena, cur).as_deref())
                {
                    return false;
                }
                if honour_skips && cur != id && hides_contents(arena, cur) {
                    return false;
                }
            }
            _ => {}
        }
        // (…a shadow root goes on at its host, and a generated box at its originating element)
        let Some(p) = n.parent.or(n.host).or(n.generated_of.map(|(origin, _)| origin)) else { break false };
        let pn = arena.get(p);
        // (…and a host's light child up the FLAT tree, through the slot it is assigned to — none, and it renders nowhere)
        if (pn.is_some_and(|pn| pn.shadow_root.is_some()) || n.assigned_slot.is_some()) && n.kind == NodeKind::Element && n.generated_of.is_none() {
            match n.assigned_slot.filter(|&s| arena.get(s).is_some()) {
                Some(slot) => cur = slot,
                None => return false,
            }
            continue;
        }
        // (…and a slot's own children are its FALLBACK, rendered only while nothing is assigned to it)
        if pn.is_some_and(|pn| pn.is_html_named("slot") && !pn.assigned.is_empty()) {
            return false;
        }
        cur = p;
    };
    connected && (ignore_visibility || shown != 2)
}

// Does `el` generate a box the rendered-text walk descends? No fallback content, nor one no UA renders;
// shown by the engine and not skipping its contents — whose text renders nothing, not even the breaks around it
// (Chrome: "A||" for `A|<div hidden=until-found>uf</div>|`). `visibility` is the walk's own, per node.
pub(crate) fn generates_text_box(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, n: &NodeData, now: f64) -> bool {
    if has_fallback_only_content(arena, n) || ua_not_rendered(n) || crate::svg_geometry::unrendered(arena, n) {
        return false;
    }
    engine.shown(arena, id, now) != 0 && !hides_contents(arena, id)
}
// …and does the frame `el` generate one, whatever is in it? (…none at `display: contents`)
pub(crate) fn generates_frame_box(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, now: f64) -> bool {
    engine.shown(arena, id, now) != 0 && crate::style::primary_style(arena, id).is_some_and(|s| !s.get_box().clone_display().is_contents())
}

// The `white-space` modes, by the three behaviours the walk asks about.
#[derive(Clone, Copy, PartialEq)]
enum Ws {
    Normal,
    Nowrap,
    Pre,
    PreWrap,
    PreLine,
    BreakSpaces,
}
impl Ws {
    fn preserving(self) -> bool {
        matches!(self, Ws::Pre | Ws::PreWrap | Ws::PreLine | Ws::BreakSpaces)
    }
}
// An element's own `white-space` keyword — None where its longhands make a combination no keyword names, which keeps the
// mode it inherits.
fn own_ws(style: &ComputedValues) -> Option<Ws> {
    use style::computed_values::text_wrap_mode::T as Wrap;
    use style::computed_values::white_space_collapse::T as Collapse;
    let t = style.get_inherited_text();
    Some(match (t.white_space_collapse, t.text_wrap_mode == Wrap::Wrap) {
        (Collapse::Collapse, true) => Ws::Normal,
        (Collapse::Collapse, false) => Ws::Nowrap,
        (Collapse::Preserve, false) => Ws::Pre,
        (Collapse::Preserve, true) => Ws::PreWrap,
        (Collapse::PreserveBreaks, true) => Ws::PreLine,
        (Collapse::BreakSpaces, true) => Ws::BreakSpaces,
        _ => return None,
    })
}
// …and the mode in force AT `id`, up its ancestors.
fn inherited_ws(arena: &RealmArena, id: Option<NodeId>) -> Ws {
    let mut at = id;
    while let Some(n) = at {
        if let Some(ws) = primary_style(arena, n).as_deref().and_then(own_ws) {
            return ws;
        }
        at = arena.get(n).and_then(|d| d.parent);
    }
    Ws::Normal
}
impl StyleEngine {
    // The `white-space` keyword a page gives what is in `id`: its nearest ancestor's or its own, or the initial one; none
    // where the user agent's sheet does (a `<pre>`'s, a `<textarea>`'s), or no keyword says it.
    pub(crate) fn page_white_space(&self, arena: &RealmArena, id: NodeId) -> Option<&'static str> {
        let says = std::iter::successors(Some(id), |&n| arena.parent_of(n)).find_map(|n| self.white_space_origin(arena, n));
        if says == Some(CascadeOrigin::UA) {
            return None;
        }
        let element = std::iter::successors(Some(id), |&n| arena.parent_of(n)).find(|&n| arena.is_element(n))?;
        Some(match own_ws(&*primary_style(arena, element)?)? {
            Ws::Normal => "normal",
            Ws::Nowrap => "nowrap",
            Ws::Pre => "pre",
            Ws::PreWrap => "pre-wrap",
            Ws::PreLine => "pre-line",
            Ws::BreakSpaces => "break-spaces",
        })
    }
    // What says an element's `white-space`, a rule's origin or its `style`'s; none where it inherits it.
    fn white_space_origin(&self, arena: &RealmArena, id: NodeId) -> Option<CascadeOrigin> {
        let style = primary_style(arena, id)?;
        // (…either of the longhands it is read from: the user agent's sheet gives a `<select>` `text-wrap-mode` alone)
        self.declaring_level(&style, &[LonghandId::WhiteSpaceCollapse, LonghandId::TextWrapMode]).map(|level| level.origin())
    }
}
// Whether a text child of `parent` collapses its white space (the mode in force there keeps none of it).
pub(crate) fn collapses_white_space(arena: &RealmArena, parent: Option<NodeId>) -> bool {
    !inherited_ws(arena, parent).preserving()
}
// …and whether it collapses its spaces: `pre-line`, which keeps its line feeds, too.
pub(crate) fn collapses_spaces(arena: &RealmArena, parent: Option<NodeId>) -> bool {
    let ws = inherited_ws(arena, parent);
    !ws.preserving() || ws == Ws::PreLine
}
// Does `id`'s `visibility` hide it — its own computed one where the engine styles it, else what it `inherited`?
pub(crate) fn hides_by_visibility(arena: &RealmArena, id: NodeId, inherited: bool) -> bool {
    use style::computed_values::visibility::T as Visibility;
    match primary_style(arena, id) {
        Some(s) => s.get_inherited_box().visibility != Visibility::Visible,
        None => inherited,
    }
}
fn text_transform(arena: &RealmArena, id: Option<NodeId>) -> TextTransform {
    id.and_then(|id| primary_style(arena, id)).map_or(TextTransform::none(), |s| s.get_inherited_text().text_transform)
}
// What is beside `id` in `slot`, which it is assigned to.
pub(crate) fn beside_in_slot(arena: &RealmArena, slot: NodeId, id: NodeId, step: isize) -> Option<NodeId> {
    let taken = &arena.get(slot)?.assigned;
    taken.get(taken.iter().position(|&n| n == id)?.checked_add_signed(step)?).copied()
}
// Where among `siblings`, `parent`'s children, `id` is — found from where the one asked of before it was: each of many asks.
fn place_among(places: &mut FxHashMap<NodeId, usize>, parent: NodeId, siblings: &[NodeId], id: NodeId) -> Option<usize> {
    let seen = places.get(&parent).map_or(0, |&k| k.min(siblings.len()));
    let place = siblings[seen..].iter().position(|&c| c == id).map(|k| seen + k).or_else(|| siblings.iter().position(|&c| c == id))?;
    places.insert(parent, place);
    Some(place)
}

// Whether the line that `id`, a box out of the flow, is written on has more in the flow after it.
fn line_goes_on(arena: &RealmArena, id: NodeId, places: &mut FxHashMap<NodeId, usize>) -> bool {
    let mut at = id;
    while let Some((parent, node)) = arena.parent_of(at).and_then(|p| Some((p, arena.get(p)?))) {
        let Some(place) = place_among(places, parent, &node.children, at) else { return false };
        if let Some(goes_on) = node.children[place + 1..].iter().find_map(|&c| on_line(arena, c)) {
            return goes_on;
        }
        if !primary_style(arena, parent).is_some_and(|s| WordBox::of(&s, false) == Some(WordBox::Inline)) {
            return false;
        }
        at = parent;
    }
    false
}
// …and whether what `id` starts with is on the line before it, or ends that: None where it is nothing to it.
fn on_line(arena: &RealmArena, id: NodeId) -> Option<bool> {
    let node = arena.get(id)?;
    match node.kind {
        NodeKind::Text => {
            let preserved = || arena.parent_of(id).and_then(|p| primary_style(arena, p)).and_then(|s| own_ws(&s)).is_some_and(Ws::preserving);
            (node.data.iter().any(|&u| !is_collapsible_ws(u)) || !node.data.is_empty() && preserved()).then_some(true)
        }
        NodeKind::Element => match WordBox::of(&*primary_style(arena, id)?, false)? {
            WordBox::Apart => Some(!block_display(arena, id)),
            WordBox::Inline if is_line_break(arena, id) => Some(false),
            WordBox::Inline if is_replaced_inline(node) => Some(true),
            WordBox::Inline => on_deep_stack(|| node.children.iter().find_map(|&c| on_line(arena, c))),
        },
        _ => None,
    }
}

// What a box is to the words around it: a part of them, or `Apart` from them, where they end — a block, an item, a cell, an
// atomic inline. None for one that is nothing to them: not rendered, or out of the flow.
#[derive(PartialEq)]
enum WordBox {
    Inline,
    Apart,
}
impl WordBox {
    // (…`item`: a flex or grid container's, which does not float)
    fn of(style: &ComputedValues, item: bool) -> Option<WordBox> {
        use style::computed_values::{float::T as Float, position::T as Position};
        let b = style.get_box();
        let display = b.clone_display();
        if display.is_contents() {
            return Some(WordBox::Inline);
        }
        if display.is_none() || matches!(b.clone_position(), Position::Absolute | Position::Fixed) || !item && b.clone_float() != Float::None {
            return None;
        }
        let inline = matches!(display.outside(), DisplayOutside::Inline) && matches!(display.inside(), DisplayInside::Flow);
        Some(if inline { WordBox::Inline } else { WordBox::Apart })
    }
}

// Who the rendered text is read for: a driver, which reads an element's by the styles of elements alone (WebDriver's atoms, a
// `::first-letter`'s `text-transform` none of them); `innerText`; the selection's stringifier (Selection API: "the rendered
// text"), which reads nothing unselectable — a `user-select: none`'s, an inert node's — Chrome and Firefox; or a copy,
// which besides reads the flat tree, an image as its `alt`, and the text without its `text-transform`, a no-break space a
// plain one (Chrome's and Firefox's; Firefox's stringifier too but for the flat tree, not Chrome's).
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Reading {
    Driver,
    InnerText,
    Selection,
    Copy,
}
impl Reading {
    fn is_selected(self) -> bool {
        matches!(self, Reading::Selection | Reading::Copy)
    }
}

// The rendered text collection's state, which STREAMS across the walk: whether a collapsible space renders depends on
// what was emitted before it, across siblings and across nesting.
struct Walk<'a> {
    engine: &'a mut StyleEngine,
    arena: &'a RealmArena,
    now: f64,
    root: NodeId,
    // (…the range it reads, where it reads one: what is outside it none of its text, nor its breaks)
    clip: Option<((NodeId, u32), (NodeId, u32))>,
    // (…the tree the range is in: a shadow tree a host in the range renders, whole)
    clip_root: Option<NodeId>,
    reading: Reading,
    // (…each element's used `user-select` none, as the walk of a selection has found it)
    selectable: FxHashMap<NodeId, bool>,
    // Nothing rendered yet: a leading collapsible space is dropped.
    at_start: bool,
    // …and the one written last is to go (`break_unseen`).
    drops_space: bool,
    // The last thing rendered was a collapsible space, or a line break: one after it renders nothing.
    ends_collapsible: bool,
    // (…and that space was in something not read, whatever the text read ends with)
    ends_unseen: bool,
    // A required break comes before whatever is collected next.
    break_pending: bool,
    // Anything at all has been rendered.
    any_rendered: bool,
    // White space comes after where a selection starts (`start_edge`).
    start_spaced: bool,
    // The breaks before the blocks with no text that come after the last text of a selection.
    textless: u32,
    // What the last collected node produced beyond its text: whether it is only collapsible white space, and the
    // required line breaks it owes its parent before its content (a block that starts it, through the inlines around it)
    // and after (one that ends it) — HTML's "required line break count" items, which merge into the parent's own.
    last_collapsible_only: bool,
    last_leading: u32,
    last_owed: u32,
    // (…and, in an `innerText`, whether the line it started on goes on past the first, and what `collect` has of the line it
    // ends on: whether something is on it, and white space after that — `line_goes_on`)
    last_goes_on: bool,
    last_line: (bool, bool),
    // Whether the line goes on past the box out of the flow asked of last, until something in the flow comes.
    goes_on: Option<bool>,
    // Whether a host's light child renders, and hidden, per slot: 0 not rendered, 1 visible, 2 visibility-hidden.
    slots: FxHashMap<NodeId, u8>,
    // For `capitalize` (`starts_in_word`): the text asked of last and whether it ends inside a word, and where among its
    // siblings a node was found last, by its parent.
    word_end: Option<(NodeId, bool)>,
    places: FxHashMap<NodeId, usize>,
}

const SPACE: u16 = 0x20;
const NEWLINE: u16 = 0x0A;
// An end of a selection (`Walk::edge`) while its text is read: the line breaks between the block it is in and the other text
// selected are the selection's (Chrome, Firefox) — from the start of an item to that of the next is `item\n`.
const EDGE: u16 = 0xFFFF;
pub(crate) fn is_collapsible_ws(u: u16) -> bool {
    matches!(u, 0x20 | 0x09 | 0x0A | 0x0D)
}
fn is_js_space(u: u16) -> bool {
    char::from_u32(u32::from(u)).is_some_and(char::is_whitespace) || u == 0xFEFF
}

fn is_blank(text: &[u16]) -> bool {
    text.iter().all(|&u| is_js_space(u))
}

// Whether `id` is an option of a drop-down that is closed, or a group of them: nothing of it is rendered.
fn in_closed_drop_down(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.is_html_named("option") || n.is_html_named("optgroup"))
        && arena.html_ancestor(id, "select", false).is_some_and(|select| !arena.is_list_box(select) && !arena.picker_of(select).is_some_and(|picker| is_open(arena, picker)))
}
fn is_open(arena: &RealmArena, picker: NodeId) -> bool {
    primary_style(arena, picker).is_some_and(|s| !s.get_box().clone_display().is_none())
}

// The options of a customizable select whose text is read as a line of each, `id` being that select, one of them or a group of
// them: what an option's own boxes are is no matter (Chrome), nor, in a closed picker, that it has none — a native one's have
// their style to be read by.
fn options_as_lines(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, now: f64) -> Option<Vec<NodeId>> {
    let node = arena.get(id)?;
    let option = node.is_html_named("option");
    let select = if node.is_html_named("select") {
        id
    } else if option || node.is_html_named("optgroup") {
        arena.html_ancestor(id, "select", false)?
    } else {
        return None;
    };
    let picker = arena.picker_of(select)?;
    if engine.shown(arena, select, now) == 0 {
        return None;
    }
    if is_open(arena, picker) {
        return (option && generates_box(arena, id)).then(|| vec![id]);
    }
    if option {
        return Some(vec![id]);
    }
    Some(arena.list_of_options(select).into_iter().filter(|&o| arena.html_ancestor(o, &node.local_name, false) == Some(id)).collect())
}

impl Walk<'_> {
    // A drop-down's options (`options_as_lines`), each a line of its own.
    fn lines_of(&mut self, options: &[NodeId], transform: TextTransform) -> Vec<u16> {
        let mut out = Vec::new();
        for (i, &option) in options.iter().enumerate() {
            if i > 0 {
                out.push(NEWLINE);
            }
            (self.at_start, self.break_pending) = (true, false);
            let mut line = self.text(option, &self.arena.text_content(option), transform, true, Ws::Normal);
            if self.ends_collapsible && line.last() == Some(&SPACE) {
                line.pop();
            }
            out.append(&mut line);
        }
        (self.last_leading, self.last_owed, self.last_collapsible_only) = (1, 1, out.is_empty());
        out
    }
    // Whether the text `node` is right in a select, or in a group of its options, which render those alone (HTML's rendered
    // text collection) — but a group asked itself gives its text, as a customizable select's picker does (Chrome, Firefox).
    fn is_beside_options(&self, node: &NodeData) -> bool {
        let select = node.parent.and_then(|p| {
            let parent = self.arena.get(p)?;
            if parent.is_html_named("optgroup") && (p != self.root || self.reading.is_selected()) { self.arena.html_ancestor(p, "select", false) } else { parent.is_html_named("select").then_some(p) }
        });
        select.is_some_and(|select| self.arena.picker_of(select).is_none())
    }
    // What `read` reads is on the line, and none of the text read.
    fn pass_over(&mut self, read: impl FnOnce(&mut Self) -> Vec<u16>) {
        let rendered = self.any_rendered;
        if !read(self).is_empty() {
            self.ends_unseen = true;
        }
        (self.any_rendered, self.last_collapsible_only) = (rendered, true);
        (self.last_leading, self.last_owed) = (0, 0);
    }
    // What the text node `id` has of the text read.
    fn own_text(&mut self, id: NodeId, node: &NodeData, transform: TextTransform, ws: Ws, hidden: bool) -> Vec<u16> {
        let arena = self.arena;
        if hidden {
            // (…its space on the line all the same: `a <i style="visibility:hidden">b</i> c` is `a  c`)
            if self.reading == Reading::InnerText {
                self.pass_over(|walk| walk.node_text(id, &node.data, 0..node.data.len(), transform, ws));
            }
            return Vec::new();
        }
        if self.reading.is_selected() && node.parent.filter(|&p| arena.is_element(p)).is_some_and(|p| unselectable(arena, p, &mut self.selectable)) {
            return Vec::new();
        }
        let Some(((start, from), (end, to))) = self.clip else { return self.node_text(id, &node.data, 0..node.data.len(), transform, ws) };
        let (from, to) = (if start == id { from as usize } else { 0 }, if end == id { to as usize } else { node.data.len() });
        let from = from.min(node.data.len());
        let mut text = self.node_text(id, &node.data, from..to.clamp(from, node.data.len()), transform, ws);
        // (…a U+FFFF of the page's own three times, so that `without_edges` tells it from the two ends)
        if text.contains(&EDGE) {
            text = text.into_iter().flat_map(|u| std::iter::repeat_n(u, if u == EDGE { 3 } else { 1 })).collect();
        }
        text
    }
    // A node's rendered text (`collectText`). `hidden`: whether THIS node's `visibility` hides it — a hidden node
    // contributes its CHILDREN's items and nothing of its own: no text, no `<br>` newline, no required breaks.
    fn collect(&mut self, id: NodeId, transform: TextTransform, ws: Ws, hidden: bool) -> Vec<u16> {
        self.last_collapsible_only = true;
        self.last_leading = 0;
        self.last_owed = 0;
        self.last_goes_on = false;
        self.last_line = (false, false);
        let arena = self.arena;
        let Some(node) = arena.get(id) else { return Vec::new() };
        if node.kind == NodeKind::Text {
            if self.reading != Reading::Driver && self.is_beside_options(node) {
                return Vec::new();
            }
            let [starts, ends] = self.edges_in(id, &node.data, hidden);
            let mut out = Vec::new();
            if starts {
                self.start_edge(&mut out, &node.data);
            }
            out.extend(self.own_text(id, node, transform, ws, hidden));
            if ends {
                self.edge(&mut out);
            }
            self.last_collapsible_only &= !starts;
            if !self.last_collapsible_only {
                self.textless = 0;
            }
            return out;
        }
        if !matches!(node.kind, NodeKind::Element | NodeKind::Document | NodeKind::Fragment) {
            return Vec::new();
        }
        let (mut transform, mut ws) = (transform, ws);
        let selected = self.reading.is_selected();
        if node.kind == NodeKind::Element {
            if let Some(options) = options_as_lines(self.engine, arena, id, self.now) {
                return if hidden || selected { Vec::new() } else { self.lines_of(&options, transform) };
            }
            // (…an image a copy takes as its `alt`, Chrome and Firefox)
            if self.reading == Reading::Copy && tag(node) == "img" && !hidden && generates_frame_box(self.engine, arena, id, self.now) {
                if let Some(alt) = node.plain_attr_units("alt").filter(|a| !a.is_empty()) {
                    self.last_collapsible_only = false;
                    self.any_rendered = true;
                    self.ends_collapsible = false;
                    return alt.to_vec();
                }
            }
            if !self.reads(id, node) {
                return Vec::new();
            }
            // (…a textarea's content is its VALUE, no rendered text of an ancestor's)
            if tag(node) == "textarea" {
                // (…but a copy's, `user-select: none` or not: Chrome — on a line of its own — and Firefox, which takes the default one)
                if self.reading == Reading::Copy && !hidden && !arena.is_inert(id) {
                    let value: Vec<u16> = arena.raw_value(node).encode_utf16().collect();
                    return self.text(id, &value, TextTransform::none(), true, Ws::PreWrap);
                }
                return Vec::new();
            }
            // (…a select's options no text of the page's a user selects: Chrome, Firefox)
            if selected && tag(node) == "select" {
                return Vec::new();
            }
            // (…what none of is selectable left out: its text — a descendant that makes itself selectable walked to)
            if selected && selects_none(arena, id, &mut self.selectable) {
                let ends = self.clip.is_some_and(|(_, (end, _))| crate::geometry::flat_inclusive_ancestor(arena, id, end));
                let mut out = Vec::new();
                if ends {
                    self.edge(&mut out);
                }
                return out;
            }
            if tag(node) == "br" {
                // (…a `display: contents` one is no break: `aa<br>bb` is one line)
                if id == self.root || !generates_box(arena, id) {
                    return Vec::new();
                }
                if hidden && !selected {
                    self.break_unseen();
                    return Vec::new();
                }
                self.last_collapsible_only = false;
                self.any_rendered = true;
                (self.ends_collapsible, self.break_pending, self.textless) = (true, false, 0);
                return vec![NEWLINE];
            }
            // (…a slot's own content rendered only where nothing is assigned to it, and what is none of its text)
            if self.reading == Reading::InnerText && node.is_html_named("slot") && !node.assigned.is_empty() {
                for &c in &node.assigned {
                    let h = hides_by_visibility(arena, c, hidden);
                    self.pass_over(|walk| on_deep_stack(|| walk.collect(c, transform, ws, h)));
                }
                return Vec::new();
            }
            let style = primary_style(arena, id);
            if let Some(s) = &style {
                transform = s.get_inherited_text().text_transform;
                ws = own_ws(s).unwrap_or(ws);
            }
            if arena.details_content(id).is_some_and(|content| skips(arena, content)) {
                // (…a closed `<details>` renders its summary alone)
                let summary = node.assigned.first().copied().filter(|&c| arena.is_details_summary(c));
                return summary.map_or(Vec::new(), |c| {
                    let h = hides_by_visibility(arena, c, hidden);
                    on_deep_stack(|| self.collect(c, transform, ws, h))
                });
            }
        }
        let inside = inside_of(arena, id);
        let flex_context = matches!(inside, Some(DisplayInside::Flex | DisplayInside::Grid));
        // (…and the table structure holds no text: white space between a table and its rows, or a row's cells, generates
        // no box, even under `white-space: pre` — Chrome: `<table style="white-space:pre">  <td>abc</td>  ` is "abc" —
        // by its display: a `display: table` div's too)
        let table_structure = matches!(
            inside,
            Some(DisplayInside::Table | DisplayInside::TableRowGroup | DisplayInside::TableHeaderGroup | DisplayInside::TableFooterGroup | DisplayInside::TableRow)
        );
        // (…a copy's the flat tree: a host's shadow tree with what its slots take — Chrome, Firefox — where `innerText` reads
        // the node tree, a host's light children through the slots they are assigned to)
        let flat = self.reading == Reading::Copy;
        let host_root = node.shadow_root.filter(|_| node.kind == NodeKind::Element && !flat);
        let kids = if flat { crate::geometry::flat_children(arena, node) } else { &node.children[..] };
        let mut out: Vec<u16> = Vec::new();
        // Required line breaks are PENDING until something is written after them: they merge (consecutive
        // requirements collapse to the largest), and collapsible white space next to one renders nothing.
        let mut pending = 0u32;
        // (…and whether an image, or another box with no text of its own, comes after them on the next line — white space
        // beside it renders — and then white space, which renders if anything else on that line follows)
        let (mut shown_since, mut space_since) = (false, false);
        // (…and those owed before anything is written here, which are the parent's to put in front of it)
        let mut leading = 0u32;
        let mut leading_goes_on = false;
        let mut collapsible_only = true;
        // (…and whether the space before its content goes with a line that content ends unseen)
        let mut drops_space = false;
        // (…the last cell and the last row among the children, each found as the first is met: the ones before it are
        // followed by another)
        let (mut last_cell, mut last_row): (Option<Option<NodeId>>, Option<Option<NodeId>>) = (None, None);
        let (clip, clip_root) = (self.clip, self.clip_root);
        let last_of = |row: bool, selectable: &mut FxHashMap<NodeId, bool>| {
            kids.iter().rev().copied().filter(|&k| in_range(arena, k, clip, clip_root)).find(|&k| match inside_of(arena, k) {
                Some(DisplayInside::TableCell) => !row && !(selected && selects_none(arena, k, selectable)),
                Some(DisplayInside::TableRow) => row,
                // (…a row group's rows its table's, as a row is: one before it is followed by them)
                inside => row && is_row_group(inside) && arena.get(k).is_some_and(|g| g.children.iter().any(|&r| inside_of(arena, r) == Some(DisplayInside::TableRow))),
            })
        };
        for &c in kids {
            let Some(cn) = arena.get(c) else { continue };
            if !self.in_range(c) {
                continue;
            }
            let mut inherited = hidden;
            // (…a HOST renders its light children only through the slots they are assigned to)
            if let Some(root) = host_root {
                let state = cn.assigned_slot.map_or(0, |slot| self.slot_state(slot, root, hidden));
                if state == 0 {
                    continue;
                }
                inherited = state == 2;
            }
            let ws_only = cn.kind == NodeKind::Text && is_blank(&cn.data);
            // (…no anonymous flex item is made for white space between items, and the table structure holds none — text the
            // DOM put there that is not white space is wrapped in an anonymous cell and renders)
            self.start_spaced |= ws_only && selected;
            if ws_only && (flex_context || table_structure) {
                continue;
            }
            let mut space_before = self.shows_space_last();
            // (…a required break SEPARATES: with nothing rendered in front of it there is nothing to separate)
            let rendered_before = self.any_rendered;
            if pending > 0 && !shown_since {
                self.break_pending = true;
            }
            let is_element = cn.kind == NodeKind::Element;
            let c_hidden = if is_element { hides_by_visibility(arena, c, inherited) } else { inherited };
            let c_inside = inside_of(arena, c);
            // (…a cell and a row by their used `display`, whatever their tags: HTML's innerText puts a tab after a
            // `table-cell` and a line feed after a `table-row`, each but the last of its parent box or table)
            // (…a cell that shows an image in place of its contents is none: Chrome, Firefox)
            let is_cell = c_inside == Some(DisplayInside::TableCell) && !cn.shows_image.get();
            let is_row = c_inside == Some(DisplayInside::TableRow);
            // (…an atomic inline — an inline-block, -flex, -grid or -table — and a cell lay their content out as a block of
            // their own does: its leading and trailing collapsible white space renders nothing, Chrome = Firefox: `123<span
            // style="display:inline-block"> abc </span>def` is "123abcdef", `<td> a </td><td> b </td>` "a\tb" — and a
            // cell's edge is a block's to the text around it too, an anonymous cell's: `<span style="display:table-cell">
            // a</span> x <span …>b</span>` is "a\txb")
            let atomic = is_element && is_atomic_inline(arena, c);
            // (…a box out of the flow, which the line `innerText` reads goes on past: the white space on either side of it one
            // stretch, and the line's end alone the end of it — Chrome, Firefox)
            let line = (self.reading != Reading::Driver && is_element && !flex_context && leaves_flow(arena, c)).then(|| {
                let started = !self.at_start && !self.break_pending;
                (self.at_start, self.ends_collapsible || space_since, self.break_pending, started, self.ends_unseen)
            });
            if line.is_none() && self.goes_on.is_some() && on_line(arena, c).is_some() {
                self.goes_on = None;
            }
            let goes_on = line.is_some() && *self.goes_on.get_or_insert_with(|| line_goes_on(arena, c, &mut self.places));
            let kept_goes_on = if line.is_some() { self.goes_on.take() } else { None };
            if is_cell && self.shows_space_last() && out.last() == Some(&SPACE) {
                out.pop();
            }
            if atomic || is_cell || (is_element && block_display(arena, c)) {
                self.at_start = true;
            }
            let unseen_block = c_hidden && line.is_none() && is_element && block_display(arena, c);
            if unseen_block {
                self.break_unseen();
            }
            // (…what a slot takes beside something else than here on the line of that: `x<slot></slot>` of `<b> c</b>` is ` c`)
            let seam = if host_root.is_some() && !unseen_block { self.seams(kids, c) } else { [false; 2] };
            if seam[0] {
                let follows = crate::editing::follows_content(arena, c);
                (self.at_start, self.ends_collapsible) = (!follows, false);
                self.break_pending &= !follows;
            }
            // (…the lines in an atomic inline or a cell none of this one)
            let dropped = (atomic || is_cell).then(|| std::mem::take(&mut self.drops_space));
            let mut part = on_deep_stack(|| self.collect(c, transform, ws, c_hidden));
            if let Some(dropped) = dropped {
                self.drops_space = dropped;
            }
            if std::mem::take(&mut self.drops_space) {
                space_before = false;
                match out.last() {
                    None => drops_space = true,
                    Some(&SPACE) => _ = out.pop(),
                    _ => {}
                }
            }
            if unseen_block {
                self.break_unseen();
                if std::mem::take(&mut self.drops_space) && part.last() == Some(&SPACE) {
                    part.pop();
                }
            }
            if seam[1] && self.shows_space_last() && part.last() == Some(&SPACE) {
                if !crate::editing::precedes_content(arena, c) {
                    part.pop();
                }
                self.ends_collapsible = false;
            }
            let (part_leading, part_owed) = (self.last_leading, self.last_owed);
            let part_collapsible = self.last_collapsible_only;
            let (part_goes_on, part_line) = (self.last_goes_on, self.last_line);
            if (atomic || is_cell) && self.shows_space_last() && part.last() == Some(&SPACE) {
                part.pop();
                self.ends_collapsible = false;
            }
            let part_ends_collapsible = self.ends_collapsible && !atomic;
            // (…an atomic inline separates the white space around it, though it may contribute no text: `abc <span
            // style="display:inline-block"></span> def` keeps both spaces, Chrome = Firefox)
            // (…as a replaced element does, but as a block, which ends the line before it)
            let replaced_box = is_element
                && is_replaced_inline(cn)
                && !(tag(cn) == "object" && renders_object_fallback(arena, cn))
                && !ua_not_rendered(cn)
                && generates_frame_box(self.engine, arena, c, self.now);
            let replaced = replaced_box && (!block_display(arena, c) || out_of_flow(arena, c) || floated(arena, c));
            if atomic || replaced {
                self.ends_collapsible = false;
                self.at_start = false;
                self.break_pending = false;
                shown_since |= pending > 0;
            }
            // (…and what a block or an atomic inline holds is on lines of its own)
            if line.is_some() {
                self.goes_on = kept_goes_on;
            } else if self.goes_on.is_some() && is_element && primary_style(arena, c).is_some_and(|s| WordBox::of(&s, false) == Some(WordBox::Apart)) {
                self.goes_on = None;
            }
            // (…a block by its used `display` — block-level or `table-caption`, HTML's innerText — whatever its tag: a
            // `<span style="display:block">` is, a `<div style="display:inline">` is not (Chrome); a `<p>` whatever its
            // display (HTML: two breaks); and a `<br>` that is no line break — block-level, floated, absolutely
            // positioned — is one)
            // (…a selection has no line of its own of one out of the flow — `a<span style="float: left">b</span>c` is "abc", as
            // of a `<p style="display: inline">`, nor two of a `<br style="display: block">` — but the lines of a hidden one, and
            // a row, which one holding nothing adds nothing to: Chrome and Firefox)
            // (…nor of an empty one no user selects, a `user-select: none` `<hr>` too: `a<div></div>b` is `ab`, both; a table's
            // stands, Firefox's)
            let is_block = is_element
                && !(selected && cn.children.is_empty() && cn.shadow_root.is_none() && c_inside != Some(DisplayInside::Table) && unselectable(arena, c, &mut self.selectable))
                && if selected { !leaves_flow(arena, c) } else { !c_hidden }
                && match tag(cn) {
                    "p" if !selected => true,
                    "br" if selected => false,
                    "br" if generates_box(arena, c) && !is_line_break(arena, c) => true,
                    // (…nor of an image, a field or a frame: Chrome, Firefox)
                    "img" | "input" | "iframe" if selected => false,
                    _ => block_display(arena, c) || selected && is_row || flex_context && generates_box(arena, c)
                };
            // (…a block that renders contributes its breaks even with no text — `abc<div></div>def` — but a shadow HOST,
            // whose tree this walk does not descend, has nothing to put between them)
            // (…nor an inline whose content owes nothing either side: `abc<span><div></div></span>def` breaks)
            // (…and an empty cell or row its separator all the same)
            let owes = part_leading > 0 || part_owed > 0;
            if part.is_empty() && !is_cell && !is_row && !owes && !(is_block && cn.shadow_root.is_none() && (replaced_box || self.reads(c, cn))) {
                if let Some((at_start, ends, breaks, _, unseen)) = line {
                    (self.at_start, self.ends_collapsible, self.break_pending, self.ends_unseen) = (at_start, ends && !space_since, breaks, unseen);
                }
                continue;
            }
            // (…a `<p>` asks for TWO breaks whatever its display)
            let breaks = if is_element && tag(cn) == "p" { 2 } else { 1 };
            // (…but what is in the line, a select's options too, ends none before it)
            let in_line = self.reading == Reading::InnerText && (atomic || replaced) && !is_block;
            let through = goes_on || in_line || part_goes_on && !is_block;
            // (…what the child owes before its content — its own block-ness, and a block starting it through an inline, a
            // cell or a row — goes in front of it here, or, nothing written here yet, before this node's content in its
            // parent's)
            let before = if is_block { breaks.max(part_leading) } else { part_leading };
            // (…the line it ends taking the collapsible space at its end with it — a floated image ends none)
            if before > 0 && !replaced && !through && space_before {
                if out.last() == Some(&SPACE) {
                    out.pop();
                }
                space_before = false;
                self.ends_collapsible &= !part.is_empty();
            }
            // (…white space since a box in the line on a line of its own between them: `one\n \ntwo`)
            let spaced = through && space_since && before > 0 && !part.is_empty() && !part_collapsible;
            let since = pending;
            if out.is_empty() {
                if before > leading {
                    (leading, leading_goes_on) = (before, through);
                }
            } else {
                pending = pending.max(before);
            }
            let wrote = !part.is_empty() && !(pending > 0 && part_collapsible);
            if wrote {
                if pending > 0 {
                    if space_before && !through && !shown_since && out.last() == Some(&SPACE) {
                        out.pop();
                    }
                    if out.is_empty() && self.reading != Reading::Driver {
                        // (…a box with no text of its own before the first of it: its breaks the parent's, as above)
                        leading = leading.max(pending);
                        self.ends_collapsible = true;
                    } else if rendered_before {
                        if spaced {
                            out.extend(std::iter::repeat_n(NEWLINE, since as usize));
                            out.push(SPACE);
                        }
                        let breaks = self.breaks_after(&out, if spaced { before } else { pending });
                        out.extend(std::iter::repeat_n(NEWLINE, breaks));
                        self.ends_collapsible = true;
                        self.any_rendered = true;
                    }
                    if space_since && before == 0 && !matches!(part.first(), Some(&(NEWLINE | SPACE))) {
                        out.push(SPACE);
                    }
                    (pending, shown_since, space_since) = (0, false, false);
                    self.at_start = false;
                    self.break_pending = false;
                } else if space_before && !part_collapsible && part.first() == Some(&NEWLINE) && out.last() == Some(&SPACE) {
                    // (…a `<br>` ends a line, and the collapsible space before it renders nothing)
                    out.pop();
                }
                out.extend_from_slice(&part);
                self.ends_collapsible = part_ends_collapsible;
                if !part_collapsible {
                    collapsible_only = false;
                }
            } else if shown_since && !part.is_empty() {
                // (…written with what follows, and not in `out` until then)
                space_since = true;
                self.ends_collapsible = false;
            } else if !part.is_empty() {
                // (…none of what is written ending in it)
                self.ends_unseen = true;
            }
            // (…and what it owes after: its own block-ness, and a block ending it through an inline)
            if is_block {
                // (…a block nobody can select ends no line of the selection)
                if part.is_empty() && !(self.reading.is_selected() && selects_none(arena, c, &mut self.selectable)) {
                    self.textless = self.textless.max(before);
                }
                // (…its last line's end the end of what it wrote: the collapsible space there renders nothing)
                if self.shows_space_last() && wrote && out.last() == Some(&SPACE) {
                    out.pop();
                    self.ends_collapsible = false;
                }
                // (…nor does one the selection starts at the end of owe a break after it: Chrome, Firefox)
                if part != [EDGE] {
                    pending = pending.max(breaks);
                }
            }
            pending = pending.max(part_owed);
            if let Some((at_start, ends, breaks, started, unseen)) = line {
                // (…a space the box itself shows at its end none of the line's)
                let shows = !part.is_empty() && out.last() == Some(&SPACE);
                (self.at_start, self.ends_collapsible, self.break_pending, self.ends_unseen) = (at_start, ends && !shows, breaks || ends && shows, unseen);
                shown_since = started;
            } else if is_block {
                (shown_since, space_since) = (false, false);
            } else if part_owed > 0 {
                (shown_since, space_since) = if in_line { (true, false) } else { part_line };
            }
            // (…and a cell is followed by a tab, a row by a line feed — text, which the required breaks before it are
            // written in front of and do not merge with: `<tr><td><div>x</div></td></tr><tr><td>y` is "x\n\ny", Chrome =
            // Firefox; a hidden one adds its children's items and no separator)
            // (…but in a selection, which has none for a cell nothing of is selectable: Chrome and Firefox)
            let unseparated = if selected { is_cell && selects_none(arena, c, &mut self.selectable) } else { c_hidden };
            let separator = if unseparated {
                None
            } else if is_cell {
                (*last_cell.get_or_insert_with(|| last_of(false, &mut self.selectable)) != Some(c)).then_some(0x09)
            } else if is_row && !selected {
                (*last_row.get_or_insert_with(|| last_of(true, &mut self.selectable)) != Some(c) || self.row_after(id)).then_some(NEWLINE)
            } else {
                None
            };
            if let Some(separator) = separator {
                // (…the breaks the child owes after its content — a block ending a cell — before it: nothing written here
                // yet, before this node's content in its parent's)
                // (…and the collapsible space before it none: `<tr><td>a </td></tr><tr>…` is "a\n…")
                if self.shows_space_last() && out.last() == Some(&SPACE) {
                    out.pop();
                }
                if out.is_empty() {
                    leading = leading.max(pending);
                } else if pending > 0 && self.any_rendered {
                    let breaks = self.breaks_after(&out, pending);
                    out.extend(std::iter::repeat_n(NEWLINE, breaks));
                }
                if pending > 0 {
                    pending = 0;
                    self.at_start = false;
                    self.break_pending = false;
                }
                out.push(separator);
                self.any_rendered = true;
                // (…what follows it starting a cell or a line: its leading collapsible space none)
                self.ends_collapsible = true;
                collapsible_only = false;
            }
        }
        // (…and where the selection ends before more of it)
        if self.ends_before(id, kids, hidden) {
            if out.is_empty() {
                leading = leading.max(pending);
            } else {
                out.extend(std::iter::repeat_n(NEWLINE, self.breaks_after(&out, pending)));
            }
            pending = 0;
            self.edge(&mut out);
            collapsible_only = false;
        }
        self.last_collapsible_only = collapsible_only;
        // (…that of its own edge, where it is empty)
        self.drops_space |= drops_space;
        // (…a trailing required break is NOT written: this element's block-ness is the PARENT's business)
        (self.last_leading, self.last_owed) = (leading, pending);
        if self.reading == Reading::InnerText {
            (self.last_goes_on, self.last_line) = (leading_goes_on, (shown_since, space_since));
        }
        out
    }

    // How many line feeds the required line breaks `breaks` are after what is written in `out`: in a selection the line breaks
    // it ends with are the first of them — `<div>a<br></div>b` is "a\nb", and "a\n\nb" of an `innerText` (Chrome, Firefox).
    fn breaks_after(&self, out: &[u16], breaks: u32) -> usize {
        if !self.reading.is_selected() {
            return breaks as usize;
        }
        // (…and one is all there is after where the selection starts, at the end of a block, and that where white space is
        // between them: Firefox, and Chrome where the space is in the block)
        let blank = out.first() == Some(&EDGE) && out.get(1) != Some(&EDGE) && out.iter().all(|&u| matches!(u, EDGE | NEWLINE));
        let breaks = if blank { breaks.min(u32::from(self.start_spaced)) } else { breaks };
        (breaks as usize).saturating_sub(out.iter().rev().take_while(|&&u| u == NEWLINE).count())
    }
    // Whether the selection starts at the end of the text `data` of the text node `id`, and whether it ends at its start, before
    // more of the page's text: none of it but white space is selected.
    fn edges_in(&mut self, id: NodeId, data: &[u16], hidden: bool) -> [bool; 2] {
        let Some(((start, from), (end, to))) = self.clip.filter(|&((start, _), (end, _))| self.reading.is_selected() && start != end) else { return [false; 2] };
        let parted = |at: u32| data.split_at((at as usize).min(data.len()));
        let starts = start == id && is_blank(parted(from).1);
        let ends = end == id && {
            let (before, after) = parted(to);
            if hidden { self.ends_blank_line(id, 0) } else { is_blank(before) && (!is_blank(after) || self.shows_after(id, hidden) || self.in_blank_item(id) || self.ends_blank_line(id, 0)) }
        };
        [starts, ends]
    }
    // Whether anything after `id` in its parent shows.
    fn shows_after(&mut self, id: NodeId, hidden: bool) -> bool {
        let arena = self.arena;
        let siblings = arena.parent_of(id).and_then(|p| arena.get(p)).map_or(&[][..], |p| &p.children);
        siblings.iter().skip_while(|&&c| c != id).skip(1).any(|&c| self.shows(c, hidden))
    }
    // Whether no text shows on the line the selection ends on before child `to` of `id`, where it ends, but something does after
    // that, there or further on: the breaks before the line are the selection's (Chrome, Firefox).
    fn ends_blank_line(&mut self, id: NodeId, to: usize) -> bool {
        let arena = self.arena;
        let mut split = to;
        let mut at = id;
        // (…still on that line, and whether it starts after another block of the one it is in)
        let (mut on_line, mut alone) = (true, false);
        while let Some(node) = arena.get(at) {
            let hidden = arena.is_element(at) && hides_by_visibility(arena, at, false);
            let (before, after) = node.children.split_at(split.min(node.children.len()));
            let last = if on_line && !alone { before.iter().rev().find(|&&c| !is_blank(&arena.text_content(c)) && self.shows(c, hidden)) } else { None };
            if let Some(&last) = last {
                if !arena.is_element(last) || !block_display(arena, last) || leaves_flow(arena, last) {
                    return false;
                }
                alone = true;
            }
            if after.iter().any(|&c| self.shows(c, hidden)) {
                return true;
            }
            on_line &= !arena.is_element(at) || primary_style(arena, at).is_some_and(|s| crate::style::in_line(arena, at, &s));
            // (…with nothing after it there, the end of that block alone)
            let Some(parent) = arena.parent_of(at).filter(|_| on_line || !alone) else { break };
            (at, split) = (parent, arena.child_index(at) + 1);
        }
        false
    }
    // Whether element `id` has text this reads: an `innerText` none of what the page skips, where a driver and a selection have
    // that of a `content-visibility: auto` box (Chrome; Firefox's selection has it not).
    fn reads(&mut self, id: NodeId, node: &NodeData) -> bool {
        generates_text_box(self.engine, self.arena, id, node, self.now) && !(self.reading == Reading::InnerText && skips(self.arena, id))
    }
    // Whether anything of `id` shows that a selection could go on with: text, a line break, a rule or a replaced element, or white space
    // for all there is in a cell or a list item.
    fn shows(&mut self, id: NodeId, hidden: bool) -> bool {
        let arena = self.arena;
        let Some(node) = arena.get(id) else { return false };
        match node.kind {
            NodeKind::Text => !hidden && !is_blank(&node.data) && !arena.parent_of(id).is_some_and(|p| arena.is_element(p) && unselectable(arena, p, &mut self.selectable)),
            NodeKind::Element => {
                let hidden = hides_by_visibility(arena, id, hidden);
                if selects_none(arena, id, &mut self.selectable) {
                    return false;
                }
                if !hidden && is_replaced_inline(node) && !ua_not_rendered(node) && generates_frame_box(self.engine, arena, id, self.now) {
                    return true;
                }
                if !generates_text_box(self.engine, arena, id, node, self.now) {
                    return false;
                }
                !hidden && (matches!(tag(node), "br" | "hr") || !node.children.is_empty() && is_item(arena, id) && is_blank(&arena.text_content(id))) || node.children.iter().any(|&c| on_deep_stack(|| self.shows(c, hidden)))
            }
            _ => false,
        }
    }
    // Whether the selection ends among `kids`, the children of `id`, with more after it there — or at the start of it, whether
    // or not what it holds shows.
    fn ends_before(&mut self, id: NodeId, kids: &[NodeId], hidden: bool) -> bool {
        let Some((_, (_, to))) = self.clip.filter(|&(_, (end, _))| end == id && self.reading.is_selected()) else { return false };
        let after = kids.get(to as usize..).unwrap_or(&[]);
        self.in_blank_item(id) || self.ends_blank_line(id, to as usize) || to == 0 && after.iter().any(|&c| !is_blank(&self.arena.text_content(c))) || after.iter().any(|&c| self.shows(c, hidden))
    }
    // Whether `id` is or is in a table cell or a list item with no text but white space, whose line the selection is on whatever
    // is after it (Chrome, Firefox; with nothing after it, that of an empty block of another kind Firefox alone).
    fn in_blank_item(&self, id: NodeId) -> bool {
        let arena = self.arena;
        let mut up = std::iter::successors(Some(id), |&n| arena.parent_of(n)).take_while(|&n| is_blank(&arena.text_content(n)));
        up.any(|n| is_item(arena, n))
    }
    // Where the selection starts written in `out`, at the end of the text `data`.
    fn start_edge(&mut self, out: &mut Vec<u16>, data: &[u16]) {
        let from = self.clip.map_or(0, |((_, from), _)| (from as usize).min(data.len()));
        let line = (self.at_start, self.ends_collapsible, self.break_pending);
        self.edge(out);
        self.start_spaced = from < data.len();
        // (…which starts the line where nothing but white space is before it: `<p>| <b>a</b></p>` is `a`)
        if is_blank(&data[..from]) {
            (self.at_start, self.ends_collapsible, self.break_pending) = line;
        }
    }
    // An end of the selection written in `out`, where there is no text of its block to show it (`EDGE`).
    fn edge(&mut self, out: &mut Vec<u16>) {
        out.push(EDGE);
        self.last_collapsible_only = false;
        self.textless = 0;
        self.any_rendered = true;
        (self.at_start, self.ends_collapsible, self.break_pending) = (false, false, false);
    }
    // A line ends where nothing shows it: a `visibility: hidden` box's edge or `<br>`. The collapsible space before it goes, and
    // the one after it.
    fn break_unseen(&mut self) {
        if self.reading == Reading::InnerText {
            self.drops_space |= self.shows_space_last();
            (self.at_start, self.ends_collapsible) = (true, false);
        }
    }
    // Whether what is before `child`, one of a host's children `kids` in a line, and what is after it are other than there where it
    // is laid out: in the slot it is assigned to, beside others of them or what is round the slot.
    fn seams(&self, kids: &[NodeId], child: NodeId) -> [bool; 2] {
        let arena = self.arena;
        let slot = arena.get(child).and_then(|n| n.assigned_slot);
        let in_line = || arena.get(child).is_some_and(|n| n.kind == NodeKind::Text) || primary_style(arena, child).is_some_and(|s| crate::style::in_line(arena, child, &s)) && !leaves_flow(arena, child);
        let Some(slot) = slot.filter(|_| in_line()) else { return [false; 2] };
        let at = kids.iter().position(|&k| k == child);
        [-1, 1].map(|step| {
            let beside = beside_in_slot(arena, slot, child, step);
            beside.is_none() || beside != at.and_then(|at| kids.get(at.checked_add_signed(step)?).copied())
        })
    }
    // Whether what was written last is a collapsible space, or a line break.
    fn shows_space_last(&self) -> bool {
        self.ends_collapsible && !self.ends_unseen
    }
    // Whether the range it reads has any of `id` in it: all of it, where it reads none.
    fn in_range(&self, id: NodeId) -> bool {
        in_range(self.arena, id, self.clip, self.clip_root)
    }
    // Whether a row follows the last row of `id`'s children in their table: one of a later sibling row group's, or a
    // later sibling row, where `id` is a row group — the rows of a table's every row group in document order, as HTML's
    // innerText reads them (the WPT "footer\n\ntbody" case: a `<tfoot>` written first is not moved to the end).
    fn row_after(&self, id: NodeId) -> bool {
        let arena = self.arena;
        let mut at = id;
        while is_row_group(inside_of(arena, at)) {
            let Some(parent) = arena.parent_of(at) else { return false };
            let Some(p) = arena.get(parent) else { return false };
            for &c in p.children.iter().skip_while(|&&c| c != at).skip(1).take_while(|&&c| self.in_range(c)) {
                let inside = inside_of(arena, c);
                if inside == Some(DisplayInside::TableRow) || (is_row_group(inside) && arena.get(c).is_some_and(|g| g.children.iter().any(|&r| inside_of(arena, r) == Some(DisplayInside::TableRow)))) {
                    return true;
                }
            }
            at = parent;
        }
        false
    }

    // Whether the text node `id` starts inside a word, as the layout has it (walk.rs `gather`): what is before it in its block
    // ends in one — text not shown and generated text too, whatever of it is read. A word ends at a line break and at each box
    // that is no plain inline one — `foo<img>bar` capitalized is "FooBar", `<li>foo</li><li>bar</li>` "Foo\nBar", and
    // `foo<span style="display:inline-block">x</span>bar` "FooXBar" (Chrome and Firefox) — and one out of the flow is no part of
    // the text around it: Firefox after a letter or a space, and CSS Text 3 §2.1, where Chrome goes on from its text. (After
    // punctuation, Firefox capitalizes nothing beside an absolutely positioned box: `.<i style="position:absolute"></i>foo` is
    // `.foo`, and `.foo` after it too, no word going on there — its own quirk; Chrome's `.Foo`.)
    fn starts_in_word(&mut self, id: NodeId) -> bool {
        let arena = self.arena;
        let mut at = id;
        while let Some((parent, node)) = crate::geometry::flat_parent(arena, at).and_then(|p| Some((p, arena.get(p)?))) {
            let siblings = crate::geometry::flat_children(arena, node);
            let Some(place) = place_among(&mut self.places, parent, siblings, at) else { return false };
            let before = siblings[..place].iter().rev().find_map(|&c| self.node_ends_in_word(c));
            if let Some(ends) = before.or_else(|| self.generated_ends_in_word(parent, crate::dom::BEFORE)) {
                return ends;
            }
            if !primary_style(arena, parent).is_some_and(|s| WordBox::of(&s, false) == Some(WordBox::Inline)) {
                return false;
            }
            at = parent;
        }
        false
    }
    // Whether what comes after `id` goes on with a word, None where it is nothing to that (`ends_in_word`).
    fn node_ends_in_word(&mut self, id: NodeId) -> Option<bool> {
        let arena = self.arena;
        let node = arena.get(id)?;
        match node.kind {
            NodeKind::Text => self.word_end.filter(|&(last, _)| last == id).map(|(_, ends)| ends).or_else(|| text_ends_in_word(&node.data)),
            NodeKind::Element => match WordBox::of(&*primary_style(arena, id)?, arena.parent_of(id).is_some_and(|p| holds_items(arena, p)))? {
                WordBox::Apart => Some(false),
                WordBox::Inline if is_line_break(arena, id) || is_replaced_inline(node) => Some(false),
                WordBox::Inline => self.generated_ends_in_word(id, crate::dom::AFTER).or_else(|| {
                    let within = || crate::geometry::flat_children(arena, node).iter().rev().find_map(|&c| self.node_ends_in_word(c));
                    on_deep_stack(within).or_else(|| self.generated_ends_in_word(id, crate::dom::BEFORE))
                }),
            },
            _ => None,
        }
    }
    // …and after its `::before` or its `::after`.
    fn generated_ends_in_word(&mut self, id: NodeId, which: usize) -> Option<bool> {
        let style = crate::walk::pseudo_rendered(self.arena, id, which)?;
        match WordBox::of(&style, holds_items(self.arena, id))? {
            WordBox::Apart => Some(false),
            WordBox::Inline => text_ends_in_word(&crate::walk::rendered_generated_text(self.arena, self.engine, id, which)?),
        }
    }

    // The contribution of `range` of the text node `id`'s `data`.
    fn node_text(&mut self, id: NodeId, data: &[u16], range: std::ops::Range<usize>, transform: TextTransform, ws: Ws) -> Vec<u16> {
        if matches!(self.reading, Reading::Driver | Reading::Copy) {
            return self.part_text(id, data, range, transform, ws);
        }
        // (…a first line's in `innerText` alone: what the selection stringifies to has it as written, Chrome and Firefox)
        let inner = self.reading == Reading::InnerText;
        let (line_end, on_line) = first_line_in(self.engine, self.arena, id).filter(|_| inner).unwrap_or((0, transform));
        let (letter, cased, floats) = letter_in(self.arena, id).unwrap_or((0..0, transform, false));
        let floats = floats && inner;
        if [on_line, cased] == [transform; 2] && !floats {
            return self.part_text(id, data, range, transform, ws);
        }
        let line_end = line_end.clamp(letter.end, data.len());
        let (mut out, mut collapsible) = (Vec::new(), true);
        for (part, transform) in [(0..letter.start, on_line), (letter.clone(), cased), (letter.end..line_end, on_line), (line_end..data.len(), transform)] {
            let part = part.start.max(range.start)..part.end.min(range.end);
            if !part.is_empty() {
                let (line, floated) = ((self.at_start, self.ends_collapsible, self.break_pending), floats && part.start >= letter.start && part.end <= letter.end);
                out.extend(self.part_text(id, data, part, transform, ws));
                collapsible &= self.last_collapsible_only;
                // (…the line starting after a floated one: `I am` is `Iam`, Chrome and Firefox)
                if floated {
                    (self.at_start, self.ends_collapsible, self.break_pending) = line;
                }
            }
        }
        self.last_collapsible_only = collapsible;
        out
    }
    fn part_text(&mut self, id: NodeId, data: &[u16], range: std::ops::Range<usize>, transform: TextTransform, ws: Ws) -> Vec<u16> {
        let at_word = transform & TextTransform::CASE_TRANSFORMS == TextTransform::CAPITALIZE && {
            let starts = self.starts_in_word(id);
            self.word_end = Some((id, text_ends_in_word(data).unwrap_or(starts)));
            !text_ends_in_word(&data[..range.start]).unwrap_or(starts)
        };
        self.text(self.arena.parent_of(id).unwrap_or(id), &data[range], transform, at_word, ws)
    }
    // …and of any text of the element `of`, `at_word` whether it starts a word: CSS white-space processing per node, streaming across nodes.
    fn text(&mut self, of: NodeId, data: &[u16], transform: TextTransform, at_word: bool, ws: Ws) -> Vec<u16> {
        let preserving = ws.preserving();
        let collapses_spaces = !preserving || ws == Ws::PreLine;
        let raw: Vec<u16> = match ws {
            // (`pre-line` collapses spaces and tabs and keeps its newlines; a space beside one goes with it)
            Ws::PreLine => {
                let mut out: Vec<u16> = Vec::with_capacity(data.len());
                for &u in data {
                    if matches!(u, 0x20 | 0x09 | 0x0C) {
                        if out.last() != Some(&SPACE) {
                            out.push(SPACE);
                        }
                    } else if u == NEWLINE {
                        if out.last() == Some(&SPACE) {
                            out.pop();
                        }
                        out.push(NEWLINE);
                    } else if out.last() == Some(&SPACE) && out.len() >= 2 && out[out.len() - 2] == NEWLINE {
                        out.pop();
                        out.push(u);
                    } else {
                        out.push(u);
                    }
                }
                // (…and a space right after a newline at the end too)
                if out.last() == Some(&SPACE) && out.len() >= 2 && out[out.len() - 2] == NEWLINE {
                    out.pop();
                }
                out
            }
            _ if preserving => data.to_vec(),
            _ => {
                let mut out: Vec<u16> = Vec::with_capacity(data.len());
                for (i, &u) in data.iter().enumerate() {
                    if !is_collapsible_ws(u) {
                        out.push(u);
                    } else if (i == 0 || !is_collapsible_ws(data[i - 1])) && !crate::layout::break_removed(data, i) {
                        out.push(SPACE);
                    }
                }
                out
            }
        };
        // (…a copy's text as the page has it: no `text-transform`, Chrome and Firefox)
        let mut text = if self.reading == Reading::Copy { raw } else { cased_text(raw, transform, || Language::of(self.arena, of), at_word) };
        // (…the run that CROSSES nodes: a collapsible space renders nothing after one, after a break, or before anything)
        if collapses_spaces && text.first() == Some(&SPACE) && (self.at_start || self.ends_collapsible || self.break_pending) {
            text.remove(0);
        }
        self.last_collapsible_only = collapses_spaces
            && text.iter().all(|&u| matches!(u, 0x20 | 0x09 | 0x0A | 0x0D | 0x0C))
            && !(preserving && text.contains(&NEWLINE));
        if !text.is_empty() {
            self.at_start = false;
            self.ends_unseen = false;
            self.break_pending = false;
            if !self.last_collapsible_only {
                self.any_rendered = true;
            }
            self.ends_collapsible = text.last() == Some(&NEWLINE) || (collapses_spaces && text.last() == Some(&SPACE));
        }
        text
    }

    // Whether a host's light child assigned to `slot` renders (0 no; 1 visible; 2 visibility-hidden): the slot asked as far
    // as its shadow root, once per walk, its `visibility` from the HOST's down the shadow-side ancestors to it.
    fn slot_state(&mut self, slot: NodeId, root: NodeId, host_hidden: bool) -> u8 {
        if let Some(&v) = self.slots.get(&slot) {
            return v;
        }
        let v = if !rendered_in_document(self.engine, self.arena, slot, true, false, Some(root), self.now) {
            0
        } else {
            let host = self.arena.get(root).and_then(|r| r.host);
            let mut chain = Vec::new();
            let mut at = Some(slot);
            while let Some(n) = at.filter(|&n| Some(n) != host) {
                chain.push(n);
                at = crate::geometry::flat_parent(self.arena, n);
            }
            let hidden = chain.iter().rev().fold(host_hidden, |h, &n| hides_by_visibility(self.arena, n, h));
            if hidden { 2 } else { 1 }
        };
        self.slots.insert(slot, v);
        v
    }
}

// Does `id` put a required line break either side of its content in its rendered text — its `display` block-level or
// `table-caption` (HTML's innerText)?
fn block_display(arena: &RealmArena, id: NodeId) -> bool {
    primary_style(arena, id).is_some_and(|s| {
        let d = s.get_box().clone_display();
        matches!(d.outside(), DisplayOutside::Block) || d == Display::TableCaption
    })
}
// Is `id` block-level — its computed `display` an outer block (a block's edge ends a line)?
pub(crate) fn is_block_level(arena: &RealmArena, id: NodeId) -> bool {
    primary_style(arena, id).is_some_and(|s| matches!(s.get_box().clone_display().outside(), DisplayOutside::Block))
}
// Does an edge of `id` end a line — one of a block-level box, or of a table's part, a cell or its caption?
pub(crate) fn is_line_apart(arena: &RealmArena, id: NodeId) -> bool {
    let outside = primary_style(arena, id).map(|s| s.get_box().clone_display().outside());
    matches!(outside, Some(DisplayOutside::Block | DisplayOutside::InternalTable | DisplayOutside::TableCaption))
}
// Is `id` inline-level — its computed `display` an outer inline (no box of a block, a table's part, a flex or grid
// container's own)? None where it has no style (none rendered).
pub(crate) fn is_inline_level(arena: &RealmArena, id: NodeId) -> Option<bool> {
    primary_style(arena, id).map(|s| matches!(s.get_box().clone_display().outside(), DisplayOutside::Inline))
}
// Is `id` an ATOMIC inline — an inline-level box laid out as a whole on its line (`inline-block`, `inline-flex`,
// `inline-grid`, `inline-table`)?
pub(crate) fn is_atomic_inline(arena: &RealmArena, id: NodeId) -> bool {
    primary_style(arena, id).is_some_and(|s| {
        let display = s.get_box().clone_display();
        matches!(display.outside(), DisplayOutside::Inline) && matches!(display.inside(), DisplayInside::FlowRoot | DisplayInside::Flex | DisplayInside::Grid | DisplayInside::Table)
    })
}
// Has `id` a border or padding, what gives an empty inline element's line a box (CSS 2.1 §9.4.2)?
pub(crate) fn has_edges(arena: &RealmArena, id: NodeId) -> bool {
    primary_style(arena, id).is_some_and(|s| {
        let p = s.get_padding();
        let padded = [&p.padding_top, &p.padding_right, &p.padding_bottom, &p.padding_left].iter().any(|w| w.0.to_length().is_none_or(|l| l.px() != 0.0));
        padded || crate::walk::used_borders(&s).iter().any(|&w| w > 0.0)
    })
}
// Is `id` floated — a flex or grid item is not, whatever its `float` — or absolutely positioned?
pub(crate) fn leaves_flow(arena: &RealmArena, id: NodeId) -> bool {
    let floated = || primary_style(arena, id).is_some_and(|s| s.get_box().clone_float() != style::computed_values::float::T::None);
    out_of_flow(arena, id) || floated() && !arena.parent_of(id).is_some_and(|p| holds_items(arena, p))
}
// Is `id`'s parent a flex container?
pub(crate) fn is_flex_item(arena: &RealmArena, id: NodeId) -> bool {
    arena.parent_of(id).and_then(|p| inside_of(arena, p)) == Some(DisplayInside::Flex)
}
// …and are `id`'s children flex or grid items?
pub(crate) fn holds_items(arena: &RealmArena, id: NodeId) -> bool {
    matches!(inside_of(arena, id), Some(DisplayInside::Flex | DisplayInside::Grid))
}
pub(crate) fn out_of_flow(arena: &RealmArena, id: NodeId) -> bool {
    use style::computed_values::position::T as Position;
    primary_style(arena, id).is_some_and(|s| matches!(s.get_box().clone_position(), Position::Absolute | Position::Fixed))
}
fn floated(arena: &RealmArena, id: NodeId) -> bool {
    primary_style(arena, id).is_some_and(|s| s.get_box().clone_float().is_floating())
}
// Is `id` itself `display: none`?
pub(crate) fn displays_none(arena: &RealmArena, id: NodeId) -> bool {
    primary_style(arena, id).is_some_and(|s| s.get_box().clone_display().is_none())
}
// Does `id` generate a box — anything but `display: contents`?
pub(crate) fn generates_box(arena: &RealmArena, id: NodeId) -> bool {
    !primary_style(arena, id).is_some_and(|s| s.get_box().clone_display().is_contents())
}
// Is `id` a `<br>` that BREAKS a line — an inline-level one, or a flex or grid item — rather than a block like any other
// (block-level, floated or absolutely positioned)?
pub(crate) fn is_line_break(arena: &RealmArena, id: NodeId) -> bool {
    use style::computed_values::position::T as Position;
    let Some(style) = primary_style(arena, id).filter(|_| arena.get(id).is_some_and(|n| n.is_html_named("br"))) else { return false };
    let d = style.get_box().clone_display();
    if d.is_none() || d.is_contents() || matches!(style.get_box().clone_position(), Position::Absolute | Position::Fixed) {
        return false;
    }
    if matches!(d.outside(), DisplayOutside::Inline) {
        return true;
    }
    let mut p = crate::geometry::flat_parent(arena, id);
    while let Some(at) = p.filter(|&at| primary_style(arena, at).is_some_and(|s| s.get_box().clone_display().is_contents())) {
        p = crate::geometry::flat_parent(arena, at);
    }
    p.and_then(|p| primary_style(arena, p)).is_some_and(|s| matches!(s.get_box().clone_display().inside(), DisplayInside::Flex | DisplayInside::Grid))
}
// Whether a `display`'s inner type is a row group's (body, header or footer).
fn is_row_group(inside: Option<DisplayInside>) -> bool {
    matches!(inside, Some(DisplayInside::TableRowGroup | DisplayInside::TableHeaderGroup | DisplayInside::TableFooterGroup))
}
// Whether `id` is a table cell or a list item.
fn is_item(arena: &RealmArena, id: NodeId) -> bool {
    inside_of(arena, id) == Some(DisplayInside::TableCell) || primary_style(arena, id).is_some_and(|s| s.get_box().display.is_list_item())
}
// An element's `display`'s inner type, none for any other node or one with no style (not rendered).
fn inside_of(arena: &RealmArena, id: NodeId) -> Option<DisplayInside> {
    if !arena.is_element(id) {
        return None;
    }
    primary_style(arena, id).map(|s| s.get_box().clone_display().inside())
}

// The VISIBLE text of `id` a driver reads (WebDriver's getText): none for a node not rendered or skipped, a textarea's
// value, else the rendered text collection from `id` under what its parent hands down — its `text-transform`, its
// `white-space` mode and its `visibility`.
fn visible_text(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, reading: Reading, now: f64) -> Vec<u16> {
    visible_text_in(engine, arena, id, None, reading, now)
}
// Whether `id`'s used `user-select` is `none` (CSS UI 4 §6.1): its own computed `none`; an `auto` one's the parent's used value
// — an editable element's `contain` — and an explicit `text`, `all` or `contain` stands. Asked of each element as the walk
// reaches it, its parent's answer kept (`selectable`), so a deep tree asks each once.
fn user_select_none(arena: &RealmArena, id: NodeId, kept: &mut FxHashMap<NodeId, bool>) -> bool {
    use style::values::computed::UserSelect;
    if let Some(&known) = kept.get(&id) {
        return known;
    }
    let own = primary_style(arena, id).map(|s| s.get_ui().clone_user_select());
    let none = match own {
        Some(UserSelect::None) => true,
        Some(UserSelect::Auto) | None => {
            let editable = arena.get(id).is_some_and(|n| n.contenteditable_state() == Some(true)) || arena.editing_host(id) == Some(id);
            !editable && arena.parent_of(id).filter(|&p| arena.is_element(p)).is_some_and(|p| on_deep_stack(|| user_select_none(arena, p, kept)))
        }
        Some(_) => false,
    };
    kept.insert(id, none);
    none
}
// …or it is inert: text no user selects (Chrome, Firefox; HTML leaves an inert node's to the user agent).
pub(crate) fn unselectable(arena: &RealmArena, id: NodeId, kept: &mut FxHashMap<NodeId, bool>) -> bool {
    arena.is_inert(id) || user_select_none(arena, id, kept)
}
// …with all that is in it.
fn selects_none(arena: &RealmArena, id: NodeId, kept: &mut FxHashMap<NodeId, bool>) -> bool {
    unselectable(arena, id, kept) && !has_selectable_descendant(arena, id)
}
// (…whether anything under `id` makes its own `user-select` other than `none`, or is the modal dialog the rest is inert
// for: the walk goes in for it)
fn has_selectable_descendant(arena: &RealmArena, id: NodeId) -> bool {
    use style::values::computed::UserSelect;
    if arena.topmost_modal().is_some_and(|modal| crate::geometry::flat_inclusive_ancestor(arena, id, modal)) {
        return true;
    }
    crate::focus::descendants(arena, id).into_iter().any(|c| {
        primary_style(arena, c).is_some_and(|s| !matches!(s.get_ui().clone_user_select(), UserSelect::None | UserSelect::Auto)) || arena.get(c).is_some_and(|d| d.contenteditable_state() == Some(true))
    })
}
fn tree_root(arena: &RealmArena, mut id: NodeId) -> NodeId {
    while let Some(p) = arena.parent_of(id) {
        id = p;
    }
    id
}
// (…whether `id` has any of the range in it: all of a tree other than the range's, which a host the range holds renders)
fn intersects(arena: &RealmArena, id: NodeId, (start, end): ((NodeId, u32), (NodeId, u32)), root: Option<NodeId>) -> bool {
    let Some(parent) = arena.parent_of(id) else { return true };
    if root.is_some_and(|r| tree_root(arena, parent) != r) {
        return true;
    }
    let at = arena.child_index(id) as u32;
    crate::ranges::compare_points(arena, start, (parent, at + 1)) == Some(std::cmp::Ordering::Less)
        && crate::ranges::compare_points(arena, end, (parent, at)) == Some(std::cmp::Ordering::Greater)
}
fn in_range(arena: &RealmArena, id: NodeId, clip: Option<((NodeId, u32), (NodeId, u32))>, root: Option<NodeId>) -> bool {
    clip.is_none_or(|clip| intersects(arena, id, clip, root))
}
// Which characters of the text node `id` the last layout had for a `::first-letter`, that one's `text-transform`, and whether it
// floats.
fn letter_in(arena: &RealmArena, id: NodeId) -> Option<(std::ops::Range<usize>, TextTransform, bool)> {
    if !arena.firsts_apart {
        return None;
    }
    let at = arena.get(crate::geometry::flat_parent(arena, id)?)?.pseudo_box(crate::dom::FIRST_LETTER).filter(|&at| crate::geometry::has_box(arena, at))?;
    let letters = arena.first_letters.borrow();
    let letter = letters.get(&at).filter(|letter| letter.text == id)?;
    Some((letter.range.start as usize..letter.range.end as usize, letter.style.get_inherited_text().text_transform, letter.style.get_box().clone_float().is_floating()))
}
// Whether the lines the content of `el` is on are a list item's with a marker outside it, and none a `::first-line` of its own
// styles: what is on the first in the case of its own, though it is painted in that of a `::first-line` it is on (Chrome;
// Firefox, which has it so of any block in the one with the `::first-line`).
fn of_marked_item(engine: &StyleEngine, arena: &RealmArena, el: NodeId) -> bool {
    let mut lines = std::iter::successors(Some(el), |&at| crate::geometry::flat_parent(arena, at));
    let block = lines.find(|&at| !primary_style(arena, at).is_some_and(|s| crate::style::in_line(arena, at, &s)));
    block.is_some_and(|block| engine.first_line_style(block).is_none() && crate::walk::has_marker_outside(arena, engine, block))
}
// …how much of it is on a first line a `::first-line` styles, and the `text-transform` it has there — but for a text whose own
// parent is `display: contents`, which has that element's (Chrome, which paints it in the line's, and Firefox).
fn first_line_in(engine: &StyleEngine, arena: &RealmArena, id: NodeId) -> Option<(usize, TextTransform)> {
    let end = *arena.first_line_ends.1.get(&id).filter(|_| arena.firsts_apart)?;
    let el = crate::geometry::flat_parent(arena, id)?;
    let own = primary_style(arena, el).filter(|s| !s.get_box().clone_display().is_contents())?;
    if of_marked_item(engine, arena, el) {
        return None;
    }
    Some((end, engine.on_first_line(arena, el, &own)?.get_inherited_text().text_transform))
}
// …which the layout has to be up to date for, where either in the subtree of `id` is not as the text round it: whether one is.
pub(crate) fn place_firsts(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId) -> bool {
    let apart = with_engine_in(scope, cid, |engine, arena, now| engine.sets_firsts_apart(arena, id, now)) == Some(true);
    if apart {
        let _ = crate::walk_ops::lay_out_shown(scope, cid);
        let pass = crate::dom::realm(scope, cid).layout_pass;
        if crate::dom::realm(scope, cid).first_line_ends.0 != pass {
            let ends = crate::text_geometry::with_text(scope, cid, |arena, g| arena.first_line_ends(g)).unwrap_or_default();
            crate::dom::realm(scope, cid).first_line_ends = (pass, ends);
        }
    }
    crate::dom::realm(scope, cid).firsts_apart = apart;
    apart
}

// The rendered text of what a Range holds — `innerText`'s of the element holding it, read within it: what a copy holds as
// text/plain, or the selection stringifies to (`reading`): `<p>one</p><p>two</p>` is `one\n\ntwo`, `display: none`
// nothing (Chrome, Firefox) — and a space the range starts or ends with kept where the line shows it, between what is
// before and after the range (`abc |def` selected from the space is ` def`), Chrome and Firefox.
pub(crate) fn range_text(engine: &mut StyleEngine, arena: &RealmArena, start: (NodeId, u32), end: (NodeId, u32), reading: Reading, now: f64) -> Vec<u16> {
    // (…in what no line shows, outside of that, where all of the range is not in it: where it starts, the breaks before that
    // place still its own)
    let outside = [(start, false), (end, true)].map(|(point, is_end)| out_of_hidden(engine, arena, point, is_end, now));
    let before = |a: (NodeId, u32), b: (NodeId, u32)| crate::ranges::compare_points(arena, a, b) == Some(std::cmp::Ordering::Less);
    let shown = before(outside[0], outside[1]);
    let [first, end] = if shown { outside } else { [start, end] };
    let common = crate::ranges::common_ancestor(arena, start.0, end.0);
    let root = if arena.is_element(common) || arena.get(common).is_some_and(|n| n.kind == NodeKind::Document) { common } else { arena.parent_of(common).unwrap_or(common) };
    if arena.is_element(root) && selects_none(arena, root, &mut FxHashMap::default()) {
        return Vec::new();
    }
    let mut text = visible_text_in(engine, arena, root, Some((start, end)), reading, now);
    if reading == Reading::Copy {
        for u in text.iter_mut() {
            if *u == 0xA0 {
                *u = SPACE;
            }
        }
    }
    let space = |u: u16| matches!(u, 0x20 | 0x09 | 0x0A | 0x0D | 0xA0);
    let data = |id: NodeId| arena.get(id).filter(|n| n.kind == NodeKind::Text).map(|n| &n.data[..]);
    let edge = |point: (NodeId, u32), forward: bool| -> bool {
        let Some((node, offset)) = text_at_edge(arena, point, forward) else { return false };
        let Some(d) = data(node) else { return false };
        let k = (offset as usize).min(d.len());
        // (…the range's first or last unit a space, and content on its line on either side of it, in the range and out of it)
        let (ahead, after) = d.split_at(k);
        let content = |part: &[u16], forward: bool| part.iter().any(|&u| !space(u)) || crate::editing::line_edge(arena, node, forward) == crate::editing::Edge::Content;
        if forward { ahead.last() } else { after.first() }.is_some_and(|&u| space(u))
            && if forward { before(first, (node, k as u32)) } else { before((node, k as u32), end) }
            && content(ahead, false)
            && content(after, true)
            && crate::rendered::collapses_white_space(arena, arena.parent_of(node))
    };
    if shown && edge(first, false) && text.first() != Some(&SPACE) {
        text.insert(0, SPACE);
    }
    if shown && edge(end, true) && text.last() != Some(&SPACE) {
        text.push(SPACE);
    }
    text
}
// Where a boundary `point` of a selection in what no line shows is on the page: at the outside of an element that is not
// rendered, or of a `visibility: hidden` inline one — before it, where it is the `end`, or after (Chrome, Firefox).
fn out_of_hidden(engine: &mut StyleEngine, arena: &RealmArena, point: (NodeId, u32), end: bool, now: f64) -> (NodeId, u32) {
    let mut out = None;
    let mut unseen = true;
    for id in std::iter::successors(Some(point.0), |&id| arena.parent_of(id)) {
        let Some(n) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { continue };
        unseen &= hides_by_visibility(arena, id, false) && primary_style(arena, id).is_some_and(|s| crate::style::in_line(arena, id, &s));
        if unseen || !generates_text_box(engine, arena, id, n, now) {
            out = Some(id);
        }
    }
    let outside = out.and_then(|id| Some((arena.parent_of(id)?, arena.child_index(id) as u32 + u32::from(!end))));
    outside.unwrap_or(point)
}
// The text a range's boundary `point` is at the edge of — the point itself in a text node, else the first in the child it
// starts at, the last in the one it ends after (`end`).
fn text_at_edge(arena: &RealmArena, (mut node, mut offset): (NodeId, u32), end: bool) -> Option<(NodeId, u32)> {
    let mut n = arena.get(node)?;
    if n.kind == NodeKind::Text {
        return Some((node, offset));
    }
    // (…at the very edge of an inline element, that of what is beside it)
    while offset as usize == if end { 0 } else { n.children.len() } && primary_style(arena, node).is_some_and(|s| crate::style::in_line(arena, node, &s)) {
        (node, offset) = (arena.parent_of(node)?, arena.child_index(node) as u32 + u32::from(!end));
        n = arena.get(node)?;
    }
    let mut at = if end { n.children.get((offset as usize).checked_sub(1)?) } else { n.children.get(offset as usize) };
    while let Some(&id) = at {
        let n = arena.get(id)?;
        if n.kind == NodeKind::Text {
            return Some((id, if end { n.data.len() as u32 } else { 0 }));
        }
        at = if end { n.children.last() } else { n.children.first() };
    }
    None
}
// Whether there is any text in the subtree of `id`.
fn holds_text(arena: &RealmArena, id: NodeId) -> bool {
    let mut within = vec![id];
    std::iter::from_fn(|| {
        let node = arena.get(within.pop()?);
        within.extend(node.map_or(&[][..], |n| &n.children[..]));
        Some(node)
    })
    .flatten()
    .any(|n| n.kind == NodeKind::Text && !n.data.is_empty())
}
fn visible_text_in(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, clip: Option<((NodeId, u32), (NodeId, u32))>, reading: Reading, now: f64) -> Vec<u16> {
    let Some(node) = arena.get(id) else { return Vec::new() };
    // (…a range's, which the page reads, none in a frame that is not rendered)
    if clip.is_some() && arena.window_viewport.unrendered() {
        return Vec::new();
    }
    let el = if node.kind == NodeKind::Element { Some(id) } else { node.parent };
    if el.and_then(|e| arena.get(e)).is_some_and(|e| e.kind == NodeKind::Element) && !rendered_in_document(engine, arena, el.unwrap_or(id), true, true, None, now) && options_as_lines(engine, arena, id, now).is_none() {
        return Vec::new();
    }
    if node.kind == NodeKind::Element && tag(node) == "textarea" && reading != Reading::InnerText {
        return arena.raw_value(node).encode_utf16().collect();
    }
    let parent = node.parent.filter(|&p| arena.get(p).is_some_and(|n| n.kind == NodeKind::Element));
    let above = parent.is_some_and(|p| hides_by_visibility(arena, p, false));
    let hidden = if node.kind == NodeKind::Element { hides_by_visibility(arena, id, above) } else { above };
    // (…an inline element's own text what its line shows of it: the space at either end where that goes on, and there is none
    // before it — `a<b> c </b>d` is ` c `, Chrome and Firefox)
    let in_line = reading == Reading::InnerText && node.kind == NodeKind::Element && primary_style(arena, id).is_some_and(|s| crate::style::in_line(arena, id, &s));
    let mut walk = Walk {
        engine,
        arena,
        now,
        root: id,
        clip,
        clip_root: clip.map(|((start, _), _)| tree_root(arena, start)),
        reading,
        selectable: FxHashMap::default(),
        at_start: !(in_line && holds_text(arena, id) && crate::editing::follows_content(arena, id)),
        drops_space: false,
        ends_collapsible: false,
        ends_unseen: false,
        break_pending: false,
        any_rendered: false,
        start_spaced: false,
        textless: 0,
        last_goes_on: false,
        last_line: (false, false),
        goes_on: None,
        last_collapsible_only: true,
        last_leading: 0,
        last_owed: 0,
        slots: FxHashMap::default(),
        word_end: None,
        places: FxHashMap::default(),
    };
    let mut out = walk.collect(id, text_transform(arena, parent), inherited_ws(arena, parent), hidden);
    // (…a collapsible space at the very END renders nothing either)
    if walk.shows_space_last() && out.last() == Some(&SPACE) && !(in_line && crate::editing::precedes_content(arena, id)) {
        out.pop();
    }
    if reading.is_selected() {
        // (…the line of a block with no text the selection ends with its own: Firefox, and Chrome where the block has a height)
        if walk.any_rendered && !out.is_empty() {
            out.extend(std::iter::repeat_n(NEWLINE, walk.breaks_after(&out, walk.textless)));
        }
        return without_edges(&out);
    }
    out
}
// The text read without the ends of the selection in it (`EDGE`), and with the page's own U+FFFFs, each there three times.
fn without_edges(out: &[u16]) -> Vec<u16> {
    out.chunk_by(|a, b| a == b).flat_map(|run| if run[0] == EDGE { &run[..run.len() / 3] } else { run }).copied().collect()
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "rendered", rendered_op);
    crate::dom::register(scope, ns, "visibleText", visible_text_op);
    crate::dom::register(scope, ns, "innerText", inner_text_op);
    crate::dom::register(scope, ns, "renderedRangeText", rendered_range_text_op);
    crate::dom::register(scope, ns, "boxKind", box_kind_op);
    crate::dom::register(scope, ns, "transparent", transparent_op);
}

// What box `id` generates by its own computed style, which says so before anything is laid out: `BOX_NONE` none — a
// `display: none` or `display: contents` element, or one with no style — `BOX_INLINE` a non-replaced inline box, which
// has no client box, and `BOX_OTHER` any other.
const BOX_NONE: i32 = 0;
const BOX_INLINE: i32 = 1;
const BOX_OTHER: i32 = 2;
// …and whether that is any box: not `display: none` either, whatever a pass left.
pub(crate) fn has_own_box(arena: &RealmArena, id: NodeId) -> bool {
    box_kind(arena, id) != BOX_NONE
}
fn box_kind(arena: &RealmArena, id: NodeId) -> i32 {
    let (Some(style), Some(n)) = (crate::geometry::box_style(arena, id), arena.get(id)) else { return BOX_NONE };
    let d = style.get_box().walk_display(n.rendering_tag());
    if d.is_none() || d.is_contents() {
        BOX_NONE
    } else if crate::geometry::inline_by_display(arena, id, &style) {
        BOX_INLINE
    } else {
        BOX_OTHER
    }
}

// The images restyled content uses that no rendering update has fetched yet, each by the element that uses it
// (`note_css_images`) — every URL once for the page (`seen`), as a browser's memory cache makes it one fetch — in the
// order the restyles reached them (the style traversal's, breadth first).
// (…and the computed URLs it saw last, by identity — every element one declaration styles shares its — kept so no other
// takes the address: a restyle of many elements under one rule finds them there without hashing the URL)
// …a mask's (CSS Masking 1 §4.1: "potentially CORS-enabled fetch", Anonymous) and a float's shape's (CSS Shapes 1 §6.1: "must use the
// CORS protocol") CORS ones, any other no-cors — and a URL's of the two two fetches, whose images are two.
struct Owed {
    id: NodeId,
    url: style::servo_arc::Arc<url::Url>,
    of: OwedOf,
}
enum OwedOf {
    Image { cors: bool },
    // …of an SVG document a property names a piece of (`note_css_documents`).
    Document(AskedFor),
}
// What `take_owed_css_images` says one is fetched as: an image by its consumer's kind, or a document as it is asked for.
pub(crate) enum OwedFetch {
    Image(u32, &'static str),
    Document(AskedFor),
}
#[derive(Default)]
pub(crate) struct CssImages {
    owed: Vec<Owed>,
    seen: [std::collections::HashSet<String>; 2],
    recent: [Option<(style::servo_arc::Arc<url::Url>, bool)>; 8],
    next_recent: usize,
    // The elements laid out by the size of an image that has not come, or beside its shape, by its URL (content_images.rs).
    pub(crate) waiting: [rustc_hash::FxHashMap<String, rustc_hash::FxHashSet<NodeId>>; 2],
    // The SVG documents asked for, and the elements that name a piece of each still to come.
    documents: std::collections::HashSet<crate::sprites::Asked>,
    pub(crate) naming: rustc_hash::FxHashMap<crate::sprites::Asked, rustc_hash::FxHashSet<NodeId>>,
    // …and what each URL obtained, for the painter to draw (paint/images.rs).
    pub(crate) pictures: crate::paint::Pictures,
}

impl CssImages {
    // Whether images a restyle gave a rendered element are owed their fetch at the next rendering update: work the
    // realm's event loop is to run (timers.rs `realmPending`), on a page with nothing else to step it for.
    pub(crate) fn owed(&self) -> bool {
        !self.owed.is_empty()
    }
}

// A restyle gave element `id` the values `style` — its own, or (`pseudo`) a `::before` / `::after` box's: the images
// they use, which a browser fetches at the rendering update that renders them — every `url()` image of the computed
// `background-image`, `cursor`, `list-style-image`, `border-image-source`, `mask-image`, `shape-outside` and `content` (a `cross-fade()`'s
// inputs, an `image-set()`'s selected candidate, no `data:` URL, and no reference to a `<mask>` of its own document), where it generates a box (no restyle reaches a `display: none` element's
// subtree; a pseudo-element's box is its `content`) — are owed a fetch, those the page has not fetched yet.
pub(crate) fn note_css_images(arena: &RealmArena, id: NodeId, style: &ComputedValues, pseudo: bool) {
    use style::values::computed::Image;
    use style::values::generics::counters::{GenericContent, GenericContentItem};
    fn image_urls<'a>(image: &'a Image, out: &mut Vec<&'a style::servo_arc::Arc<url::Url>>) {
        match image {
            Image::Url(u) => {
                if let Some(url) = u.url().filter(|u| u.scheme() != "data") {
                    out.push(url);
                }
            }
            Image::CrossFade(fade) => {
                for e in fade.elements.iter() {
                    if let style::values::generics::image::CrossFadeImage::Image(i) = &e.image {
                        image_urls(i, out);
                    }
                }
            }
            Image::ImageSet(set) => {
                if let Some(item) = set.items.get(set.selected_index) {
                    image_urls(&item.image, out);
                }
            }
            _ => {}
        }
    }
    let content = &style.get_counters().content;
    if style.get_box().clone_display().is_none() || (pseudo && !matches!(content, GenericContent::Items(_))) {
        return;
    }
    note_css_documents(arena, id, style);
    let mut urls = Vec::new();
    for image in style.get_background().background_image.0.iter() {
        image_urls(image, &mut urls);
    }
    for cursor in style.get_inherited_ui().cursor.images.iter() {
        image_urls(&cursor.image, &mut urls);
    }
    // (…those that size a box: a marker's its list item's, whatever inherits it)
    let mut placed = urls.len();
    image_urls(&style.get_list().list_style_image, &mut urls);
    if !style.get_box().clone_display().is_list_item() {
        placed = urls.len();
    }
    if let GenericContent::Items(items) = content {
        for item in items.items.iter() {
            if let GenericContentItem::Image(image) = item {
                image_urls(image, &mut urls);
            }
        }
    }
    let placed = placed..urls.len();
    image_urls(&style.get_border().border_image_source, &mut urls);
    let masks = urls.len();
    for image in style.get_svg().mask_image.0.iter() {
        image_urls(image, &mut urls);
    }
    let shapes = urls.len();
    if let style::values::generics::basic_shape::ShapeOutside::Image(image) = &style.get_box().shape_outside {
        image_urls(image, &mut urls);
    }
    if urls.is_empty() {
        return;
    }
    let mut images = arena.css_images.borrow_mut();
    for (k, url) in urls.into_iter().enumerate() {
        let cors = k >= masks;
        let mode = if cors { crate::image_requests::ANONYMOUS } else { crate::image_requests::NO_CORS };
        if (placed.contains(&k) || k >= shapes) && !images.pictures.has(mode, url.as_str()) {
            images.waiting[usize::from(cors)].entry(url.as_str().to_owned()).or_default().insert(id);
        }
        if (masks..shapes).contains(&k) && crate::svg_geometry::own_fragment(arena, id, url.as_str()).is_some() {
            continue;
        }
        if images.recent.iter().flatten().any(|(r, asked)| *asked == cors && style::servo_arc::Arc::ptr_eq(r, url)) {
            continue;
        }
        let at = images.next_recent;
        images.recent[at] = Some((url.clone(), cors));
        images.next_recent = (at + 1) % images.recent.len();
        if !images.seen[usize::from(cors)].contains(url.as_str()) {
            images.seen[usize::from(cors)].insert(url.as_str().to_owned());
            images.owed.push(Owed { id, url: url.clone(), of: OwedOf::Image { cors } });
        }
    }
}
// …and the SVG documents its properties name a piece of (sprites.rs) — a `clip-path`'s, a `filter`'s, an `offset-path`'s, an SVG
// element's paint servers' and markers' — as the text asks for each: a filter's of its own origin alone (`AskedFor`), any other's with
// CORS; each document once for the page by each, whichever pieces of it are named (Chrome 159 and Firefox 162, 2026-12-30). A
// mask's is fetched as the image it may be, and a `data:` URL's is there as it is named.
fn note_css_documents(arena: &RealmArena, id: NodeId, style: &ComputedValues) {
    use style::values::computed::basic_shape::ClipPath;
    use style::values::computed::effects::Filter;
    use style::values::computed::motion::OffsetPathFunction;
    use style::values::computed::url::UrlOrNone;
    use style::values::generics::motion::GenericOffsetPath as OffsetPath;
    use style::values::generics::svg::GenericSVGPaintKind as Paint;
    let note = |url: &style::values::computed::url::ComputedUrl, asked: AskedFor| {
        let Some((document, _)) = crate::svg_geometry::external_reference(arena, id, url).filter(|(document, _)| !document.starts_with("data:")) else { return };
        let mut images = arena.css_images.borrow_mut();
        let document = (document.to_owned(), asked == AskedFor::Cors);
        if !arena.has_document(&document) {
            images.naming.entry(document.clone()).or_default().insert(id);
        }
        if images.documents.insert(document) {
            images.owed.extend(url.url().map(|url| Owed { id, url: url.clone(), of: OwedOf::Document(asked) }));
        }
    };
    let effects = style.get_effects();
    for filter in effects.filter.0.iter().chain(effects.backdrop_filter.0.iter()) {
        if let Filter::Url(url) = filter {
            note(url, AskedFor::SameOrigin);
        }
    }
    if let ClipPath::Url(url) = &style.get_svg().clip_path {
        note(url, AskedFor::Cors);
    }
    if let OffsetPath::OffsetPath { path, .. } = &style.get_box().offset_path {
        if let OffsetPathFunction::Url(url) = &**path {
            note(url, AskedFor::Cors);
        }
    }
    let svg = style.get_inherited_svg();
    let servers = [&svg.fill, &svg.stroke].into_iter().filter_map(|paint| if let Paint::PaintServer(url) = &paint.kind { Some(url) } else { None });
    let markers = [&svg.marker_start, &svg.marker_mid, &svg.marker_end].into_iter().filter_map(|marker| if let UrlOrNone::Url(url) = marker { Some(url) } else { None });
    let mut painted = servers.chain(markers).peekable();
    if painted.peek().is_some() && arena.get(id).is_some_and(crate::svg_geometry::is_svg) {
        painted.for_each(|url| note(url, AskedFor::Cors));
    }
}

// The images the rendering update fetches — the page styled as it stands, what its restyles left owed
// (`note_css_images`), in the order the restyles reached them — each `(what, url, referrer)`: the consumer its
// request is planned for (subresource_plan.rs) and its Resource Timing
// initiator, an image's (`body` for a `<body background>` attribute's, which the style engine folds into `background-image` as a
// presentational hint, `css` for every other) and the location of the sheet that declared it, which it is referred by
// (None for its document: `StyleEngine::image_referrer`). Taken: none is owed after (subresource_obtain.rs
// `fetchCssImages`).
pub(crate) fn take_owed_css_images(scope: &mut v8::PinScope<'_, '_>) -> Vec<(OwedFetch, String, Option<String>)> {
    let owed = with_engine(scope, |engine, arena, now| {
        engine.flush(arena, now);
        let owed = std::mem::take(&mut arena.css_images.borrow_mut().owed);
        owed.into_iter()
            .map(|Owed { id, url, of }| {
                let attr = arena.get(id).filter(|n| n.is_html_named("body")).and_then(|n| n.plain_attr("background"));
                let body = attr.and_then(|bg| engine.resolve_url(bg.trim())).is_some_and(|bg| bg == url.as_str());
                let referrer = engine.image_referrer(&url).filter(|r| !r.is_empty()).map(str::to_owned);
                let fetch = match of {
                    OwedOf::Image { cors } => OwedFetch::Image(if cors { J_CSS_MASK } else { J_CSS_IMAGE }, if body { "body" } else { "css" }),
                    OwedOf::Document(asked) => OwedFetch::Document(asked),
                };
                (fetch, url.as_str().to_owned(), referrer)
            })
            .collect::<Vec<_>>()
    });
    // (…none where the realm has no engine to say which: let go of all the same — owed for ever, they would keep its
    // event loop stepping, `realmPending`)
    owed.unwrap_or_else(|| {
        let cid = crate::dom::realm_id(scope);
        crate::dom::realm(scope, cid).css_images.get_mut().owed.clear();
        Vec::new()
    })
}

// Whether `id` or an element of its flat-tree ancestry has an `opacity` of 0 — what `checkVisibility({opacityProperty})`
// refuses.
pub(crate) fn transparent(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, now: f64) -> bool {
    std::iter::successors(Some(id), |&n| crate::geometry::flat_parent(arena, n))
        .take_while(|&n| arena.is_element(n))
        .any(|n| engine.computed_style(arena, n, None, now).is_some_and(|s| s.get_effects().opacity == 0.0))
}
// __dom.transparent(nid) -> `transparent`; undefined where the realm has no style engine.
fn transparent_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    if let Some(answer) = with_engine(scope, |engine, arena, now| transparent(engine, arena, id, now)) {
        rv.set_bool(answer);
    }
}

// One question asked of the realm's arena and its style engine at the event loop's clock `now`: what it answers, or nothing
// where the realm has no engine or the engine failed a verification (thrown here).
pub(crate) fn with_engine<R>(scope: &mut v8::PinScope<'_, '_>, ask: impl FnMut(&mut StyleEngine, &RealmArena, f64) -> R) -> Option<R> {
    let cid = crate::dom::realm_id(scope);
    with_engine_in(scope, cid, ask)
}
// …of the realm whose tree `el` is in, the sheets its bindings hold fed to it first (cascade.js
// `feedStyleEngineSheetsOf`): None where a script was terminated, or that realm has no bindings to feed it.
pub(crate) fn ask_engine<R>(scope: &mut v8::PinScope<'_, '_>, el: NodeId, ask: impl FnMut(&mut StyleEngine, &RealmArena, f64) -> R) -> Option<Option<R>> {
    let target = crate::dom::node_value(scope, Some(el));
    crate::dom::call_host_step(scope, "feedStyleEngineSheetsOf", &[target])?;
    let cid = crate::dom::dom(scope).arena.get(el).map(|n| n.realm)?;
    Some(with_engine_in(scope, cid, ask))
}
// …of realm `cid`, whichever realm's op asks — again on a layout, where what it found is the layout's to say
// (`RealmState::layout_asked`).
pub(crate) fn with_engine_in<R>(scope: &mut v8::PinScope<'_, '_>, cid: i32, mut ask: impl FnMut(&mut StyleEngine, &RealmArena, f64) -> R) -> Option<R> {
    let answer = ask_once(scope, cid, &mut ask);
    let asked = |scope: &mut v8::PinScope<'_, '_>| crate::dom::dom(scope).arena.enter_known(cid).is_some_and(|arena| arena.layout_asked.take());
    if !asked(scope) || crate::walk_ops::lay_out_realm(scope, cid).is_err() {
        return answer;
    }
    let answer = ask_once(scope, cid, &mut ask);
    asked(scope);
    answer
}
fn ask_once<R>(scope: &mut v8::PinScope<'_, '_>, cid: i32, ask: &mut impl FnMut(&mut StyleEngine, &RealmArena, f64) -> R) -> Option<R> {
    let now = crate::dom::dom(scope).arena.timeline_time(cid);
    let mut answer = None;
    crate::dom::style_op(scope, cid, |scope| {
        let d = crate::dom::dom(scope);
        let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return };
        crate::smil::sync(arena, Some(engine));
        let mut out = ask(engine, arena, now);
        while crate::pickers::settle(engine, arena) {
            out = ask(engine, arena, now);
        }
        let failures = engine.take_verify_failures();
        if !crate::dom::threw_verify_failures(scope, failures) {
            answer = Some(out);
        }
    });
    answer
}
// Whether every frame realm `cid`'s document is in is rendered, where it is in any: nothing of a document in a
// `display: none` one is (Chrome, Firefox) — nor, with `honour_skips`, in one its page skips (`content-visibility: hidden`)
// or `visibility` hides.
pub(crate) fn frames_rendered(scope: &mut v8::PinScope<'_, '_>, mut cid: i32, honour_skips: bool) -> bool {
    loop {
        let arena = &crate::dom::dom(scope).arena;
        let Some((container, outer)) = arena.live_container(cid).and_then(|c| Some((c, arena.get(c)?.realm))).filter(|&(_, outer)| outer != cid) else { return true };
        let shown = with_engine_in(scope, outer, |engine, arena, now| rendered(engine, arena, container, !honour_skips, honour_skips, None, now));
        if shown == Some(false) {
            return false;
        }
        cid = outer;
    }
}
// What `ask` measures in realm `cid`'s layout, the engine at hand for the content of a `<clipPath>` or a `<use>`'s
// instance, which nothing else styles (svg_geometry.rs `with_instance_styles`) — asked again once a face its text is
// measured with, which nothing measured before, is told (font_resolve.rs `teach_style_faces`), what the pass `kept`
// forgotten.
pub(crate) fn measured_in<R>(scope: &mut v8::PinScope<'_, '_>, cid: i32, kept: &crate::clip_path::Clips, ask: impl Fn(&RealmArena) -> R) -> R {
    let answer = styling_instances(scope, cid, &ask);
    if !crate::font_resolve::teach_style_faces(scope, cid) {
        return answer;
    }
    kept.forget();
    styling_instances(scope, cid, &ask)
}
// …asked once.
pub(crate) fn styling_instances<R>(scope: &mut v8::PinScope<'_, '_>, cid: i32, ask: impl Fn(&RealmArena) -> R) -> R {
    let styled = with_engine_in(scope, cid, |engine, arena, _| crate::svg_geometry::with_instance_styles(engine, || ask(arena)));
    styled.unwrap_or_else(|| ask(crate::dom::realm(scope, cid)))
}

// The generations of a realm that a style read's answer keys on (`Answered`, canvas_state.rs `inherited_rtl`): the
// settle generation, the rule set's, the style state's, the tree's — the parser's changes too — the layout dirty
// sequence, and the media's (a viewport resize that flips an `@media` rule moves none of the others).
pub(crate) const ANSWER_KEY: [usize; 6] = [
    crate::dom::GEN_SETTLE,
    crate::dom::GEN_CASCADE,
    crate::dom::GEN_STYLE_STATE,
    crate::dom::GEN_TREE,
    crate::dom::GEN_DIRTY,
    crate::dom::GEN_MEDIA,
];

// What a realm's reads asked of its own nodes answered — whether each element is rendered, by the four ways of asking,
// and each node's visible text and `innerText` — for as long as nothing they read can have moved: the realm's
// generations (`ANSWER_KEY`), which a change to any of empties. Every used-value `getComputedStyle` read and every
// geometry read asks whether an element is rendered, and Capybara's `has_text?` polls an unchanged node's text. (…none while
// an animation runs that moves it with the clock: `waapi::Animations::moves_rendering`.) A
// node another realm's tree holds is not kept: its realm's generations, not these, say when its answer moves.
#[derive(Default)]
pub(crate) struct Answered {
    key: Option<[u32; 6]>,
    rendered: FxHashMap<NodeId, [Option<bool>; 4]>,
    // (…with the layout one goes by, of a first line in another case, which its width moves: no generation says)
    texts: FxHashMap<(NodeId, bool), (Option<u64>, std::rc::Rc<[u16]>)>,
}
impl Answered {
    // The answers of realm `cid` — the one `arena` holds the state of — as its generations stand, where `id` is its own.
    fn of(arena: &mut RealmArena, cid: i32, id: NodeId) -> Option<&mut Answered> {
        if arena.get(id)?.realm != cid {
            return None;
        }
        let g = &arena.generations;
        let key = ANSWER_KEY.map(|w| g.get(w));
        let answered = &mut arena.answered;
        if answered.key != Some(key) {
            answered.key = Some(key);
            answered.rendered.clear();
            answered.texts.clear();
        }
        Some(answered)
    }
}

// Whether the element `id` is in one whose content has no box, as Chrome and Firefox answer `checkVisibility()`: a control
// or a void element of one of its own, a column, and a drop-down select — whose options are displayed all the same as
// WebDriver and the rendered text ask, so only here.
fn in_boxless_content(arena: &RealmArena, id: NodeId) -> bool {
    std::iter::successors(crate::geometry::flat_parent(arena, id), |&p| crate::geometry::flat_parent(arena, p)).any(|p| {
        arena.get(p).filter(|n| n.is_html()).is_some_and(|n| match tag(n) {
            "input" | "textarea" | "img" | "br" | "wbr" | "col" => true,
            // (…a customizable one's have, in its picker)
            "select" => !arena.is_list_box(p) && arena.base_picker_of(p).is_none() && primary_style(arena, p).is_some_and(|s| crate::walk::native_drop_down(n, &s)),
            _ => false,
        })
    })
}

// __dom.rendered(nid, ignoreVisibility, honourSkips) -> whether the element is rendered (`rendered`), kept
// (`Answered`); undefined where the realm has no engine.
fn rendered_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let [ignore_visibility, honour_skips] = [args.get(1).is_true(), args.get(2).is_true()];
    let cid = crate::dom::realm_id(scope);
    if let Some(r) = rendered_in(scope, cid, id, ignore_visibility, honour_skips) {
        rv.set_bool(r);
    }
}
// …of a node of realm `cid`, whichever realm's op asks: kept (`Answered`) for as long as nothing it reads can have
// moved. None where the realm has no engine.
pub(crate) fn rendered_in(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, ignore_visibility: bool, honour_skips: bool) -> Option<bool> {
    let way = usize::from(ignore_visibility) | usize::from(honour_skips) << 1;
    if let Some(r) = Answered::of(crate::dom::realm(scope, cid), cid, id).and_then(|a| a.rendered.get(&id)?[way]) {
        return Some(r);
    }
    // (…`checkVisibility()`'s way of asking, an SVG resource's box too)
    let unseen = ignore_visibility && honour_skips;
    let (r, stands) = with_engine_in(scope, cid, |engine, arena, now| {
        let mut shown = |id| rendered(engine, arena, id, ignore_visibility, honour_skips, None, now);
        // (…asked once it is styled, which a drop-down select is told by)
        let r = shown(id) || unseen && crate::svg_geometry::unseen_box_in(arena, id).is_some_and(shown) && !Skipped::default().node(arena, id);
        (r && !(unseen && in_boxless_content(arena, id)), !engine.web_animations.moves_rendering())
    })?;
    if let Some(a) = Answered::of(crate::dom::realm(scope, cid), cid, id).filter(|_| stands) {
        a.rendered.entry(id).or_default()[way] = Some(r);
    }
    Some(r)
}

// A node's text as a read asks it (`inner` its `innerText`, else its visible text), kept (`Answered`) — but a
// `<textarea>`'s visible text, its value, which changes with no generation moving (cheap: no subtree walk).
fn kept_text(scope: &mut v8::PinScope<'_, '_>, id: NodeId, inner: bool) -> Option<std::rc::Rc<[u16]>> {
    let cid = crate::dom::realm_id(scope);
    let arena = crate::dom::realm(scope, cid);
    let textarea = !inner && arena.get(id).is_some_and(|n| n.kind == NodeKind::Element && tag(n) == "textarea");
    // (…a viewport of no size shows a driver nothing: displayed.rs)
    if !inner && arena.window_viewport.size().contains(&0.0) {
        return Some([].into());
    }
    if !textarea {
        let held = |arena: &mut RealmArena| Answered::of(arena, cid, id).and_then(|a| a.texts.get(&(id, inner)).cloned());
        match held(arena) {
            Some((None, text)) => return Some(text),
            Some((pass, _)) => {
                let _ = crate::walk_ops::lay_out_shown(scope, cid);
                let arena = crate::dom::realm(scope, cid);
                if let Some((_, text)) = held(arena).filter(|_| pass == Some(arena.layout_pass)) {
                    return Some(text);
                }
            }
            None => {}
        }
    }
    let by_lines = inner && place_firsts(scope, cid, id);
    let (text, stands): (std::rc::Rc<[u16]>, bool) = with_engine_in(scope, cid, |engine, arena, now| {
        // HTML "innerText getter" step 1: an element NOT being rendered — DISPLAY-side hiding (display:none, `hidden`, an
        // unrendered ancestor), not `visibility: hidden`, which generates boxes — answers its textContent, not the
        // (empty) rendered text (Avo's date_field_controller reads one inside an inactive tab), up the FLAT tree: a
        // light child no rendered slot takes is not rendered (Chrome and Firefox: its textContent, "ab", where a
        // node-tree walk gave the rendered "a").
        let not_rendered = inner && !rendered(engine, arena, id, true, false, None, now);
        let reading = if inner { Reading::InnerText } else { Reading::Driver };
        let text = if not_rendered || inner && in_closed_drop_down(arena, id) {
            arena.text_content(id)
        } else if inner && crate::content_visibility::in_skipped_contents(arena, id) {
            // (…of what the page skips, none: Chrome, Firefox)
            Vec::new()
        } else {
            on_deep_stack(|| visible_text(engine, arena, id, reading, now))
        };
        (text.into(), !engine.web_animations.moves_rendering())
    })?;
    if !textarea && stands {
        let arena = crate::dom::realm(scope, cid);
        let pass = by_lines.then_some(arena.layout_pass);
        if let Some(a) = Answered::of(arena, cid, id) {
            a.texts.insert((id, inner), (pass, text.clone()));
        }
    }
    Some(text)
}

// __dom.visibleText(nid) -> the node's visible text (`visible_text`), kept; undefined where the realm has no engine.
fn visible_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    if let Some(text) = kept_text(scope, id, false) {
        let s = v8::String::new_from_two_byte(scope, &text, v8::NewStringType::Normal).unwrap();
        rv.set(s.into());
    }
}
// __dom.innerText(nid) -> the element's `innerText` getter: its textContent where it is not being rendered, else its
// rendered text — kept; undefined where the realm has no engine.
fn inner_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    if let Some(text) = kept_text(scope, id, true) {
        let s = v8::String::new_from_two_byte(scope, &text, v8::NewStringType::Normal).unwrap();
        rv.set(s.into());
    }
}

// __dom.renderedRangeText(startNid, startOffset, endNid, endOffset) -> `range_text`.
fn rendered_range_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(start), Some(end)) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 2)) else { return };
    let (from, to) = (args.get(1).uint32_value(scope).unwrap_or(0), args.get(3).uint32_value(scope).unwrap_or(0));
    if let Some(text) = with_engine(scope, |engine, arena, now| range_text(engine, arena, (start, from), (end, to), Reading::Copy, now)) {
        rv.set(crate::dom::utf16_value(scope, &text));
    }
}

// __dom.boxKind(nid) -> what box the element generates by its own style (`box_kind`); undefined where the realm has
// no engine.
fn box_kind_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    if let Some(kind) = with_engine(scope, |engine, arena, now| {
        engine.flush(arena, now);
        box_kind(arena, id)
    }) {
        rv.set_int32(kind);
    }
}


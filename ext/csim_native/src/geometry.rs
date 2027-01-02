// The page-visible GEOMETRY of the last layout: what the boxes it left on the nodes (`NodeData::layout_box`) come to
// once the scroll offsets the page has moved since (`NodeData::scroll`) carry them — read by the geometry API
// (`getBoundingClientRect`, the hit test, `scrollIntoView`) through the ops at the end of this file.
//
// A box is placed in DOCUMENT coordinates by the layout; scrolling moves no box, it moves what the viewport shows of
// it. So the scroll shift is a paint-time offset taken here, at read time — as is a `position: sticky` box's, which
// the layout places in flow like any other and which sticks only as the page scrolls past it.

use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeId, NodeKind, RealmArena, AFTER, BEFORE, CHECKMARK, FIRST_LETTER, IMAGE, MARKER, PICKER_ICON};
use crate::layout::{Box, CB_RECT, CLIP_SCROLLS, OOF_FIXED, POSITION_STICKY, TRAIT_NO_MARGINS, TRAIT_SKIPS, TRAIT_TRANSFORMS};
use crate::hit_test::{box_parent, box_parent_or_inline, clipping_parent};
use crate::scroll_into_view::inset;
use crate::walk::WalkDisplay;
use style::servo_arc::Arc;
use style::computed_values::float::T as Float;
use style::properties::ComputedValues;
use style::values::computed::Length;
use style::values::specified::box_::{Display, DisplayInside, DisplayOutside};

// A node's parent in the FLAT tree (the style engine's `traversal_parent`): a slotted node's slot, a
// shadow tree's top-level node's host — none for a host's child no slot takes — and a generated box's element. (…what a
// customizable select has assigned to its button or its picker, pickers.rs, as what a host has to a slot.)
// (…`#[inline]`: the ancestor walks of every pass step through it — called, it came to 0.3% of the instructions of a suite)
#[inline]
pub(crate) fn flat_parent(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    let node = arena.get(id)?;
    if let Some((origin, _)) = node.generated_of {
        // (…an element-backed one's the one it is in: its element, but in a view transition's tree)
        return if node.is_element_backed() { node.parent } else { Some(origin) };
    }
    let p = node.parent?;
    let pn = arena.get(p)?;
    if pn.shadow_root.is_some() || node.assigned_slot.is_some() {
        return node.assigned_slot.filter(|&s| arena.get(s).is_some());
    }
    match pn.host {
        Some(host) if pn.kind != NodeKind::Element => Some(host),
        _ => Some(p),
    }
}
// The element a box is of, as its styles and its tree have it: itself, or the one a generated box is of — a `::first-letter`'s
// in a `::before`'s text that one's.
pub(crate) fn originating_element(arena: &RealmArena, id: NodeId) -> NodeId {
    std::iter::successors(Some(id), |&at| arena.get(at)?.generated_of.map(|(origin, _)| origin)).last().unwrap_or(id)
}
// Whether the current layout gave `id` a box, or an inline box's fragments.
pub(crate) fn has_box(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| laid(arena, n).is_some() || laid_frags(arena, n).is_some())
}
// Whether a node is the box of a `::first-letter`.
pub(crate) fn is_first_letter(node: &crate::dom::NodeData) -> bool {
    node.generated_of.is_some_and(|(_, which)| usize::from(which) == FIRST_LETTER)
}
// …and in the RENDERING, the element whose box `id`'s is drawn inside: that parent — none for an element in the top
// layer, rendered as the root's sibling (CSS Position 4 §3.1: "Ancestor elements with overflow, opacity, mask, etc.
// cannot affect it"), which none of its ancestors transforms, clips, fades or stacks, and the multi-column container for
// a box that spans its columns, which nothing between the two clips, fades or stacks (Chrome and Firefox; one that is
// positioned Chrome stacks in the context between).
pub(crate) fn render_parent(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    if arena.in_top_layer(id) { None } else { spanned_columns(arena, id).or_else(|| flat_parent(arena, id)) }
}
// …and `id`'s flat tree ancestors, itself first (`flat_ancestry`) or not.
pub(crate) fn flat_ancestry(arena: &RealmArena, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    std::iter::successors(Some(id), |&at| flat_parent(arena, at))
}
pub(crate) fn flat_ancestors(arena: &RealmArena, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    flat_ancestry(arena, id).skip(1)
}
// Whether `a` is `b` or one of its flat-tree ancestors.
pub(crate) fn flat_inclusive_ancestor(arena: &RealmArena, a: NodeId, b: NodeId) -> bool {
    flat_ancestry(arena, b).any(|n| n == a)
}

// …and its children there (the style engine's `traversal_children`): a host's are its shadow root's, a slot its assigned
// nodes where it has any, anything else its own.
pub(crate) fn flat_children<'a>(arena: &'a RealmArena, node: &'a crate::dom::NodeData) -> &'a [NodeId] {
    match node.shadow_root.and_then(|r| arena.get(r)) {
        Some(root) => &root.children,
        None if !node.assigned.is_empty() => &node.assigned,
        None => &node.children,
    }
}

// Whether `id` is a fieldset's RENDERED LEGEND (HTML §15.3.12): the first child box of the fieldset's box that is a
// `<legend>`, neither floated nor absolutely positioned — so one that generates no box is passed over, one reached
// through a `display: contents` wrapper or a slot counts, and a box-less fieldset has none (Chrome and Firefox).
pub(crate) fn rendered_legend(arena: &RealmArena, id: NodeId) -> bool {
    use style::computed_values::float::T as Float;
    use style::computed_values::position::T as Position;
    use style::values::specified::box_::Display;
    if !arena.get(id).is_some_and(|n| n.is_html_named("legend")) {
        return false;
    }
    let boxless = |c: NodeId| arena.get(c).is_some_and(|n| n.kind == NodeKind::Element)
        && box_style(arena, c).is_some_and(|s| s.get_box().walk_display(arena.get(c).map_or("", |n| n.rendering_tag())).is_contents());
    let mut fieldset = flat_parent(arena, id);
    while let Some(p) = fieldset.filter(|&p| boxless(p)) {
        fieldset = flat_parent(arena, p);
    }
    let Some(fieldset) = fieldset.filter(|&p| arena.get(p).is_some_and(|n| n.is_html_named("fieldset"))) else { return false };
    let mut stack: Vec<NodeId> = arena.get(fieldset).map_or(Vec::new(), |n| flat_children(arena, n).iter().rev().copied().collect());
    while let Some(c) = stack.pop() {
        if boxless(c) {
            stack.extend(arena.get(c).map_or(Vec::new(), |n| flat_children(arena, n).iter().rev().copied().collect::<Vec<_>>()));
            continue;
        }
        if !arena.get(c).is_some_and(|n| n.is_html_named("legend")) {
            continue;
        }
        let in_flow = box_style(arena, c).is_some_and(|cs| {
            let b = cs.get_box();
            b.clone_display() != Display::None && b.clone_float() == Float::None && !matches!(b.clone_position(), Position::Absolute | Position::Fixed)
        });
        if in_flow {
            return c == id;
        }
    }
    false
}

// The style a box was laid out with: an element's, or a generated box's — its element's `::before` / `::after`, or the
// `::marker` the walk read.
pub(crate) fn box_style(arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
    match arena.get(id)?.generated_of {
        Some((origin, which)) if usize::from(which) == crate::dom::MARKER => arena.marker_styles.borrow().get(&origin).and_then(|(_, style)| style.clone()),
        Some((_, which)) if usize::from(which) == FIRST_LETTER => crate::style::letter_style(arena, id),
        Some((_, which)) if usize::from(which) == IMAGE => crate::style::image_style(arena, id),
        Some((origin, which)) if !crate::dom::is_element_backed(usize::from(which)) => crate::style::generated_style(arena, origin, usize::from(which)),
        _ => crate::style::primary_style(arena, id),
    }
}

// The box `node` holds from the CURRENT layout — what an earlier one left is no box of this one — and the fragments.
pub(crate) fn laid<'a>(arena: &RealmArena, node: &'a crate::dom::NodeData) -> Option<&'a Box> {
    node.layout_box.as_ref().filter(|_| node.laid_at == arena.layout_pass)
}
// (…or, of a box broken over columns, its pieces: it has its box as well)
pub(crate) fn laid_frags<'a>(arena: &RealmArena, node: &'a crate::dom::NodeData) -> Option<&'a [[f64; 4]]> {
    node.layout_frags.as_deref().filter(|_| node.laid_at == arena.layout_pass)
}
// …an inline box's fragments alone.
pub(crate) fn line_frags<'a>(arena: &RealmArena, node: &'a crate::dom::NodeData) -> Option<&'a [[f64; 4]]> {
    laid_frags(arena, node).filter(|_| node.layout_box.is_none())
}

// What the geometry reads keep between two changes to anything they read (`RealmArena::geometry_epoch`: a layout pass,
// a scroll, a restyle, a tree change): each node's transform chain and the scroll shift of the boxes it holds. A rect
// read and every candidate of a hit test ask them, and each walks every ancestor's style without one.
// (…the extents, which no scroll offset enters, against `boxes_epoch`: a virtual list reading its scroll height after
// every scroll would walk its whole subtree again for each.)
#[derive(Default)]
pub(crate) struct Memo {
    epoch: u64,
    chains: rustc_hash::FxHashMap<NodeId, Option<M4>>,
    // …whether nothing of each is shown, for how a transform turns it (`unshown`).
    unshown: rustc_hash::FxHashMap<NodeId, Unshown>,
    below: rustc_hash::FxHashMap<NodeId, [f64; 2]>,
    // …and how far down the viewport each piece of text may be drawn (text_geometry.rs `text_bands`).
    text_bands: Option<std::rc::Rc<[[f64; 2]]>>,
    // How far each sticky box has stuck with the ones around it in its scroller, which carry it (`sticky_delta`).
    carried: rustc_hash::FxHashMap<NodeId, [f64; 2]>,
    boxes_epoch: u64,
    extents: rustc_hash::FxHashMap<NodeId, Extent>,
    // …and the out-of-flow boxes in each that are content of a box further out (`extent`), where it has any.
    escaping: rustc_hash::FxHashMap<NodeId, Vec<NodeId>>,
    // …and those deeper in each than its children that are its own content, where it has any (`contained`).
    contained: rustc_hash::FxHashMap<NodeId, Vec<NodeId>>,
    // …and the box an SVG `<use>`'s instance, or a `<text>`, may take a point in (svg_geometry.rs `kept_box`).
    graphics: rustc_hash::FxHashMap<NodeId, Option<[f64; 4]>>,
    // …and the offset transform of a box with an `offset-path` (`offset_transform`).
    offsets: rustc_hash::FxHashMap<NodeId, Option<M4>>,
    // Whether an extent is being measured, and how many times a scroll was asked for meanwhile (`scroll_asked_of_extent`).
    measuring: bool,
    misasked: std::cell::Cell<u32>,
}
// An extent is of the page as it was laid out: no scroll offset enters it — and none may, as a sticky box's sticking is
// itself of how far its scroller scrolls, an extent, and asking for the one in the other never ends. So a scroll asked for
// while one is measured answers as the page laid out has it, none, and is counted: a box was read in `Frame::Viewport` there,
// which every spec session fails on at its end, as on a page the walk declined (`layout_stats`).
struct Measuring<'a>(&'a RealmArena, bool);
impl<'a> Measuring<'a> {
    fn extent(arena: &'a RealmArena) -> Self {
        Measuring(arena, std::mem::replace(&mut arena.geometry_memo.borrow_mut().measuring, true))
    }
}
impl Drop for Measuring<'_> {
    fn drop(&mut self) {
        self.0.geometry_memo.borrow_mut().measuring = self.1;
    }
}
fn scroll_asked_of_extent(arena: &RealmArena) -> bool {
    let memo = arena.geometry_memo.borrow();
    if memo.measuring {
        memo.misasked.set(memo.misasked.get() + 1);
    }
    memo.measuring
}
pub(crate) fn scrolls_misasked(arena: &RealmArena) -> u32 {
    arena.geometry_memo.borrow().misasked.get()
}
fn memo(arena: &RealmArena) -> std::cell::RefMut<'_, Memo> {
    let mut memo = arena.geometry_memo.borrow_mut();
    let epoch = arena.geometry_epoch.get();
    if memo.epoch != epoch {
        memo.epoch = epoch;
        memo.chains.clear();
        memo.unshown.clear();
        memo.below.clear();
        memo.text_bands = None;
        memo.carried.clear();
    }
    let boxes_epoch = arena.boxes_epoch.get();
    if memo.boxes_epoch != boxes_epoch {
        memo.boxes_epoch = boxes_epoch;
        memo.extents.clear();
        memo.escaping.clear();
        memo.contained.clear();
        memo.graphics.clear();
        memo.offsets.clear();
    }
    memo
}
pub(crate) fn kept_text_bands(arena: &RealmArena) -> Option<std::rc::Rc<[[f64; 2]]>> {
    memo(arena).text_bands.clone()
}
pub(crate) fn keep_text_bands(arena: &RealmArena, bands: std::rc::Rc<[[f64; 2]]>) {
    memo(arena).text_bands = Some(bands);
}
pub(crate) fn kept_graphics_box(arena: &RealmArena, id: NodeId) -> Option<Option<[f64; 4]>> {
    memo(arena).graphics.get(&id).copied()
}
pub(crate) fn keep_graphics_box(arena: &RealmArena, id: NodeId, found: Option<[f64; 4]>) {
    memo(arena).graphics.insert(id, found);
}

// Is this the box of a `position: fixed` element laid out against the VIEWPORT — which no scrolling moves?
pub(crate) fn is_fixed(b: &Box) -> bool {
    b.out_of_flow == OOF_FIXED && b.cb == CB_RECT
}

// The total scroll shift the page has carried `id`'s box by, `[x, y]`: the document's scroll, and every scroll
// container's around it, compounding up its containing-block chain — less the distance a STICKY box among them (it
// included) has stuck.
pub(crate) fn scroll_shift(arena: &RealmArena, id: NodeId) -> [f64; 2] {
    if scroll_asked_of_extent(arena) {
        return [0.0; 2];
    }
    let Some(node) = arena.get(id) else { return [0.0; 2] };
    // The document's scroll moves the ROOT ELEMENT's own box, not just its descendants': `html`'s client rect sits at
    // `(-scrollX, -scrollY)` in every browser (Floating UI reads its scrollbar offset as `left + scrollLeft`).
    if Some(id) == arena.layout_root {
        return node.scroll;
    }
    let mut shift = shift_around(arena, id);
    follow_anchor(arena, id, &mut shift);
    unstick(&mut shift, sticky_delta(arena, id));
    shift
}
// …the part of it that comes of what is around the box: none for a `position: fixed` one, which is laid out against the
// VIEWPORT, so no scrolling moves it — that is what fixed means, and how a pinned header stays put while the page scrolls
// under it.
pub(crate) fn shift_around(arena: &RealmArena, id: NodeId) -> [f64; 2] {
    if arena.get(id).and_then(|n| laid(arena, n)).is_some_and(is_fixed) {
        return [0.0; 2];
    }
    match scrolled_by(arena, id) {
        Some((p, true)) => shift_below(arena, p),
        Some((p, false)) => scroll_shift(arena, p),
        None => [0.0; 2],
    }
}
// …the box whose scrolling carries `id`'s: its parent, or an out-of-flow box's CONTAINING BLOCK — the initial one, the
// root's, where it names none — so a scroll container between an absolutely positioned box and the block it is placed
// in moves it no more than it clips it (Chrome: an `absolute` box at `top: 4px` inside an unpositioned scroller stays
// at 4 however far that scroller scrolls) — and whether that box's OWN scrolling moves it: not a fieldset's its rendered
// legend, which it carries no less, as `overflow` is its anonymous content box's (HTML §15.3.12; Chrome and Firefox: the
// legend stays where it is in a fieldset scrolled 30 down).
pub(crate) fn scrolled_by(arena: &RealmArena, id: NodeId) -> Option<(NodeId, bool)> {
    let node = arena.get(id)?;
    let b = laid(arena, node);
    let by = match b {
        Some(b) if b.out_of_flow != 0 => node.containing_block.or(arena.layout_root),
        // (…a spanner's the container whose columns it spans: Chrome and Firefox)
        _ => spanned_columns(arena, id).or_else(|| flat_parent(arena, id)),
    };
    Some((by?, !b.is_some_and(|b| b.legend)))
}
// Whether the page's scrolling moves box `id`: it is in none that is fixed, but for one that follows an anchor.
pub(crate) fn scrolls_with_page(arena: &RealmArena, id: NodeId) -> bool {
    let mut at = Some(id);
    while let Some(of) = at {
        if arena.get(of).and_then(|n| laid(arena, n)).is_some_and(is_fixed) {
            return crate::anchors::carried_by_page(arena, of) != [false; 2];
        }
        at = scrolled_by(arena, of).map(|(by, _)| by);
    }
    true
}
// Whether `node`, laid out as `b`, moves what is in it by its scroll offset: a scroll container, or a text field its line.
pub(crate) fn scrolls_content(node: &crate::dom::NodeData, b: &Box) -> bool {
    b.clip & CLIP_SCROLLS != 0 || crate::walk::edits_line(node)
}
// …and whether box `id` has a scroll offset as it is laid out: it does so, or it is the root, whose is the viewport's.
pub(crate) fn has_offset(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).and_then(|node| Some((node, laid(arena, node)?))).is_some_and(|(node, b)| scrolls_content(node, b) || Some(id) == arena.layout_root)
}
// …the shift of the boxes `p` holds: its own scroll where it is the root or a scroll container, less what it has stuck
// if it is sticky, and its ancestors' — none past a FIXED one, whose own scroll still moves its content.
pub(crate) fn shift_below(arena: &RealmArena, p: NodeId) -> [f64; 2] {
    if scroll_asked_of_extent(arena) {
        return [0.0; 2];
    }
    // (…walked up and summed back down, as `transform_chain` is)
    let mut pending = Vec::new();
    let mut next = Some(p);
    let mut shift = [0.0; 2];
    while let Some(of) = next {
        if let Some(&known) = memo(arena).below.get(&of) {
            shift = known;
            break;
        }
        let Some(node) = arena.get(of) else { break };
        let b = laid(arena, node);
        pending.push((of, node, b.is_some_and(|b| scrolls_content(node, b))));
        next = match scrolled_by(arena, of).filter(|_| !b.is_some_and(is_fixed)) {
            Some((p, true)) => Some(p),
            Some((p, false)) => {
                shift = on_deep_stack(|| scroll_shift(arena, p));
                None
            }
            None => None,
        };
    }
    for (of, node, scrolls) in pending.into_iter().rev() {
        if scrolls || Some(of) == arena.layout_root {
            shift[0] += node.scroll[0];
            shift[1] += node.scroll[1];
        }
        follow_anchor(arena, of, &mut shift);
        unstick(&mut shift, sticky_delta(arena, of));
        memo(arena).below.insert(of, shift);
    }
    shift
}
// …with what its default anchor's scrolling carried box `id` by, where it is placed by one (anchors.rs).
fn follow_anchor(arena: &RealmArena, id: NodeId, shift: &mut [f64; 2]) {
    if let Some([dx, dy]) = crate::anchors::scroll_shift(arena, id) {
        shift[0] += dx;
        shift[1] += dy;
    }
}
fn unstick(shift: &mut [f64; 2], delta: Option<[f64; 2]>) {
    if let Some([dx, dy]) = delta {
        shift[0] -= dx;
        shift[1] -= dy;
    }
}

// How far a `position: sticky` box has STUCK, `[dx, dy]` — None for any other box, or one not moved. It is laid out
// in flow like any other box; it scrolls with its container until it reaches the offset its insets give it inside the
// nearest SCROLLPORT, then stays there while the content scrolls on under it, as far as the end of its containing
// block, which pushes it back out (css-position-3 §3.4). Without it a sticky sidebar scrolled off the top of the
// viewport with the page, and a sticky header stopped covering what it covers.
pub(crate) fn sticky_delta(arena: &RealmArena, id: NodeId) -> Option<[f64; 2]> {
    sticky_box(arena, id)?;
    // …those of the sticky boxes around it in its scroller along each axis first, from the outermost in: each carries what is
    // in it
    let mut around = Vec::new();
    let mut carried = [0.0; 2];
    let mut within = [true; 2];
    let mut at = id;
    while let Some((p, _)) = scrolled_by(arena, at) {
        if arena.get(p).and_then(|n| laid(arena, n)).is_some_and(is_fixed) {
            break;
        }
        within = [0, 1].map(|axis| within[axis] && !scrolls_along(arena, p, axis));
        if within == [false; 2] {
            break;
        }
        if sticky_box(arena, p).is_some() {
            if let Some(&by) = memo(arena).carried.get(&p) {
                carried = [0, 1].map(|axis| if within[axis] { by[axis] } else { 0.0 });
                break;
            }
            around.push((p, within));
        }
        at = p;
    }
    for (of, within) in around.into_iter().rev() {
        let by = stuck(arena, of, carried).unwrap_or([0.0; 2]);
        carried = [0, 1].map(|axis| if within[axis] { carried[axis] + by[axis] } else { 0.0 });
        if within == [true; 2] {
            memo(arena).carried.insert(of, carried);
        }
    }
    stuck(arena, id, carried)
}
// `id` as a sticky box — its border box, its margins and whether it is a rendered legend — None for any other. An INLINE
// box is one too (§2.1: `sticky` "applies to: all elements except table-column-group and table-column boxes"): the box
// around its fragments, which stick together. One broken over columns has its size of itself, from where it starts
// (`own_box`), as its containing block has (`containing_rect`): Chrome's; Firefox goes by boxes around the pieces.
struct StickyBox {
    rect: [f64; 4],
    margins: [f64; 4],
    legend: bool,
}
fn sticky_box(arena: &RealmArena, id: NodeId) -> Option<StickyBox> {
    let node = arena.get(id)?;
    if let Some(b) = laid(arena, node) {
        let margins = b.edges.map_or([0.0; 4], |e| [e[8], e[9], e[10], e[11]]);
        return (b.position == POSITION_STICKY).then(|| own_box(arena, id)).flatten().map(|rect| StickyBox { rect, margins, legend: b.legend });
    }
    if !arena.sticky_inline_seen.get() || line_frags(arena, node).is_none_or(<[_]>::is_empty) {
        return None;
    }
    box_style(arena, id).filter(|s| s.get_box().clone_position() == style::computed_values::position::T::Sticky)?;
    // (…its margins those across its line too, which take no room there: Chrome and Firefox)
    let margins = edges(arena, id).map_or([0.0; 4], |e| [e[8], e[9], e[10], e[11]]);
    Some(StickyBox { rect: placed_box(arena, id)?, margins, legend: false })
}
// Whether what is in `id` moves with it: a box the layout placed, or an inline one that sticks.
pub(crate) fn carries(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| laid(arena, n).is_some()) || sticky_box(arena, id).is_some()
}
fn stuck(arena: &RealmArena, id: NodeId, carried: [f64; 2]) -> Option<[f64; 2]> {
    stuck_in(arena, id, carried, scrollport(arena, id)?)
}
// …were `port` the scrollport it sticks within.
fn stuck_in(arena: &RealmArena, id: NodeId, carried: [f64; 2], port: [f64; 4]) -> Option<[f64; 2]> {
    let StickyBox { rect: [bx, by, bw, bh], margins: [mt, mr, mb, ml], legend } = sticky_box(arena, id)?;
    let block = sticky_containing_block(arena, id)?;
    let cb = if legend {
        // (…a fieldset's rendered legend's from its own place, over the border, and no more of it than there is unscrolled)
        let [x, y, w, h] = content_box(laid(arena, arena.get(block)?)?);
        let [left, top] = [x.min(bx), y.min(by)];
        [left, top, (x + w).max(bx + bw) - left, (y + h).max(by + bh) - top]
    } else {
        containing_rect(arena, block)?
    };
    // (…the sticky boxes it is in having carried it, and its containing block)
    let port = [port[0] - carried[0], port[1] - carried[1], port[2], port[3]];
    let style = box_style(arena, id)?;
    let pos = style.get_position();
    let inset = |v, basis: f64| {
        crate::walk::inset_lp(v).ok().flatten().map(|lp| f64::from(lp.resolve(Length::new(basis as f32)).px()))
    };
    let (top, bottom) = (inset(&pos.top, port[3]), inset(&pos.bottom, port[3]));
    let (left, right) = (inset(&pos.left, port[2]), inset(&pos.right, port[2]));
    // (…and where both hold it in less room than it takes, the end one gives way: "the effective end-edge inset in the
    // affected axis is reduced … where end is interpreted relative to the writing mode of the containing block")
    let held = |least: Option<f64>, most: Option<f64>, from_most: bool| {
        let [least, most] = [least.unwrap_or(f64::NEG_INFINITY), most.unwrap_or(f64::INFINITY)];
        if from_most { 0.0f64.max(least).min(most) } else { 0.0f64.min(most).max(least) }
    };
    let wm = box_style(arena, block)?.writing_mode;
    let from_right = if wm.is_vertical() { wm.is_vertical_rl() } else { !wm.is_bidi_ltr() };
    let from_bottom = wm.is_vertical() && !wm.is_inline_tb();
    let mut dx = held(left.map(|left| port[0] + left - bx), right.map(|right| port[0] + port[2] - right - bw - bx), from_right);
    let mut dy = held(top.map(|top| port[1] + top - by), bottom.map(|bottom| port[1] + port[3] - bottom - bh - by), from_bottom);
    // …never past its containing block, its margins with it but for what of them is out of it already: a sticky box leaves
    // with it rather than outliving it — and only in an axis it has an inset in, since an axis with none never moves (§3.4:
    // clamping an unmoved axis against the block SHIFTED a box whose static position overflowed it).
    if top.is_some() || bottom.is_some() {
        dy = dy.clamp((cb[1] - by + mt).min(0.0), (cb[1] + cb[3] - mb - by - bh).max(0.0));
    }
    if left.is_some() || right.is_some() {
        dx = dx.clamp((cb[0] - bx + ml).min(0.0), (cb[0] + cb[2] - mr - bx - bw).max(0.0));
    }
    (dx != 0.0 || dy != 0.0).then_some([dx, dy])
}

// The sticky boxes that carry `id` as scroll container `source` scrolls along `axis`, the outermost first, itself the last where it is one.
pub(crate) fn sticky_boxes(arena: &RealmArena, id: NodeId, source: NodeId, axis: usize) -> Vec<NodeId> {
    let around = std::iter::successors(Some(id), |&at| scrolled_by(arena, at).map(|(p, _)| p)).take_while(|&at| at != source);
    let mut sticky: Vec<NodeId> = around.filter(|&at| sticky_box(arena, at).is_some() && scroller_along(arena, at, axis).or(arena.layout_root) == Some(source)).collect();
    sticky.reverse();
    sticky
}
// …how far they would have carried it along `axis` were that scrolled to `to`.
pub(crate) fn stuck_at(arena: &RealmArena, sticky: &[NodeId], source: NodeId, axis: usize, to: f64) -> f64 {
    let from = arena.get(source).map_or(0.0, |n| n.scroll[axis]);
    let mut carried = [0.0; 2];
    for &of in sticky {
        let port = scrollport(arena, of).map(|mut port| {
            port[axis] += to - from;
            port
        });
        let [dx, dy] = port.and_then(|port| stuck_in(arena, of, carried, port)).unwrap_or([0.0; 2]);
        carried = [carried[0] + dx, carried[1] + dy];
    }
    carried[axis]
}
// The box of a view timeline's subject on the page as it was laid out, `[x, y, w, h]`: no transform of a box moves it (Scroll
// Animations 1 §3.1) — but an SVG graphics element, which has its geometry's, where that is drawn.
pub(crate) fn subject_box(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    if crate::svg_geometry::outer_svg(arena, id).is_none() {
        return own_box(arena, id);
    }
    let ([x, y, w, h], [dx, dy]) = (crate::svg_geometry::client_rect(arena, id)?, scroll_shift(arena, id));
    Some([x + dx, y + dy, w, h])
}
// …and the scrollport of `id`, the viewport for the root, with nothing scrolled.
pub(crate) fn port_laid_out(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    if Some(id) == arena.layout_root {
        let [w, h] = arena.viewport;
        return Some([0.0, 0.0, w, h]);
    }
    let b = laid(arena, arena.get(id)?)?;
    let e = scrollport_edges(arena, id, b.edges);
    Some([b.x + e[7], b.y + e[4], b.w - e[5] - e[7], b.h - e[4] - e[6]])
}

// A sticky box's containing block: its nearest BLOCK CONTAINER — past a box-less ancestor, past the table parts it sits
// in (a sticky `<th>` holds for the whole TABLE in a browser, not just its row), and past the inline boxes it sits in; a
// spanner's the container whose columns it spans (CSS Multi-column Layout 1 §6.1).
fn sticky_containing_block(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    if let Some(columns) = spanned_columns(arena, id) {
        return Some(columns);
    }
    let display = |at: NodeId| {
        let node = arena.get(at)?;
        Some(box_style(arena, at)?.get_box().walk_display(node.rendering_tag()))
    };
    let mut at = flat_parent(arena, id)?;
    while display(at)?.is_contents() {
        at = flat_parent(arena, at)?;
    }
    while matches!(display(at)?.outside(), DisplayOutside::InternalTable) {
        at = flat_parent(arena, at)?;
    }
    while display(at).is_some_and(|d| matches!(d.outside(), DisplayOutside::Inline) && matches!(d.inside(), DisplayInside::Flow)) {
        at = flat_parent(arena, at)?;
    }
    Some(at)
}

// The rect a sticky box may not leave, its containing block's content box — all of it a SCROLL CONTAINER scrolls
// through, where it is one: a sticky child of a scroller sticks for as long as the scroller has content to scroll
// (Chrome and Firefox: stuck 5px into a 200px scroller scrolled 250px down, where the content box alone let it go),
// short of its padding. One broken over columns has its size of itself, from where it starts.
fn containing_rect(arena: &RealmArena, cb: NodeId) -> Option<[f64; 4]> {
    let b = laid(arena, arena.get(cb)?)?;
    let [x, y, w, h] = within(own_box(arena, cb)?, &b.edges.unwrap_or([0.0; 12]));
    if b.clip & CLIP_SCROLLS == 0 || Some(cb) == arena.layout_root {
        return Some([x, y, w, h]);
    }
    let e = b.edges.unwrap_or([0.0; 12]);
    let [across, down, from_left, from_top] = scroll_region(arena, cb)?;
    let (w, h) = (w.max(across - e[1] - e[3]), h.max(down - e[0] - e[2]));
    let [right, bottom] = [b.x + b.w - e[5] - e[1], b.y + b.h - e[6] - e[2]];
    Some([if from_left == 1.0 { x } else { right - w }, if from_top == 1.0 { y } else { bottom - h }, w, h])
}

// The nearest scroll container that scrolls `id` — not one between an out-of-flow box it is in and that one's containing
// block, nor a fieldset its rendered legend (`scrolled_by`).
pub(crate) fn scroller_around(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    let mut at = id;
    loop {
        let (p, scrolls_it) = scrolled_by(arena, at)?;
        if scrolls_it && is_scroller(arena, p) {
            return Some(p);
        }
        at = p;
    }
}
fn is_scroller(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).and_then(|n| laid(arena, n)).is_some_and(|b| b.clip & CLIP_SCROLLS != 0)
}
// …whether it scrolls along `axis`, and does not clip there beside an axis it scrolls.
fn scrolls_along(arena: &RealmArena, id: NodeId, axis: usize) -> bool {
    let clips = || box_style(arena, id).is_some_and(|s| crate::scroll_boxes::overflows(&s)[axis] == style::computed_values::overflow_x::T::Clip);
    is_scroller(arena, id) && !clips()
}
// …and the nearest that scrolls `id` along `axis`; None for the viewport.
fn scroller_along(arena: &RealmArena, id: NodeId, axis: usize) -> Option<NodeId> {
    let around = std::iter::successors(scroller_around(arena, id), |&p| scroller_around(arena, p));
    around.take_while(|&p| Some(p) != arena.layout_root).find(|&p| scrolls_along(arena, p, axis))
}
// The SCROLLPORT a sticky box sticks within, `[x, y, width, height]` in the document coordinates the boxes are in, each axis
// that of "the nearest scroll container with a matching scrollable axis" (CSS Positioned Layout 3 §3.4): its padding box
// inset by its padding (Chrome pins a sticky child of a `border: 10px; padding: 20px` scroller 30px in), or the viewport —
// each from where its own scroll has moved it to, the viewport of a box in a fixed one where it is.
fn scrollport(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let [across, down] = [0, 1].map(|axis| scroller_along(arena, id, axis));
    let port = port_of(arena, id, across)?;
    if across == down {
        return Some(port);
    }
    let [_, y, _, h] = port_of(arena, id, down)?;
    Some([port[0], y, port[2], h])
}
fn port_of(arena: &RealmArena, id: NodeId, scroller: Option<NodeId>) -> Option<[f64; 4]> {
    let root = arena.layout_root?;
    if let Some(p) = scroller {
        let pn = arena.get(p)?;
        let [x, y, w, h] = content_box(laid(arena, pn)?);
        return Some([x + pn.scroll[0], y + pn.scroll[1], w, h]);
    }
    // (…the viewport, past the root or past an element in the top layer, the root's sibling)
    let [w, h] = arena.viewport;
    let scroll = if scrolls_with_page(arena, id) { arena.get(root)?.scroll } else { [0.0; 2] };
    Some([scroll[0], scroll[1], w, h])
}

// A box's CONTENT box, `[x, y, width, height]`: its border box less the borders and padding the pass laid it out with.
pub(crate) fn content_box(b: &Box) -> [f64; 4] {
    within([b.x, b.y, b.w, b.h], &b.edges.unwrap_or([0.0; 12]))
}

// What a pass laid out, kept on the nodes for the geometry: each record's box (`NodeData::layout_box`), each INLINE
// box's fragments in place of one, off its fragment rows `[inline index, x, y, w, h]` and the node each inline entry is
// (`inline_nids`, `NodeData::layout_frags`), each out-of-flow box's containing block, which its record names by its own
// index (`NodeData::containing_block`), and each element's anonymous boxes, its own by the records of `inputs`
// (`NodeData::anon_boxes`) — all of it the current layout's (`laid_at`) — and each grid
// container's tracks (`RealmState::grid_tracks`) and each multi-column one's gaps (`RealmState::column_gaps`).
pub(crate) fn store_layout(arena: &mut RealmArena, laid: &crate::layout::Laid, inputs: &[crate::layout::Input], inline_nids: &[f64], tall: &[(usize, [f64; 4])]) {
    let pass = arena.layout_pass;
    let nid = |v: f64| NodeId::from_i64(v as i64).filter(|_| v >= 0.0);
    let mut transforms = laid.boxes.iter().any(|b| b.traits & TRAIT_TRANSFORMS != 0);
    let mut by_inline: Vec<Vec<[f64; 4]>> = vec![Vec::new(); inline_nids.len()];
    let mut hung: Vec<usize> = Vec::new();
    for &[at, x, y, w, h, hang, first] in &laid.frags {
        if let Some(list) = by_inline.get_mut(at as usize) {
            list.push([x, y, w, h]);
        }
        if hang != 0.0 {
            hung.push(at as usize);
        }
        if let Some(id) = inline_nids.get(at as usize).and_then(|&v| nid(v)).filter(|_| first != 0.0) {
            if first == crate::layout::BLOCK_RUN {
                arena.block_runs.entry(id).or_default().push([x, y, w, h]);
            } else {
                *arena.on_first_line.entry(id).or_insert(0) += 1;
            }
        }
    }
    // (…and what one with white space that hangs reaches without that: `RealmState::unhung`)
    hung.sort_unstable();
    hung.dedup();
    for &[at, x, y, w, h, hang, _] in laid.frags.iter().filter(|f| !hung.is_empty() && hung.binary_search(&(f[0] as usize)).is_ok()) {
        let Some((id, style)) = inline_nids.get(at as usize).and_then(|&v| nid(v)).and_then(|id| Some((id, box_style(arena, id)?))) else { continue };
        let mut rect = corners([x, y, w, h]);
        let axis = usize::from(crate::writing_modes::is_vertical(crate::writing_modes::wm_of(&style)));
        rect[axis] -= hang.min(0.0);
        rect[axis + 2] -= hang.max(0.0);
        union(arena.unhung.entry(id).or_insert(NO_REACH), rect);
    }
    // (…an element tabled more than once — an inline box broken around block-level boxes, its pieces and the runs of
    // blocks between them — has its fragments in table order: walk.rs `mixed_block`)
    for (at, frags) in inline_nids.iter().zip(by_inline) {
        let Some(id) = nid(*at).filter(|_| !frags.is_empty()) else { continue };
        // (…a widget the lines broke like any inline box, an inline `<fieldset>`, can be transformed as they cannot)
        transforms = transforms
            || box_style(arena, id).is_some_and(|s| has_transform(s.get_box())) && arena.get(id).is_some_and(|n| atomic(arena, id, n));
        let Some(node) = arena.get_mut_quietly(id) else { continue };
        let frags = match node.layout_frags.take().filter(|_| node.laid_at == pass) {
            Some(held) => [&held[..], &frags[..]].concat(),
            None => frags,
        };
        node.layout_box = None;
        node.layout_frags = Some(frags.into_boxed_slice());
        node.laid_at = pass;
        node.anon_boxes = None;
    }
    for b in &laid.boxes {
        let cb = match b.cb {
            _ if b.out_of_flow == 0 => None,
            at if at >= 0 => laid.boxes.get(at as usize).and_then(|c| nid(c.nid)),
            crate::layout::CB_INLINE => inline_nids.get(b.cb_inline as usize).and_then(|&v| nid(v)),
            _ => None,
        };
        if let Some(node) = nid(b.nid).and_then(|id| arena.get_mut_quietly(id)) {
            node.layout_box = Some(*b);
            node.layout_frags = None;
            node.laid_at = pass;
            node.containing_block = cb;
            node.anon_boxes = None;
        }
    }
    arena.foreign_laid = laid.boxes.iter().any(|b| b.out_of_flow == crate::layout::OOF_FOREIGN);
    arena.transform_laid = transforms;
    let element_around = |record: usize| std::iter::successors(inputs.get(record), |r| inputs.get(r.parent as usize)).find_map(|r| nid(r.nid));
    let mut anonymous: Vec<(NodeId, [f64; 4])> = Vec::new();
    // (…but a table's anonymous rows, no more of it than the cells in them and the space between)
    for (record, b) in laid.boxes.iter().enumerate().filter(|&(record, b)| b.nid < 0.0 && inputs[record].display != crate::layout::DISPLAY_TABLE_ROW) {
        if let Some(container) = element_around(record) {
            anonymous.push((container, [b.x, b.y, b.w, b.h]));
            // (…and its lines, as far as they reach past it)
            anonymous.extend(b.line_rect.map(|[l, t, r, bottom]| (container, [b.x + l, b.y + t, r - l, bottom - t])));
        }
    }
    anonymous.sort_by_key(|&(container, _)| container.idx);
    for boxes in anonymous.chunk_by(|a, b| a.0 == b.0) {
        if let Some(node) = arena.get_mut_quietly(boxes[0].0) {
            node.anon_boxes = Some(boxes.iter().map(|&(_, rect)| rect).collect());
        }
    }
    for &(record, rect) in tall {
        if let Some(element) = element_around(record) {
            let mut rect = corners(rect);
            // (…along the line no further than the line reaches: white space that hangs at its end is no overflow)
            if let Some((b, [l, t, r, bottom])) = laid.boxes.get(record).and_then(|b| Some((b, b.line_rect?))) {
                let (start, from, to) = if crate::writing_modes::is_vertical(inputs[record].wm) { (1, b.y + t, b.y + bottom) } else { (0, b.x + l, b.x + r) };
                rect[start] = rect[start].max(from).min(to);
                rect[start + 2] = rect[start + 2].max(from).min(to);
            }
            union(arena.tall_glyphs.entry(element).or_insert(NO_REACH), rect);
        }
    }
    // (…a box broken over columns keeps its pieces beside it, as an inline box does its fragments)
    for (record, pieces) in &laid.columns.pieces {
        if let Some(node) = laid.boxes.get(*record).and_then(|b| nid(b.nid)).and_then(|id| arena.get_mut_quietly(id)) {
            node.layout_frags = Some(pieces.clone().into_boxed_slice());
        }
    }
    let of = |record: usize| nid(laid.boxes.get(record)?.nid);
    arena.column_gaps = laid.columns.gaps.iter().filter_map(|(record, gaps)| Some((of(*record)?, gaps.clone()))).collect();
    arena.stitched = laid.columns.stitched.iter().filter_map(|&(record, stitched)| Some((of(record)?, stitched))).collect();
    if !arena.stitched.is_empty() {
        for &(record, anonymous) in laid.columns.stitched.iter().filter(|&&(record, _)| of(record).is_none()) {
            let Some(around) = element_around(record).and_then(|id| arena.stitched.get_mut(&id)) else { continue };
            let mut reach = around.content.unwrap_or(NO_REACH);
            union(&mut reach, corners(anonymous.rect));
            around.content = Some(reach);
        }
    }
    arena.grid_tracks = laid.tracks.iter().filter_map(|(record, tracks)| Some((nid(laid.boxes.get(*record)?.nid)?, tracks.clone()))).collect();
}

// The offset each of `scrollers` is clamped to, where the range its box has now leaves it out: a scroller whose content shrank
// shows its end. One whose box has no offset now keeps its own, for the box it gets back (Chrome and Firefox: a scroller made
// `display: none`, a table or `overflow: visible`, and a scroller again, is where it was), as does one whose contents are
// skipped (Firefox; Chrome has none to show meanwhile).
pub(crate) fn clamped_scrolls(arena: &RealmArena, scrollers: &[NodeId]) -> Vec<(NodeId, [f64; 2])> {
    let clamped = |id: NodeId| {
        let at = arena.get(id).filter(|_| has_offset(arena, id) && !crate::rendered::skips(arena, id))?.scroll;
        let range = scroll_range(arena, id)?;
        let to = [0, 1].map(|axis| at[axis].clamp(range[axis][0], range[axis][1]));
        (to != at).then_some((id, to))
    };
    let mut moves: Vec<_> = scrollers.iter().filter_map(|&id| clamped(id)).collect();
    // (…each after those in it, in tree order: Chrome 159 and Firefox 162 lay a box out once what it holds is)
    moves.sort_by_cached_key(|&(id, _)| [crate::style::tree_path(arena, id), vec![i64::MAX]].concat());
    moves
}
// The range `id`'s scroll offsets may take in each axis, `[min, max]`: from 0 to how far its region reaches past its
// scrollport — the viewport for the root, else its padding box — or to 0 from minus that where it scrolls from its far
// edge — and nowhere where the region fits as it is, which its size to a whole pixel (`scroll_size`) may not, or along an
// axis of `overflow: clip`, which "forbids scrolling entirely" (CSS Overflow 3 §3.1) beside one that scrolls too. None for a
// node with no box.
pub(crate) fn scroll_range(arena: &RealmArena, id: NodeId) -> Option<[[f64; 2]; 2]> {
    let ([w, h, from_left, from_top], [port_w, port_h]) = region_and_port(arena, id)?;
    // (…a text field clips in both, and scrolls its text all the same: Chrome, Firefox)
    let clips = |style: Arc<ComputedValues>| crate::scroll_boxes::overflows(&style).map(|o| o == style::computed_values::overflow_x::T::Clip);
    let [still_x, still_y] = box_style(arena, id).filter(|_| Some(id) != arena.layout_root).map(clips).filter(|&on| on != [true; 2]).unwrap_or_default();
    let span = |size: f64, port: f64, from_start: f64, still: bool| {
        let reach = if !still && exceeds_port(size, port) { (size.round() - port).max(0.0) } else { 0.0 };
        if from_start == 1.0 { [0.0, reach] } else { [-reach, 0.0] }
    };
    Some([span(w, port_w, from_left, still_x), span(h, port_h, from_top, still_y)])
}
// …how far that reaches, to no whole pixel.
pub(crate) fn scroll_reach(arena: &RealmArena, id: NodeId) -> Option<[f64; 2]> {
    region_and_port(arena, id).map(|([w, h, ..], [port_w, port_h])| [w - port_w, h - port_h])
}
// Whether its region reaches past its scrollport in each axis, by however little (`scroll_range` may have it nowhere to go).
pub(crate) fn overflows_port(arena: &RealmArena, id: NodeId) -> [bool; 2] {
    region_and_port(arena, id).map_or([false; 2], |([w, h, ..], [port_w, port_h])| [exceeds_port(w, port_w), exceeds_port(h, port_h)])
}
fn exceeds_port(size: f64, port: f64) -> bool {
    size - port >= crate::layout::LAYOUT_UNIT
}
// …the two of them: the region as `scroll_region` has it, and the size of the scrollport.
fn region_and_port(arena: &RealmArena, id: NodeId) -> Option<([f64; 4], [f64; 2])> {
    let region = scroll_region(arena, id)?;
    let port = if Some(id) == arena.layout_root {
        arena.viewport
    } else {
        let b = laid(arena, arena.get(id)?)?;
        let e = scrollport_edges(arena, id, b.edges);
        [b.w - e[5] - e[7], b.h - e[4] - e[6]]
    };
    Some((region, port))
}

// The box the last layout placed `id` in, `[x, y, w, h]` in document coordinates: its record's border box, or the union
// of an inline box's fragments.
pub(crate) fn placed_box(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let node = arena.get(id)?;
    if let Some(b) = laid(arena, node) {
        return Some([b.x, b.y, b.w, b.h]);
    }
    let frags = laid_frags(arena, node)?;
    let [mut x0, mut y0, mut x1, mut y1] = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for &[x, y, w, h] in frags {
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x + w);
        y1 = y1.max(y + h);
    }
    Some([x0, y0, x1 - x0, y1 - y0])
}

// The effective zoom of `id`'s box, which the lengths CSSOM View reads off an element — its offsets, its client box, its
// scrolling area, the used values `getComputedStyle` reports — are unzoomed by (CSS Viewport 1 §5: in its own coordinate
// space, where its client rects are not): Chrome's and Firefox's `zoom: 2; width: 50px` box is 50 wide to `offsetWidth`
// and `getComputedStyle`, 100 to `getBoundingClientRect`.
pub(crate) fn zoom_of(arena: &RealmArena, id: NodeId) -> f64 {
    box_style(arena, id).map_or(1.0, |s| s.effective_zoom.value() as f64)
}

// ── offsets ────────────────────────────────────────────────────────────────────────────────────────────────────
// CSSOM View's `offsetParent`, `offsetLeft` / `offsetTop` and `offsetWidth` / `offsetHeight` of `id`, as `[offsetParent
// nid (-1 for none), left, top, width, height]` — None for an element with no box (a `display: contents` one, one not
// rendered), whose offsets are all 0. Layout positions, in document space: no scroll moves them and no transform (Chrome:
// a `rotate(45deg)` 100x50 box is 100 wide, its client rect 106).
pub(crate) fn offsets(arena: &RealmArena, id: NodeId) -> Option<[f64; 5]> {
    let [x, y] = offset_origin(arena, id)?;
    let [_, _, w, h] = placed_box(arena, id)?;
    let zoom = zoom_of(arena, id);
    let round = |v: f64| crate::walk::js_round(v / zoom);
    // (…the BODY's own position is 0, whatever its margin puts it at: CSSOM View answers zero for "the HTML body element")
    if is_body(arena, id) {
        return Some([-1.0, 0.0, 0.0, round(w), round(h)]);
    }
    let parent = offset_parent(arena, id);
    let static_body = |p: NodeId| is_body(arena, p) && !positioned(arena, p);
    let [px, py] = match parent {
        // (…from the offsetParent's PADDING edge — but a static `<body>`'s offsets are the ROOT's border box's, its
        // margin NOT subtracted, where CSSOM View would: a body-level element is at 8, not 0, in Chrome and Firefox, and 11
        // under a root moved 30 down by its margin and a relative offset — not 41, its distance from the viewport's top —
        // and the initial containing block's for a box placed against that, which no root moves: an absolute box at
        // `top: 0` under a root 20 down by its margin is at 0 in both)
        Some(p) if static_body(p) => match arena.layout_root.and_then(|root| placed_box(arena, root)) {
            Some([x, y, _, _]) if !arena.get(id).and_then(|n| laid(arena, n)).is_some_and(|b| b.out_of_flow != 0 && b.cb == CB_RECT) => [x, y],
            _ => [0.0, 0.0],
        },
        Some(p) => {
            // (…which carries it as far as it has stuck itself)
            let [bx, by] = first_corner(arena, p)?;
            // (…and a NON-ATOMIC inline offsetParent's BORDER edge: a positioned `<span style="border: 5px">` puts a child
            // at its own border edge 5 from it, where an `inline-block` in the same shape says 0)
            let inline = box_style(arena, p).is_some_and(|s| non_replaced_inline(arena, p, &s));
            let e = if inline { [0.0; 12] } else { declared_edges(arena, p).unwrap_or([0.0; 12]) };
            [bx + e[7], by + e[4]]
        }
        _ => [0.0, 0.0],
    };
    Some([parent.map_or(-1.0, NodeId::to_f64), round(x - px), round(y - py), round(w), round(h)])
}
// Where `id`'s offsets are measured from, in document space: its first CSS box's corner — a broken inline's FIRST piece,
// not the union, whose left edge is the leftmost line's (Chrome: a link 36px into a line that wraps is at 36, its
// bounding rect at 0) — moved by how far it has stuck if it is sticky (`rect.top + scrollY` stays its `offsetTop`), and by
// how far its anchor's scrolling carried it (Chrome and Firefox).
fn offset_origin(arena: &RealmArena, id: NodeId) -> Option<[f64; 2]> {
    let [x, y] = first_corner(arena, id)?;
    let [dx, dy] = sticky_delta(arena, id).unwrap_or([0.0; 2]);
    let [ax, ay] = crate::anchors::scroll_shift(arena, id).unwrap_or([0.0; 2]);
    Some([x + dx - ax, y + dy - ay])
}
fn first_corner(arena: &RealmArena, id: NodeId) -> Option<[f64; 2]> {
    let style = box_style(arena, id)?;
    if is_boxless(arena, id, &style) {
        return None;
    }
    let node = arena.get(id)?;
    if let Some(frags) = laid_frags(arena, node).filter(|f| f.len() > 1) {
        return Some([frags[0][0], frags[0][1]]);
    }
    let [x, y, _, _] = placed_box(arena, id)?;
    Some([x, y])
}
// CSSOM View's `offsetParent`: none for the root, the body, and a FIXED box no ancestor is the containing block of
// (Chrome: null, and `left: 40px` as its offsetLeft whatever it sits in); else the nearest FLAT-TREE ancestor that is
// one of its shadow-including ancestors and the containing block of absolutely positioned boxes — positioned, or transformed,
// filtered, contained (a `translateX(10px)` div is an absolute child's, 4 from it, where the body is 14) — or the body,
// or, for a static `id`, an HTML `<td>` / `<th>` / `<table>` with a box (by tag: a `display: block` `<td>` still counts,
// a `display: table-cell` `<div>` does not, a box-less one is passed). A fixed box's is the one ancestor that contains
// it, whatever positioned ones lie between. A positioned shadow HOST is one, its shadow content its descendants; a box
// in a shadow tree its slotted content is not in is passed — hidden from it whether the tree is open or closed, as
// `offsetParent-across-shadow-boundaries.html` holds both engines to (the spec's text says closed only) — and a FIXED
// one there that nothing contains ends the walk with none. An element in the top layer is the root's sibling: nothing
// contains a fixed box in it, nor one inside it past it, and an absolute one's is the body.
fn offset_parent(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    use style::computed_values::position::T as Position;
    let node = arena.get(id)?;
    if is_body(arena, id) || node.parent.and_then(|p| arena.get(p)).is_some_and(|p| p.kind == crate::dom::NodeKind::Document) {
        return None;
    }
    let style = box_style(arena, id)?;
    let contains = |p: NodeId| {
        let (Some(pn), Some(ps)) = (arena.get(p), box_style(arena, p)) else { return false };
        !is_boxless(arena, p, &ps) && crate::walk::contains_out_of_flow(&ps, arena, p, pn)
    };
    // (…whether some flat-tree ancestor of `from` is the containing block of fixed boxes — none past the top layer)
    let contained = |from: NodeId| std::iter::successors(render_parent(arena, from), |&q| render_parent(arena, q)).any(contains);
    let fixed = style.get_box().clone_position() == Position::Fixed;
    if fixed && !contained(id) {
        return None;
    }
    // (…and for an absolute box in the top layer the body, the walk's last answer once none of its ancestors is its
    // containing block: CSSOM View has no word for the top layer, and the engines part — Firefox answers the body,
    // Chrome none, as for a fixed box)
    if arena.in_top_layer(id) {
        return std::iter::successors(flat_parent(arena, id), |&p| flat_parent(arena, p)).find(|&p| is_body(arena, p));
    }
    let position = style.get_box().clone_position();
    let static_id = position == Position::Static;
    // (…by way of what contains a spanner, the multi-column container, past a positioned box between, but for an absolute one in
    // it: the offsets are from there in Chrome and Firefox, whose `offsetParent` alone goes with them)
    let around = |p: NodeId| if position.is_absolutely_positioned() { flat_parent(arena, p) } else { render_parent(arena, p) };
    let mut at = spanned_columns(arena, id).or_else(|| flat_parent(arena, id));
    let mut past_containing = false;
    while let Some(p) = at {
        let pn = arena.get(p)?;
        if pn.kind != crate::dom::NodeKind::Element {
            break;
        }
        // (…one in a shadow tree `id` is not in is no offset parent of its: slotted content is not told of a positioned
        // box inside the shadow tree it is slotted through, open or closed — `offsetParent-across-shadow-boundaries`)
        let hidden = !arena.shadow_including_ancestor(p, id);
        if hidden && box_style(arena, p).is_some_and(|s| s.get_box().clone_position() == Position::Fixed) && !contained(p) {
            return None;
        }
        // (…past the one that contains a fixed box, hidden from it, the next as for any: Chrome's and Firefox's, where CSSOM
        // View has a box in a fixed position containing block look for another of those alone, and so none)
        let within_containing = fixed && !past_containing;
        past_containing |= hidden && contains(p);
        // (…a fixed box's only the one that contains it: a positioned ancestor or the body inside that is passed)
        let cell = static_id && ["td", "th", "table"].iter().any(|t| pn.is_html_named(t)) && offset_origin(arena, p).is_some();
        let qualifies = if within_containing { contains(p) } else { is_body(arena, p) || positioned(arena, p) || contains(p) || cell };
        if !hidden && qualifies {
            return Some(p);
        }
        at = around(p);
    }
    None
}
// Is `id` its document's BODY: the root `<html>`'s `<body>` child?
fn is_body(arena: &RealmArena, id: NodeId) -> bool {
    let parent = |n: NodeId| arena.get(n).and_then(|n| n.parent).and_then(|p| arena.get(p).map(|d| (p, d)));
    arena.get(id).is_some_and(|n| n.is_html_named("body"))
        && parent(id).is_some_and(|(p, html)| html.is_html_named("html") && parent(p).is_some_and(|(_, d)| d.kind == crate::dom::NodeKind::Document))
}
// …with the size the box has of itself, `[x, y, w, h]` from the corner of its first piece: what CSSOM reports of it, and a
// percentage in it is of. A box broken over columns has the size of its pieces one after the other — Chrome's `width: 192px;
// height: 100px` of a 100px box in two columns, where its bounding client rect is 400 by 50 (Firefox has the height of the
// first piece).
pub(crate) fn own_box(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let whole = placed_box(arena, id)?;
    let Some(pieces) = arena.get(id).filter(|n| laid(arena, n).is_some()).and_then(|n| laid_frags(arena, n)) else { return Some(whole) };
    let ([x, y, ..], [_, _, w, h]) = (pieces[0], arena.stitched.get(&id).map_or(whole, |s| s.rect));
    Some([x, y, w, h])
}
// …and its content box so.
pub(crate) fn own_content_box(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let b = laid(arena, arena.get(id)?)?;
    Some(within(own_box(arena, id)?, &b.edges.unwrap_or([0.0; 12])))
}
// Box `id`'s border box in the coordinates the insets of a box placed against `around` are in: as laid out — but with the
// columns `around` is broken over one after the other in one, from the corner of its first piece.
pub(crate) fn box_in_flow(arena: &RealmArena, id: NodeId, around: Option<NodeId>) -> Option<[f64; 4]> {
    let Some((flow, corner)) = around.and_then(|cb| Some((arena.stitched.get(&cb)?.rect, own_box(arena, cb)?))) else { return placed_box(arena, id) };
    let Some([x, y, w, h]) = unbroken(arena, id) else { return placed_box(arena, id) };
    Some([x - flow[0] + corner[0], y - flow[1] + corner[1], w, h])
}
// The multi-column container whose columns `id` spans, out of a box in one of them or right in it, None for any other box: what is in the
// columns by itself is kept as it is there (`RealmState::stitched`), all but the spanners.
pub(crate) fn spanned_columns(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    if arena.column_gaps.is_empty() || arena.stitched.contains_key(&id) || laid(arena, arena.get(id)?).is_none() {
        return None;
    }
    // (…nor one out of the flow, which hangs from the columns)
    if box_style(arena, id)?.get_box().clone_position().is_absolutely_positioned() {
        return None;
    }
    let holds = |p: &NodeId| arena.column_gaps.contains_key(p) || arena.stitched.get(p).is_some_and(|flow| flow.open);
    let around = box_parent(arena, id).filter(holds)?;
    std::iter::successors(Some(around), |&at| box_parent(arena, at)).find(|at| arena.column_gaps.contains_key(at))
}
// Which column of those the clipping box `clipper` is broken over what `el` draws at `at`, where the layout put it, is in: how
// far that column is across from the first, along which axis, with how far each piece of `clipper` is — None where `at` is
// not given and `el` is in several.
pub(crate) fn column_around(arena: &RealmArena, el: NodeId, at: Option<[f64; 4]>, clipper: NodeId) -> Option<(usize, Vec<f64>, f64)> {
    let whole = |id: NodeId| arena.get(id).and_then(|n| laid_frags(arena, n)).is_none_or(|f| f.len() < 2);
    let at = at.or_else(|| placed_box(arena, el).filter(|_| whole(el)))?;
    // (…the box around it that was put in those columns by itself: not one in columns within them, which moved with them)
    let (mut up, mut own) = (el, None);
    loop {
        if arena.column_gaps.contains_key(&up) {
            own = None;
        }
        own = own.or_else(|| arena.stitched.contains_key(&up).then_some(up));
        if up == clipper {
            break;
        }
        up = clipping_parent(arena, up)?;
    }
    let columns = std::iter::successors(box_parent(arena, clipper), |&at| box_parent(arena, at)).find(|at| arena.column_gaps.contains_key(at))?;
    use crate::walk::{flow_sides, Side};
    let across = usize::from(matches!(flow_sides(&*box_style(arena, columns)?)[0], Side::Left | Side::Right));
    let pieces = |id: NodeId| arena.get(id).and_then(|n| laid_frags(arena, n)).map_or_else(|| placed_box(arena, id).into_iter().collect(), <[_]>::to_vec);
    let from = |id: NodeId| arena.stitched.get(&id).map(|flow| flow.rect[across]);
    // (…the piece it is beside, and starts in: what is too long for its line goes past the end of that — else the nearest that
    // starts after it, as what a negative margin takes out of its column does)
    let own = own?;
    let backwards = matches!(flow_sides(&*box_style(arena, own)?)[2], Side::Right | Side::Bottom);
    let away = |p: &[f64; 4]| {
        let down = 1 - across;
        let middle = at[down] + at[down + 2] / 2.0;
        let starts = at[across] - p[across];
        let into = if backwards { p[across + 2] - at[across + 2] - starts } else { starts };
        let off = if into > p[across + 2] + 0.01 { 2.0 } else { f64::from(u8::from(into < -0.01)) };
        ((p[down] - middle).max(middle - p[down] - p[down + 2]).max(0.0), off, into.abs())
    };
    let beside = pieces(own).into_iter().min_by(|a, b| away(a).partial_cmp(&away(b)).unwrap_or(std::cmp::Ordering::Equal))?;
    let start = from(clipper)?;
    Some((across, pieces(clipper).iter().map(|p| p[across] - start).collect(), beside[across] - from(own)?))
}
// …and which piece of `around`, a box broken over columns, is in that column, the nearest down it.
pub(crate) fn piece_around(arena: &RealmArena, el: NodeId, at: [f64; 4], around: NodeId) -> Option<usize> {
    let (across, shifts, column) = column_around(arena, el, Some(at), around)?;
    let pieces = column_pieces(arena, around)?;
    let down = 1 - across;
    let away = |piece: &[f64; 4]| (at[down] - piece[down] - piece[down + 2]).max(piece[down] - at[down] - at[down + 2]);
    let beside = pieces.iter().enumerate().filter(|&(k, _)| (shifts[k] - column).abs() < 0.5);
    beside.min_by(|a, b| away(a.1).total_cmp(&away(b.1))).map(|(k, _)| k)
}
// The pieces of a box broken over columns, where the layout put them; None of any other, and of one in more of them than what
// is done with each beside every other is worth.
pub(crate) fn column_pieces(arena: &RealmArena, id: NodeId) -> Option<&[[f64; 4]]> {
    const MOST: usize = 512;
    if arena.column_gaps.is_empty() {
        return None;
    }
    let node = arena.get(id)?;
    laid_frags(arena, node).filter(|f| (2..=MOST).contains(&f.len()) && laid(arena, node).is_some())
}
// …where it is with those columns one after the other in one, None for one in none of them: a spanner, and all it holds.
fn unbroken(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    if let Some(own) = arena.stitched.get(&id) {
        return Some(own.rect);
    }
    let mut around = id;
    while !arena.stitched.contains_key(&around) {
        if spanned_columns(arena, around).is_some() {
            return None;
        }
        around = box_parent_or_inline(arena, around)?;
    }
    let flow = arena.stitched.get(&around)?;
    // (…its fragments each as far down as the pieces before the one it is in reach)
    let whole = [placed_box(arena, around)?];
    let pieces = arena.get(around).and_then(|n| laid_frags(arena, n)).unwrap_or(&whole);
    let own = [placed_box(arena, id)?];
    let block_start = crate::walk::flow_sides(&*box_style(arena, around)?)[0];
    let mut reach = NO_REACH;
    for &[x, y, w, h] in arena.get(id).and_then(|n| laid_frags(arena, n)).unwrap_or(&own) {
        let [cx, cy] = [x + w / 2.0, y + h / 2.0];
        let at = pieces.iter().position(|&[l, t, w, h]| cx >= l && cx <= l + w && cy >= t && cy <= t + h).unwrap_or(0);
        let before = |axis: usize| pieces[..at].iter().map(|p| p[axis]).sum::<f64>();
        let ([l, t, pw, _], [fx, fy, fw, _]) = (pieces[at], flow.rect);
        let [left, top] = match block_start {
            crate::walk::Side::Left => [fx + before(2), fy],
            crate::walk::Side::Right => [fx + fw - before(2) - pw, fy],
            _ => [fx, fy + before(3)],
        };
        union(&mut reach, corners([x - l + left, y - t + top, w, h]));
    }
    let [l, t, r, b] = reach;
    Some([l, t, r - l, b - t])
}

// Is `id` positioned — a box whose `position` is anything but `static`?
fn positioned(arena: &RealmArena, id: NodeId) -> bool {
    box_style(arena, id).is_some_and(|s| s.get_box().clone_position() != style::computed_values::position::T::Static && !is_boxless(arena, id, &s))
}

// …and where the page's scrolling has carried it to: in VIEWPORT coordinates, untransformed.
pub(crate) fn laid_out_box(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    Some(Frame::Viewport.of(arena, id, placed_box(arena, id)?))
}
// The coordinates a box is asked in: the viewport's, or the page's as it was laid out, which no scrolling moves — nor a
// sticky box's sticking, itself of how far its scroller scrolls (`containing_rect`).
#[derive(Clone, Copy)]
pub(crate) enum Frame {
    Viewport,
    Page,
}
impl Frame {
    // Rect `[x, y, w, h]` of `id`, of the page as it was laid out.
    pub(crate) fn of(self, arena: &RealmArena, id: NodeId, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
        let [sx, sy] = match self {
            Frame::Viewport => scroll_shift(arena, id),
            Frame::Page => [0.0; 2],
        };
        [x - sx, y - sy, w, h]
    }
}

// …with its own size, the box its transform goes by (Chrome and Firefox: `scale(0.5)` of a box in two columns, each 192px wide,
// is about 96px in): its border box, or the content box where its `transform-box` is that or `fill-box` (CSS Transforms 1 §5).
// A table's is its wrapper's border box in either case, as the text and Firefox have it — Chrome goes by the content box of
// its grid — and a row's, a row group's or a column's, which has no padding or border of its own, its border box.
pub(crate) fn reference_box(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> Option<[f64; 4]> {
    use style::values::computed::TransformBox;
    let whole = own_box(arena, id)?;
    if !matches!(style.get_box().transform_box, TransformBox::ContentBox | TransformBox::FillBox) {
        return Some(whole);
    }
    let display = style.get_box().clone_display();
    if is_table_box(arena, id, style) || display.outside() == DisplayOutside::InternalTable && display.inside() != DisplayInside::TableCell {
        return Some(whole);
    }
    Some(within(whole, &declared_edges(arena, id).unwrap_or([0.0; 12])))
}
// Rect `[x, y, w, h]` less the padding and the borders of edges `e`.
fn within([x, y, w, h]: [f64; 4], e: &[f64; 12]) -> [f64; 4] {
    let [top, right, bottom, left] = [e[0] + e[4], e[1] + e[5], e[2] + e[6], e[3] + e[7]];
    [x + left, y + top, (w - left - right).max(0.0), (h - top - bottom).max(0.0)]
}

// ── transforms ─────────────────────────────────────────────────────────────────────────────────────────────────
// A transform does not move the element in FLOW, but it moves the box the page can MEASURE: a client rect and a hit
// test see the transformed quad. The map from an element's own coordinates to the viewport is its transform taken
// ABOUT ITS ORIGIN, then every transformed ancestor's, outermost last — crossing into each parent as css-transforms-2
// orders it: the parent's `perspective`, then a FLATTEN unless the parent shares its 3D rendering context. 4x4s in
// CSS `matrix3d()` order (column-major), as the style engine composes them.
pub(crate) type M4 = [f64; 16];

pub(crate) fn multiply(a: &M4, b: &M4) -> M4 {
    let mut out = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            out[c * 4 + r] = a[r] * b[c * 4] + a[4 + r] * b[c * 4 + 1] + a[8 + r] * b[c * 4 + 2] + a[12 + r] * b[c * 4 + 3];
        }
    }
    out
}
pub(crate) fn translate([x, y, z]: [f64; 3]) -> M4 {
    [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, x, y, z, 1.0]
}
// `m` taken about `origin`: `translate(origin) · m · translate(-origin)`.
fn about(origin: [f64; 3], m: &M4) -> M4 {
    multiply(&translate(origin), &multiply(m, &translate(origin.map(|v| -v))))
}
// A 3D map FLATTENED onto the plane it lands in (css-transforms-2 §6): no z in, none out.
fn flatten(m: &M4) -> M4 {
    let mut out = *m;
    for i in [2, 6, 8, 9, 11, 14] {
        out[i] = 0.0;
    }
    out[10] = 1.0;
    out
}

// The map from `id`'s box to the viewport, None where nothing on the way transforms it: its own step,
// then each ancestor's after crossing into it — and the chain an ancestor maps ITS box by, taken whole, from the first
// crossing that FLATTENS (or that carries no map at all): `flatten(A · B)` is `flatten(A) · B` only where B is flat,
// so across a `preserve-3d` boundary the steps are composed one by one.
pub(crate) fn transform_chain(arena: &RealmArena, id: NodeId) -> Option<M4> {
    if !arena.transform_laid {
        return None;
    }
    // (…walked up to the first ancestor whose own is known, and composed back down: a page's tree may be deeper than a
    // stack. Each box on the way with its map into the ancestor after it)
    let mut pending = Vec::new();
    let mut of = id;
    let mut chain = loop {
        if let Some(&known) = memo(arena).chains.get(&of) {
            break known;
        }
        let mut m = transform_step(arena, of, Frame::Viewport);
        let mut at = of;
        let flattened = loop {
            let Some(up) = boxed_parent(arena, at) else { break None };
            let crossed = cross_into(arena, up, m, Frame::Viewport);
            if m.is_none() || !shares_context(arena, up) {
                break Some((up, crossed));
            }
            m = compose(transform_step(arena, up, Frame::Viewport), crossed);
            at = up;
        };
        let Some((up, crossed)) = flattened else {
            memo(arena).chains.insert(of, m);
            break m;
        };
        pending.push((of, crossed));
        of = up;
    };
    for (below, inner) in pending.into_iter().rev() {
        chain = compose(chain, inner);
        memo(arena).chains.insert(below, chain);
    }
    chain
}
// …and the same map UNFLATTENED — each step and each perspective composed as it is, no z dropped at a crossing — which
// is what Intersection Observer v2's "effective transformation matrix" is: a `translateZ(10px)` that flattening makes a
// no-op still moves the box off its plane (Chrome: not visible). A perspective projects only what is transformed under
// it, an identity transform too (Chrome: a plain child of a `perspective` box is visible, a `translateZ(0)` one is not).
// None where nothing transforms it.
pub(crate) fn unflattened_chain(arena: &RealmArena, id: NodeId) -> Option<M4> {
    let mut m = transform_step(arena, id, Frame::Viewport);
    let mut transformed = declares_transform(arena, id);
    let mut at = id;
    while let Some(up) = render_parent(arena, at).filter(|&n| arena.get(n).is_some_and(|n| n.kind == NodeKind::Element)) {
        let perspective = if transformed { perspective_step(arena, up, Frame::Viewport) } else { None };
        for step in [perspective, transform_step(arena, up, Frame::Viewport)].into_iter().flatten() {
            m = Some(m.map_or(step, |inner| multiply(&step, &inner)));
        }
        transformed |= declares_transform(arena, up);
        at = up;
    }
    m
}
// The element whose box `id`'s is in, for how it is drawn: its nearest ancestor that has one — a 3D rendering context goes
// through a `display: contents`, as Chrome's and Firefox's do.
pub(crate) fn boxed_parent(arena: &RealmArena, id: NodeId) -> Option<NodeId> {
    let element = |n: &NodeId| arena.get(*n).is_some_and(|n| n.kind == NodeKind::Element);
    let mut up = render_parent(arena, id).filter(element)?;
    while box_style(arena, up).is_some_and(|style| is_boxless(arena, up, &style)) {
        up = render_parent(arena, up).filter(element)?;
    }
    Some(up)
}

// What of an element a transform leaves unshown (css-transforms-1 §3: "If a transform function causes the current
// transformation matrix of an object to be non-invertible, the object and its content do not get displayed";
// css-transforms-2 §5: a `backface-visibility: hidden` one whose back is to the viewer): the 3D rendering context it is
// in — all of what it holds — or its plane, but not the planes in that context its children are where it shares it with
// them (`own_plane`).
#[derive(Clone, Copy, Default)]
struct Unshown {
    context: bool,
    plane: bool,
}
pub(crate) fn unshown(arena: &RealmArena, id: NodeId) -> bool {
    if !arena.transform_laid {
        return false;
    }
    let mut pending = Vec::new();
    let mut at = Some(id);
    let mut above = loop {
        let Some(of) = at else { break Unshown::default() };
        if let Some(&known) = memo(arena).unshown.get(&of) {
            break known;
        }
        pending.push(of);
        at = boxed_parent(arena, of);
    };
    for of in pending.into_iter().rev() {
        let context = if own_plane(arena, of) { above.context } else { above.plane };
        let context = context || collapsed(arena, of);
        above = Unshown { context, plane: context || turned_away(arena, of) };
        memo(arena).unshown.insert(of, above);
    }
    above.plane
}
// Whether `id`'s own transform leaves it no depth or no area.
pub(crate) fn collapsed(arena: &RealmArena, id: NodeId) -> bool {
    transform_step(arena, id, Frame::Viewport).is_some_and(|m| determinant(&m) == 0.0)
}
// Whether `id`, in the 3D rendering context of the box it is in, is a plane apart from that one's: a box with a transform, or a
// `will-change` that names one, or `preserve-3d`, a grouped one too — Firefox; Chrome hides every one with the box it is in.
pub(crate) fn own_plane(arena: &RealmArena, id: NodeId) -> bool {
    use style::computed_values::transform_style::T as TransformStyle;
    use style::values::specified::box_::WillChangeBits;
    boxed_parent(arena, id).is_some_and(|up| shares_context(arena, up)) && box_style(arena, id).is_some_and(|style| {
        let b = style.get_box();
        (has_transform(b) || b.transform_style == TransformStyle::Preserve3d || b.will_change.bits.intersects(WillChangeBits::TRANSFORM))
            && takes_transforms(arena, id, &style)
    })
}
// Whether `id` is `backface-visibility: hidden` and its back is to the viewer: whether the normal of its plane points away
// once the 3D rendering context it is in has turned it, by the transforms and the perspectives of what shares it.
pub(crate) fn turned_away(arena: &RealmArena, id: NodeId) -> bool {
    use style::computed_values::backface_visibility::T as Backface;
    // (…a transformable element's alone: no non-replaced inline's)
    if box_style(arena, id).is_none_or(|s| s.get_box().backface_visibility != Backface::Hidden || !takes_transforms(arena, id, &s)) {
        return false;
    }
    scene_map(arena, id).is_some_and(|m| {
        let facing = m[0] * (m[5] * m[15] - m[13] * m[7]) - m[4] * (m[1] * m[15] - m[13] * m[3]) + m[12] * (m[1] * m[7] - m[5] * m[3]);
        facing * determinant(&m) < 0.0
    })
}
// The map from `id`'s box to its 3D rendering context's space, the perspective it is seen in with it, no z dropped on the
// way: None where nothing does.
pub(crate) fn scene_map(arena: &RealmArena, id: NodeId) -> Option<M4> {
    let mut m = transform_step(arena, id, Frame::Viewport);
    let mut at = id;
    while let Some(up) = boxed_parent(arena, at) {
        let shared = shares_context(arena, up);
        m = compose(perspective_step(arena, up, Frame::Viewport), m);
        if !shared {
            break;
        }
        m = compose(transform_step(arena, up, Frame::Viewport), m);
        at = up;
    }
    m
}
// …of a box `id` in the box `up`, which shares its context with it and whose own map is `m`.
pub(crate) fn scene_step(arena: &RealmArena, m: Option<M4>, up: NodeId, id: NodeId) -> Option<M4> {
    compose(compose(m, perspective_step(arena, up, Frame::Viewport)), transform_step(arena, id, Frame::Viewport))
}
fn compose(outer: Option<M4>, inner: Option<M4>) -> Option<M4> {
    match (outer, inner) {
        (Some(outer), Some(inner)) => Some(multiply(&outer, &inner)),
        (outer, inner) => outer.or(inner),
    }
}
fn determinant(m: &M4) -> f64 {
    // (…by the 2x2 minors of its first two columns and of its last two)
    let minor = |c: usize, i: usize, j: usize| m[c * 4 + i] * m[c * 4 + 4 + j] - m[c * 4 + 4 + i] * m[c * 4 + j];
    let [near, far] = [0, 2].map(|c| move |i, j| minor(c, i, j));
    near(0, 1) * far(2, 3) - near(0, 2) * far(1, 3) + near(0, 3) * far(1, 2) + near(1, 2) * far(0, 3) - near(1, 3) * far(0, 2) + near(2, 3) * far(0, 1)
}
// Whether `node` declares a transform that applies to it — `transform`, `translate`, `rotate` or `scale`, an identity
// one too — on a box a transform applies to.
fn declares_transform(arena: &RealmArena, node: NodeId) -> bool {
    let Some(style) = box_style(arena, node) else { return false };
    has_transform(style.get_box())
        && !is_boxless(arena, node, &style)
        && takes_transforms(arena, node, &style)
}
fn cross_into(arena: &RealmArena, node: NodeId, m: Option<M4>, frame: Frame) -> Option<M4> {
    let mut m = m?;
    if let Some(p) = perspective_step(arena, node, frame) {
        m = multiply(&p, &m);
    }
    Some(if shares_context(arena, node) { m } else { flatten(&m) })
}

// Whether `node`'s children share its 3D rendering context: `transform-style: preserve-3d`, which a GROUPING property
// makes `flat` all the same (css-transforms-2 §6.1 — Chrome: an overflow other than visible, a filter, an opacity
// below 1, isolation, a blend mode, a `clip`, a clip path, a mask, a `will-change` naming one of them; not `contain: paint`) and
// a non-replaced inline box, no transformable element, never has.
pub(crate) fn shares_context(arena: &RealmArena, node: NodeId) -> bool {
    use style::computed_values::transform_style::T as TransformStyle;
    let Some(style) = box_style(arena, node) else { return false };
    let b = style.get_box();
    b.transform_style == TransformStyle::Preserve3d && !groups(&style) && takes_transforms(arena, node, &style)
}
fn groups(style: &ComputedValues) -> bool {
    use style::computed_values::isolation::T as Isolation;
    use style::computed_values::mix_blend_mode::T as MixBlendMode;
    use style::computed_values::overflow_x::T as Overflow;
    let b = style.get_box();
    let effects = style.get_effects();
    b.overflow_x != Overflow::Visible
        || b.overflow_y != Overflow::Visible
        || effects.opacity < 1.0
        || b.isolation == Isolation::Isolate
        || effects.mix_blend_mode != MixBlendMode::Normal
        || !effects.filter.0.is_empty()
        || !effects.backdrop_filter.0.is_empty()
        || crate::clip_path::clip_applies(style)
        || style.get_svg().mask_image.0.iter().any(|i| !matches!(i, style::values::computed::Image::None))
        || !matches!(style.get_svg().clip_path, style::values::generics::basic_shape::GenericClipPath::None)
        || will_change_groups(b)
}
// …a `will-change` naming one of them — asked only of a `preserve-3d` box, so its names are read off its text.
fn will_change_groups(b: &style::properties::style_structs::Box) -> bool {
    use style_traits::ToCss;
    const GROUPING: [&str; 8] = ["opacity", "filter", "backdrop-filter", "clip-path", "mask", "mask-image", "isolation", "mix-blend-mode"];
    let names = b.will_change.to_css_string();
    names.split(", ").any(|n| GROUPING.contains(&n))
}

// The parent's `perspective`, about its `perspective-origin`, in the coordinates of `frame` — None for `none` (a negative depth
// is no value; zero is one, floored at a pixel as the function is). (Its percentages are of its reference box; its place is
// from its border box's corner all the same: Chrome and Firefox, where css-transforms-2 §9 has the reference box's.)
fn perspective_step(arena: &RealmArena, node: NodeId, frame: Frame) -> Option<M4> {
    use style::values::generics::box_::Perspective;
    let style = box_style(arena, node)?;
    let b = style.get_box();
    let Perspective::Length(d) = &b.perspective else { return None };
    if is_boxless(arena, node, &style) {
        return None;
    }
    let [x, y, ..] = frame.of(arena, node, own_box(arena, node)?);
    let [_, _, w, h] = reference_box(arena, node, &style)?;
    let origin = &b.perspective_origin;
    let ox = resolve(&origin.horizontal, w);
    let oy = resolve(&origin.vertical, h);
    let mut p = translate([0.0; 3]);
    p[11] = -1.0 / f64::from(d.px()).max(1.0);
    Some(about([x + ox, y + oy, 0.0], &p))
}

// One element's own map (`transformStepOf`): its `translate`, `rotate`, `scale` and `transform`, composed in that order
// as one 4x4 (css-transforms-2 §8 — Chrome: `translate: 10px; transform: translateX(20px)` moves the box 30px), taken
// about its `transform-origin`. None for an element a transform does not apply to: a non-replaced INLINE box (Chrome
// leaves `a:hover { transform: translateY(-1px) }` measuring where the link is), or one that generates no box.
// …and a `<foreignObject>`'s the map its box is drawn under inside its `<svg>` (svg_geometry.rs `foreign_step`), its own
// transform and its containers' in it.
fn transform_step(arena: &RealmArena, node: NodeId, frame: Frame) -> Option<M4> {
    // (…what the walk that laid its box out read, where it has one of its own)
    if laid(arena, arena.get(node)?).is_some_and(|b| b.traits & TRAIT_TRANSFORMS == 0) {
        return None;
    }
    if arena.get(node).is_some_and(crate::svg_geometry::is_foreign_object) {
        let [a, b, c, d, e, f] = crate::svg_geometry::foreign_step(arena, node, frame)?;
        return Some([a, b, 0.0, 0.0, c, d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, e, f, 0.0, 1.0]);
    }
    let style = box_style(arena, node)?;
    let b = style.get_box();
    if !has_transform(b) {
        return None;
    }
    if is_boxless(arena, node, &style) || !takes_transforms(arena, node, &style) {
        return None;
    }
    let rect = frame.of(arena, node, reference_box(arena, node, &style)?);
    style_transform(b, rect, |origin| offset_transform(arena, node, &style, origin))
}
// …of a box styled `b` whose reference box is the rectangle given, `moved` the offset transform about the origin it is handed
// (css-motion-1 §2.7), None for none.
pub(crate) fn style_transform(b: &style::properties::style_structs::Box, [x, y, w, h]: [f64; 4], moved: impl FnOnce([f64; 2]) -> Option<M4>) -> Option<M4> {
    let reference = euclid::default::Rect::new(
        euclid::default::Point2D::origin(),
        euclid::default::Size2D::new(Length::new(w as f32), Length::new(h as f32)),
    );
    let matrix = |m: M4, ops: &[style::values::computed::TransformOperation]| {
        ops.iter().try_fold(m, |m, op| {
            use style::values::generics::transform::ToMatrix;
            Some(multiply(&m, &exact(op.to_3d_matrix(Some(&reference)).ok()?.to_array())))
        })
    };
    let origin = &b.transform_origin;
    let [ox, oy] = [resolve(&origin.horizontal, w), resolve(&origin.vertical, h)];
    let mut m = matrix(translate([0.0; 3]), &individual_transforms(b))?;
    if let Some(moved) = moved([ox, oy]) {
        m = multiply(&m, &moved);
    }
    let m = matrix(m, &b.transform.0)?;
    if m == translate([0.0; 3]) {
        return None;
    }
    Some(about([x + ox, y + oy, f64::from(origin.depth.px())], &m))
}
// The offset transform of `node`, a box, about its transform's `origin` in its reference box.
fn offset_transform(arena: &RealmArena, node: NodeId, style: &ComputedValues, [ox, oy]: [f64; 2]) -> Option<M4> {
    if matches!(style.get_box().offset_path, style::values::generics::motion::GenericOffsetPath::None) {
        return None;
    }
    let kept = memo(arena).offsets.get(&node).copied();
    kept.unwrap_or_else(|| {
        let found = placed_on_path(arena, node, style, [ox, oy]);
        memo(arena).offsets.insert(node, found);
        found
    })
}
fn placed_on_path(arena: &RealmArena, node: NodeId, style: &ComputedValues, [ox, oy]: [f64; 2]) -> Option<M4> {
    let reference = reference_box(arena, node, style)?;
    let [x, y, w, h] = own_box(arena, node)?;
    // (…the initial containing block and the viewport no element's)
    let around = match arena.get(node)?.containing_block {
        _ if Some(node) == arena.layout_root => None,
        None if crate::rendered::out_of_flow(arena, node) => None,
        Some(cb) => Some(cb),
        None => sticky_containing_block(arena, node),
    };
    let boxes = around.and_then(|cb| Some((box_style(arena, cb)?, containing_extent(arena, cb)?, edges(arena, cb)?)));
    let coord_box = |of| match &boxes {
        // (…its corners as the `inset(0 round …)` a bare box stands for has them, no less round for being inside its border)
        Some((s, [x, y, w, h], e)) => {
            let [top, right, bottom, left] = crate::clip_path::insets(*e, of);
            let rect = [x + left, y + top, (w - left - right).max(0.0), (h - top - bottom).max(0.0)];
            (rect, crate::clip_path::border_radii(s, rect))
        }
        None => ([0.0, 0.0, arena.viewport[0], arena.viewport[1]], [[0.0; 2]; 4]),
    };
    let setting = crate::motion::Setting { corner: [x, y], reference, half: &|| w.max(h) / 2.0, coord_box: &coord_box };
    let [a, b, c, d, e, f] = crate::motion::offset_transform(arena, node, style, [reference[0] + ox, reference[1] + oy], &setting)?;
    Some(exact([a, b, 0.0, 0.0, c, d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, e, f, 0.0, 1.0]))
}
// A function's matrix with what is only floating-point noise around a whole number taken as that number: an exact
// quarter turn has EXACT components — `cos(90deg)` is 6.1e-17 through the library, and a browser reports a clean 0 —
// so a `rotateX(90deg)` puts a box exactly edge-on, and `rotateY(360deg)` is exactly no turn at all.
fn exact(m: [f64; 16]) -> M4 {
    m.map(|v| if (v - v.round()).abs() < 1e-12 { v.round() } else { v })
}
// Whether a style has a transform at all, by any of the four properties or by an `offset-path`, whatever box it is of and
// one that moves nothing included (`translate(0)`).
pub(crate) fn has_transform(b: &style::properties::style_structs::Box) -> bool {
    use style::values::computed::transform::{Rotate, Scale, Translate};
    use style::values::generics::motion::GenericOffsetPath;
    !(b.transform.0.is_empty()
        && matches!(b.translate, Translate::None)
        && matches!(b.rotate, Rotate::None)
        && matches!(b.scale, Scale::None)
        && matches!(b.offset_path, GenericOffsetPath::None))
}
// `translate`, `rotate` and `scale`, as the transform functions they are.
pub(crate) fn individual_transforms(b: &style::properties::style_structs::Box) -> Vec<style::values::computed::TransformOperation> {
    use style::values::computed::transform::{Rotate, Scale, Translate};
    use style::values::computed::TransformOperation as Op;
    let mut ops = Vec::new();
    if let Translate::Translate(x, y, z) = &b.translate {
        ops.push(Op::Translate3D(x.clone(), y.clone(), *z));
    }
    match &b.rotate {
        Rotate::None => {}
        Rotate::Rotate(a) => ops.push(Op::Rotate(*a)),
        Rotate::Rotate3D(x, y, z, a) => ops.push(Op::Rotate3D(*x, *y, *z, *a)),
    }
    if let Scale::Scale(x, y, z) = &b.scale {
        ops.push(Op::Scale3D(*x, *y, *z));
    }
    ops
}
pub(crate) fn resolve(lp: &style::values::computed::LengthPercentage, basis: f64) -> f64 {
    f64::from(lp.resolve(Length::new(basis as f32)).px())
}

// Does `node` generate no box of its own — `display: contents`?
pub(crate) fn is_boxless(arena: &RealmArena, node: NodeId, style: &ComputedValues) -> bool {
    arena.get(node).is_some_and(|n| style.get_box().walk_display(n.rendering_tag()).is_contents())
}
// …or is it a non-replaced INLINE box: one the lines broke into fragments — around the block it holds among them, too
// — or one by its display (a used display, no computed one — a rendered `<legend>` is a block whatever it declares).
pub(crate) fn non_replaced_inline(arena: &RealmArena, node: NodeId, style: &ComputedValues) -> bool {
    arena.get(node).is_some_and(|n| line_frags(arena, n).is_some() && !atomic(arena, node, n)) || inline_by_display(arena, node, style)
}
// Whether a transform applies to `node`'s box: to no non-replaced inline one, nor a ruby's base or annotation (Chrome, Firefox).
pub(crate) fn takes_transforms(arena: &RealmArena, node: NodeId, style: &ComputedValues) -> bool {
    !non_replaced_inline(arena, node, style) && !crate::walk::is_ruby_internal(style.get_box().clone_display().inside())
}
// …or one by its computed display alone, which says so before anything is laid out.
pub(crate) fn inline_by_display(arena: &RealmArena, node: NodeId, style: &ComputedValues) -> bool {
    let Some(n) = arena.get(node) else { return false };
    let d = style.get_box().walk_display(n.rendering_tag());
    matches!(d.outside(), DisplayOutside::Inline) && matches!(d.inside(), DisplayInside::Flow) && !atomic(arena, node, n)
}
// Whether `id`'s box, of `display`, can take size containment: any its display lets, and one an inline display leaves
// atomic — a `<button style="display: inline">`, an `<svg>` — but no `<foreignObject>` ("the contain property only
// applies to svg elements that have an associated CSS layout box", CSS Contain 2 §2; Chrome and Firefox).
pub(crate) fn takes_size_containment(arena: &RealmArena, id: NodeId, display: &Display) -> bool {
    let Some(n) = arena.get(id).filter(|n| !crate::svg_geometry::is_foreign_object(n)) else { return false };
    crate::style::takes_size_containment(display) || (matches!(display.outside(), DisplayOutside::Inline) && matches!(display.inside(), DisplayInside::Flow) && atomic(arena, id, n))
}
// A widget's inline-level box is an inline-block whatever the lines made of it — HTML's button layout — a replaced
// element's is atomic, and a fieldset's rendered legend is a block whatever it declares.
fn atomic(arena: &RealmArena, node: NodeId, n: &crate::dom::NodeData) -> bool {
    crate::walk::replaced_or_control(arena, node, n) || crate::walk::widget_tag(n.rendering_tag()) || rendered_legend(arena, node)
}

// A rect's image under `m`: the axis-aligned box its transformed quad occupies, which both rect APIs report — in single
// precision, as a browser's quads are, so that what a turn and its undoing leave of 100 is 100. A corner ON the horizon
// has no image; the corners that do project decide it, and a quad with none left is nowhere.
pub(crate) fn transformed_rect(m: &M4, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
    let corners = [[x, y], [x + w, y], [x, y + h], [x + w, y + h]];
    let mut ext = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut any = false;
    for [cx, cy] in corners {
        let Some([px, py]) = project(m, cx, cy) else { continue };
        any = true;
        ext = [ext[0].min(px), ext[1].min(py), ext[2].max(px), ext[3].max(py)];
    }
    if !any {
        return [0.0; 4];
    }
    [ext[0], ext[1], ext[2] - ext[0], ext[3] - ext[1]].map(|v| f64::from(v as f32))
}
// The map back: `m`'s homography inverted, as a matrix `project` reads — what takes a point of the viewport to the
// plane `m` maps from. None where `m` flattens that plane onto a line, which nothing maps back from.
pub(crate) fn inverse_homography(m: &M4) -> Option<M4> {
    let [a, b, c, d, e, f, g, h, i] = [m[0], m[4], m[12], m[1], m[5], m[13], m[3], m[7], m[15]];
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let mut inv = [0.0; 16];
    [inv[0], inv[4], inv[12]] = [(e * i - f * h) / det, (c * h - b * i) / det, (b * f - c * e) / det];
    [inv[1], inv[5], inv[13]] = [(f * g - d * i) / det, (a * i - c * g) / det, (c * d - a * f) / det];
    [inv[3], inv[7], inv[15]] = [(d * h - e * g) / det, (b * g - a * h) / det, (a * e - b * d) / det];
    Some(inv)
}
// A point of the plane z = 0 under `m` (its homography: columns 1, 2 and 4, rows 1, 2 and 4), None on the horizon.
pub(crate) fn project(m: &M4, x: f64, y: f64) -> Option<[f64; 2]> {
    let w = m[3] * x + m[7] * y + m[15];
    if w == 0.0 {
        return None;
    }
    Some([(m[0] * x + m[4] * y + m[12]) / w, (m[1] * x + m[5] * y + m[13]) / w])
}

// `id`'s BORDER BOX as the page measures it (`renderedBox`): where its scrolls carried it, under every transform on the
// way — None where it generates no box.
pub(crate) fn rendered_box(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    // (…a graphics element inside an `<svg>` its geometry's: the layout gives the `<svg>` alone a box)
    if crate::svg_geometry::outer_svg(arena, id).is_some() {
        return crate::svg_geometry::client_rect(arena, id);
    }
    let style = box_style(arena, id)?;
    if is_boxless(arena, id, &style) {
        return None;
    }
    // (…an inline box's fragments' bounding rect as `getBoundingClientRect` makes it of its client rects, passing over one
    // of no area (CSSOM View §6.1) — the empty first piece of a link broken around a card, as Chrome and Firefox do —
    // where its offsets and its containing block keep all of them)
    if arena.get(id).and_then(|n| laid_frags(arena, n)).is_some_and(|f| f.len() > 1) {
        return Some(crate::ranges::bounding_rect(&client_rects(arena, id)?.concat()));
    }
    let b = laid_out_box(arena, id)?;
    Some(match transform_chain(arena, id) {
        Some(m) => transformed_rect(&m, b),
        None => b,
    })
}

// `id`'s CLIENT box as CSSOM reports it, `[clientLeft, clientTop, clientWidth, clientHeight]`, each rounded: its padding
// box — the scrollport — as the layout sized it, with the top and left borders it lies inside. What a `transform` draws
// it as is no part of it (Chrome: a 100px scroller under `scale(0.5)` keeps a clientHeight of 100), and a TABLE box's is
// its whole BORDER box in Blink, its border (and, separate-mode, its padding) not subtracted; a text field's lies inside
// its inline padding too (`scrollport_edges`). None where it has none: no
// box, a box-less one, a non-replaced inline one. (A scrollbar on the left in RTL would add to `clientLeft`: none is
// modelled.)
pub(crate) fn client_box(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let style = box_style(arena, id)?;
    if is_boxless(arena, id, &style) || non_replaced_inline(arena, id, &style) {
        return None;
    }
    let [_, _, w, h] = own_box(arena, id)?;
    let e = scrollport_edges(arena, id, declared_edges(arena, id));
    let zoom = zoom_of(arena, id);
    let round = |v: f64| crate::walk::js_round(v / zoom);
    let [w, h] = if is_table_box(arena, id, &style) { [w, h] } else { [w - e[5] - e[7], h - e[4] - e[6]] };
    Some([round(e[7]), round(e[4]), round(w.max(0.0)), round(h.max(0.0))])
}

// The sizes a ResizeObserver observes of `id` (Resize Observer §3.4.8), `[border width, border height, content width,
// content height, padding-left, padding-top, vertical, zoom, content x, content y]`: its border area and content area as
// the layout sized them — unrounded, and no `transform` changes them ("observations will not be triggered by CSS
// transforms") — in its own coordinate space, its zoom undone (`zoom_of`; Chrome's and Firefox's `zoom: 2; width: 50px` box
// observes 50), whether its writing mode is vertical, whose inline size is a height, the zoom, which its device pixels
// have, and where on the page its content area is, which they are counted from. None where it has none: no box, a box-less
// one, and a non-replaced inline one ("non-replaced inline Elements will always have an empty content rect").
pub(crate) fn observed_sizes(arena: &RealmArena, id: NodeId) -> Option<[f64; 10]> {
    let style = box_style(arena, id)?;
    if is_boxless(arena, id, &style) || non_replaced_inline(arena, id, &style) {
        return None;
    }
    let [x, y, w, h] = own_box(arena, id)?;
    let e = declared_edges(arena, id).unwrap_or([0.0; 12]);
    let at = [x + e[3] + e[7], y + e[0] + e[4]];
    let [cw, ch] = [(w - e[1] - e[3] - e[5] - e[7]).max(0.0), (h - e[0] - e[2] - e[4] - e[6]).max(0.0)];
    let zoom = style.effective_zoom.value();
    // (…in the style engine's own precision: a 50px box zoomed by 0.1 is 5 wide, and 50 again)
    let unzoomed = |v: f64| if zoom == 1.0 { v } else { f64::from(v as f32 / zoom) };
    let [w, h, cw, ch, left, top] = [w, h, cw, ch, e[3], e[0]].map(unzoomed);
    let zoom = f64::from(zoom);
    Some([w, h, cw, ch, left, top, f64::from(u8::from(style.writing_mode.is_vertical())), zoom, at[0], at[1]])
}

// The VIEWPORT a frame element gives the document inside it, `[x, y, w, h]` in this one's viewport: its box less its
// borders and padding — HTML draws a 2px frame round an `<iframe>`, and the document inside a `width: 200px` one sees a
// viewport 200 wide, not the 204 its border box measures — as the layout sized it: a `transform` draws the frame
// elsewhere and resizes no viewport (Chrome: a 200x80 frame under `scale(0.5)` keeps an `innerWidth` of 200). None
// where it has no box.
pub(crate) fn frame_viewport(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let [x, y, w, h] = laid_out_box(arena, id)?;
    let e = edges(arena, id).unwrap_or([0.0; 12]);
    let [top, right, bottom, left] = [e[0] + e[4], e[1] + e[5], e[2] + e[6], e[3] + e[7]];
    Some([x + left, y + top, (w - left - right).max(0.0), (h - top - bottom).max(0.0)])
}
// …and the viewport point (`x`, `y`) in it: carried back through the element's transforms and its zoom — None where the
// document is not what the pointer is over there: outside it, or of an element no pointer reaches (`pointer-events: none`).
pub(crate) fn point_in_frame(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> Option<[f64; 2]> {
    let style = box_style(arena, id)?;
    if style.get_inherited_ui().pointer_events == style::computed_values::pointer_events::T::None {
        return None;
    }
    let [.., w, h] = frame_viewport(arena, id)?;
    let ([x, y], zoom) = (from_frame_origin(arena, id, x, y)?, zoom_of(arena, id));
    (x >= 0.0 && y >= 0.0 && x * zoom < w && y * zoom < h).then_some([x, y])
}
// …in the coordinates of that document's viewport, in it or out of it.
pub(crate) fn from_frame_origin(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> Option<[f64; 2]> {
    let [left, top, ..] = frame_viewport(arena, id)?;
    let [px, py] = crate::hit_test::untransformed(arena, id, x, y)?;
    let zoom = zoom_of(arena, id);
    Some([(px - left) / zoom, (py - top) / zoom])
}
// …and the point (`x`, `y`) of that viewport in the coordinates of the one the element is in.
pub(crate) fn point_around_frame(arena: &RealmArena, id: NodeId, x: f64, y: f64) -> Option<[f64; 2]> {
    let [left, top, ..] = frame_viewport(arena, id)?;
    let zoom = zoom_of(arena, id);
    let at = [left + x * zoom, top + y * zoom, 0.0, 0.0];
    let [x, y, ..] = transform_chain(arena, id).map_or(at, |m| transformed_rect(&m, at));
    Some([x, y])
}

// `id`'s CLIENT RECTS as `getClientRects` answers them: one per line an inline box broke over, else its border box —
// where the page's scrolling carried each, under every transform on the way — or a graphics element's one bounding box
// (CSSOM View: "an associated SVG layout box"). None where it generates no box.
pub(crate) fn client_rects(arena: &RealmArena, id: NodeId) -> Option<Vec<[f64; 4]>> {
    if crate::svg_geometry::outer_svg(arena, id).is_some() {
        return crate::svg_geometry::client_rect(arena, id).map(|r| vec![r]);
    }
    let style = box_style(arena, id)?;
    if is_boxless(arena, id, &style) {
        return None;
    }
    let pieces = match arena.get(id).and_then(|n| laid_frags(arena, n)).filter(|f| f.len() > 1) {
        Some(frags) => {
            let [sx, sy] = scroll_shift(arena, id);
            frags.iter().map(|&[x, y, w, h]| [x - sx, y - sy, w, h]).collect()
        }
        None => vec![laid_out_box(arena, id)?],
    };
    Some(match transform_chain(arena, id) {
        Some(m) => pieces.into_iter().map(|r| transformed_rect(&m, r)).collect(),
        None => pieces,
    })
}

// The box a driver's synthetic POINTER is aimed at, in the viewport `[width, height]`: WebDriver measures its in-view
// centre point on the element's FIRST client rect, not on its bounding box — for an inline that wrapped, the bounding
// box's centre can miss the element entirely: a link's union spans two lines and its middle is the paragraph text
// between them (Chrome puts the click at 550,137; the union centre is 347,146, which hit-tests to the `<p>`) — its
// border box where it has none — cut to the part of it that can be seen: to the padding box of every box that clips it
// (in the axes it clips, `clipping_ancestors`), and to the viewport as the in-view centre point is. A button half
// hidden by an `overflow: hidden` ancestor is clicked in the half that shows, where the centre of the whole would
// land on the ancestor; a first fragment scrolled half off the top would otherwise put the pointer at a negative
// clientY, which reads as obscured and is not where a browser would click. The first rect WITH AN AREA, where the first
// has none, as ChromeDriver takes it (`getFirstNonZeroWidthHeightRect`): a link broken around a block — `<a><div>card
// </div></a>`, whose first piece is an empty one at the card's top-left — is clicked on the card, where WebDriver's first
// rect would aim at a point of no size (geckodriver's "could not be scrolled into view"). All 0 for an element not laid out
// (`rendered`, ignoring `visibility`). Its fifth answer is whether the boxes that clip it hid all of it that the viewport
// shows, as they stand once it was scrolled into view: one fully clipped, which no pointer can reach (WebDriver Element
// Click's "element not interactable" — Capybara + Selenium on Chrome 158 and Firefox 162 alike for a button in a
// `width: 0; height: 0; overflow: hidden` box, measured 2026-12-11), where an element of no size of its own is not.
pub(crate) fn pointer_rect(engine: &mut crate::style::StyleEngine, arena: &RealmArena, id: NodeId, viewport: [f64; 2], now: f64) -> [f64; 5] {
    use crate::layout::{CLIP_X, CLIP_Y};
    let laid_out = crate::rendered::rendered(engine, arena, id, true, false, None, now);
    let first = laid_out.then(|| {
        crate::svg_geometry::with_instance_styles(engine, || {
            client_rects(arena, id)
                .and_then(|rects| rects.iter().find(|&&[_, _, w, h]| w > 0.0 && h > 0.0).or(rects.first()).copied())
                .or_else(|| rendered_box(arena, id))
        })
    });
    let [x, y, w, h] = first.flatten().unwrap_or([0.0; 4]);
    // (…as edges, `[left, top, right, bottom]`, each cut in turn)
    let mut seen = [x.max(0.0), y.max(0.0), (x + w).min(viewport[0]), (y + h).min(viewport[1])];
    let area = |[left, top, right, bottom]: [f64; 4]| right > left && bottom > top;
    let shown = area(seen);
    if w > 0.0 || h > 0.0 {
        crate::hit_test::clipping_ancestors(arena, id, |at, clip| {
            if let Some([cx, cy, cw, ch]) = (clip != 0).then(|| crate::hit_test::clip_rect(arena, at)).flatten() {
                if clip & CLIP_X != 0 {
                    seen = [seen[0].max(cx), seen[1], seen[2].min(cx + cw), seen[3]];
                }
                if clip & CLIP_Y != 0 {
                    seen = [seen[0], seen[1].max(cy), seen[2], seen[3].min(cy + ch)];
                }
            }
            true
        });
    }
    let clipped = shown && !area(seen);
    let [left, top, right, bottom] = seen;
    [left, top, (right - left).max(0.0), (bottom - top).max(0.0), f64::from(u8::from(clipped))]
}

// The origin of the border edge of `id`'s FIRST box, as `client_rects` would give it with no transform applied — in the
// viewport, where the page's scrolling carried it (CSSOM View's `x` / `y` of an `<img>`: Chrome and Firefox read 30
// for a `translate(7px, 9px)` image laid out at 30, and -50 for one at 50 on a page scrolled by 100). None where it
// generates no box.
pub(crate) fn first_box_origin(arena: &RealmArena, id: NodeId) -> Option<[f64; 2]> {
    let style = box_style(arena, id)?;
    if is_boxless(arena, id, &style) {
        return None;
    }
    if let Some(&[x, y, _, _]) = arena.get(id).and_then(|n| laid_frags(arena, n)).filter(|f| f.len() > 1).and_then(|f| f.first()) {
        let [sx, sy] = scroll_shift(arena, id);
        return Some([x - sx, y - sy]);
    }
    laid_out_box(arena, id).map(|[x, y, _, _]| [x, y])
}

// The map the PAINTER draws `id` under, `[a, b, c, d, e, f]` — a 2D affine, all a canvas has — None where no transform
// moves it, and `Some(None)` where one does that the painter cannot express at all, which it must not read as "none"
// and draw at the layout position. A homography whose projective row is `0, 0, w` is no projection: it is a UNIFORM
// scale by `1 / w`, which an affine holds exactly — the shape `perspective(d) translateZ(z)` and `matrix3d(…, w)` both
// take. A genuine projection is the affine that carries three of the box's corners where the projection carries them:
// the homography's LINEAR PART is not the same map at all — where a projection puts the box on a line (`rotateX(90deg)`
// about a perspective origin the box is centred on) it is perfectly invertible, and the painter inked a band where the
// box has no area. Three corners is all an affine has room for, so the fourth lands at `p1 + p2 - p0` — a parallelogram
// where the truth is a trapezoid — and the painter clips to the true quad (`paint_quad`).
pub(crate) fn paint_transform(arena: &RealmArena, id: NodeId) -> Option<Option<[f64; 6]>> {
    transform_chain(arena, id).map(|m| drawn_affine(&m, || laid_out_box(arena, id)))
}
// …`m` as that affine, of the box `rect` gives.
pub(crate) fn drawn_affine(m: &M4, rect: impl FnOnce() -> Option<[f64; 4]>) -> Option<[f64; 6]> {
    if m[3] == 0.0 && m[7] == 0.0 {
        let w = if m[15] == 0.0 { 1.0 } else { 1.0 / m[15] };
        return Some([m[0] * w, m[1] * w, m[4] * w, m[5] * w, m[12] * w, m[13] * w]);
    }
    let [x, y, w, h] = rect().filter(|r| r[2] != 0.0 && r[3] != 0.0)?;
    let [p0, p1, p2] = [project(m, x, y)?, project(m, x + w, y)?, project(m, x, y + h)?];
    let [a, b] = [(p1[0] - p0[0]) / w, (p1[1] - p0[1]) / w];
    let [c, d] = [(p2[0] - p0[0]) / h, (p2[1] - p0[1]) / h];
    Some([a, b, c, d, p0[0] - a * x - c * y, p0[1] - b * x - d * y])
}
// …and the true QUAD a projected box covers, its corners clockwise from the top left — for the painter to clip that
// parallelogram to. None where the map is affine (the quad is exactly what the matrix draws) or a corner has no image.
pub(crate) fn paint_quad(arena: &RealmArena, id: NodeId) -> Option<[f64; 8]> {
    let m = transform_chain(arena, id)?;
    if m[3] == 0.0 && m[7] == 0.0 {
        return None;
    }
    let [x, y, w, h] = laid_out_box(arena, id).filter(|r| r[2] != 0.0 && r[3] != 0.0)?;
    let [p0, p1, p2, p3] = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(|[cx, cy]| project(&m, cx, cy));
    let [p0, p1, p2, p3] = [p0?, p1?, p2?, p3?];
    Some([p0[0], p0[1], p1[0], p1[1], p2[0], p2[1], p3[0], p3[1]])
}
// The clips the painter lays `id` down under, innermost first — `id`'s own too where `own` (what it draws is its
// CONTENT, which its own overflow clips) — each a clipping ancestor's padding box in the UNTRANSFORMED space the painter
// draws in, open (±1e7) along an axis it does not clip (`clip` beside `visible` stays so), and the affine THAT clipper
// is drawn under — a scrollport holds still while its child translates out of it, so
// drawn under the child's own matrix the clip travelled with the child (Chrome: no red at x 220 where it painted some)
// — `[1, 0, 0, 1, 0, 0]` for none, or for a map the painter cannot express. Up the CONTAINING-BLOCK chain, as the hit
// test's clip is (`hit_test::clipped_at`): an out-of-flow box escapes every clipper between it and its containing
// block, and a fixed one against the viewport escapes them all (Chrome paints a fixed child of an `overflow: hidden`
// box whole; it was not painted at all).
// (…the rectangle a clipping box of border box `border` clips to)
pub(crate) fn clip_edge(arena: &RealmArena, id: NodeId, border: [f64; 4]) -> [f64; 4] {
    let edges = arena.get(id).and_then(|n| laid(arena, n)?.edges).unwrap_or([0.0; 12]);
    inset(border, clip_insets(arena, id, edges))
}
// …how far inside each side of its border box, of these `edges`: at its padding box — or, of one that is no scroll
// container, at the box its `overflow-clip-margin` names, and as far out of that as it says (CSS Overflow 3 §3.2, "overflow
// clip edge"), in the axis it clips where it clips one (Firefox; Chrome heeds it in both or neither).
pub(crate) fn clip_insets(arena: &RealmArena, id: NodeId, e: [f64; 12]) -> [f64; 4] {
    use style::values::generics::box_::OverflowClipMarginBox;
    let border = [e[4], e[5], e[6], e[7]];
    if arena.get(id).and_then(|n| laid(arena, n)).is_some_and(|b| b.clip & CLIP_SCROLLS != 0) {
        return border;
    }
    let margin = box_style(arena, id).map(|s| s.get_margin().overflow_clip_margin);
    let Some(margin) = margin.filter(|m| m.offset.px() != 0.0 || m.visual_box != OverflowClipMarginBox::PaddingBox) else {
        return border;
    };
    let within = match margin.visual_box {
        OverflowClipMarginBox::ContentBox => [0, 1, 2, 3].map(|side| border[side] + e[side]),
        OverflowClipMarginBox::PaddingBox => border,
        OverflowClipMarginBox::BorderBox => [0.0; 4],
    };
    within.map(|v| v - f64::from(margin.offset.px()))
}
pub(crate) struct ClipBox {
    pub(crate) clipper: NodeId,
    pub(crate) rect: [f64; 4],
    pub(crate) m: [f64; 6],
    // …whether it clips in both axes, where the curve of a rounded edge clips too (`clip_path::rounded_clip`).
    pub(crate) both: bool,
}
pub(crate) fn clip_boxes(arena: &RealmArena, id: NodeId, own: bool) -> Vec<ClipBox> {
    use crate::layout::{CLIP_X, CLIP_Y};
    const OPEN: f64 = 1e7;
    let mut out = Vec::new();
    let mut take = |p: NodeId, clip: u8| {
        if let Some(border) = (clip != 0).then(|| laid_out_box(arena, p)).flatten() {
            let [px, py, pw, ph] = clip_edge(arena, p, border);
            let [cx, cw] = if clip & CLIP_X != 0 { [px, pw] } else { [-OPEN, 2.0 * OPEN] };
            let [cy, ch] = if clip & CLIP_Y != 0 { [py, ph] } else { [-OPEN, 2.0 * OPEN] };
            let m = paint_transform(arena, p).flatten().unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            out.push(ClipBox { clipper: p, rect: [cx, cy, cw, ch], m, both: clip == CLIP_X | CLIP_Y });
        }
        true
    };
    if own {
        take(id, crate::hit_test::clip_axes(arena, id));
    }
    crate::hit_test::clipping_ancestors(arena, id, take);
    out
}

// ── the scrollable overflow region ─────────────────────────────────────────────────────────────────────────────
// `scrollWidth` / `scrollHeight` (css-overflow-3 §3): how far the box's content reaches from the edge it scrolls FROM.
// Each box's EXTENT — its own box unioned with what the boxes it is the containing block of reach, one that clips taken at
// its own box in the axes it clips, a transformed one where its transform puts it, a fixed one not at all — is kept in the
// memo, so a read is no walk of the subtree it measures.
#[derive(Clone, Copy)]
pub(crate) struct Extent {
    // The union with the box's own border box as its seed, `[left, top, right, bottom]`…
    outer: [f64; 4],
    // …the union of its IN-FLOW children's MARGIN boxes, at the place the flow gave them — the half of the region the
    // box's own end padding extends (§3.2)…
    inflow: [f64; 4],
    // …and the children's reach without the seed, which sees a box in the BORDER region (a table caption, a negative
    // margin) as overflow past the padding box rather than lost behind the seed.
    kids: [f64; 4],
}
pub(crate) fn corners([x, y, w, h]: [f64; 4]) -> [f64; 4] {
    [x, y, x + w, y + h]
}
const NO_REACH: [f64; 4] = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
fn union(a: &mut [f64; 4], [l, t, r, b]: [f64; 4]) {
    *a = [a[0].min(l), a[1].min(t), a[2].max(r), a[3].max(b)];
}

// The edges of the columns of the multi-column container `id`, laid out side by side from its content box's start with a gap
// between each two (`RealmState::column_gaps`): None for a box of one column, or of none.
fn columns_reach(arena: &RealmArena, id: NodeId, node: &crate::dom::NodeData) -> Option<[f64; 4]> {
    let gaps = arena.column_gaps.get(&id)?.iter().map(|&gap| corners(gap)).reduce(|mut a, b| {
        union(&mut a, b);
        a
    })?;
    let b = laid(arena, node)?;
    let e = b.edges.unwrap_or([0.0; 12]);
    let content = corners(inset([b.x, b.y, b.w, b.h], std::array::from_fn(|k| e[k] + e[k + 4])));
    let mode = box_style(arena, id)?.writing_mode;
    let axis = usize::from(mode.is_vertical());
    let mut reach = gaps;
    if mode.is_bidi_ltr() {
        reach[axis + 2] += gaps[axis] - content[axis];
    } else {
        reach[axis] -= content[axis + 2] - gaps[axis + 2];
    }
    Some(reach)
}

fn extent(arena: &RealmArena, id: NodeId) -> Option<Extent> {
    if let Some(&e) = memo(arena).extents.get(&id) {
        return Some(e);
    }
    let (e, escaping, contained) = measure(arena, id, false)?;
    let mut memo = memo(arena);
    memo.extents.insert(id, e);
    if !escaping.is_empty() {
        memo.escaping.insert(id, escaping);
    }
    if !contained.is_empty() {
        memo.contained.insert(id, contained);
    }
    Some(e)
}
// …with the boxes in it that are content of one further out, and those deeper in it than its children that are content of its own —
// `whole`, with the contents it skips.
fn measure(arena: &RealmArena, id: NodeId, whole: bool) -> Option<(Extent, Vec<NodeId>, Vec<NodeId>)> {
    let _measuring = Measuring::extent(arena);
    let [x, y, w, h] = if Some(id) == arena.layout_root { root_scroll_seed(arena, id) } else { placed_box(arena, id)? };
    // (…white space that hangs being no overflow)
    let mut e = Extent { outer: arena.unhung.get(&id).copied().unwrap_or([x, y, x + w, y + h]), inflow: NO_REACH, kids: NO_REACH };
    let node = arena.get(id)?;
    // (…the root's no further, where what overflows it is ink alone: `clipped_reach`)
    if Some(id) == arena.layout_root && laid(arena, node).is_some_and(|b| b.contained) {
        return Some((e, Vec::new(), Vec::new()));
    }
    // (…its LINE BOXES' content, which the scrollable overflow holds as it holds boxes — a `nowrap` line, an unbreakable
    // word — and which the end padding follows as an in-flow child's margin box does; a line that holds nothing of any
    // width, a `<br>`'s, is only that: Chrome and Firefox scroll a box for its own and none for one in a box in it)
    if let Some((bx, [l, t, r, b])) = laid(arena, node).and_then(|b| Some(((b.x, b.y), b.line_rect?))) {
        let reach = [bx.0 + l, bx.1 + t, bx.0 + r, bx.1 + b];
        if l < r {
            union(&mut e.outer, reach);
            union(&mut e.kids, reach);
        }
        union(&mut e.inflow, reach);
    }
    // (…and its columns, each whole however little of it is filled)
    if let Some(reach) = columns_reach(arena, id, node) {
        union(&mut e.outer, reach);
        union(&mut e.kids, reach);
        union(&mut e.inflow, reach);
    }
    // (…and their glyphs, where those are taller — which no padding follows: Chrome and Firefox scroll a `line-height: 20px`
    // line of 24px text 3px down)
    if let Some(&reach) = arena.tall_glyphs.get(&id) {
        union(&mut e.outer, reach);
        union(&mut e.kids, reach);
    }
    let scrolls = laid(arena, node).is_some_and(|b| b.clip & CLIP_SCROLLS != 0);
    // (…an `<svg>`'s graphics, a `<foreignObject>` among them, being none of it, clipped or not: Chrome and Firefox)
    let children = if crate::svg_geometry::is_svg(node) && !crate::svg_geometry::is_foreign_object(node) { Vec::new() } else { box_children(arena, id) };
    // (…what it skips is clipped to a box of no room, paint containment, CSS Contain 2 §3.5 — where it does not scroll to it)
    let skips = !(whole || scrolls || children.is_empty() || laid(arena, node).is_some_and(|b| b.traits & TRAIT_SKIPS == 0)) && crate::rendered::skips(arena, id);
    // (…a box wholly past the edge it scrolls FROM is no scrollable overflow in either axis: CSS Overflow 3 §2.2 — Chrome:
    // `left: -9999px; top: 3000px` makes the page no taller)
    let unreachable = |[l, t, r, b]: [f64; 4]| {
        let root = Some(id) == arena.layout_root;
        if !(scrolls || root) {
            return false;
        }
        let e = laid(arena, node).and_then(|b| b.edges).unwrap_or([0.0; 12]);
        let [x0, y0, x1, y1] = if root { [0.0, 0.0, arena.viewport[0], arena.viewport[1]] } else { [x + e[7], y + e[4], x + w - e[5], y + h - e[6]] };
        let [before, after] = [[r <= x0, b <= y0], [l >= x1, t >= y1]];
        (before != [false; 2] || after != [false; 2])
            && box_style(arena, id).is_some_and(|s| {
                let from_start = scroll_origin(arena, id, &s);
                (0..2).any(|axis| if from_start[axis] { before[axis] } else { after[axis] })
            })
    };
    // (…an out-of-flow box is content of its containing block, however deep in it: Chrome and Firefox scroll a static
    // `overflow: auto` box nowhere for an absolute child of the page's)
    let mut escaping: Vec<NodeId> = Vec::new();
    // (…which side the blocks in its flow end at, where it knows how far that goes)
    let flow_end = laid(arena, node).filter(|b| b.line_rect.is_some()).and_then(|_| box_style(arena, id)).and_then(|s| {
        crate::writing_modes::physical_sides(crate::writing_modes::wm_of(&s), [false, false, true, false]).iter().position(|&end| end)
    });
    let held = |c: NodeId| arena.get(c).is_some_and(|n| n.containing_block == Some(id));
    for c in children {
        let Some(cn) = arena.get(c) else { continue };
        if skips {
            continue;
        }
        let b = laid(arena, cn);
        // (…a FIXED box is anchored to the viewport, no scrollable content of anything: Chrome reports a page holding
        // one at `top: 900px` exactly one viewport tall — and an element in the top layer is the root's content, not its
        // ancestors')
        if b.is_some_and(is_fixed) || arena.in_top_layer(c) {
            continue;
        }
        // (…nor is a fieldset's rendered legend content its scrolling moves, `scrolled_by`: Chrome and Firefox scroll a 200px
        // one under a 400px legend nowhere)
        if scrolls && b.is_some_and(|b| b.legend) {
            continue;
        }
        if b.is_some_and(|b| b.out_of_flow != 0) && !held(c) {
            escaping.push(c);
            continue;
        }
        if let Some(reach) = clipped_reach(arena, id, c, b).filter(|&r| !unreachable(r)) {
            union(&mut e.outer, reach);
            union(&mut e.kids, reach);
        }
        if let Some(out) = memo(arena).escaping.get(&c) {
            escaping.extend(out);
        }
        let Some(b) = b.filter(|b| b.out_of_flow == 0) else { continue };
        // (…by its MARGIN box where it has one — not a table's internal box, CSS 2.1 §17.5, nor a `<br>` — at the
        // place the flow gave it, its own relative shift taken back off)
        let m = if b.traits & TRAIT_NO_MARGINS == 0 { b.edges.map_or([0.0; 4], |e| [e[8], e[9], e[10], e[11]]) } else { [0.0; 4] };
        let [fx, fy] = [b.x - b.rel[0], b.y - b.rel[1]];
        let mut sides = [fy - m[0], fx + b.w + m[1], fy + b.h + m[2], fx - m[3]];
        // (…but for the end of a block in the flow, whose margin is collapsed with others: `line_rect` has what it came to)
        if let Some(end) = flow_end.filter(|_| box_style(arena, c).is_some_and(|s| s.get_box().clone_float() == Float::None && s.get_box().clone_display().outside() != DisplayOutside::Inline)) {
            let start = (end + 2) % 4;
            sides[end] = if m[start] > 0.0 { sides[start] } else { [fy, fx + b.w, fy + b.h, fx][start] };
        }
        let [t, r, bottom, l] = sides;
        union(&mut e.inflow, [l, t, r, bottom]);
    }
    let (escaping, contained): (Vec<NodeId>, Vec<NodeId>) = escaping.into_iter().partition(|&c| Some(id) != arena.layout_root && !held(c));
    for &c in &contained {
        if let Some(reach) = clipped_reach(arena, id, c, arena.get(c).and_then(|n| laid(arena, n))).filter(|&r| !unreachable(r)) {
            union(&mut e.outer, reach);
            union(&mut e.kids, reach);
        }
    }
    // (…the root's content the absolute elements in the top layer too, its siblings as they are rendered: Chrome, a popover
    // at `top: 2000px` in a 1000px `overflow: auto` box leaves the box 1000 tall and makes the page 2034)
    if Some(id) == arena.layout_root {
        for &t in arena.top_layer.iter().filter(|&&t| t != id) {
            let b = arena.get(t).and_then(|n| laid(arena, n));
            if let Some(reach) = b.filter(|b| !is_fixed(b)).and_then(|_| clipped_reach(arena, id, t, b)) {
                union(&mut e.outer, reach);
                union(&mut e.kids, reach);
            }
        }
    }
    // (…and the anonymous boxes the pass made of its content, which reach as far as their boxes)
    for &[ax, ay, aw, ah] in node.anon_boxes.as_deref().unwrap_or(&[]) {
        let reach = [ax, ay, ax + aw, ay + ah];
        union(&mut e.outer, reach);
        union(&mut e.kids, reach);
        union(&mut e.inflow, reach);
    }
    Some((e, escaping, contained))
}
// How far a box `c` (laid out as `b`) reaches as the content of the box `around` it: what it holds, where its transform
// puts it (CSS Overflow 3 §2.2, "accounting for transforms by projecting each box onto the plane of the element") — None
// where that is nowhere — but content that overflows a CLIPPING box is scrollable within it, in the axes it clips, and no
// content of what is around it (Chrome, a 200px `overflow: auto` box over 2400px of rows gives html / body / box 681 / 200
// / 2400); nor is what overflows one under layout containment, "ink overflow" (CSS Contain 2 §3.3).
fn clipped_reach(arena: &RealmArena, around: NodeId, c: NodeId, b: Option<&Box>) -> Option<[f64; 4]> {
    let mut reach = match b {
        Some(b) if b.contained => [b.x, b.y, b.x + b.w, b.y + b.h],
        _ => on_deep_stack(|| extent(arena, c))?.outer,
    };
    if let Some(b) = b.filter(|b| b.clip & (crate::layout::CLIP_X | crate::layout::CLIP_Y) != 0) {
        // (…no further than its clip edge, where an `overflow-clip-margin` has that outside the box)
        let [x, y, w, h] = clip_edge(arena, c, [b.x, b.y, b.w, b.h]);
        if b.clip & crate::layout::CLIP_X != 0 {
            [reach[0], reach[2]] = [reach[0].max(x).min(b.x), reach[2].min(x + w).max(b.x + b.w)];
        }
        if b.clip & crate::layout::CLIP_Y != 0 {
            [reach[1], reach[3]] = [reach[1].max(y).min(b.y), reach[3].min(y + h).max(b.y + b.h)];
        }
    }
    if let Some(m) = cross_into(arena, around, transform_step(arena, c, Frame::Page), Frame::Page) {
        let [l, t, r, b] = reach;
        reach = corners(transformed_rect(&m, [l, t, r - l, b - t]));
    }
    // (…an area of none being nowhere, clipped or scaled to none too: Chrome and Firefox scroll no further for a 0x0 box at
    // `left: 200px`, a menu collapsed to `height: 0; overflow: hidden`, a `scale(0)` one)
    (reach[0] < reach[2] && reach[1] < reach[3]).then_some(reach)
}
// How far `id`'s box and what it holds reach, `[left, top, right, bottom]` in document coordinates (`Extent::outer`): its
// border box unioned with its content's reach, a clipping box's taken at its box in the axes it clips — measured from its
// deepest box up, so on a deep stack of the caller's (deep_stack.rs), as is `contained`.
pub(crate) fn reach(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    extent(arena, id).map(|e| e.outer)
}
// …the positioned boxes box `id` is the containing block of that are deeper in it than its children, in tree order.
pub(crate) fn contained(arena: &RealmArena, id: NodeId) -> Vec<NodeId> {
    extent(arena, id).and_then(|_| memo(arena).contained.get(&id).cloned()).unwrap_or_default()
}
// The boxes an element's box holds: its `::marker`, its `::before`, its flat-tree children — a box-less one replaced by
// its own, and a container inside an `<svg>` by the `<foreignObject>`s it holds — and its `::after`, each one the current
// layout gave a box or fragments.
pub(crate) fn box_children(arena: &RealmArena, id: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    push_box_children(arena, id, false, &mut out);
    out
}
// …and its texts among them, in the order they come: what may be a scroll anchor (scroll_anchoring.rs).
pub(crate) fn anchor_children(arena: &RealmArena, id: NodeId) -> Vec<NodeId> {
    let mut out = Vec::new();
    push_box_children(arena, id, true, &mut out);
    out
}
fn push_box_children(arena: &RealmArena, id: NodeId, texts: bool, out: &mut Vec<NodeId>) {
    let Some(node) = arena.get(id) else { return };
    let of = |which: [usize; 4]| which.into_iter().filter_map(|which| node.pseudo_box(which));
    let (first, last) = (of([CHECKMARK, MARKER, BEFORE, FIRST_LETTER]), [AFTER, PICKER_ICON].into_iter().filter_map(|which| node.pseudo_box(which)));
    for c in first.chain(node.image_boxes(arena)).chain(flat_children(arena, node).iter().copied()).chain(last) {
        let Some(cn) = arena.get(c) else { continue };
        if cn.kind != NodeKind::Element {
            if texts && cn.kind == NodeKind::Text {
                out.push(c);
            }
            continue;
        }
        if has_box(arena, c) {
            out.push(c);
        } else if (arena.foreign_laid && crate::svg_geometry::renders_children(cn)) || box_style(arena, c).is_some_and(|s| s.get_box().walk_display(cn.rendering_tag()).is_contents()) {
            on_deep_stack(|| push_box_children(arena, c, texts, out));
        }
    }
}
// Whether a box has a MARGIN box: not a table's internal one, nor a `<br>`'s.
pub(crate) fn margin_box_applies(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> bool {
    let Some(n) = arena.get(id) else { return false };
    let d = style.get_box().walk_display(n.rendering_tag());
    !(n.rendering_tag() == "br" && matches!(d.outside(), DisplayOutside::Inline)) && !matches!(d.outside(), DisplayOutside::InternalTable)
}
// The seed of the ROOT's extent: the viewport's scrolling area — the initial containing block, and the root's MARGIN box
// where that reaches further (Chrome: `html { margin-top: 32px }` over a 2000px body scrolls 2048). A root of `display:
// none` has no box to reach anywhere, and the viewport its scrolling area all the same (CSSOM View §6 `scrollWidth` asks
// for the root before it asks for a box: Chrome 1024 wide; Firefox 0).
pub(crate) fn root_scroll_seed(arena: &RealmArena, root: NodeId) -> [f64; 4] {
    let [vw, vh] = arena.viewport;
    let Some(b) = arena.get(root).and_then(|n| laid(arena, n)) else { return [0.0, 0.0, vw, vh] };
    let [mt, mr, mb, ml] = b.edges.map_or([0.0; 4], |e| [e[8], e[9], e[10], e[11]]);
    let [x, y] = [(b.x - ml).min(0.0), (b.y - mt).min(0.0)];
    [x, y, vw.max(b.x + b.w + mr) - x, vh.max(b.y + b.h + mb) - y]
}

// The scrollable overflow region of `id` as `[width, height]` (`contentExtent`): from the edge it scrolls FROM to the
// far end of what is reachable — at least its padding box, and nothing behind the scroll origin — and then whether it
// scrolls from its left and its top edge (1) or the far one (0), where its offsets run negative (CSSOM View §6). A
// scroll container's in-flow children's margin boxes take its end padding after them (§3.2: a `padding: 10px` scroller
// over a 110px child is 130); an `overflow: visible` (or `clip`) box reports the plain union. The root's is the
// viewport's, from the initial containing block. None for a box that has no scrolling area: none at all, or a
// non-replaced inline.
pub(crate) fn scroll_size(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    arena.content_visibility.measured(id).or_else(|| scroll_region(arena, id)).map(|region| region.map(f64::round))
}
// …with the contents it skips, where it does not scroll to them (`scroll_region` has those).
pub(crate) fn unskipped_scroll_size(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    laid(arena, arena.get(id)?).filter(|b| b.clip & CLIP_SCROLLS == 0)?;
    region_reached(arena, id, |arena, id| measure(arena, id, true).map(|(e, ..)| e))
}
// The SCROLLABLE CONTAINING BLOCK box `id` establishes where it is a scroll container (CSS Positioned Layout 4 §2), `[x, y,
// width, height]` of the page as it was laid out: its padding box with all of its flow and its own end padding after that —
// but not what is positioned, shifted or transformed out there, as Chrome has it, and the text; Firefox takes the two last in.
pub(crate) fn scrollable_block(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let b = laid(arena, arena.get(id)?).filter(|b| b.clip & CLIP_SCROLLS != 0)?;
    let [x, y, w, h] = padding_rect(arena, id)?;
    let inflow = on_deep_stack(|| extent(arena, id))?.inflow;
    let [from_left, from_top] = scroll_origin(arena, id, &*box_style(arena, id)?);
    let [top, right, bottom, left] = b.edges.map_or([0.0; 4], |e| [e[0], e[1], e[2], e[3]]);
    let reach = |from_start: bool, [near, far]: [f64; 2], [start, end]: [f64; 2]| if from_start { [near, far.max(end)] } else { [near.min(start), far] };
    let [l, r] = reach(from_left, [x, x + w], [inflow[0] - left, inflow[2] + right]);
    let [t, b] = reach(from_top, [y, y + h], [inflow[1] - top, inflow[3] + bottom]);
    Some([l, t, r - l, b - t])
}
// Box `id` in the coordinates the contents of `around` — the containing block of `of`, None for the viewport — are laid out
// in, as scrolling and transforms carried it there within that.
pub(crate) fn box_within(arena: &RealmArena, id: NodeId, of: NodeId, around: Option<NodeId>) -> Option<[f64; 4]> {
    let [dx, dy] = shift_around(arena, of);
    let into = around.and_then(|cb| transform_chain(arena, cb));
    if crate::svg_geometry::outer_svg(arena, id).is_none() && into.is_none() && transform_chain(arena, id).is_none() {
        let ([x, y, w, h], [sx, sy]) = (box_in_flow(arena, id, around)?, scroll_shift(arena, id));
        return Some([x - sx + dx, y - sy + dy, w, h]);
    }
    let rendered = rendered_box(arena, id)?;
    let [x, y, w, h] = match into {
        // (…within what turns both, by the map there)
        Some(m) => match (transform_chain(arena, id), laid_out_box(arena, id)) {
            _ if crate::svg_geometry::outer_svg(arena, id).is_some() => transformed_rect(&inverse_homography(&m)?, rendered),
            (Some(own), Some(b)) => transformed_rect(&multiply(&inverse_homography(&m)?, &own), b),
            _ => transformed_rect(&inverse_homography(&m)?, rendered),
        },
        None => rendered,
    };
    Some([x + dx, y + dy, w, h])
}
fn scroll_region(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    region_reached(arena, id, extent)
}
// …by what `extent` has it reach.
fn region_reached(arena: &RealmArena, id: NodeId, extent: impl Fn(&RealmArena, NodeId) -> Option<Extent>) -> Option<[f64; 4]> {
    let node = arena.get(id)?;
    let style = box_style(arena, id)?;
    if is_boxless(arena, id, &style) || non_replaced_inline(arena, id, &style) {
        return None;
    }
    // (…measured from its deepest box up)
    let ext = on_deep_stack(|| extent(arena, id))?;
    let [from_left, from_top] = scroll_origin(arena, id, &style);
    if Some(id) == arena.layout_root {
        let [vw, vh] = arena.viewport;
        let w = if from_left { ext.outer[2].max(ext.kids[2]) } else { vw - ext.outer[0].min(ext.kids[0]) };
        let h = if from_top { ext.outer[3].max(ext.kids[3]) } else { vh - ext.outer[1].min(ext.kids[1]) };
        return Some([w, h, f64::from(u8::from(from_left)), f64::from(u8::from(from_top))]);
    }
    let b = laid(arena, node)?;
    let scrolls = b.clip & CLIP_SCROLLS != 0;
    // (…its padding box starting inside the border it declares — but a scrolling fieldset scrolls the box of its content
    // alone, after its legend: Chrome and Firefox)
    let e = scrollport_edges(arena, id, if scrolls { b.edges } else { declared_edges(arena, id) });
    let [pt, pr, pb, pl, bt, br, bb, bl] = [e[0], e[1], e[2], e[3], e[4], e[5], e[6], e[7]];
    // (…a border-collapse TABLE's region runs to its BORDER box's far corner: Chrome counts the far outer-half border in)
    let to_border = is_collapsing_table(&style);
    let pad = [b.x + bl, b.y + bt, b.x + b.w - if to_border { 0.0 } else { br }, b.y + b.h - if to_border { 0.0 } else { bb }];
    let pad = [pad[0], pad[1], pad[2].max(pad[0]), pad[3].max(pad[1])];
    let kid = [
        (if ext.outer[0] < b.x { ext.outer[0] } else { pad[0] }).min(ext.kids[0]),
        (if ext.outer[1] < b.y { ext.outer[1] } else { pad[1] }).min(ext.kids[1]),
        (if ext.outer[2] > b.x + b.w { ext.outer[2] } else { pad[2] }).max(ext.kids[2]),
        (if ext.outer[3] > b.y + b.h { ext.outer[3] } else { pad[3] }).max(ext.kids[3]),
    ];
    let inflow = if scrolls { [ext.inflow[0] - pl, ext.inflow[1] - pt, ext.inflow[2] + pr, ext.inflow[3] + pb] } else { NO_REACH };
    let axis = |from_start: bool, start: f64, end: f64, kid_start: f64, kid_end: f64, in_start: f64, in_end: f64| {
        if from_start { end.max(kid_end).max(in_end) - start } else { end - start.min(kid_start).min(in_start) }
    };
    // (…of a box in columns, all of what is in it with them one after the other)
    if let Some((own, kids)) = on_deep_stack(|| stitched_reach(arena, id)) {
        let w = if from_left { (own[2] - br).max(kids[2]) - own[0] - bl } else { own[2] - br - (own[0] + bl).min(kids[0]) };
        let h = if from_top { (own[3] - bb).max(kids[3]) - own[1] - bt } else { own[3] - bb - (own[1] + bt).min(kids[1]) };
        return Some([w, h, f64::from(u8::from(from_left)), f64::from(u8::from(from_top))]);
    }
    let w = axis(from_left, pad[0], pad[2], kid[0], kid[2], inflow[0], inflow[2]);
    let h = axis(from_top, pad[1], pad[3], kid[1], kid[3], inflow[1], inflow[3]);
    // (…a text field's one line across its box alone: Chrome and Firefox)
    let [w, h] = match edited_line(arena, id) {
        Some(0) => [w, pad[3] - pad[1]],
        Some(_) => [pad[2] - pad[0], h],
        None => [w, h],
    };
    Some([w, h, f64::from(u8::from(from_left)), f64::from(u8::from(from_top))])
}
// The scrollable overflow area of the scroll container `id`, whose border box is at `border`, where it is scrolled to: None
// for a box that is none, and for the root, whose scrolling is the viewport's.
pub(crate) fn scrolled_area(arena: &RealmArena, id: NodeId, border: [f64; 4]) -> Option<[f64; 4]> {
    let node = arena.get(id).filter(|_| Some(id) != arena.layout_root)?;
    let b = laid(arena, node).filter(|b| b.clip & CLIP_SCROLLS != 0)?;
    let e = scrollport_edges(arena, id, b.edges);
    let [x, y, w, h] = inset(border, [e[4], e[5], e[6], e[7]]);
    let [across, down, from_left, from_top] = scroll_region(arena, id)?;
    let near = |start: f64, port: f64, whole: f64, from_start: f64, scroll: f64| start + if from_start != 0.0 { 0.0 } else { port - whole } - scroll;
    Some([near(x, w, across, from_left, node.scroll[0]), near(y, h, down, from_top, node.scroll[1]), across, down])
}
// The axis the line of the text field `id` runs in — 0 across, 1 down — None for anything else.
fn edited_line(arena: &RealmArena, id: NodeId) -> Option<usize> {
    arena.get(id).filter(|n| crate::walk::edits_line(n))?;
    Some(usize::from(box_style(arena, id)?.writing_mode.is_vertical()))
}
// `id`'s edges, `e` (its record's, or its declared ones), as its scrollport lies inside them: a text field's
// padding at either end of its line counted with its border, its line scrolling between them — clientLeft 25 for a border
// of 5 and a padding of 20, scrollWidth the text's own where it is wider than the field (Chrome 159 and Firefox 162; CSS
// Working Group resolution of csswg-drafts#13502, 2026-04-29), where CSSOM View's client area is the padding box.
pub(crate) fn scrollport_edges(arena: &RealmArena, id: NodeId, e: Option<[f64; 12]>) -> [f64; 12] {
    let mut e = e.unwrap_or([0.0; 12]);
    let ends = match edited_line(arena, id) {
        Some(0) => [1, 3],
        Some(_) => [0, 2],
        None => return e,
    };
    for side in ends {
        e[4 + side] += std::mem::take(&mut e[side]);
    }
    e
}
fn is_collapsing_table(style: &ComputedValues) -> bool {
    use style::computed_values::border_collapse::T as BorderCollapse;
    matches!(style.get_box().clone_display().inside(), DisplayInside::Table) && style.get_inherited_table().border_collapse == BorderCollapse::Collapse
}
// Box `id` broken over columns, or as one that may be, and what is in it, each reaching `[left, top, right, bottom]` with the
// columns one after the other in one (Chrome: a 300px child of a box 192px wide in two columns makes its `scrollWidth` 300,
// not the 508 to the second column): None for any other box.
fn stitched_reach(arena: &RealmArena, id: NodeId) -> Option<([f64; 4], [f64; 4])> {
    // (…but of a container with columns of its own, which are in those of another, each where it is)
    let own = arena.stitched.get(&id).filter(|s| s.open && !arena.column_gaps.contains_key(&id))?;
    let mut reach = NO_REACH;
    if let Some(content) = own.content {
        union(&mut reach, content);
    }
    let mut todo = box_children(arena, id);
    while let Some(c) = todo.pop() {
        let b = arena.get(c).and_then(|n| laid(arena, n));
        if b.is_some_and(is_fixed) || arena.in_top_layer(c) {
            continue;
        }
        // (…nor is an out-of-flow box whose containing block is further out content of this one)
        if b.is_some_and(|b| b.out_of_flow != 0) && !arena.get(c).and_then(|n| n.containing_block).is_some_and(|cb| std::iter::successors(Some(cb), |&p| flat_parent(arena, p)).any(|p| p == id)) {
            continue;
        }
        match arena.stitched.get(&c) {
            // (…one moved whole, with all it has: a container, too, that ends in no column around it)
            Some(s) if !s.open || arena.column_gaps.contains_key(&c) && laid_frags(arena, arena.get(c)?).is_none() => if let (Some([x, y, ..]), Some([l, t, r, b])) = (placed_box(arena, c), clipped_reach(arena, id, c, b)) {
                let [dx, dy] = [s.rect[0] - x, s.rect[1] - y];
                union(&mut reach, [l + dx, t + dy, r + dx, b + dy]);
            },
            Some(s) => {
                union(&mut reach, corners(s.rect));
                if b.is_none_or(|b| b.clip == 0) && !arena.column_gaps.contains_key(&c) {
                    if let Some(content) = s.content {
                        union(&mut reach, content);
                    }
                    todo.extend(box_children(arena, c));
                }
            }
            // (…an inline box, whose fragments are on the lines)
            None if b.is_none() => todo.extend(box_children(arena, c)),
            None => {}
        }
    }
    Some((corners(own.rect), reach))
}
// The edges a box scrolls FROM, `[left, top]` (each true for that edge, false for the far one): a flex SCROLL container
// from its main-start corner (Chrome: a `row-reverse` row overflowing 200px leftwards reports 100 while visible, 300 once
// it scrolls), the root from where the initial containing block starts, any other box from the corner its flow starts
// at — its block start and its inline start (a 300px child in a 100px `direction: rtl` box lands at -200..100, and so
// does one in a `vertical-rl` box, as in Chrome).
fn scroll_origin(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> [bool; 2] {
    use crate::walk::Side;
    let d = style.get_box().clone_display();
    let scrolls = arena.get(id).and_then(|n| laid(arena, n)).is_some_and(|b| b.clip & CLIP_SCROLLS != 0);
    if matches!(d.inside(), DisplayInside::Flex | DisplayInside::WebkitBox) && scrolls {
        let plan = crate::walk::FlexPlan::of(style);
        return if plan.main_is_x {
            [plan.main_start != Side::Right, !plan.cross_far]
        } else {
            [!plan.cross_far, plan.main_start != Side::Bottom]
        };
    }
    if Some(id) == arena.layout_root {
        return crate::walk::principal_starts(arena, id);
    }
    crate::walk::starts_of(style)
}

// ── the used values ────────────────────────────────────────────────────────────────────────────────────────────
// The RESOLVED value `getComputedStyle` reports of `property` where CSSOM makes it the USED one, in px — None where
// there is none to report and the computed value stands (no box; a static box's inset; a sticky box's `auto` one; a
// property whose resolved value is its computed one, the borders among them): `width` / `height` as the box
// `box-sizing` names (Chrome: `border-box; width: 300px; padding: 0 40px` is 300px, not the 220 of content),
// `inline-size` / `block-size` by the writing mode — as every flow-relative name is mapped, the margins', paddings' and
// insets' (Chrome: an rtl `padding-inline-start: 5%` of 180px is 9px) — the paddings, a margin as the slack an `auto` one took where its
// placer distributed some, else as its edge says, and a positioned box's insets (`used_insets`): a DECLARED one as
// itself, an `auto` one from the box. One geometry: `getComputedStyle(el).width` and `getBoundingClientRect().width` are
// two views of one box — each in the element's own coordinate space, its zoom undone (`zoom_of`).
pub(crate) fn used_value(arena: &RealmArena, id: NodeId, property: &str) -> Option<f64> {
    zoomed_used_value(arena, id, property).map(|v| v / zoom_of(arena, id))
}
fn zoomed_used_value(arena: &RealmArena, id: NodeId, property: &str) -> Option<f64> {
    use crate::walk::Side;
    use style::computed_values::position::T as Position;
    let style = box_style(arena, id)?;
    let [block_start, block_end, inline_start, inline_end] = crate::walk::flow_sides(&style);
    let physical = |side: Side| ["top", "right", "bottom", "left"][match side {
        Side::Top => 0,
        Side::Right => 1,
        Side::Bottom => 2,
        Side::Left => 3,
    }];
    let horizontal = matches!(inline_start, Side::Left | Side::Right);
    // (…a flow-relative name is the physical side the writing mode and direction make it)
    let logical = |p: &str| -> Option<String> {
        let (prefix, flow) = ["inset", "margin", "padding"].iter().find_map(|&pre| Some((pre, p.strip_prefix(pre)?.strip_prefix('-')?)))?;
        let side = match flow {
            "block-start" => block_start,
            "block-end" => block_end,
            "inline-start" => inline_start,
            "inline-end" => inline_end,
            _ => return None,
        };
        Some(if prefix == "inset" { physical(side).to_owned() } else { format!("{prefix}-{}", physical(side)) })
    };
    let mapped = logical(property);
    let property = match property {
        "inline-size" => if horizontal { "width" } else { "height" },
        "block-size" => if horizontal { "height" } else { "width" },
        p => mapped.as_deref().unwrap_or(p),
    };
    let side = ["top", "right", "bottom", "left"].iter().position(|&s| s == property);
    if let Some(k) = side {
        let position = style.get_box().clone_position();
        if position == Position::Static {
            return None;
        }
        let insets = used_insets(arena, id)?;
        return if !insets[k].is_nan() {
            Some(insets[k])
        } else if position == Position::Sticky || insets[4 + k].is_nan() {
            None
        } else {
            Some(insets[4 + k])
        };
    }
    let [_, _, w, h] = own_box(arena, id)?;
    let e = declared_edges(arena, id)?;
    // (…a `<foreignObject>`'s box the one its `width` and `height` give it: walk.rs `foreign_object`)
    let border_box = style.get_position().box_sizing == style::computed_values::box_sizing::T::BorderBox || arena.get(id).is_some_and(crate::svg_geometry::is_foreign_object);
    let margin = |k: usize| {
        let used = arena.get(id).and_then(|n| laid(arena, n)).and_then(|b| b.used_margins).map(|m| m[k]).filter(|m| !m.is_nan());
        used.unwrap_or(e[8 + k])
    };
    // (…a collapsing table's padding what it declares, though it has none: Chrome)
    let padding = |k: usize| if is_collapsing_table(&style) { declared_by_style(arena, id).map_or(0.0, |e| e[k]) } else { e[k] };
    Some(match property {
        "width" if border_box => w,
        "width" => (w - e[3] - e[7] - e[1] - e[5]).max(0.0),
        "height" if border_box => h,
        "height" => (h - e[0] - e[4] - e[2] - e[6]).max(0.0),
        "padding-top" => padding(0),
        "padding-right" => padding(1),
        "padding-bottom" => padding(2),
        "padding-left" => padding(3),
        "margin-top" => margin(0),
        "margin-right" => margin(1),
        "margin-bottom" => margin(2),
        "margin-left" => margin(3),
        _ => return None,
    })
}

// ── the used insets ────────────────────────────────────────────────────────────────────────────────────────────
// What `getComputedStyle` reports of a POSITIONED box's `top` / `right` / `bottom` / `left`, `[declared…, used…]` each
// top / right / bottom / left (NaN for none), from the box the pass placed and the containing block it placed it in:
// an inset the page DECLARED is reported as itself, resolved against that block (Chrome: `left: 0; right: 0; width:
// 40px; margin: auto` answers `left: 0px` though the box sits 180px in), and only an `auto` one is derived from the
// box — an absolutely positioned box's distance to its containing block's padding edge past its margin, a relatively
// positioned (or sticky) box's SHIFT. None for a static box or one with no box.
pub(crate) fn used_insets(arena: &RealmArena, id: NodeId) -> Option<[f64; 8]> {
    use style::computed_values::position::T as Position;
    let style = box_style(arena, id)?;
    let position = style.get_box().clone_position();
    if position == Position::Static || is_boxless(arena, id, &style) {
        return None;
    }
    let [x, y, ..] = match arena.get(id).and_then(|n| n.containing_block).filter(|_| position == Position::Absolute) {
        Some(block) => box_in_flow(arena, id, Some(block))?,
        None => own_box(arena, id)?,
    };
    let [_, _, w, h] = own_box(arena, id)?;
    let [cx, cy, cw, ch] = inset_containing_block(arena, id, position)?;
    let pos = style.get_position();
    let resolve = |v, basis: f64| crate::walk::inset_lp(v).ok().flatten().map(|lp| f64::from(lp.resolve(Length::new(basis as f32)).px()));
    let mut declared = [resolve(&pos.top, ch), resolve(&pos.right, cw), resolve(&pos.bottom, ch), resolve(&pos.left, cw)];
    let mut used: [Option<f64>; 4];
    if matches!(position, Position::Absolute | Position::Fixed) {
        let e = edges(arena, id).unwrap_or([0.0; 12]);
        let [mt, mr, mb, ml] = [e[8], e[9], e[10], e[11]];
        used = [Some(y - mt - cy), Some(cx + cw - (x + w + mr)), Some(cy + ch - (y + h + mb)), Some(x - ml - cx)];
        // (…with what its default anchor's scrolling carried it by, in an axis of one inset: Chrome and Firefox)
        let [dx, dy] = crate::anchors::scroll_shift(arena, id).unwrap_or([0.0; 2]);
        for (near, far, by) in [(3, 1, dx), (0, 2, dy)] {
            if declared[near].is_some() != declared[far].is_some() {
                for insets in [&mut declared, &mut used] {
                    insets[near] = insets[near].map(|v| v - by);
                    insets[far] = insets[far].map(|v| v + by);
                }
            }
        }
    } else {
        // (…a relative SHIFT: the declared inset where there is one, else the opposite one's negation — and with both
        // `left` and `right` given, over-constrained, the containing block's `direction` drops one, §9.4.3)
        let [top, right, bottom, left] = declared;
        let dx = match (left, right) {
            (Some(l), Some(r)) => if flow_relative_rtl(arena, id) { -r } else { l },
            (Some(l), None) => l,
            (None, r) => -r.unwrap_or(0.0),
        };
        let dy = top.unwrap_or_else(|| -bottom.unwrap_or(0.0));
        used = [Some(dy), Some(-dx), Some(-dy), Some(dx)];
    }
    let mut out = [f64::NAN; 8];
    for k in 0..4 {
        out[k] = declared[k].unwrap_or(f64::NAN);
        out[4 + k] = used[k].unwrap_or(f64::NAN);
    }
    Some(out)
}
// The block an inset resolves against, `[x, y, w, h]` in document coordinates — the one the placement used: an
// absolutely positioned box's containing block's PADDING box, or the grid area in it whose lines it names (the viewport
// where it was placed against that), a sticky one's nearest scroller's content box (the viewport's, with none —
// css-position §sticky-pos: Chrome resolves `top: 10%` in a 100px block in a 200px `overflow: hidden` scroller to 20px),
// and a relative one's parent box's content box — the initial containing block, the root's.
fn inset_containing_block(arena: &RealmArena, id: NodeId, position: style::computed_values::position::T) -> Option<[f64; 4]> {
    use style::computed_values::position::T as Position;
    let [vw, vh] = arena.viewport;
    match position {
        Position::Absolute | Position::Fixed => {
            let node = arena.get(id)?;
            // (…a box placed by an anchor in the area that says: Chrome and Firefox)
            if let Some([x, y, w, h]) = crate::anchors::area(arena, id) {
                return Some([x, y, w, h]);
            }
            Some(match node.containing_block {
                // (…of the grid area it was placed in, where it names lines of a grid: Chrome and Firefox answer `left: 0px`
                // for a box at the start of the second column)
                Some(cb) => match laid(arena, node).and_then(|b| b.area) {
                    Some([left, top, w, h]) => {
                        let [x, y, ..] = padding_rect(arena, cb)?;
                        [x + left, y + top, w, h]
                    }
                    None => padding_rect(arena, cb)?,
                },
                None => [0.0, 0.0, vw, vh],
            })
        }
        Position::Sticky => {
            scroller_around(arena, id).map_or(Some([0.0, 0.0, vw, vh]), |p| content_rect(arena, p))
        }
        // (…the root's, the initial containing block: Chrome resolves `top: 10%` on a relative `<html>` to 76.8px)
        _ if Some(id) == arena.layout_root => Some([0.0, 0.0, vw, vh]),
        // (…the nearest block container's, an inline box round it none of those)
        _ => {
            let inline = |b: &NodeId| box_style(arena, *b).is_some_and(|s| inline_by_display(arena, *b, &s));
            content_rect(arena, std::iter::successors(box_parent(arena, id), |&b| box_parent(arena, b)).find(|b| !inline(b))?)
        }
    }
}
// A box's padding box and content box, `[x, y, w, h]` — an inline box's from where its first fragment starts to where
// its last one ends (a dropdown hung off a wrapping link opens under where the link STARTS: Chrome), an rtl one's
// fragments running from the right (CSS 2.1 §10.1; layout.rs `inline_padding_box`).
pub(crate) fn padding_rect(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let [x, y, w, h] = containing_extent(arena, id)?;
    let e = edges(arena, id).unwrap_or([0.0; 12]);
    Some([x + e[7], y + e[4], (w - e[7] - e[5]).max(0.0), (h - e[4] - e[6]).max(0.0)])
}
fn content_rect(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let [x, y, w, h] = containing_extent(arena, id)?;
    let e = edges(arena, id).unwrap_or([0.0; 12]);
    let [top, right, bottom, left] = [e[0] + e[4], e[1] + e[5], e[2] + e[6], e[3] + e[7]];
    Some([x + left, y + top, (w - left - right).max(0.0), (h - top - bottom).max(0.0)])
}
fn containing_extent(arena: &RealmArena, id: NodeId) -> Option<[f64; 4]> {
    let node = arena.get(id)?;
    if let Some(frags) = line_frags(arena, node).filter(|f| f.len() > 1) {
        let (first, last) = (frags[0], frags[frags.len() - 1]);
        let rtl = box_style(arena, id).is_some_and(|s| !s.writing_mode.is_bidi_ltr());
        let (l, r) = if rtl { (last[0], first[0] + first[2]) } else { (first[0], last[0] + last[2]) };
        return Some([l, first[1], r - l, last[1] + last[3] - first[1]]);
    }
    own_box(arena, id)
}
// Does `id`'s containing block run right to left — the nearest block around it, an inline box being no containing
// block (and one broken around the block it holds still an inline box here)?
fn flow_relative_rtl(arena: &RealmArena, id: NodeId) -> bool {
    let mut at = flat_parent(arena, id);
    while let Some(p) = at.filter(|&p| arena.get(p).is_some_and(|n| n.kind == NodeKind::Element)) {
        // (…the root's the direction it uses, the principal writing mode's: walk.rs `flow_relative_rtl`)
        if Some(p) == arena.layout_root {
            return crate::walk::principal_rtl(arena, p);
        }
        let Some(style) = box_style(arena, p) else { return false };
        let d = style.get_box().walk_display(arena.get(p).map_or("", |n| n.rendering_tag()));
        if !(matches!(d.outside(), DisplayOutside::Inline) && matches!(d.inside(), DisplayInside::Flow)) {
            return !style.writing_mode.is_bidi_ltr();
        }
        at = flat_parent(arena, p);
    }
    // (…and the initial containing block's, the root's own)
    arena.layout_root.is_some_and(|root| root == id && crate::walk::principal_rtl(arena, root))
}
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    use crate::dom::register;
    register(scope, ns, "renderedBox", rendered_box_op);
    register(scope, ns, "scrollSize", scroll_size_op);
    register(scope, ns, "laidOutScrollSize", laid_out_scroll_size_op);
    register(scope, ns, "paddingEdgeOffset", padding_edge_offset_op);
    register(scope, ns, "clientBox", client_box_op);
    register(scope, ns, "cssZoom", css_zoom_op);
    register(scope, ns, "frameViewport", frame_viewport_op);
    register(scope, ns, "pointInFrame", point_in_frame_op);
    register(scope, ns, "clientRects", client_rects_op);
    register(scope, ns, "pointerRect", pointer_rect_op);
    register(scope, ns, "offsets", offsets_op);
    register(scope, ns, "imagePosition", image_position);
}

// The parts of a pixel a script reads the edges of a box in.
pub(crate) const READ_PARTS: f64 = 1e9;
// A rectangle `[x, y, w, h]` as a script reads it: its edges to the billionth of a pixel, what is past that being the rounding
// of the sums they came by. Chrome and Firefox lay out in units (1/64 px, 1/60 px), in which two boxes that end at one edge have
// the same number there, whatever each was summed from: the last item of a `space-between` line and its container both end at
// 48.1 — and so by the sum a script has a far edge as, `x` + `width`, but where that would take a box of whole pixels from its
// width: one 29px wide is that at 10.73 too.
pub(crate) fn as_read([x, y, w, h]: [f64; 4]) -> [f64; 4] {
    fn rounded(v: f64) -> f64 {
        let parts = v * READ_PARTS;
        if parts.is_finite() { parts.round() / READ_PARTS } else { v }
    }
    let side = |at: f64, size: f64| {
        let (start, end, size) = (rounded(at), rounded(at + size), rounded(size));
        let exact = end - start;
        if size.fract() == 0.0 {
            return size;
        }
        [size, exact, exact.next_up(), exact.next_down()].into_iter().find(|size| start + size == end).unwrap_or(size)
    };
    [rounded(x), rounded(y), side(x, w), side(y, h)]
}
// __dom.renderedBox(nid, out) -> whether the element `nid` is rendered and has a box: that as the page measures it
// (`rendered_box`), written to the Float64Array `out` — the whole of a page's read of it, its document styled, and laid out
// where it is rendered, in the one call.
fn rendered_box_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let laid = crate::dom::nid_arg(scope, &args, 0).is_some_and(|id| {
        crate::sheet_feed::fed(scope, cid).is_ok()
            && crate::rendered::rendered_in(scope, cid, id, true, false) == Some(true)
            && crate::walk_ops::lay_out_for(scope, cid, id).is_ok()
    });
    if laid {
        answer_into(scope, &args, rv, |arena, id| rendered_box(arena, id).map(as_read));
    } else {
        rv.set_bool(false);
    }
}
// __dom.scrollSize(nid, out) -> whether `nid` has a scrollable overflow region: its size (`scroll_size`) as `scrollWidth` /
// `scrollHeight` report it, in its own coordinate space (`zoom_of`), written to the Float64Array `out`.
// laidOutScrollSize(nid, out): that region as laid out, zoomed, as the viewport's pixels are — what a full-page screenshot
// is as tall as.
fn scroll_size_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    answer_into(scope, &args, rv, |arena, id| scroll_size(arena, id).map(|[w, h, ..]| [w, h].map(|v| v / zoom_of(arena, id))));
}
fn laid_out_scroll_size_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    answer_into(scope, &args, rv, |arena, id| scroll_size(arena, id).map(|[w, h, ..]| [w, h]));
}
// The viewport point `point` carried back through the transforms that turn `id`'s box: where it is beside that box as it is
// laid out (`laid_out_box`). None where nothing maps back.
pub(crate) fn untransformed(arena: &RealmArena, id: NodeId, point: [f64; 2]) -> Option<[f64; 2]> {
    match transform_chain(arena, id) {
        Some(m) => project(&inverse_homography(&m)?, point[0], point[1]),
        None => Some(point),
    }
}
// __dom.paddingEdgeOffset(nid, out, x, y, content): where the viewport point (`x`, `y`) is, written to `out`, from the corner of the padding edge of
// `nid`'s box, carried back through the transforms that turn both — a mouse event's offset (CSSOM View: "ignoring the transforms
// that apply to the element and its ancestors") — of `content` in the box, which scrolls with it, from where that has carried the
// corner (Chrome 159, Firefox 162). Whether there is one: not of an element with no box, nor of one drawn at no
// size, which nothing maps back to.
fn padding_edge_offset_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let point = [2, 3].map(|i| args.get(i).number_value(scope).unwrap_or(f64::NAN));
    let content = args.get(4).is_true();
    let cid = crate::dom::realm_id(scope);
    let offset = crate::dom::nid_arg(scope, &args, 0).and_then(|id| {
        of_element(scope, cid, id, |arena, id| {
            let [left, top, ..] = laid_out_box(arena, id)?;
            // (…past its borders, laid out as they are — none for a box-less one, a non-replaced inline one: `client_box`)
            let style = box_style(arena, id)?;
            let bordered = !(is_boxless(arena, id, &style) || non_replaced_inline(arena, id, &style));
            let e = if bordered { declared_edges(arena, id).unwrap_or([0.0; 12]) } else { [0.0; 12] };
            let [x, y] = untransformed(arena, id, point)?;
            // (…the root's scrolling the viewport's, which has moved its box)
            let [across, down] = arena.get(id).filter(|_| content && arena.layout_root != Some(id)).map_or([0.0; 2], |n| n.scroll);
            Some([x - left - crate::walk::js_round(e[7]) + across, y - top - crate::walk::js_round(e[4]) + down])
        })
    });
    if let Some(offset) = offset {
        crate::dom::write_f64s(args.get(1), &offset);
    }
    rv.set_bool(offset.is_some());
}
// The content area's `[width, height]` of `id`'s box, None for none, as the layout sized it, in its own coordinate space
// (`observed_sizes`) — a non-replaced inline's, an image rendering its alt text, its fragments' bounding box less its
// borders and padding (Chrome: `<img alt="hi there" style="padding:3px; border:1px solid">` reads 64 where its box is
// 72.4 wide) — what an image being rendered answers for `width` / `height`.
pub(crate) fn content_size(arena: &RealmArena, id: NodeId) -> Option<[f64; 2]> {
    observed_sizes(arena, id).map(|[_, _, w, h, ..]| [w, h]).or_else(|| {
        let [_, _, w, h] = laid_out_box(arena, id)?;
        let e = edges(arena, id).unwrap_or([0.0; 12]);
        Some([(w - e[1] - e[3] - e[5] - e[7]).max(0.0), (h - e[0] - e[2] - e[4] - e[6]).max(0.0)].map(|v| v / zoom_of(arena, id)))
    })
}
// What `read` measures of `id` in realm `cid` — a graphics element's as svg_geometry.rs `measured` has it.
fn of_element<R>(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, read: impl Fn(&RealmArena, NodeId) -> R) -> R {
    if !crate::dom::realm(scope, cid).get(id).is_some_and(crate::svg_geometry::is_svg) {
        return read(crate::dom::realm(scope, cid), id);
    }
    crate::svg_geometry::measured_in(scope, cid, |arena| read(arena, id))
}
fn answer_into<const N: usize>(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
    read: fn(&RealmArena, NodeId) -> Option<[f64; N]>,
) {
    let cid = crate::dom::realm_id(scope);
    let answer = crate::dom::nid_arg(scope, args, 0).and_then(|id| of_element(scope, cid, id, read));
    if let Some(vals) = answer {
        crate::dom::write_f64s(args.get(1), &vals);
    }
    rv.set(v8::Boolean::new(scope, answer.is_some()).into());
}

// Is `id` a TABLE box as the walk lays it out — whose client box is its border box, its borders in its grid? A widget's
// table display is HTML's flow-root block (`<button style="display: table">`, `button-layout/display-other`), and a
// replaced element's an inline-block.
pub(crate) fn is_table_box(arena: &RealmArena, id: NodeId, style: &ComputedValues) -> bool {
    let Some(n) = arena.get(id) else { return false };
    let tag = n.rendering_tag();
    matches!(style.get_box().walk_display(tag).inside(), DisplayInside::Table)
        && !crate::walk::widget_tag(tag)
        && !crate::walk::replaced_or_control(arena, id, n)
}
// A box's EDGES — padding, border and margin, each top / right / bottom / left, an `auto` margin as 0: the ones the pass
// laid it out with, or for a box the pass gave none of its own — a table row or row group, whose margins and padding do
// not apply and whose border is its cells' to draw (CSS 2.1 §17.5), an inline box, which the lines lay out by halves —
// as its style declares them, a percentage against its containing block's content width: what CSSOM reports of them.
pub(crate) fn edges(arena: &RealmArena, id: NodeId) -> Option<[f64; 12]> {
    let node = arena.get(id)?;
    let b = laid(arena, node);
    if let Some(e) = b.and_then(|b| b.edges) {
        return Some(e);
    }
    if b.is_none() && laid_frags(arena, node).is_none() {
        return None;
    }
    declared_by_style(arena, id)
}
// …as its style declares them.
fn declared_by_style(arena: &RealmArena, id: NodeId) -> Option<[f64; 12]> {
    let style = box_style(arena, id)?;
    let basis = arena.get(id).and_then(|n| laid(arena, n)).and_then(|b| b.cb_w).or_else(|| {
        let p = box_parent(arena, id)?;
        Some(content_box(laid(arena, arena.get(p)?)?)[2])
    }).unwrap_or(0.0);
    let (lps, _) = crate::walk::edge_lps(&style).ok()?;
    // (…a margin with a percentage of a table's row, group, column or cell, which has none, being 0 where a length is itself:
    // Chrome, Firefox — and its padding, but a cell's: Firefox, and Chrome in a table of no width)
    let display = style.get_box().clone_display();
    let unlaid = |k: usize| display.outside() == DisplayOutside::InternalTable && (k < 4 || display.inside() != DisplayInside::TableCell);
    let px = |k: usize| {
        lps[k].filter(|lp| !(lp.has_percentage() && unlaid(k))).map_or(0.0, |lp| f64::from(lp.resolve(Length::new(basis as f32)).px()))
    };
    let [bt, br, bb, bl] = crate::walk::used_borders(&style);
    let pad = |k: usize| px(k).max(0.0);
    Some([pad(4), pad(5), pad(6), pad(7), bt, br, bb, bl, px(0), px(1), px(2), px(3)])
}
// …with the block-start border of a fieldset the one it DECLARES, less the room its rendered legend takes past it: what
// CSSOM reports of its box — `clientTop` "the computed value of the 'border-top-width' property" (CSSOM View §6), its
// client box and its used height all it holds within that border (Chrome, and Firefox but for the client box of one that
// scrolls: a legend 30 tall on a 2px border over a 22px line in 4px of padding is a clientHeight of 58, a height of 50).
pub(crate) fn declared_edges(arena: &RealmArena, id: NodeId) -> Option<[f64; 12]> {
    let mut e = edges(arena, id)?;
    if let Some(b) = arena.get(id).and_then(|n| laid(arena, n)).filter(|b| b.legend_spill != 0.0) {
        e[4 + block_start_side(arena, id)] -= b.legend_spill;
    }
    Some(e)
}
// The side `id`'s blocks start from — 0 its top, 1 its right, 3 its left.
fn block_start_side(arena: &RealmArena, id: NodeId) -> usize {
    match box_style(arena, id).map(|s| crate::walk::flow_sides(&s)[0]) {
        Some(crate::walk::Side::Right) => 1,
        Some(crate::walk::Side::Left) => 3,
        _ => 0,
    }
}
// Where a box paints its background and its borders, `[x, y, w, h]` with the borders' widths — `border`, its border box,
// all of it but a fieldset's, whose rendered legend its block-start border is centred on — and the part of it the
// borders are not painted in, "behind the rectangle" the legend's box gives (HTML §15.3.12): along the block axis its
// margin box and the border's, along the inline one its border box, at its static position. (The text has that
// rectangle reach the fieldset's own inline edges, which would leave the side no border at all: WPT
// `legend-position-relative.html`, Chrome and Firefox leave the gap at the legend.)
pub(crate) struct BorderArea {
    pub(crate) rect: [f64; 4],
    pub(crate) edges: [f64; 12],
    pub(crate) gap: Option<[f64; 4]>,
    // How much of the box the legend is above the border.
    pub(crate) above: f64,
}
pub(crate) fn border_area(arena: &RealmArena, id: NodeId, border: [f64; 4]) -> BorderArea {
    let edges = declared_edges(arena, id).unwrap_or([0.0; 12]);
    // (…one that skips its contents, and shows no legend, as any other box)
    let fieldset = arena.get(id).filter(|n| n.is_html_named("fieldset") && !crate::rendered::skips(arena, id)).and_then(|n| laid(arena, n));
    let legend = || box_children(arena, id).into_iter().find_map(|c| laid(arena, arena.get(c)?).filter(|b| b.legend));
    let Some((b, l)) = fieldset.and_then(|b| Some((b, legend()?))) else { return BorderArea { rect: border, edges, gap: None, above: 0.0 } };
    let side = block_start_side(arena, id);
    // (…the legend's place in the border box, and the axis — 0 its x, 1 its y — the blocks run along)
    let at = [l.x - l.rel[0] - b.x, l.y - l.rel[1] - b.y];
    let [axis, across] = if side == 0 { [1, 0] } else { [0, 1] };
    let (len, size) = ([b.w, b.h][axis], [l.w, l.h]);
    let from_start = if side == 1 { len - at[axis] - size[axis] } else { at[axis] };
    let width = edges[4 + side];
    let offset = (from_start + (size[axis] - width) / 2.0).max(0.0).min(b.legend_spill);
    let mut rect = border;
    rect[2 + axis] -= offset;
    if side != 1 {
        rect[axis] += offset;
    }
    let margin = l.edges.map_or([0.0; 4], |e| [e[8], e[9], e[10], e[11]]);
    let [before, after] = [margin[side], margin[(side + 2) % 4]];
    let (start, end) = ((from_start - before).min(offset), (from_start + size[axis] + after).max(offset + width));
    let mut gap = [0.0; 4];
    gap[axis] = border[axis] + if side == 1 { len - end } else { start };
    gap[2 + axis] = end - start;
    gap[across] = border[across] + at[across];
    gap[2 + across] = size[across];
    BorderArea { rect, edges, gap: Some(gap), above: offset }
}
// __dom.clientBox(nid, out) / frameViewport(nid, out) -> whether `nid` has one: its client box (`client_box`), and the
// size of the viewport a frame element gives the document inside it (`frame_viewport`) in the pixels of that document, with the
// element's `zoom`, which scales them (CSS Viewport 1: "nested frames"; Chrome and Firefox) — written to the Float64Array `out`.
fn client_box_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    answer_into(scope, &args, rv, client_box);
}
fn frame_viewport_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    answer_into(scope, &args, rv, |arena, id| {
        let ([.., w, h], zoom) = (frame_viewport(arena, id)?, zoom_of(arena, id));
        // (…in the precision of the zoom: a 200px frame of `zoom: .8` is 200 wide to its page)
        let unzoomed = |v: f64| if zoom == 1.0 { v } else { f64::from(v as f32 / zoom as f32) };
        Some([unzoomed(w), unzoomed(h), zoom])
    });
}
// __dom.pointInFrame(nid, x, y) -> `[x, y]`, the viewport point in the document the frame element shows (`point_in_frame`),
// undefined for none — nor for a pointer that is captured (pointer.rs `goes_into_frames`). (…one making a drag is in that
// document too: Chrome 159 and Firefox 162, real input, 2026-12-29; their WebDriver's drag is over the element.)
fn point_in_frame_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    if !crate::pointer::goes_into_frames(&crate::dom::dom(scope).mouse) {
        return;
    }
    let cid = crate::dom::realm_id(scope);
    let [x, y] = [1, 2].map(|i| args.get(i).number_value(scope).unwrap_or(f64::NAN));
    let point = crate::dom::nid_arg(scope, &args, 0).and_then(|id| point_in_frame(crate::dom::realm(scope, cid), id, x, y));
    if let Some(point) = point {
        let items = point.map(|v| v8::Number::new(scope, v).into());
        rv.set(v8::Array::new_with_elements(scope, &items).into());
    }
}

// __dom.cssZoom(nid) -> its effective zoom — 1 for an element not rendered, or one of no box (`display: contents`: Chrome
// and Firefox).
fn css_zoom_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let zoom = crate::dom::nid_arg(scope, &args, 0).and_then(|id| {
        let arena = crate::dom::realm(scope, cid);
        let style = box_style(arena, id)?;
        let boxed = !style.get_box().clone_display().is_none() && !is_boxless(arena, id, &style);
        boxed.then(|| f64::from(style.effective_zoom.value()))
    });
    rv.set_double(zoom.unwrap_or(1.0));
}

// __dom.offsets(nid, out) -> whether `nid` has a box, and `[offsetParent nid, left, top, width, height]` written to `out`
// (`offsets`).
fn offsets_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    answer_into(scope, &args, rv, offsets);
}
// __dom.imagePosition(nid, axis) -> where `nid`'s first box's border edge is in the viewport in `axis` (0 x, 1 y), its
// realm laid out: an `<img>`'s `x` / `y`, ignoring any transforms, or 0 for one not rendered — of the scrolled viewport, as
// Chrome and Firefox have it, where CSSOM View says "relative to the initial containing block origin".
fn image_position(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let axis = (args.get(1).int32_value(scope).unwrap_or(0) as usize).min(1);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0).filter(|&id| crate::walk_ops::lay_out_for(scope, cid, id).is_ok()) else { return };
    let origin = first_box_origin(crate::dom::realm(scope, cid), id).map_or(0.0, |at| at[axis]);
    rv.set_double(origin.trunc());
}
// __dom.clientRects(nid) -> Float64Array: `nid`'s client rects, `[x, y, w, h]` each (`client_rects`), none for no box.
fn client_rects_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let flat: Vec<f64> = crate::dom::nid_arg(scope, &args, 0)
        .and_then(|id| of_element(scope, cid, id, client_rects))
        .map(|rects| rects.into_iter().flat_map(as_read).collect())
        .unwrap_or_default();
    rv.set(crate::dom::f64_array(scope, &flat).into());
}

// __dom.pointerRect(nid, out): the box the driver's pointer aimed at `nid` takes its centre on (`pointer_rect`), `[x, y,
// w, h, clipped]` written to `out`.
fn pointer_rect_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let viewport = crate::viewport::here(scope);
    let rect = crate::rendered::with_engine(scope, |engine, arena, now| pointer_rect(engine, arena, id, viewport, now));
    crate::dom::write_f64s(args.get(1), &rect.unwrap_or([0.0; 5]));
}

// The scroll offset `id` keeps back at the origin — quietly: a scroll offset is no input to the layout, only to the
// geometry's.
pub(crate) fn unscroll(arena: &mut crate::dom::RealmArena, id: crate::dom::NodeId) {
    arena.scrolled();
    if let Some(node) = arena.get_mut_quietly(id) {
        node.scroll = [0.0; 2];
    }
}

// A document that renders nothing laid out: no box, of this layout or an earlier one, and no text placed for a painter.
pub(crate) fn lay_out_nothing(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId) {
    let viewport = crate::viewport::of(scope, cid);
    let arena = crate::dom::realm(scope, cid);
    arena.begin_layout(root, viewport);
    arena.painted.replace(None);
}

// A document the Rust walk lays nothing out for laid out as its root box alone: that box at the origin, as wide as the
// viewport or its declared width, its declared height else none, and an extent the viewport tall — and no other box of
// an earlier layout left standing.
pub(crate) fn lay_out_root_alone(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId) {
    lay_out_nothing(scope, cid, root);
    let arena = crate::dom::realm(scope, cid);
    let [vw, vh] = arena.viewport;
    let declared = |size: Option<&style::values::computed::Size>, basis: f64| {
        size.and_then(crate::walk::size_lp).map(|lp| f64::from(lp.resolve(Length::new(basis as f32)).px()))
    };
    let style = crate::style::primary_style(arena, root);
    let position = style.as_ref().map(|s| s.get_position());
    let w = declared(position.map(|p| &p.width), vw).unwrap_or(vw);
    let h = declared(position.map(|p| &p.height), vh).unwrap_or(0.0);
    let pass = arena.layout_pass;
    if let Some(node) = arena.get_mut_quietly(root) {
        node.layout_box = Some(Box::at(root.to_f64(), [0.0, 0.0, w, h]));
        node.layout_frags = None;
        node.laid_at = pass;
    }
}

// Realm `cid` — the asking realm — and the realms whose arenas hold `nodes` laid out (`lay_out_shown`): what an observation
// of a frame's element reads, as a geometry read of one does. A parent before its frames, whose viewports its pass
// sizes: in tree order from the top-level realm down (`child_realms_in_tree_order`), any not under it last.
pub(crate) fn lay_out_realms_of(scope: &mut v8::PinScope<'_, '_>, cid: i32, nodes: &[NodeId]) {
    let mut wanted = vec![cid];
    for &n in nodes {
        let Some(r) = crate::dom::dom(scope).arena.get(n).map(|d| d.realm) else { continue };
        if !wanted.contains(&r) {
            wanted.push(r);
        }
    }
    // (…the common observer's, its targets all its own: no tree to order)
    if wanted.len() > 1 {
        let arena = &crate::dom::dom(scope).arena;
        let mut order = Vec::new();
        let mut queue = std::collections::VecDeque::from([arena.top_level_realm(cid)]);
        while let Some(r) = queue.pop_front() {
            order.push(r);
            queue.extend(arena.child_realms_in_tree_order(r));
        }
        wanted.sort_by_key(|&r| order.iter().position(|&o| o == r).unwrap_or(usize::MAX));
    }
    for r in wanted {
        let _ = crate::walk_ops::lay_out_shown(scope, r);
    }
}
// …and with them the documents theirs are nested in.
pub(crate) fn lay_out_documents_around(scope: &mut v8::PinScope<'_, '_>, cid: i32, mut nodes: Vec<NodeId>) {
    let arena = &crate::dom::dom(scope).arena;
    let mut realms: Vec<i32> = Vec::new();
    for k in 0..nodes.len() {
        let mut at = arena.get(nodes[k]).map(|n| n.realm);
        while let Some(realm) = at.filter(|realm| !realms.contains(realm)) {
            realms.push(realm);
            let container = arena.live_container(realm);
            nodes.extend(container);
            at = container.and_then(|c| arena.get(c)).map(|n| n.realm);
        }
    }
    lay_out_realms_of(scope, cid, &nodes);
}

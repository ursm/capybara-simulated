// The order a READING FLOW CONTAINER (CSS Display 4 §5: a block, flex or grid container with a `reading-flow` of its kind)
// has its children read and navigated to in, each put before or after the others by its `reading-order` (§5.1). Chrome
// alone has it; where the text says nothing, as Chrome does.

use rustc_hash::FxHashMap;
use style::computed_values::position::T as Position;
use style::computed_values::reading_flow::T as ReadingFlow;
use style::properties::ComputedValues;
use style::values::computed::FlexWrap;
use style::values::specified::box_::{DisplayInside, DisplayOutside};

use crate::dom::{NodeId, NodeKind, RealmArena};
use crate::geometry::{flat_children, laid};
use crate::style::{boxless, primary_style};

// Where an item comes in its container's: by its `reading-order`, those out of a flex or grid container's flow after the
// rest, and then by where the layout has it, across two axes at most.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Place {
    group: i32,
    last: bool,
    at: [i64; 2],
    index: usize,
}

// The `reading-flow` of `id` where it makes it such a container. (…a table too, and a box of one: Chrome)
fn flow_of(style: &ComputedValues) -> Option<ReadingFlow> {
    let flow = style.get_position().clone_reading_flow();
    if flow == ReadingFlow::Normal {
        return None;
    }
    let display = style.get_box().clone_display();
    let applies = match flow {
        ReadingFlow::SourceOrder => !matches!(display.outside(), DisplayOutside::None) && !display.is_inline_flow(),
        ReadingFlow::FlexVisual | ReadingFlow::FlexFlow => display.inside() == DisplayInside::Flex,
        _ => display.inside() == DisplayInside::Grid,
    };
    applies.then_some(flow)
}

pub(crate) type Places = FxHashMap<NodeId, Place>;

// The places of the children of `container`, None where it is no reading flow container. What is in a child with no box
// (`display: contents`) is an item of the container as the rest are, and the child comes where the first of it does.
pub(crate) fn places(arena: &RealmArena, container: NodeId) -> Option<Places> {
    let style = primary_style(arena, container)?;
    let flow = flow_of(&style)?;
    let mut items = Vec::new();
    collect(arena, flat_children(arena, arena.get(container)?), &mut items);
    let source = flow == ReadingFlow::SourceOrder;
    // (…in order-modified document order, which the places of an axis go by and ties too)
    let mut order: Vec<usize> = (0..items.len()).collect();
    let out_of_flow = |(_, style): &Item| !source && matches!(style.get_box().clone_position(), Position::Absolute | Position::Fixed);
    if !source {
        order.sort_by_key(|&k| if out_of_flow(&items[k]) { (true, 0) } else { (false, items[k].1.get_position().order) });
    }
    let placed = Placed::of(arena, container, &style, flow);
    let mut places: Places = order.into_iter().enumerate().map(|(index, k)| {
        let (id, style) = &items[k];
        let last = out_of_flow(&items[k]);
        let at = if last { [0, 0] } else { placed.at(arena, *id, index) };
        (*id, Place { group: style.get_position().reading_order, last, at, index })
    }).collect();
    place_boxless(arena, flat_children(arena, arena.get(container)?), &mut places);
    Some(places)
}
// …of the children among `nodes` that have no box, in the group of their own `reading-order`.
fn place_boxless(arena: &RealmArena, nodes: &[NodeId], places: &mut Places) {
    for &id in nodes.iter().filter(|&&id| is_boxless(arena, id)) {
        let Some(node) = arena.get(id) else { continue };
        let held = flat_children(arena, node);
        crate::deep_stack::on_deep_stack(|| place_boxless(arena, held, places));
        let group = primary_style(arena, id).map_or(0, |style| style.get_position().reading_order);
        if let Some(first) = held.iter().filter_map(|id| places.get(id)).map(|&place| Place { group, ..place }).min() {
            places.insert(id, first);
        }
    }
}
// Whether `id` is an element with no box that what is in it has.
pub(crate) fn is_boxless(arena: &RealmArena, id: NodeId) -> bool {
    arena.is_element(id) && primary_style(arena, id).is_some_and(|style| boxless(&style))
}

type Item = (NodeId, style::servo_arc::Arc<ComputedValues>);
fn collect(arena: &RealmArena, nodes: &[NodeId], items: &mut Vec<Item>) {
    for &id in nodes {
        let Some(node) = arena.get(id).filter(|n| n.kind == NodeKind::Element) else { continue };
        let Some(style) = primary_style(arena, id) else { continue };
        if boxless(&style) {
            crate::deep_stack::on_deep_stack(|| collect(arena, flat_children(arena, node), items));
        } else {
            items.push((id, style));
        }
    }
}

// What a container's layout is asked of the places of its items.
enum Placed {
    // Nothing: they are in order already, or run the other way…
    InOrder { reverse: bool },
    // …or a flex container's visual order, its lines or the items of each from the end;
    Lines { lines_reverse: bool, items_reverse: bool },
    // …or a grid's, by its rows or by its columns.
    Cells(FxHashMap<NodeId, [i64; 2]>),
}

impl Placed {
    fn of(arena: &RealmArena, container: NodeId, style: &ComputedValues, flow: ReadingFlow) -> Placed {
        use style::computed_values::flex_direction::T as Direction;
        let axis = match flow {
            ReadingFlow::FlexVisual => {
                let pos = style.get_position();
                let items_reverse = matches!(pos.flex_direction, Direction::RowReverse | Direction::ColumnReverse);
                let lines_reverse = pos.flex_wrap == FlexWrap::WrapReverse;
                if pos.flex_wrap == FlexWrap::Nowrap || items_reverse == lines_reverse {
                    return Placed::InOrder { reverse: items_reverse };
                }
                asks_layout(arena);
                return Placed::Lines { lines_reverse, items_reverse };
            }
            ReadingFlow::GridRows => 1,
            ReadingFlow::GridColumns => 0,
            _ => return Placed::InOrder { reverse: false },
        };
        asks_layout(arena);
        let cells = arena.grid_tracks.get(&container).map_or(&[][..], |tracks| &tracks.items);
        Placed::Cells(cells.iter().filter_map(|&(id, cell)| Some((NodeId::from_i64(id as i64)?, [cell[axis] as i64, cell[1 - axis] as i64]))).collect())
    }
    fn at(&self, arena: &RealmArena, id: NodeId, index: usize) -> [i64; 2] {
        let toward = |reverse: bool, at: i64| if reverse { -at } else { at };
        match self {
            Placed::InOrder { reverse } => [0, toward(*reverse, index as i64)],
            Placed::Lines { lines_reverse, items_reverse } => {
                let line = arena.get(id).and_then(|n| laid(arena, n)).map_or(0, |b| i64::from(b.line));
                [toward(*lines_reverse, line), toward(*items_reverse, index as i64)]
            }
            Placed::Cells(cells) => cells.get(&id).copied().unwrap_or_default(),
        }
    }
}
// …asked of the layout there is: with none that is current the question is put again on one (rendered.rs `with_engine_in`).
fn asks_layout(arena: &RealmArena) {
    if !crate::walk_ops::laid_out(arena) {
        arena.layout_asked.set(true);
    }
}

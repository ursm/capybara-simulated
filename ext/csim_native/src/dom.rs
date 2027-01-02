// Native DOM: the isolate's node arena the native readers — selector matching, the style engine, the layout walk,
// XPath — read.
//
// Lives in capybara-simulated's OWN native extension (not in rusty_racer, which stays a pure V8
// binding). rusty_racer is linked as a library and exposes one generic seam — set_realm_init_hook —
// which calls `install` in every realm. State lives in the isolate's own TypeId-keyed slot (`Dom`,
// reached via `dom(scope)`), independent of rusty_racer's IsolateState.
//
// `Dom` holds ONE `RealmArena` for every realm's nodes, with each realm's own state (keyed by rusty_racer's
// context_id; see `install` / `realm`). It is the tree: every node joins it at its making, and the bindings'
// tree accessors and edge writes (tree.js, through native-query-shadow.js) are its ops; the Servo `selectors` matcher
// (selector.rs), the style engine (style.rs) and the layout walk (walk.rs) read a RealmArena directly.
//
// GENERATIONAL ARENA. A node lives in a SLOT (`Vec<Slot>`); a slot carries a `gen` counter and, when
// free, an empty `data`. A `NodeId` is a `(index, gen)` pair — and so is every INTERNAL edge
// (`parent` / `children`). Freeing a node bumps its slot's gen and lists the index for reuse; a later
// `importNode` hands the recycled index a fresh gen. The point: a STALE edge (a `children` entry left
// pointing at an index whose node was since freed + the slot reused — the class of bug the DOM has
// ~30 unsynced `_children` splice sites that can plant) carries the OLD gen, so following it
// gen-mismatches and is SKIPPED rather than aliasing the new occupant. That converts the silent
// tree corruption naive index-reuse caused (proven on Avo) into safe, self-healing behaviour, which
// is what lets a collected node's slot be reclaimed (its handle's, node_handle.rs) and bounds arena
// growth in a long no-navigation session. See native-query-shadow.js for the JS lifecycle.
//
// The `nid` that crosses the FFI is the `(index, gen)` pair PACKED into one JS Number (index in the
// low `INDEX_BITS`, gen above — both fit exactly under 2^53); JS treats it as an opaque token and only
// hands it back. `attrsView(nid)` is the native-backed attribute store (`attrsOf`, a named interceptor over a node's
// attributes Vec), installed by the Element constructor in place of the JS `{}`.

use crate::child_list::{ChildList, Shift};
use std::borrow::Cow;
use style::Atom;
use web_atoms::{ns, LocalName, Namespace};

// How a NodeId splits across a JS Number: the low INDEX_BITS are the slot index, the rest the
// generation. A packed nid must stay an EXACT f64, i.e. below 2^53 (NID_BITS) — so index and
// generation share those 53 bits. 26 index bits = up to ~67M live slots (a page's high-water element
// count); the remaining 53 - 26 = 27 gen bits = ~134M reuses of one slot before it must retire (see
// `free_node`). JS never unpacks — it stores the Number and passes it back — so the split is private
// to this file + selector.rs.
const NID_BITS: u32 = 53;
const INDEX_BITS: u32 = 26;
const INDEX_MASK: i64 = (1 << INDEX_BITS) - 1;
// Largest generation the pack can represent while keeping the whole nid < 2^53. NOT tied to u32 width:
// the ceiling is the f64 exact-integer budget above the index bits (27 bits here, ~134M), so a hot
// slot is reused ~134M times before it retires — not 63, which a `32 - INDEX_BITS` split would give
// and which would starve the free-list (defeating reclamation) almost immediately in a churny session.
const GEN_MAX: u32 = (1 << (NID_BITS - INDEX_BITS)) - 1;
// The slots an arena keeps whatever its pages use (some 9 MB), and how many pages it waits before it gives any of the rest
// back (`RealmArena::shed_slots`): a suite whose big page comes every few examples keeps that page's room.
const KEPT_SLOTS: usize = 1 << 13;
const SHED_AFTER_PAGES: u32 = 16;

// A stable reference to an arena node: which slot, and which generation of it. Held both as the JS
// `nid` (packed) and as every internal tree edge, so a reference outliving its node's freeing is
// detectable (the slot's live gen no longer equals `gen`). `Copy` so the matcher's Element-returning
// methods stay cheap.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub(crate) struct NodeId {
    pub(crate) idx: u32,
    pub(crate) generation: u32,
}

impl NodeId {
    // Pack into one JS Number (exact f64). gen above INDEX_BITS, index below.
    pub(crate) fn to_f64(self) -> f64 {
        (((self.generation as i64) << INDEX_BITS) | (self.idx as i64)) as f64
    }
    // Unpack a non-negative wire value; a negative value (the JS `-1` "no node" sentinel) is None.
    pub(crate) fn from_i64(n: i64) -> Option<NodeId> {
        if n < 0 {
            return None;
        }
        Some(NodeId {
            idx: (n & INDEX_MASK) as u32,
            generation: (n >> INDEX_BITS) as u32,
        })
    }
}

// What kind of DOM node an arena node mirrors — the arena holds EVERY node of every tree (documents, fragments and
// shadow roots, text and comments as well as elements), so a native reader sees the tree a script sees. The element
// navigation (first child / siblings / element children) steps over the rest.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum NodeKind {
    Element,
    // Text and CDATA sections: character data that counts as content (`:empty`, text runs).
    Text,
    // Comments: character data that does not.
    Comment,
    // A processing instruction: character data that does not either, with its target in `local_name`.
    ProcessingInstruction,
    Document,
    // A DocumentFragment — a shadow root included.
    Fragment,
    // A doctype: a child of a document and nothing else.
    Other,
}

// The DOM's node types (`nodeType`), Node's constants.
// The XLink namespace, of SVG 1.1's `xlink:href`.
pub(crate) const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

pub(crate) const ELEMENT_NODE: u32 = 1; // IDL: Node
pub(crate) const ATTRIBUTE_NODE: u32 = 2; // IDL: Node
pub(crate) const TEXT_NODE: u32 = 3; // IDL: Node
pub(crate) const CDATA_SECTION_NODE: u32 = 4; // IDL: Node
pub(crate) const PROCESSING_INSTRUCTION_NODE: u32 = 7; // IDL: Node
pub(crate) const COMMENT_NODE: u32 = 8; // IDL: Node
pub(crate) const DOCUMENT_NODE: u32 = 9; // IDL: Node
pub(crate) const DOCUMENT_TYPE_NODE: u32 = 10; // IDL: Node
pub(crate) const DOCUMENT_FRAGMENT_NODE: u32 = 11; // IDL: Node

impl NodeKind {
    // From the DOM `nodeType`.
    fn from_node_type(t: u32) -> NodeKind {
        match t {
            ELEMENT_NODE => NodeKind::Element,
            TEXT_NODE | CDATA_SECTION_NODE => NodeKind::Text,
            PROCESSING_INSTRUCTION_NODE => NodeKind::ProcessingInstruction,
            COMMENT_NODE => NodeKind::Comment,
            DOCUMENT_NODE => NodeKind::Document,
            DOCUMENT_FRAGMENT_NODE => NodeKind::Fragment,
            _ => NodeKind::Other,
        }
    }
}

// Where one node is against another in their node tree (`RealmArena::relation`): the same node, an ancestor of it, a
// descendant of it, or before or after it otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Relation {
    Same,
    Ancestor,
    Descendant,
    Before,
    After,
}

// __dom.nodesUnder(rootNid, [nid, …]) -> [kept, nodes]: of the nodes named, those `rootNid` is a shadow-including
// inclusive ancestor of (`kept`, their nids, in the order named) and the nodes themselves, as `nodes_value` answers them
// — which a page side that has only nids (an animation's target) finds them by, in place of a walk of the tree.
fn nodes_under(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(root) = nid_arg(scope, &args, 0) else { return };
    let named = crate::dom::f64_arg(args.get(1)).to_vec();
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let kept: Vec<NodeId> = named
        .iter()
        .filter_map(|&n| NodeId::from_i64(n as i64))
        .filter(|&id| arena.get(id).is_some() && arena.shadow_including_ancestor(root, id))
        .collect();
    let kept_nids: Vec<f64> = kept.iter().map(|id| id.to_f64()).collect();
    let nodes = nodes_value(scope, cid, &kept);
    let kept_nids = f64_array(scope, &kept_nids);
    let answer = v8::Array::new_with_elements(scope, &[kept_nids.into(), nodes]);
    rv.set(answer.into());
}

// What a shadow root was attached with (`attachShadow`'s init, as far as the engine reads it).
// A shadow root's init (DOM "attach a shadow root", HTML's declarative one): `NodeData::shadow_init`'s bits.
pub(crate) const SHADOW_DELEGATES_FOCUS: u8 = 1;
pub(crate) const SHADOW_MANUAL_SLOTS: u8 = 1 << 1;
pub(crate) const SHADOW_CLOSED: u8 = 1 << 2;
pub(crate) const SHADOW_CLONABLE: u8 = 1 << 3;
pub(crate) const SHADOW_SERIALIZABLE: u8 = 1 << 4;
// (…made by the parser from a `<template shadowrootmode>`, which an `attachShadow` of its mode then reuses)
pub(crate) const SHADOW_DECLARATIVE: u8 = 1 << 5;
// (…"available to element internals")
pub(crate) const SHADOW_INTERNALS: u8 = 1 << 6;

// An element's name as the DOM holds it, UTF-16 throughout (`NodeData::name_u16`).
#[derive(Clone, PartialEq)]
pub(crate) struct ExactName {
    pub(crate) local: Vec<u16>,
    pub(crate) ns: Vec<u16>,
    pub(crate) prefix: Option<Vec<u16>>,
}

// An attribute of the DOM's attribute list (`NodeData::attribute_list`): its namespace, prefix, local name and value.
pub(crate) struct Attribute {
    pub(crate) ns: Option<String>,
    pub(crate) prefix: Option<String>,
    pub(crate) local: String,
    pub(crate) value: Vec<u16>,
}

// Which generated box of its element a slot is (`NodeData::pseudo_boxes`, `generated_of`), and the pseudo-element each
// is: `::before`, `::after`, `::marker` — and those of a customizable `<select>`, an option's `::checkmark`, its
// `::picker-icon` and its `::picker(select)`, the box of its options (pickers.rs).
pub(crate) const BEFORE: usize = 0;
pub(crate) const AFTER: usize = 1;
pub(crate) const MARKER: usize = 2;
pub(crate) const CHECKMARK: usize = 3;
pub(crate) const PICKER_ICON: usize = 4;
pub(crate) const PICKER: usize = 5;
// …and `::first-letter`, whose box is made of the text of the element it is linked to (`RealmArena::first_letters`).
pub(crate) const FIRST_LETTER: usize = 6;
// …and an image in the `content` of a generated box, linked to that box (content_images.rs).
pub(crate) const IMAGE: usize = 7;
// …and a `<details>`'s `::details-content`, the box of all it holds but its summary (details.rs).
pub(crate) const DETAILS_CONTENT: usize = 8;
// …and the document element's `::view-transition`, the root of a view transition's tree (view_transitions.rs) — whose other
// boxes are what that one holds, and linked to no element as its own.
pub(crate) const VIEW_TRANSITION: usize = 9;
pub(crate) const IN_VIEW_TRANSITION: usize = 10;
pub(crate) const GENERATED_NAMES: [&str; 10] =
    ["before", "after", "marker", "checkmark", "picker-icon", "picker(select)", "first-letter", "image", "details-content", "view-transition"];
// Whether the box `which` is ELEMENT-BACKED (CSS Pseudo-Elements 4 §2.2): an element to the style engine and to the layout, its
// element's child in the flat tree, with nodes assigned to it as to a slot.
pub(crate) const fn is_element_backed(which: usize) -> bool {
    matches!(which, PICKER | DETAILS_CONTENT | VIEW_TRANSITION | IN_VIEW_TRANSITION)
}
// A `::first-letter`'s box as the walk made it: the block whose pseudo-element it is, the text node its characters are in and
// which of its data they are, and its style — what it inherits, from the element that holds the text, included.
pub(crate) struct LetterBox {
    pub(crate) block: NodeId,
    pub(crate) text: NodeId,
    pub(crate) range: std::ops::Range<u32>,
    pub(crate) style: style::servo_arc::Arc<style::properties::ComputedValues>,
}

// One arena node's data: what the native readers see. Attributes are the source of truth
// (ordered, as the DOM keeps them); for a non-element, `local_name` / `ns` / the attributes are empty.
pub(crate) struct NodeData {
    pub(crate) kind: NodeKind,
    // The character data of a Text / Comment node (empty for any other), as the DOM holds it: UTF-16 code units, a lone
    // surrogate included.
    pub(crate) data: Vec<u16>,
    // An element's local name (`localName`: a case-preserved SVG `foreignObject` stays so) and namespace (the empty
    // one for an element in no namespace), interned — what every matcher compares.
    pub(crate) local_name: LocalName,
    pub(crate) ns: Namespace,
    // An element's namespace prefix (`prefix`; None for none) — fixed at creation, but for the one a custom element
    // "create an element" constructs synchronously is given after its constructor returns (`setElementPrefix`).
    pub(crate) prefix: Option<Box<str>>,
    // …and, for the rare element whose local name, namespace or prefix carries a LONE SURROGATE (U+FFFD in the three
    // above), all three exactly — what a namespace lookup (`ns_units`, `prefix_units`) and `isEqualNode` compare.
    pub(crate) name_u16: Option<Box<ExactName>>,
    pub(crate) attributes: Vec<(String, String)>,
    // Lossless override for the rare attribute value that carries a LONE SURROGATE (unpaired U+D800..
    // U+DFFF) — valid in a JS DOMString (UTF-16) but not in Rust's UTF-8 `String`, where it degrades to
    // U+FFFD. The selector matcher reads `attributes` (the lossy UTF-8) — a lone surrogate can't appear in
    // a spec-parsed selector anyway (an escape resolves to U+FFFD), so matching is unaffected — but the
    // attrsView GETTER must return exactly what was written (getAttribute identity), so it
    // reads the original UTF-16 units from here when present. Empty for virtually every element; only the
    // value that actually lost data lands here, keyed by attribute name.
    pub(crate) attr_u16: Vec<(String, Vec<u16>)>,
    // The namespace and local name of each attribute that HAS a namespace, by its store key (its qualified name, numbered
    // where two share one: attributes.rs): (key, namespace URL, local name). Empty for virtually every element — every
    // other attribute is in no namespace, named by its key.
    pub(crate) attr_ns: Vec<(String, String, String)>,
    // …and, for the rare one whose namespace or local name carries a lone surrogate, both exactly: (key, namespace, local
    // name) as UTF-16.
    pub(crate) attr_ns_u16: Vec<(String, Vec<u16>, Vec<u16>)>,
    pub(crate) parent: Option<NodeId>,
    pub(crate) children: ChildList,
    // Where it is in `parent.children`: its index there plus the parent's `first_position` (`NodeData::index_in`,
    // `RealmArena::child_index`) — kept current on every link/unlink, so the selector engine's prev/next-sibling nav is
    // O(1) — without it `:nth-child` is O(n²) per query on a wide parent (a 500-sibling list measured 2.5x slower than
    // the JS matcher it replaced; O(1) flips it). It counts ALL entries (a stale edge included), so the sibling walks
    // step from it and skip any stale neighbour they land on. Positions order siblings as their indexes do.
    pub(crate) position: i64,
    // …and, for a parent, the position its first child has: a child taken from or put at the FRONT moves this rather
    // than every sibling's (a `while (el.firstChild) el.removeChild(el.firstChild)` over 20,000 children was quadratic).
    pub(crate) first_position: i64,
    // The box the last layout pass that laid this node out gave it (`geometry::store_layout`) — KEPT by a pass that lays
    // it out no longer, which `laid_at` tells apart. None until a pass lays it out.
    pub(crate) layout_box: Option<crate::layout::Box>,
    // …or, for an INLINE box, which no record lays out, the FRAGMENTS the lines broke it into, `[x, y, w, h]` each
    // (`geometry::store_layout`); None for any other node. A node has one or the other, as the last pass laid it out.
    pub(crate) layout_frags: Option<Box<[[f64; 4]]>>,
    // The layout pass (`RealmState::layout_pass`) that last laid it out: its box or fragments are the page's only while
    // this is the current one (`geometry::laid`).
    pub(crate) laid_at: u64,
    // …and, for an OUT-OF-FLOW box, the element whose box it was placed against (None: the viewport, or a box in flow).
    pub(crate) containing_block: Option<NodeId>,
    // …and the ANONYMOUS boxes the pass made of its content — a block's runs of lines beside its block-level children, a
    // flex or grid container's anonymous items, a table's anonymous cells — which no node is, `[x, y, w, h]` each: what the
    // scrollable overflow region of it reaches.
    pub(crate) anon_boxes: Option<Box<[[f64; 4]]>>,
    // Its SCROLL OFFSET, `[x, y]`: the scroll container's (the document scroller's on the root element), 0 on any other.
    pub(crate) scroll: [f64; 2],
    // An element's live STATE that no attribute carries (`state` bits, below): what a script or the user did to it.
    pub(crate) state: u32,
    // A script element's flags (HTML §4.12.1.1: "already started", parser-inserted, "force async" — script.rs `SCRIPT_*`).
    pub(crate) script_flags: u8,
    // The flags of an element's own steps that no attribute carries and the bindings set (element_flags.rs): a
    // select's, a form's, a style's, a script's.
    pub(crate) element_flags: u16,
    // An HTML or SVG `<style>`'s, an HTML `<link>`'s count of the sheets it has had (sheet_owners.rs).
    pub(crate) sheet_gen: u32,
    // A shadow root's host (None for every other node): the shadow-including ancestor chain `:focus` walks…
    pub(crate) host: Option<NodeId>,
    // …and a host's shadow root, the other way; and a shadow root's init (`SHADOW_*`): whether it delegates focus, assigns
    // its slots by hand (slots.rs), is closed, clonable, serializable, declarative, available to element internals —
    // and its `shadowrootadoptedstylesheets` as written, a declarative one's (getHTML gives it back).
    pub(crate) shadow_root: Option<NodeId>,
    pub(crate) shadow_init: u8,
    pub(crate) adopted_sheets_attr: Option<Box<[u16]>>,
    // …and a slot's nodes `assign()`ed to it, in that order — those in this arena.
    pub(crate) manual_assigned: Vec<NodeId>,
    // The node's handle on the C++ heap (node_handle.rs), whose tree edges the slot's are written into.
    pub(crate) link: crate::node_handle::Link,
    // The realm whose tree it is in (the one that made it, until it joins another's: `RealmArena::adopt`), and its index
    // in that realm's list of nodes (`RealmArena::realm_nodes`).
    pub(crate) realm: i32,
    pub(crate) realm_pos: u32,
    // A slot's assigned nodes, in tree order, and a slotted node's slot: the flat tree the style engine walks.
    pub(crate) assigned: Vec<NodeId>,
    pub(crate) assigned_slot: Option<NodeId>,
    // A CDATA section, of the text nodes — which XML serializes as one.
    pub(crate) cdata: bool,
    // A doctype's public and system identifiers (its name is its `data`) — which XML serializes.
    pub(crate) doctype_ids: Option<Box<(Vec<u16>, Vec<u16>)>>,
    // A `<template>`'s contents (the fragment `content` is), which no child list holds — what serializing it writes; and
    // a contents fragment's template, the other way.
    pub(crate) template_content: Option<NodeId>,
    pub(crate) template_host: Option<NodeId>,
    // The `is` value an element was made with (a customized built-in's) — serialized where it holds no `is` attribute.
    pub(crate) is_value: Option<Box<[u16]>>,
    // A form control's live value once dirty (a script's `.value`, typing), in UTF-16 code units; None while it is
    // its default — the `value` attribute, or a `<textarea>`'s text.
    pub(crate) value: Option<Box<[u16]>>,
    // An `<img>`'s natural size once its image has decoded, which the layout sizes it from; None while it has not —
    // no source, still loading, broken.
    pub(crate) natural_size: Option<NaturalSize>,
    // An element's generated-content boxes, `::before`, `::after` and `::marker` (`BEFORE`, `AFTER`, `MARKER`) — slots of
    // their own, made the first time one renders (`link_generated`), which no tree holds — for the walk to lay out as its
    // first and last children, and a list item's marker beside or before its content. (…and a customizable select's parts;
    // none allocated for an element with none of them: `pseudo_box`)
    pub(crate) pseudo_boxes: Option<Box<[Option<NodeId>; GENERATED_NAMES.len()]>>,
    // …and such a box's element and which of them it is: its parent in the flat tree, and whose style it has.
    pub(crate) generated_of: Option<(NodeId, u8)>,
    // Whether the style the engine gave an element has an image in place of its contents (`content_images::replaces`).
    pub(crate) shows_image: std::cell::Cell<bool>,
    // What the style engine keeps on a node (an element's id atom, parsed `style` attribute and computed style; a
    // parent's selector flags): made the first time the engine asks, so a realm with no style engine pays a pointer.
    pub(crate) style: std::cell::OnceCell<Box<crate::style::StyleSlot>>,
    // The declaration block a CSSOM write made of an element's `style` attribute, and the text it wrote there — what
    // the style engine computes the element's style from while the attribute still holds that text, rather than a
    // parse of it (cssom_decl.rs: the text rounds what the write said).
    pub(crate) written_style: Option<Box<crate::cssom_decl::WrittenStyle>>,
    // …and the text of each negative `width` and `height` the SVG DOM wrote there, a length of 0 while the attribute holds it
    // (`is_written_negative`).
    pub(crate) written_negative: Option<Box<[Option<String>; 2]>>,
    // What SVG's animation elements show of an element, over its attributes (smil.rs).
    pub(crate) shown: Option<Box<crate::smil::WithCopies<crate::smil::Shown>>>,
    // The layout epoch (`RealmArena::layout_epoch`) at which this node's FLAT SUBTREE — it, or anything the flat tree
    // puts under it — last changed in a way a layout walk reads: its data, children, attributes, state or style. A
    // subtree stamped no later than the epoch the last walk began at is built as that walk built it (`walk_reuse`).
    // Kept current up the flat tree by `stamp_change`.
    pub(crate) stamp: std::cell::Cell<u64>,
}

// The attributes `NodeData::written_negative` is of, in its order.
const SIZES: [&str; 2] = ["width", "height"];

// The element state bits (`NodeData::state`, native-query-shadow.js `STATE_*`): focus and hover (the realm's one
// focused / hovered element carries its bit, see `RealmArena::set_state`), checkedness (dirty, then its value — a
// clean one is the `checked` attribute), an option's selectedness, indeterminate, an open popover, a modal dialog, a
// filtered option, a form-associated custom element, a custom element that is custom (constructed or upgraded, not
// failed), and one created with an `is` value.
pub(crate) const STATE_FOCUSED: u32 = 1;
// What a realm's focus shows of its ring (`RealmState::focus_ring`).
pub(crate) const RING_SHOWN: u8 = 0;
pub(crate) const RING_POINTER: u8 = 1;
pub(crate) const RING_HIDDEN: u8 = 2;
pub(crate) const STATE_HOVERED: u32 = 1 << 1;
pub(crate) const STATE_CHECKED_DIRTY: u32 = 1 << 2;
pub(crate) const STATE_CHECKED: u32 = 1 << 3;
pub(crate) const STATE_SELECTED: u32 = 1 << 4;
pub(crate) const STATE_INDETERMINATE: u32 = 1 << 5;
pub(crate) const STATE_POPOVER_OPEN: u32 = 1 << 6;
pub(crate) const STATE_MODAL: u32 = 1 << 7;
// (…its fullscreen flag: fullscreen.rs)
pub(crate) const STATE_FULLSCREEN: u32 = 1 << 27;
// …and what puts an element in its document's TOP LAYER (CSS Position 4 §3): a modal dialog, a showing popover, an
// element made fullscreen — each rendered as the root's sibling, over everything (`RealmState::top_layer`).
pub(crate) const STATE_TOP_LAYER: u32 = STATE_POPOVER_OPEN | STATE_MODAL | STATE_FULLSCREEN;
// …and what was one and leaves it, in its place there as long as its `overlay` is `auto`: as it transitions (§3.2's
// "pending top layer removals"; `settle_top_layer`).
pub(crate) const STATE_LEAVING_TOP_LAYER: u32 = 1 << 29;
// …and a view transition's tree, by its root: rendered over that too, and in no list of it.
pub(crate) const STATE_VIEW_TRANSITION: u32 = 1 << 28;
pub(crate) const STATE_FILTERED: u32 = 1 << 8;
pub(crate) const STATE_FORM_ASSOCIATED: u32 = 1 << 9;
pub(crate) const STATE_CUSTOM: u32 = 1 << 10;
pub(crate) const STATE_IS_VALUE: u32 = 1 << 11;
// …what constraint validation reads that no attribute records: a value last changed by the user, the user having
// interacted with the control, and an `<input type=file>` holding files (a custom validity is `custom_validity`'s)…
pub(crate) const STATE_DIRTY_BY_USER: u32 = 1 << 12;
pub(crate) const STATE_USER_INTERACTED: u32 = 1 << 14;
pub(crate) const STATE_HAS_FILES: u32 = 1 << 15;
// …and a value-mode input's live value its own with its dirty value flag false: one a type change sanitized out of the
// value its attribute gave it, which the attribute's next change sets again (HTML §4.10.5.4) — where no live value at all
// is the clean value its attribute gives.
pub(crate) const STATE_CLEAN_VALUE: u32 = 1 << 26;
// …and an option's selectedness flags (HTML §4.10.10): dirty — set by script or the user, after which its `selected`
// attribute no longer drives it — and initialised from that attribute once.
pub(crate) const STATE_SELECTED_DIRTY: u32 = 1 << 16;
pub(crate) const STATE_SELECTED_INIT: u32 = 1 << 17;
// …and its custom element state (HTML §4.13), past "undefined" and "uncustomized" (which of those, its name says) once
// an upgrade begins or a constructor makes it (`STATE_UPGRADED`): "custom" with `STATE_CUSTOM`, "precustomized" with
// this as its upgrade's constructor runs, "failed" with neither — an upgrade that threw before its constructor ran, or
// a construction that failed (ce_reactions.rs `ceUpgrade`). One whose constructor threw stays "precustomized", as HTML
// has it. Its custom element reactions run once it is "custom" (custom_elements.rs `custom_elements_in`), whatever its
// registry resolves to after (adopted into an inert document).
pub(crate) const STATE_PRECUSTOMIZED: u32 = 1 << 13;
pub(crate) const STATE_UPGRADED: u32 = 1 << 18;
// …and, on a document, that it is an XML document — not an HTML one, whose HTML elements' names are ASCII-lowercased
// (DOM "HTML document").
pub(crate) const STATE_XML_DOCUMENT: u32 = 1 << 19;
// …and that its design mode is enabled (HTML §6.8.2 `designMode`): its document element an editing host.
pub(crate) const STATE_DESIGN_MODE: u32 = 1 << 20;
// …and, on a `<link>`, that it is a preload it obtained nothing of because its `media` or its `type` did not match, which a
// change of that obtains (link_resource.rs `link_plan`) — the engine's alone: no binding reads it (`linkSkipped` answers it).
pub(crate) const STATE_LINK_SKIPPED: u32 = 1 << 21;
// …and, on an `<object>`, that it shows its fallback content as its processing last ended (HTML's object processing
// model: "fallback"): its resource failed to load, or it has none to process (plugins.rs `shows`).
pub(crate) const STATE_OBJECT_FALLBACK: u32 = 1 << 22;
// …and, on a document, that it is its navigable's initial about:blank (HTML "is initial about:blank") — which the document
// open steps make it no more (document_lifecycle.rs `docOpen`); the bindings' too (native-query-shadow.js
// `STATE_INITIAL_ABOUT_BLANK`).
pub(crate) const STATE_INITIAL_ABOUT_BLANK: u32 = 1 << 23;
// …and, on a document, that its visibility state is "hidden" — the bindings' alone, which nothing here reads
// (native-query-shadow.js `STATE_HIDDEN`).
#[allow(dead_code)]
pub(crate) const STATE_HIDDEN: u32 = 1 << 24;
// The element the mouse pointer pressed, while a button is down (`:active`: pointer.rs, which alone writes it).
pub(crate) const STATE_ACTIVE: u32 = 1 << 25;
// …and those the focus and the pointer move from element to element, which nothing but a style reads of one.
const POINTER_STATES: u32 = STATE_FOCUSED | STATE_HOVERED | STATE_ACTIVE;

// The nodes DOM's tree accessors name (`relativeNode`): a node's parent, its parent where that is an element, its
// first and last child, its previous and next sibling, and the element ones of those — and the bindings' own upward
// steps: a node's parent or, for a shadow root, its host; its tree's root (a shadow root the root of its own); and its
// shadow-including root — a document's head and body (HTML §3.1.3) — and the trees a node owns beside its children: a
// host's shadow root, a template's contents, and the other way, a shadow root's host or a template contents' template;
// and a document's doctype.
pub(crate) const RELATIVE_PARENT: u32 = 0;
const RELATIVE_PARENT_ELEMENT: u32 = 1;
pub(crate) const RELATIVE_FIRST_CHILD: u32 = 2;
pub(crate) const RELATIVE_LAST_CHILD: u32 = 3;
pub(crate) const RELATIVE_PREVIOUS: u32 = 4;
pub(crate) const RELATIVE_NEXT: u32 = 5;
const RELATIVE_FIRST_ELEMENT: u32 = 6;
const RELATIVE_LAST_ELEMENT: u32 = 7;
const RELATIVE_PREVIOUS_ELEMENT: u32 = 8;
const RELATIVE_NEXT_ELEMENT: u32 = 9;
const RELATIVE_PARENT_OR_HOST: u32 = 10;
const RELATIVE_ROOT: u32 = 11;
const RELATIVE_SHADOW_INCLUDING_ROOT: u32 = 12;
const RELATIVE_HEAD: u32 = 13;
pub(crate) const RELATIVE_BODY: u32 = 14;
const RELATIVE_SHADOW_ROOT: u32 = 15;
pub(crate) const RELATIVE_HOST: u32 = 16;
const RELATIVE_TEMPLATE_CONTENT: u32 = 17;
pub(crate) const RELATIVE_DOCTYPE: u32 = 18;

impl NodeData {
    // A node of `kind` with its character data and nothing else — the element fields are filled by the caller.
    pub(crate) fn of_kind(kind: NodeKind, data: Vec<u16>) -> NodeData {
        NodeData {
            kind,
            data,
            local_name: LocalName::default(),
            ns: Namespace::default(),
            prefix: None,
            name_u16: None,
            attributes: Vec::new(),
            attr_u16: Vec::new(),
            attr_ns: Vec::new(),
            attr_ns_u16: Vec::new(),
            parent: None,
            children: ChildList::default(),
            position: 0,
            first_position: 0,
            layout_box: None,
            layout_frags: None,
            laid_at: 0,
            containing_block: None,
            anon_boxes: None,
            scroll: [0.0; 2],
            state: 0,
            script_flags: 0,
            element_flags: 0,
            sheet_gen: 0,
            host: None,
            shadow_root: None,
            shadow_init: 0,
            adopted_sheets_attr: None,
            manual_assigned: Vec::new(),
            link: crate::node_handle::Link::default(),
            assigned: Vec::new(),
            assigned_slot: None,
            cdata: false,
            doctype_ids: None,
            template_content: None,
            template_host: None,
            realm: 0,
            realm_pos: 0,
            is_value: None,
            value: None,
            natural_size: None,
            pseudo_boxes: None,
            generated_of: None,
            shows_image: std::cell::Cell::new(false),
            style: std::cell::OnceCell::new(),
            written_style: None,
            written_negative: None,
            shown: None,
            stamp: std::cell::Cell::new(0),
        }
    }
    // Its generated box `which` (`BEFORE`…).
    pub(crate) fn pseudo_box(&self, which: usize) -> Option<NodeId> {
        self.pseudo_boxes.as_ref().and_then(|boxes| boxes[which])
    }
    // …and all it has.
    pub(crate) fn generated_boxes(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.pseudo_boxes.iter().flat_map(|boxes| boxes.iter().flatten().copied())
    }
    // Whether it is the picker of a customizable select, which its options are in (pickers.rs).
    pub(crate) fn is_picker(&self) -> bool {
        self.generated_of.is_some_and(|(_, which)| usize::from(which) == PICKER)
    }
    // …a generated box that is as an element is: that, or a `<details>`'s content's.
    pub(crate) fn is_element_backed(&self) -> bool {
        self.generated_of.is_some_and(|(_, which)| is_element_backed(usize::from(which)))
    }
    // …or an element of the page's tree.
    pub(crate) fn is_page_element(&self) -> bool {
        self.kind == NodeKind::Element && self.generated_of.is_none()
    }
    // …and each such box it has.
    pub(crate) fn element_backed_boxes(&self) -> impl Iterator<Item = NodeId> + '_ {
        [PICKER, DETAILS_CONTENT, VIEW_TRANSITION].into_iter().filter_map(|which| self.pseudo_box(which))
    }
    // A shadow root's init bit `bit` (`SHADOW_*`).
    pub(crate) fn shadow_is(&self, bit: u8) -> bool {
        self.shadow_init & bit != 0
    }
    // An element in the HTML namespace.
    pub(crate) fn is_html(&self) -> bool {
        self.kind == NodeKind::Element && self.ns == ns!(html)
    }
    // …and one of those named `name` (a lowercase local name).
    pub(crate) fn is_html_named(&self, name: &str) -> bool {
        self.is_html() && &*self.local_name == name
    }
    // …one whose content is always a child navigable's: an `<iframe>`, a `<frame>`.
    pub(crate) fn is_frame(&self) -> bool {
        self.is_html() && matches!(&*self.local_name, "iframe" | "frame")
    }
    // …and one whose resource says whether it is (plugins.rs): an `<object>`, an `<embed>`.
    pub(crate) fn is_plugin(&self) -> bool {
        self.is_html() && matches!(&*self.local_name, "object" | "embed")
    }
    // …and an `<embed>` that names neither a resource nor a type of one: HTML's "potentially active" wants one of them. No UA
    // renders it, whatever the page declares: Chrome gives it no box at all while its computed `display` stays `inline`.
    pub(crate) fn embeds_nothing(&self) -> bool {
        self.is_html_named("embed") && self.plain_attr("src").is_none() && self.plain_attr("type").is_none()
    }
    // Whether its own `contenteditable` says it is an editing host or says nothing (HTML §6.8.1): an HTML element's, in
    // the true or plaintext-only state, Some(true); in the false state Some(false); missing, invalid or another
    // namespace's, None — its parent's then.
    pub(crate) fn contenteditable_state(&self) -> Option<bool> {
        let v = self.plain_attr("contenteditable").filter(|_| self.is_html())?;
        if v.is_empty() || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("plaintext-only") {
            Some(true)
        } else {
            v.eq_ignore_ascii_case("false").then_some(false)
        }
    }
    // A hyperlink: an HTML `<a>` / `<area>` with an `href` in no namespace (a `<link>` is none), or an SVG `<a>` with that
    // or an XLink `href` (SVG 1.1's `xlink:href`, or one set unprefixed by `setAttributeNS`) — what `:link` matches and
    // a click follows.
    pub(crate) fn is_hyperlink(&self) -> bool {
        match &*self.local_name {
            "a" | "area" if self.is_html() => self.plain_attr("href").is_some(),
            "a" if self.ns == ns!(svg) => self.shown_href().is_some(),
            _ => false,
        }
    }
    // …and the URL it is followed to, as it is written: its `href`, an SVG `<a>`'s XLink one where it has none.
    pub(crate) fn hyperlink_href(&self) -> Option<&str> {
        if self.ns == ns!(svg) { self.shown_href() } else { self.plain_attr("href") }
    }
    // Its style slot, made on first use.
    #[inline]
    pub(crate) fn style_slot(&self) -> &crate::style::StyleSlot {
        self.style.get_or_init(|| Box::new(crate::style::StyleSlot::of(self)))
    }
    // What its animation elements show of it, or of the copy of it being taken. (Asked of every element the matcher comes to:
    // one that nothing animates answers by the field alone.)
    #[inline]
    pub(crate) fn shown(&self) -> Option<&crate::smil::Shown> {
        self.shown.as_ref().map(|shown| shown.here())
    }
    // …the value they give the attribute `local` of it.
    #[inline]
    pub(crate) fn given_attr(&self, local: &str) -> Option<&str> {
        self.shown().and_then(|shown| shown.attribute(local))
    }
    // …the one it shows: that, or its own.
    pub(crate) fn shown_attr(&self, local: &str) -> Option<&str> {
        self.given_attr(local).or_else(|| self.plain_attr(local))
    }
    // …each it has or is given, by its key.
    pub(crate) fn shown_attributes(&self) -> impl Iterator<Item = (&str, &str)> {
        let given = self.shown().into_iter().flat_map(|shown| &shown.attributes).filter(|(name, _)| self.get_attr(name).is_none());
        let own = self.attributes.iter().map(|(key, value)| {
            let given = self.given_attr(key).filter(|_| self.attr_ns.iter().all(|(k, _, _)| k != key));
            (key.as_str(), given.unwrap_or(value))
        });
        own.chain(given.map(|(name, value)| (name.as_str(), value.as_str())))
    }
    // …SVG 2's URL reference attribute (`svg_href`): each of the two by what it shows.
    pub(crate) fn shown_href(&self) -> Option<&str> {
        self.shown_attr("href").or_else(|| self.given_attr("xlink:href")).or_else(|| self.ns_attr(XLINK_NS, "href"))
    }
    // SVG 2's URL reference attribute, of an SVG element that has one: its `href`, even an empty one, else its XLink
    // `href`.
    pub(crate) fn svg_href(&self) -> Option<&str> {
        self.plain_attr("href").or_else(|| self.ns_attr(XLINK_NS, "href"))
    }
    // The tag HTML's rendering rules know an element by: its local name in the HTML namespace, `svg` for an SVG root (a
    // replaced element to the HTML around it), and none — "" — for every other element, which CSS lays out by its style
    // alone (an element of an unknown namespace is no `<img>` and no `<br>`, whatever its local name) — a customizable
    // `<select>` too, whose rules are all in the style sheet (pickers.rs). One its `content` makes an image is that, whatever
    // else it is (content_images.rs).
    pub(crate) fn rendering_tag(&self) -> &str {
        let svg_root = self.ns == ns!(svg) && &*self.local_name == "svg";
        if self.pseudo_boxes.as_ref().is_some_and(|boxes| boxes[PICKER].is_some()) {
            return "";
        }
        if self.shows_image.get() {
            return crate::content_images::TAG;
        }
        if self.kind == NodeKind::Element && (self.ns == ns!(html) || svg_root) { &self.local_name } else { "" }
    }
    // The attribute list as the DOM sees it, in its order: each one's namespace, prefix (from its qualified name), local
    // name and value.
    pub(crate) fn attribute_list(&self) -> Vec<Attribute> {
        self.attributes
            .iter()
            .map(|(key, value)| {
                let value = match self.attr_u16.iter().find(|(k, _)| k == key) {
                    Some((_, units)) => units.clone(),
                    None => value.encode_utf16().collect(),
                };
                match self.attr_ns.iter().find(|(k, _, _)| k == key) {
                    Some((_, url, local)) => {
                        // (…a store key is the qualified name, a NUL and a counter after it where two would share it)
                        let qn = key.split('\0').next().unwrap_or(key);
                        let prefix = qn.split_once(':').filter(|(_, l)| l == local).map(|(p, _)| p.to_string());
                        Attribute { ns: (!url.is_empty()).then(|| url.clone()), prefix, local: local.clone(), value }
                    }
                    None => Attribute { ns: None, prefix: None, local: key.clone(), value },
                }
            })
            .collect()
    }
    // Its index in `parent`'s children, where that is its parent — None for a position that drifted out of the list.
    pub(crate) fn index_in(&self, parent: &NodeData) -> Option<usize> {
        usize::try_from(self.position - parent.first_position).ok().filter(|&i| i < parent.children.len())
    }
    // The DOM `nodeType` (an arena node with no kind of its own — no element, character data, document or fragment —
    // is a doctype where it carries one's identifiers, else an Attr's slot).
    pub(crate) fn node_type(&self) -> u32 {
        match self.kind {
            NodeKind::Element => ELEMENT_NODE,
            NodeKind::Text if self.cdata => CDATA_SECTION_NODE,
            NodeKind::Text => TEXT_NODE,
            NodeKind::ProcessingInstruction => PROCESSING_INSTRUCTION_NODE,
            NodeKind::Comment => COMMENT_NODE,
            NodeKind::Document => DOCUMENT_NODE,
            NodeKind::Fragment => DOCUMENT_FRAGMENT_NODE,
            NodeKind::Other if self.doctype_ids.is_some() => DOCUMENT_TYPE_NODE,
            NodeKind::Other => ATTRIBUTE_NODE,
        }
    }
    pub(crate) fn get_attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    // Whether the attribute under `key` holds `value` already — its lossy UTF-8 and, where that lost a lone surrogate,
    // its exact units — or (None) is absent: a write of it changes nothing a style reads.
    fn holds_attr(&self, key: &str, value: Option<(&str, Option<&[u16]>)>) -> bool {
        match value {
            Some((lossy, exact)) => self.get_attr(key) == Some(lossy) && self.get_attr_u16(key) == exact,
            None => self.get_attr(key).is_none(),
        }
    }

    // Set the lossy-UTF-8 value the matcher reads, plus (only when the write lost a lone surrogate) the
    // lossless UTF-16 units the getter needs (attrs_get / setAttr). A clean value clears any stale override.
    fn set_attr_full(&mut self, name: &str, value: String, u16: Option<Vec<u16>>) {
        match self.attributes.iter_mut().find(|(k, _)| k == name) {
            Some(slot) => slot.1 = value,
            None => self.attributes.push((name.to_string(), value)),
        }
        self.attr_changed(Some(name));
        match u16 {
            Some(u) => match self.attr_u16.iter_mut().find(|(k, _)| k == name) {
                Some(slot) => slot.1 = u,
                None => self.attr_u16.push((name.to_string(), u)),
            },
            None => {
                if !self.attr_u16.is_empty() {
                    self.attr_u16.retain(|(k, _)| k != name);
                }
            }
        }
    }

    // …of an element the engine makes: an attribute in no namespace, none of whose write's steps run.
    pub(crate) fn set_attribute(&mut self, name: &str, value: &str) {
        self.set_attr_full(name, value.to_owned(), None);
    }

    // An element's namespace, exactly (the empty one for none).
    pub(crate) fn ns_units(&self) -> Cow<'_, [u16]> {
        match &self.name_u16 {
            Some(exact) => Cow::Borrowed(&exact.ns),
            None => Cow::Owned(self.ns.encode_utf16().collect()),
        }
    }
    // Whether an element's namespace is `units`, exactly.
    pub(crate) fn ns_is(&self, units: &[u16]) -> bool {
        match &self.name_u16 {
            Some(exact) => exact.ns == units,
            None => self.ns.encode_utf16().eq(units.iter().copied()),
        }
    }
    // …and its prefix (None for none).
    pub(crate) fn prefix_is(&self, units: Option<&[u16]>) -> bool {
        match (&self.name_u16, units) {
            (Some(exact), _) => exact.prefix.as_deref() == units,
            (None, Some(units)) => self.prefix.as_deref().is_some_and(|p| p.encode_utf16().eq(units.iter().copied())),
            (None, None) => self.prefix.is_none(),
        }
    }
    // …and its prefix, exactly.
    pub(crate) fn prefix_units(&self) -> Option<Cow<'_, [u16]>> {
        match &self.name_u16 {
            Some(exact) => exact.prefix.as_deref().map(Cow::Borrowed),
            None => self.prefix.as_deref().map(|p| Cow::Owned(p.encode_utf16().collect())),
        }
    }
    // Whether two elements have one name — local name, namespace and prefix — exactly.
    pub(crate) fn same_name(&self, other: &NodeData) -> bool {
        match (&self.name_u16, &other.name_u16) {
            (None, None) => self.local_name == other.local_name && self.ns == other.ns && self.prefix == other.prefix,
            (Some(x), Some(y)) => x == y,
            _ => false,
        }
    }
    // The attributes that are in a namespace, in attribute-list order: each one's key, namespace and local name, exactly.
    pub(crate) fn namespaced_attributes(&self) -> impl Iterator<Item = (&str, Cow<'_, [u16]>, Cow<'_, [u16]>)> {
        let records = if self.attr_ns.is_empty() { &[][..] } else { &self.attributes[..] };
        records.iter().filter_map(|(key, _)| {
            let (_, ns, local) = self.attr_ns.iter().find(|(k, _, _)| k == key)?;
            Some(match self.attr_ns_u16.iter().find(|(k, _, _)| k == key) {
                Some((_, ns, local)) => (key.as_str(), Cow::Borrowed(&ns[..]), Cow::Borrowed(&local[..])),
                None => (key.as_str(), Cow::Owned(ns.encode_utf16().collect()), Cow::Owned(local.encode_utf16().collect())),
            })
        })
    }
    // The value of the attribute stored under `key`, exactly.
    pub(crate) fn attr_units(&self, key: &str) -> Option<Cow<'_, [u16]>> {
        match self.get_attr_u16(key) {
            Some(units) => Some(Cow::Borrowed(units)),
            None => self.get_attr(key).map(|v| Cow::Owned(v.encode_utf16().collect())),
        }
    }
    // The namespace record of the attribute under `key`: `ns` its namespace and local name, or (None) none — in no
    // namespace, named by its key. (…exactly, beside, where either lost a lone surrogate)
    fn set_attr_record(&mut self, key: &str, ns: Option<(&[u16], &[u16])>) {
        self.retain_attr_ns(|k| k != key);
        if let Some((url, local)) = ns {
            let (lossy_url, lossy_local) = (String::from_utf16_lossy(url), String::from_utf16_lossy(local));
            if !lossy_url.encode_utf16().eq(url.iter().copied()) || !lossy_local.encode_utf16().eq(local.iter().copied()) {
                self.attr_ns_u16.push((key.to_owned(), url.to_vec(), local.to_vec()));
            }
            self.attr_ns.push((key.to_owned(), lossy_url, lossy_local));
        }
        self.attr_changed(None);
    }
    // Keep the namespace records of the attributes `keep` names.
    fn retain_attr_ns(&mut self, keep: impl Fn(&str) -> bool) {
        self.attr_ns.retain(|(k, _, _)| keep(k));
        self.attr_ns_u16.retain(|(k, _, _)| keep(k));
    }

    // The value of the attribute `local` in NO namespace — what an HTML reflection or an unprefixed selector names.
    pub(crate) fn plain_attr(&self, local: &str) -> Option<&str> {
        if self.attr_ns.iter().any(|(k, _, _)| k == local) {
            return None;
        }
        self.get_attr(local)
    }
    // The (namespace, local name) of the attribute stored under `key`: the namespace record where it has one, else no
    // namespace and the key itself — less the `\0`-numbered suffix a key two same-named attributes share is minted with.
    pub(crate) fn attribute_name<'a>(&'a self, key: &'a str) -> (&'a str, &'a str) {
        match self.attr_ns.iter().find(|(k, _, _)| k == key) {
            Some((_, ns, local)) => (ns, local),
            None => ("", key.split('\0').next().unwrap_or(key)),
        }
    }
    // The value of the attribute (`ns`, `local`).
    pub(crate) fn ns_attr(&self, ns: &str, local: &str) -> Option<&str> {
        let (key, _, _) = self.attr_ns.iter().find(|(_, n, l)| n == ns && l == local)?;
        self.get_attr(key)
    }
    // Drop the attribute stored under `name`, with what rides beside it.
    fn remove_attr(&mut self, name: &str) {
        self.attributes.retain(|(k, _)| k != name);
        self.clear_attr_u16(name);
        if !self.attr_ns.is_empty() {
            self.retain_attr_ns(|k| k != name);
        }
        if name == "textLength" {
            self.element_flags |= crate::element_flags::TEXT_LENGTH_TAKEN;
        }
        self.attr_changed(Some(name));
    }

    // The declarations of the element's `style` attribute as text: none of one a CSP list blocked.
    pub(crate) fn style_declarations(&self) -> Option<&str> {
        self.plain_attr("style").filter(|_| self.element_flags & crate::element_flags::STYLE_ATTRIBUTE_BLOCKED == 0)
    }

    // The attribute `name` changed (None: any may have) — what the style engine keeps of the attributes follows, and
    // the block a CSSOM write made of the `style` attribute stops being the attribute's once it holds any other text.
    // (…and a CSP list's verdict on the attribute it held: csp.rs `csp_style_attribute_set`)
    fn attr_changed(&mut self, name: Option<&str>) {
        if name.is_none_or(|n| n == "style") {
            self.element_flags &= !crate::element_flags::STYLE_ATTRIBUTE_BLOCKED;
            if self.written_style.as_ref().is_some_and(|w| self.plain_attr("style") != Some(w.text())) {
                self.written_style = None;
            }
        }
        if let Some(mut written) = self.written_negative.take() {
            for (name, text) in SIZES.into_iter().zip(written.iter_mut()) {
                text.take_if(|text| self.plain_attr(name) != Some(text.as_str()));
            }
            self.written_negative = written.iter().any(Option::is_some).then_some(written);
        }
        if self.style.get().is_none() {
            return;
        }
        let id = name.is_none_or(|n| n == "id").then(|| self.plain_attr("id").map(Atom::from)).flatten();
        if let Some(slot) = self.style.get_mut() {
            slot.attr_changed(name, id);
        }
    }

    // The SVG DOM is about to write `text`, a negative length, as the `width` or `height` `name`: in an attribute it is an
    // error, and ignored (SVG 2 §7.2), where Chrome and Firefox have one a script set so be 0.
    pub(crate) fn write_negative(&mut self, name: &str, text: String) {
        if let Some(at) = SIZES.iter().position(|&size| size == name) {
            self.written_negative.get_or_insert_default()[at] = Some(text);
        }
    }
    pub(crate) fn is_written_negative(&self, name: &str) -> bool {
        let Some(written) = &self.written_negative else { return false };
        SIZES.iter().zip(written.iter()).any(|(&size, text)| size == name && text.is_some() && text.as_deref() == self.plain_attr(name))
    }

    fn clear_attr_u16(&mut self, name: &str) {
        if !self.attr_u16.is_empty() {
            self.attr_u16.retain(|(k, _)| k != name);
        }
    }

    pub(crate) fn get_attr_u16(&self, name: &str) -> Option<&[u16]> {
        if self.attr_u16.is_empty() {
            return None;
        }
        self.attr_u16.iter().find(|(k, _)| k == name).map(|(_, u)| u.as_slice())
    }
    // Whether the attribute `local` in no namespace has the value `other`'s attribute `other_local` has — both present,
    // compared exactly, as UTF-16 (a lone surrogate is not U+FFFD): an id against a `for` or a `form`.
    pub(crate) fn same_attr(&self, local: &str, other: &NodeData, other_local: &str) -> bool {
        let (Some(a), Some(b)) = (self.plain_attr(local), other.plain_attr(other_local)) else { return false };
        if self.attr_u16.is_empty() && other.attr_u16.is_empty() {
            return a == b;
        }
        self.plain_attr_units(local) == other.plain_attr_units(other_local)
    }
    // The attribute stored under `key`'s value as its text (`Text`): the lossless UTF-16 override where it carried a lone
    // surrogate, else its UTF-8.
    pub(crate) fn attr_text(&self, key: &str) -> Option<Text> {
        match self.get_attr_u16(key) {
            Some(u) => Some(Text::Units(u.to_vec())),
            None => self.get_attr(key).map(|v| Text::Utf8(v.to_owned())),
        }
    }
    // …the one in no namespace named `local`'s.
    pub(crate) fn plain_attr_text(&self, local: &str) -> Option<Text> {
        self.plain_attr(local).and_then(|_| self.attr_text(local))
    }
    // …as the page wrote it: UTF-16, a lone surrogate included.
    pub(crate) fn plain_attr_units(&self, local: &str) -> Option<Vec<u16>> {
        self.plain_attr_text(local).map(Text::into_units)
    }
    // Whether the attribute `local` in no namespace is `units`, exactly (as UTF-16) — compared where the arena holds it,
    // no copy made.
    pub(crate) fn plain_attr_is(&self, local: &str, units: &[u16]) -> bool {
        match (self.plain_attr(local), self.get_attr_u16(local)) {
            (None, _) => false,
            (Some(_), Some(own)) => own == units,
            (Some(value), None) => value.encode_utf16().eq(units.iter().copied()),
        }
    }
}

// Is `key` the store key of an attribute named `local` when it has no namespace record — `local` itself, or `local`
// with the `\0`-numbered suffix a shared name is minted with? (`NodeData::attribute_name` without the record lookup.)
pub(crate) fn store_key_names(key: &str, local: &str) -> bool {
    key.starts_with(local) && (key.len() == local.len() || key.as_bytes()[local.len()] == 0)
}

// Does this UTF-16 unit sequence contain an unpaired surrogate (a high with no following low, or a lone
// low)? Only such a value needs the lossless override — a well-formed value round-trips through UTF-8.
fn has_lone_surrogate(u: &[u16]) -> bool {
    let mut i = 0;
    while i < u.len() {
        let c = u[i];
        if (0xD800..=0xDBFF).contains(&c) {
            if i + 1 < u.len() && (0xDC00..=0xDFFF).contains(&u[i + 1]) {
                i += 2;
                continue;
            }
            return true; // lone high surrogate
        }
        if (0xDC00..=0xDFFF).contains(&c) {
            return true; // lone low surrogate
        }
        i += 1;
    }
    false
}

// Read a V8 value as (lossy UTF-8, optional lossless UTF-16). The UTF-8 is what the matcher stores; the
// UTF-16 is filled ONLY when the value degraded — detected cheaply, since a lost surrogate shows up as a
// U+FFFD in the lossy string (so a value with no U+FFFD skips the second read entirely).
fn read_v8_value(scope: &mut v8::PinScope<'_, '_>, val: v8::Local<'_, v8::Value>) -> (String, Option<Vec<u16>>) {
    let utf8 = val.to_rust_string_lossy(scope);
    if !utf8.contains('\u{FFFD}') {
        return (utf8, None);
    }
    let Some(vs) = val.to_string(scope) else {
        return (utf8, None);
    };
    let mut u = vec![0u16; vs.length()];
    vs.write_v2(scope, 0, &mut u, v8::WriteFlags::empty());
    if has_lone_surrogate(&u) {
        (utf8, Some(u))
    } else {
        (utf8, None) // the U+FFFD was a genuine replacement char in the source, not a lost surrogate
    }
}

// One slot of the arena: the current generation, and the node (None = free). A NodeId referring to a
// slot is live only while `gen` still equals the id's gen — freeing bumps `gen`, so the id (and any
// tree edge holding it) reads as absent afterwards.
#[derive(Default)]
struct Slot {
    generation: u32,
    data: Option<NodeData>,
}

// The realm that made node `id`, where it is not freed.
fn live_node_realm(slots: &[Slot], id: NodeId) -> Option<i32> {
    slots.get(id.idx as usize).filter(|s| s.generation == id.generation).and_then(|s| s.data.as_ref()).map(|n| n.realm)
}

// A word the bindings read with no call: one u32 in a buffer every realm's `__dom` views under a name (`view_word`), which
// the engine sets — a count it moves (`bump`), what a memo of the bindings keys on, or flags it says something by (`set`).
#[derive(Default)]
pub(crate) struct SharedWord {
    value: u32,
    buffer: Option<v8::SharedRef<v8::BackingStore>>,
}

impl SharedWord {
    pub(crate) fn set(&mut self, value: u32) {
        self.value = value;
        if let Some(buffer) = &self.buffer {
            for (cell, byte) in buffer.iter().zip(value.to_ne_bytes()) {
                cell.set(byte);
            }
        }
    }
    pub(crate) fn bump(&mut self) {
        self.set(self.value.wrapping_add(1));
    }
    // …as it stands, a binding's write to its view included.
    pub(crate) fn get(&self) -> u32 {
        match &self.buffer {
            Some(buffer) => u32::from_ne_bytes(std::array::from_fn(|i| buffer[i].get())),
            None => self.value,
        }
    }
    // …the buffer it is held in, which a realm's `__dom` views (`view_word`).
    pub(crate) fn store(&mut self) -> v8::SharedRef<v8::BackingStore> {
        let value = self.value;
        self.buffer.get_or_insert_with(|| v8::ArrayBuffer::new_backing_store_from_vec(value.to_ne_bytes().to_vec()).make_shared()).clone()
    }
}

// The generations a realm's bindings key their memos on (mutation-observer.js, cascade.js), by index (`GEN_*`): u32s in
// a buffer the realm's `__dom` views (`generations`), which the bindings move and the engine moves with them — read
// from the buffer each time, as either may have written it last.
#[derive(Default)]
pub(crate) struct Generations {
    buffer: Option<v8::SharedRef<v8::BackingStore>>,
}
// …the sequence of the last change a layout has to see; how many subtree-wide layout marks there were (a diagnostic);
// the settle generation (every observable change); the tree's (that and every parser change); the nodes' (that but a
// text's data); the style state's (a state no other moves); the rule set's (the cascade made of other sheets — the
// bindings' `currentCascadeVersion`, generations.js); the scroll's (a scroll offset moved, or a scroll into view asked for, which
// moves every rendered box and no other generation). And beside them a word of flags rather than a count: the
// observations the realm owes at its next rendering update (observations.rs), which keep its event loop
// stepping (timers.rs `realmPending`); and the marks of what its style engine was handed (sheet_feed.rs `fresh`) —
// whether its document's cascade is stale (1 until it is first handed one), the rule-set generation its document's
// sheets were handed at, and the rule-set and tree generations its shadow roots' were — which the bindings compare with
// no call before they ask the engine anything (cascade.js `feedStyleEngineSheets`). And last the media's: moved where
// what a media query asks of the realm's screen did — its viewport's size, the session's pointer — which no other
// generation sees until the cascade is fed again, and a `matchMedia` list never. And then a word of flags again: the kinds
// of observers the realm has (observations.rs), which a change asks the observations of only where it has some. And last
// whether a style of the realm may ask a container its size, which a read of it is settled for first (container_queries.rs),
// and whether a policy of the isolate's requires Trusted Types, which each injection sink asks of then (trusted_types.rs).
pub(crate) const GEN_DIRTY: usize = 0;
pub(crate) const GEN_SUBTREE_MARKS: usize = 1;
pub(crate) const GEN_SETTLE: usize = 2;
pub(crate) const GEN_TREE: usize = 3;
pub(crate) const GEN_NODES: usize = 4;
pub(crate) const GEN_STYLE_STATE: usize = 5;
pub(crate) const GEN_CASCADE: usize = 6;
pub(crate) const GEN_SCROLL: usize = 7;
pub(crate) const GEN_OBSERVATIONS: usize = 8;
pub(crate) const GEN_STYLE_STALE: usize = 9;
pub(crate) const GEN_STYLE_FED: usize = 10;
pub(crate) const GEN_SHADOWS_FED: usize = 11;
pub(crate) const GEN_SHADOWS_TREE: usize = 12;
pub(crate) const GEN_MEDIA: usize = 13;
pub(crate) const GEN_OBSERVERS: usize = 14;
pub(crate) const GEN_CONTAINERS: usize = 15;
pub(crate) const GEN_TRUSTED_TYPES: usize = 16;
const GENERATIONS: usize = 17;

impl Generations {
    pub(crate) fn get(&self, which: usize) -> u32 {
        let Some(buffer) = &self.buffer else { return 0 };
        let mut bytes = [0u8; 4];
        for (byte, cell) in bytes.iter_mut().zip(&buffer[which * 4..which * 4 + 4]) {
            *byte = cell.get();
        }
        u32::from_ne_bytes(bytes)
    }
    pub(crate) fn bump(&self, which: usize) {
        self.bump_by(which, 1);
    }
    pub(crate) fn set(&self, which: usize, value: u32) {
        let Some(buffer) = &self.buffer else { return };
        for (cell, byte) in buffer[which * 4..which * 4 + 4].iter().zip(value.to_ne_bytes()) {
            cell.set(byte);
        }
    }
    pub(crate) fn bump_by(&self, which: usize, by: u32) {
        let Some(buffer) = &self.buffer else { return };
        let cells = &buffer[which * 4..which * 4 + 4];
        let mut bytes = [0u8; 4];
        for (byte, cell) in bytes.iter_mut().zip(cells) {
            *byte = cell.get();
        }
        for (cell, byte) in cells.iter().zip(u32::from_ne_bytes(bytes).wrapping_add(by).to_ne_bytes()) {
            cell.set(byte);
        }
    }
    // The style text `css` is the realm's: whether it may ask a container its size (container_queries.rs `asks`).
    pub(crate) fn note_style(&self, css: &str) {
        if self.get(GEN_CONTAINERS) == 0 && crate::container_queries::asks(css) {
            self.set(GEN_CONTAINERS, 1);
        }
    }
    // …the buffer, made as the realm's bindings first view it: every generation 0, its cascade stale.
    fn store(&mut self, trusted_types: bool) -> v8::SharedRef<v8::BackingStore> {
        self.buffer
            .get_or_insert_with(|| {
                let mut words = [0u32; GENERATIONS];
                words[GEN_STYLE_STALE] = 1;
                words[GEN_TRUSTED_TYPES] = trusted_types.into();
                let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
                v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared()
            })
            .clone()
    }
}

// …a realm's `__dom.<name>`: a Uint32Array of one over a word's buffer.
pub(crate) fn view_word(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, name: &str, store: v8::SharedRef<v8::BackingStore>) {
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    if let (Some(view), Some(key)) = (v8::Uint32Array::new(scope, buffer, 0, 1), v8::String::new(scope, name)) {
        ns.set(scope, key.into(), view.into());
    }
}

// The forms the HTML parser's form element pointer gave controls (`RealmArena::parser_form_owners`), and each one's
// controls.
#[derive(Default)]
struct ParserFormOwners {
    forms: rustc_hash::FxHashMap<NodeId, NodeId>,
    controls: rustc_hash::FxHashMap<NodeId, rustc_hash::FxHashSet<NodeId>>,
}

impl ParserFormOwners {
    fn is_empty(&self) -> bool {
        self.forms.is_empty()
    }
    fn get(&self, control: NodeId) -> Option<NodeId> {
        self.forms.get(&control).copied()
    }
    fn of(&self, form: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.controls.get(&form).into_iter().flatten().copied()
    }
    // …each answering the form `control` had.
    fn insert(&mut self, control: NodeId, form: NodeId) -> Option<NodeId> {
        let had = self.remove(control);
        self.forms.insert(control, form);
        self.controls.entry(form).or_default().insert(control);
        had
    }
    fn remove(&mut self, control: NodeId) -> Option<NodeId> {
        let form = self.forms.remove(&control)?;
        if let Some(controls) = self.controls.get_mut(&form) {
            controls.remove(&control);
            if controls.is_empty() {
                self.controls.remove(&form);
            }
        }
        Some(form)
    }
    fn retain(&mut self, live: impl Fn(&NodeId) -> bool) {
        self.forms.retain(|control, _| live(control));
        self.controls.retain(|_, controls| {
            controls.retain(|control| live(control));
            !controls.is_empty()
        });
    }
}

// The isolate's node arena: every realm's nodes, in one slot space, so a node keeps its id whichever realm's tree it is
// in. The selector matcher reads it through NodeRef with direct slot indexing (no per-node-access map lookup).
// Element-tree navigation lives here: every navigation and deref goes through `get` (gen-checked), so a stale edge
// self-elides.
//
// What is a realm's own — its document's focus, sheets, layout, geometry — is its `RealmState`: the arena holds the one
// of the realm an op works in (`enter`), which its fields are read through (`Deref`), and keeps the others aside.
#[derive(Default)]
pub(crate) struct RealmArena {
    slots: Vec<Slot>,
    // What the nodes made and freed since V8 was last told of it weigh (`NODE_WEIGHT` each), which `dom` tells it as
    // external memory — a tree of nodes no object holds yet is otherwise a tree V8's heap does not see (an engine
    // build's), and its collections come too late for the memory it holds.
    pub(crate) external: i64,
    // Indices whose slot is free, LIFO. `importNode` pops one before growing `slots`, so a page's
    // live-node high-water mark bounds `slots.len()` even as nodes churn.
    free: Vec<u32>,
    // …those an unusually big page left given back once the pages after it have no use for them (`shed_slots`): the most
    // nodes there were as a realm's went, and how many documents of the main realm have, since that was last asked; and
    // the generation a slot made anew begins at, that of no node a slot given back held.
    most_nodes: usize,
    pages_gone: u32,
    first_generation: u32,
    // The realm whose state is `state`; the others' states; and the realms `dropRealm` freed, whose state an op a script
    // of one still runs gets afresh and leaves behind (context ids are never reused, so each would stay an entry).
    pub(crate) cur: i32,
    state: RealmState,
    parked: rustc_hash::FxHashMap<i32, RealmState>,
    dropped: rustc_hash::FxHashSet<i32>,
    // Each realm's nodes, by slot index: what a realm's style engine walks (`element_ids`) and a new context or
    // `dropRealm` frees, in the realm's size rather than the isolate's.
    realm_nodes: rustc_hash::FxHashMap<i32, Vec<u32>>,
    // Whether any shadow root has a host — `:focus` walks out of shadow trees only then.
    pub(crate) has_shadow_hosts: bool,
    // Whether the options selected now are by the user's gesture (list_box.rs `picked_by_user`).
    pub(crate) user_picks: bool,
    // The form the HTML parser's form element pointer gave a control or an `<img>` it made, no ancestor of it perhaps
    // (`<table><form>…<input>`), until a script parts them or writes its `form` attribute (HTML's parser inserted flag).
    parser_form_owners: ParserFormOwners,
    // A custom element's custom states (`ElementInternals.states`, `:state()`), for the few elements that have any.
    custom_states: rustc_hash::FxHashMap<NodeId, Vec<String>>,
    // What a file input shows of the files chosen for it (paint/widgets.rs), for those that have any.
    pub(crate) chosen_files: rustc_hash::FxHashMap<NodeId, String>,
    // The styles a layout walk laid lazy pseudo-elements out in — a control's placeholder, its file button, a disclosure's
    // contents — by element (style.rs `stamp_walked_lazily`).
    pub(crate) walked_lazily: std::cell::RefCell<crate::style::LazyStyles>,
    // The style of each `::checkmark` and `::picker-icon` there is, by the option or the select it is of and which of them it
    // is, as the last flush left it (`StyleEngine::style_select_parts`).
    pub(crate) part_styles: std::cell::RefCell<rustc_hash::FxHashMap<(NodeId, usize), style::servo_arc::Arc<style::properties::ComputedValues>>>,
    // An element's custom validity (validity.rs `set_custom_validity`), for the few that have one.
    pub(crate) custom_validity: rustc_hash::FxHashMap<NodeId, crate::validity::CustomValidity>,
    // What a user has filled in of the fields of a date or time control (temporal_fields.rs), for those one has edited.
    pub(crate) temporal_edits: rustc_hash::FxHashMap<NodeId, crate::temporal_fields::Editing>,
    // Each document's and shadow root's `adoptedStyleSheets` (CSSOM §6.6: the list the bindings' ObservableArray reads
    // and writes through `adoptedSheet*`) — the only one there is.
    pub(crate) adopted_sheets: rustc_hash::FxHashMap<NodeId, crate::adopted_sheets::AdoptedSheets>,
    // The `<link>`s whose `disabled` attribute was removed — "explicitly enabled" (HTML): an alternate style sheet one
    // applies then, whatever the selected set (sheet_owners.rs).
    pub(crate) explicitly_enabled: rustc_hash::FxHashSet<NodeId>,
    // Each slottable's manual slot assignment (DOM): the slot a script's `assign()` gave it, for the few that have one.
    pub(crate) manual_slots: rustc_hash::FxHashMap<NodeId, NodeId>,
    // Each sheet owner's sheet as the bindings last made it — its id in `sheets`, and the owner's count of sheets then
    // (`NodeData::sheet_gen`): the owner's sheet while that count holds (`ownerSheet`).
    pub(crate) owner_sheets: rustc_hash::FxHashMap<NodeId, (u32, u32)>,
    // …and what it was made of, by the realm whose store holds it (sheet_owners.rs `MadeSheet`).
    pub(crate) made_sheets: rustc_hash::FxHashMap<NodeId, crate::sheet_owners::MadeSheet>,
    // The blob URLs the isolate's realms made (blob_urls.rs).
    pub(crate) blob_urls: crate::blob_urls::BlobUrls,
    // …and each tree's style sheet sets (sheet_owners.rs `sheet_set`) — a document's, a shadow root's — as of `mutations`
    // and `sheet_epoch`, which moves with what else they turn on: a sheet disabled or renewed, an owner's sheet made.
    pub(crate) sheet_sets: rustc_hash::FxHashMap<NodeId, (u64, u32, std::rc::Rc<crate::sheet_owners::SheetSet>)>,
    pub(crate) sheet_epoch: u32,
    // Each element's nonce, once its `nonce` attribute was written or the element cloned with one (nonce.rs).
    pub(crate) nonces: rustc_hash::FxHashMap<NodeId, Vec<u16>>,
    // The markers a `<template for>` finds (content_patching.rs).
    pub(crate) markers: crate::content_patching::Markers,
    // Each dialog's return value, once a close or a script gave it one (dialogs.rs).
    pub(crate) dialog_return_values: rustc_hash::FxHashMap<NodeId, Vec<u16>>,
    // …and what a request to close it holds until it closes it (dialogs.rs `RequestClose`).
    pub(crate) dialog_requests: rustc_hash::FxHashMap<NodeId, crate::dialogs::RequestClose>,
    // The options selected since the last layout, for the next to show in their list boxes (list_box.rs).
    pub(crate) option_reveals: Vec<NodeId>,
    // …and the carets a user's keys moved or edited at since, each to be shown by the next (scroll_into_view.rs
    // `reveal_carets`).
    pub(crate) caret_reveals: Vec<crate::scroll_into_view::CaretReveal>,
    // …and the control or the editing host the gesture of keys under way has shown it in already.
    pub(crate) caret_shown: Option<NodeId>,
    // The iframes made fullscreen themselves, not for an element in them (their iframe fullscreen flag).
    pub(crate) iframe_fullscreen: rustc_hash::FxHashSet<NodeId>,
    // Each media element's state, from its first use, and the resource its current load fetched, held for the media data
    // processing tasks that apply it (media.rs).
    pub(crate) media: rustc_hash::FxHashMap<NodeId, crate::media::Media>,
    pub(crate) media_arrived: rustc_hash::FxHashMap<NodeId, crate::media::MediaResource>,
    // …and the text tracks of the `<track>` elements and the media elements (text_tracks.rs).
    pub(crate) text_tracks: crate::text_tracks::TextTracks,
    // …and whether they play with no user activation, the session's say (the driver's `autoplay:`).
    pub(crate) autoplay: bool,
    // …and whether a script may open a window with no user activation, the session's say too (unless the driver's
    // `popup_blocking: true`; navigables.rs `popup_allowed`).
    pub(crate) popups_allowed: bool,
    // The number of the isolate's window's blob URL registry (blob_registry.rs), which its contexts' URLs resolve in.
    pub(crate) blob_window: Option<u64>,
    // The mailbox of the isolate's window: what the session's other windows post and change for it, and whom its own
    // posts and changes go on to (window_mail.rs).
    pub(crate) mail: Option<std::sync::Arc<crate::window_mail::Mail>>,
    // Each document's map of preloaded resources, by preload key (preload_map.rs).
    pub(crate) preloads: std::collections::HashMap<crate::preload_map::Key, crate::preload_map::Preloaded>,
    // The requests the engine made whose service worker's `fetch` event is yet to answer, by the token it handed the
    // bindings with each (subresource_obtain.rs), and the last token.
    pub(crate) obtains: rustc_hash::FxHashMap<u32, crate::subresource_obtain::Request>,
    pub(crate) obtain_tokens: u32,
    // Each `<link rel=preload>`'s plan of its fetch (subresource_obtain.rs `LinkPreload`).
    pub(crate) link_preloads: rustc_hash::FxHashMap<NodeId, crate::subresource_obtain::LinkPreload>,
    // Each style sheet owner's request of the sheet it obtains (sheet_fetch.rs).
    pub(crate) sheet_requests: rustc_hash::FxHashMap<NodeId, crate::sheet_fetch::SheetRequest>,
    // Each image element's requests, from its first update (image_requests.rs).
    pub(crate) images: rustc_hash::FxHashMap<NodeId, crate::image_requests::ImageRequest>,
    // …the fetches of theirs the host makes on threads of its own, by the id it numbers them with, until it hands the
    // result back (image_requests.rs `HostFetch`), each document's list of available images (`AvailableImages`), those
    // coming (`ComingImages`), and the requests lazy loading put off, until they intersect the viewport (`imageLazyResume`).
    pub(crate) image_fetches: rustc_hash::FxHashMap<u32, crate::image_requests::HostFetch>,
    pub(crate) available_images: crate::image_requests::AvailableImages,
    pub(crate) coming_images: crate::image_requests::ComingImages,
    pub(crate) lazy_images: Vec<(NodeId, u32)>,
    // …and the images whose `sizes` is `auto`, resumed, each with the width it had as its source was last selected.
    pub(crate) auto_sized_images: Vec<(NodeId, f64)>,
    // The video elements' decoded frames (media.rs): each one's first, which a canvas draws — none until a
    // video decodes, and none again once a load fails.
    pub(crate) video_frames: rustc_hash::FxHashMap<NodeId, crate::image_requests::Pixels>,
    // Each `<canvas>`'s 2D context, its drawing state's object (canvas_state.rs `context_of`) — held weakly: the context
    // lives as long as its canvas's bindings keep it.
    pub(crate) canvas_contexts: rustc_hash::FxHashMap<NodeId, v8::Weak<v8::Object>>,
    // Every node's registered observer list, and each mutation observer's nodes (mutation_observers.rs).
    pub(crate) observers: crate::mutation_observers::Observers,
    // Each frame container's child navigable, each top-level one's target name, each realm's document (navigables.rs).
    pub(crate) navigables: crate::navigables::Navigables,
    // Whether some realm's observer observes another realm's node, read with no call by every realm's bindings
    // (`__dom.foreignObserved`): a change in any realm then asks those realms for their observations too.
    pub(crate) foreign_observed: SharedWord,
    // Whether some animation element is timed by an event, listened to or not, read so by every dispatch
    // (`__dom.eventsTiming`; smil.rs).
    pub(crate) events_timing: SharedWord,
    // …and the types of those events.
    pub(crate) timing_events: rustc_hash::FxHashSet<String>,
    // How many times some realm's origin's domain moved — a `document.domain` write, a document's origin given another
    // record — read with no call by every realm's bindings (`__dom.domainWrites`): what a WindowProxy's memo of whether
    // its window is same origin-domain keys on — none, the common page's, keeps it a load of a word (realm_location.rs
    // `set_origin_domain`, `give_origin_record`).
    pub(crate) domain_writes: SharedWord,
    // The service worker registry of its session (sw_registry.rs: its partition, the host's to say, 0 none).
    pub(crate) sw_registry: u64,
    // Each browsing context group's historical agent cluster key map (HTML): by group and origin, whether the agent
    // cluster of the documents of that origin in it is origin-keyed — the first one's to decide (realm_location.rs
    // `origin_keyed_cluster`).
    pub(crate) agent_cluster_keys: std::collections::HashMap<(String, String), bool>,
    // …and which realms they are (foreign_observations.rs).
    pub(crate) foreign_observations: crate::foreign_observations::ForeignObservations,
    // Each frame container's navigation as it goes (frame_navigation.rs).
    pub(crate) frame_navigations: crate::frame_navigation::FrameNavigations,
    // The form submissions frames' documents made that the host routes (navigation_plan.rs `RoutedSubmissions`).
    pub(crate) routed_submissions: crate::navigation_plan::RoutedSubmissions,
    // Each document's mode, readiness and flags (document_state.rs).
    pub(crate) document_states: crate::document_state::DocumentStates,
    // The line of its document the text of each script and style the parser made begins on (html_parse.rs `OP_TEXT_LINE`),
    // a script's until it runs (script.rs `scriptEnter`).
    pub(crate) text_lines: rustc_hash::FxHashMap<NodeId, u32>,
    // The base URL of each classic script fetched that is not the URL its element names — its response's, a redirect's end
    // — until it runs (subresource_obtain.rs `classic_answer`, module_map.rs `classic_referring`).
    pub(crate) script_bases: rustc_hash::FxHashMap<NodeId, String>,
    // Each script element's script text, where a policy of the isolate's has come to require Trusted Types — none kept
    // before one does (trusted_types.rs).
    pub(crate) script_texts: Option<rustc_hash::FxHashMap<NodeId, Vec<u16>>>,
    // …and each event handler content attribute's value, until its steps run (event_handlers.rs `inlineHandler`).
    pub(crate) handler_lines: rustc_hash::FxHashMap<NodeId, Vec<(String, u32)>>,
    // The URLs of the classic scripts its realms fetched whose errors are muted (HTML "muted errors": a response of
    // another origin), as each was last fetched.
    pub(crate) muted_scripts: std::collections::HashSet<String>,
    // Each element's toggle task tracker (toggle_tasks.rs).
    pub(crate) toggle_tasks: crate::toggle_tasks::ToggleTasks,
    // Each image button's selected coordinate (selected_coordinates.rs).
    pub(crate) selected_coordinates: crate::selected_coordinates::SelectedCoordinates,
    // What a user's gestures on each `multiple` list box extend from (list_box.rs).
    pub(crate) list_boxes: crate::list_box::ListBoxes,
    // Each document's pending scroll and scrollend event targets (scroll_events.rs).
    pub(crate) pending_scroll_events: crate::scroll_events::PendingScrollEvents,
    // Each top-level document's autofocus candidates (autofocus.rs).
    pub(crate) autofocus: crate::autofocus::Autofocus,
    // What the Navigation API keeps of the agent (session_history/navigation_api.rs).
    pub(crate) navigation_api: crate::session_history::navigation_api::Agent,
    // How many changes of the tree gave a sheet owner a new sheet (sheet_owners.rs), which a change's record asks of
    // (mutation.rs `record_child_list`)…
    pub(crate) sheet_renewals: u32,
    // …and whether a change under way is a move (`moveBefore`, mutation.rs `move_child`), which takes an element's state along.
    pub(crate) moving: bool,
    // The `<style>` elements owed a `load` since their sheets were made (sheet_owners.rs `renew_sheet`).
    pub(crate) style_loads_owed: Vec<NodeId>,
    // The `<img>`s owed "update the image data" by a change of their `<picture>`'s `<source>`s, or their move into or
    // out of one (image_requests.rs `owe_picture_images`, `owe_images_of_change`).
    pub(crate) picture_images_owed: Vec<NodeId>,
    // …how many wrote a tree's edges — a node linked or unlinked, anywhere, by whichever realm's code: what the bindings'
    // collections of a parent's children key on (`edgeGen`)…
    pub(crate) edge_gen: SharedWord,
    // How many entries the lists of children moved or renumbered, changed elsewhere than at their end (`shift_children`).
    pub(crate) child_entries_moved: u64,
    // …and what the last change of a parent's children said of itself as it returned (mutation.rs `CHANGE_*`).
    pub(crate) change_flags: SharedWord,
    // …and whether a removal has discarded a frame, which may run script, since the last insertion that asked (mutation.rs
    // `insertion_undone`).
    pub(crate) frames_discarded: bool,
    // The event types a node has ever had a listener of, and how often a node has gained a store or a type one
    // (node_handle.rs).
    pub(crate) listener_types: crate::node_handle::ListenerTypes,
    // Each element's "previously focused element": what its document had focused as an open dialog opened, or as the
    // first popover of a stack showed, which closing or hiding it gives focus back to — whichever realm's script opens and
    // closes it (focus.rs, popovers.rs).
    pub(crate) previously_focused: rustc_hash::FxHashMap<NodeId, NodeId>,
    // How many focus update steps have begun: one that a listener's own moved the focus during stops (focus_update.rs).
    pub(crate) focus_updates: u32,
    // …and the realm whose Window is being told its `blur` as the focus goes on from its document.
    pub(crate) window_blurring: Option<i32>,
    // Each focused text control's value as it was focused, and whether the user edited it since (change_on_blur.rs).
    pub(crate) change_baselines: crate::change_on_blur::ChangeBaselines,
    // The elements set through an element reference's IDL attribute, by element and attribute (element_references.rs).
    pub(crate) explicit_elements: crate::element_references::ExplicitElements,
    // Each custom element's internal content attribute map, what its ElementInternals reflect (element_references.rs).
    pub(crate) internal_attributes: crate::element_references::InternalAttributes,
    // Each text control's selection, once it has one (text_selection.rs).
    pub(crate) text_selections: rustc_hash::FxHashMap<NodeId, crate::text_selection::TextSelection>,
    // The timelines of the SVG document fragments, by their outermost `<svg>`s (svg_timelines.rs).
    pub(crate) svg_timelines: rustc_hash::FxHashMap<NodeId, crate::svg_timelines::SvgTimeline>,
    // How each `<svg>` a script magnified or panned is (svg_geometry.rs `set_view_op`).
    pub(crate) svg_views: rustc_hash::FxHashMap<NodeId, [f64; 6]>,
    // What the user can undo of each text control and each document's editing hosts (edit_history.rs).
    pub(crate) histories: crate::edit_history::Histories,
    // …and the control a press focuses, with whether its selection was set since (pointer.rs `ControlPress`).
    pub(crate) focusing_control: Option<(NodeId, bool)>,
    // The radio buttons that have been checked, by their name and form owner (element_state.rs `note_radio`) — kept so
    // the radio buttons' steps find the checked ones of a group in its size, not the tree's: the parser inserts a checked
    // radio a row, and a walk of the document for each was quadratic. An entry may since have been unchecked, renamed or
    // moved, which a lookup sees and drops; a freed one goes as it is freed.
    pub(crate) checked_radios: std::collections::HashMap<(Vec<u16>, Option<NodeId>), Vec<NodeId>>,
    // Each document's open dialogs list (HTML §4.11.4), by the document's slot, in the order they opened (dialogs.rs).
    pub(crate) open_dialogs: rustc_hash::FxHashMap<NodeId, Vec<NodeId>>,
    // …and its popovers' state — its showing popovers, its flags, its pointerdown targets — and each popover's
    // (popovers.rs).
    pub(crate) popovers: crate::popovers::Popovers,
    // …and each open dialog's and showing auto or hint popover's close watcher, with the Window it is of, and the count
    // that numbers the isolate's close watchers (close_watchers.rs).
    pub(crate) element_watchers: rustc_hash::FxHashMap<NodeId, (i32, u64)>,
    pub(crate) close_watcher_ids: u64,
    // …and its policy container's referrer policy, as its `<meta name="referrer">` elements set it (url_ops.rs
    // `meta_referrer_steps`), by the document's slot; none for one no meta has set.
    pub(crate) referrer_policies: rustc_hash::FxHashMap<NodeId, &'static str>,
    // …and the policy each request element was inserted under — its document's then, '' for none — which the fetch its
    // insertion begins is made under, whatever a `<meta>` after it sets before the fetch runs (url_ops.rs
    // `note_request_policy`).
    pub(crate) request_policies: rustc_hash::FxHashMap<NodeId, &'static str>,
    // …and each style sheet's referrer policy, as its response's `Referrer-Policy` header set it, by its location: the
    // policy the requests it is responsible for are made under (url_ops.rs `note_sheet_policy`).
    pub(crate) sheet_policies: std::collections::HashMap<String, &'static str>,
    // …and the URL each `<link>` filed its last Resource Timing entry for (resource_timing.rs `filed_once`).
    pub(crate) link_timings: rustc_hash::FxHashMap<NodeId, Box<str>>,
    // The keys of the tasks the platform queues on the realms' timer lists, the isolate's (timers.rs).
    pub(crate) task_keys: crate::timers::TaskKeys,
    // …and the agent's event loop, which runs them — its clock, the order its tasks were queued in (timers.rs).
    pub(crate) event_loop: crate::timers::EventLoop,
    // The document a navigable left last, whose next one's timing has the times of its unload (navigation_timing.rs).
    pub(crate) left_document: Option<crate::navigation_timing::Left>,
    // The selects whose `<selectedcontent>` waits for an update at the agent's next microtask, whichever realm's they are
    // (selected_content.rs).
    pub(crate) pending_selected_content: Vec<NodeId>,
    // The options a `multiple` select's `<selectedcontent>` has copies of, by the copy (HTML "source option").
    pub(crate) option_sources: rustc_hash::FxHashMap<NodeId, NodeId>,
    // The documents and text controls with a `selectionchange` scheduled and not yet fired — each one's "has scheduled
    // selectionchange event" — by the realm whose event loop has the task that fires it (selection.rs
    // `scheduleSelectionChange`): one whose realm went, and the task with it, is scheduled afresh in another.
    pub(crate) selection_change_scheduled: rustc_hash::FxHashSet<(i32, NodeId)>,
    // The custom element reactions: each element's reaction queue, and the agent's reactions stack (ce_reactions.rs).
    pub(crate) ce_reactions: crate::ce_reactions::Reactions,
    // Moves with every write to the arena (a node made or freed, any `get_mut`): what a memo of it keys on.
    pub(crate) mutations: u64,
    // The lock the style engines' rules and every element's parsed declarations are read under — ONE for the isolate's
    // life, as a block parsed under one lock can never be read under another, and an element keeps its `style` block
    // into another realm's tree.
    pub(crate) style_lock: crate::style::StyleLock,
    // Per tree root, the elements of each id, made once a tree is asked for ids often between changes
    // (collections.rs `IdIndex`)…
    pub(crate) id_index: std::cell::RefCell<crate::collections::IdIndex>,
    // …and what those changes are: moves with every one that can change which element of a tree has an id — a node
    // linked or unlinked, freed, an `id` attribute written — and with nothing else (`mutations` moves with every write,
    // a layout's and a `data-` attribute's alike, where `getElementById(x).setAttribute(…)` is how a page asks).
    pub(crate) id_epoch: u64,
    // How many HTML `<base>` elements the arena holds, anywhere: none, and a document has no base element without a
    // walk of its tree (`base_element`)…
    pub(crate) base_elements: u32,
    // …and HTML `<title>` elements: none, and a document has no HTML title element without a walk of its tree
    // (`title_element`) — Capybara's `has_title?` polls `document.title`.
    pub(crate) title_elements: u32,
    // …and HTML `<details>` elements: none, and no insertion has a details element's exclusivity to ensure
    // (details.rs `detailsToClose`).
    pub(crate) details_elements: u32,
    // The children of `<details>` elements that went from the summary's place to the content's or back, to be told to the
    // style engine (details.rs `tell_details_moved`).
    pub(crate) details_moved: Vec<NodeId>,
    // …and what moves where a document's base element can have changed — a `<base>` linked, unlinked or freed, its
    // `href` written — and with nothing else: the base URL a page reads after every write is kept against it.
    pub(crate) base_epoch: u64,
    // Per tree root, the facts element_state.rs asks of every control in turn, as of `mutations` (`form_facts`).
    pub(crate) form_facts: std::cell::RefCell<crate::element_state::FormFactsMemo>,
    // Each form's past names map (HTML §4.10.3): the names its named getter has answered with one element, each with that
    // element, in the order they were first added (`form_named_item`).
    pub(crate) form_past_names: rustc_hash::FxHashMap<NodeId, Vec<(Vec<u16>, NodeId)>>,
    // The elements `:focus-within`, `:hover` and `:active` match on, each with the `mutations` and the element it was found
    // for (`matches_user_action`).
    pub(crate) user_action_chains: std::cell::RefCell<[((u64, Option<NodeId>), Vec<NodeId>); 3]>,
    // Each element's resolved directionality asked so far, true for rtl, as of `mutations` (`is_rtl`)…
    pub(crate) directionality: std::cell::RefCell<(u64, rustc_hash::FxHashMap<NodeId, bool>)>,
    // …which nothing need be asked about until an element has ever been able to decide one of its own — a `dir`
    // written, a `<bdi>` or an `<input>` made (`notes_direction`): every other page is ltr throughout, and asking
    // cost the state scan a walk per element (a 1500-row append, 626 → 1150 ms).
    pub(crate) direction_sources: bool,
    // Whether an element has ever carried an `inert` attribute (`notes_inert`): until one has, only a modal dialog makes
    // a node inert, and `is_inert` — asked of every box the hit test passes — need walk no ancestors.
    pub(crate) inert_sources: bool,
    // Whether an element has ever carried a `contenteditable` attribute or a document been put in design mode
    // (`notes_editing`): until then nothing is in an editing host, and `editing_host` — `:read-write` of every element the
    // state scan reads — need walk no ancestors.
    pub(crate) editing_sources: bool,
    // The layout walks' clock: a walk moves it on as it begins, and a change is stamped with where it stands
    // (`NodeData::stamp`), so a stamp past the epoch a walk began at is a change since that walk — one clock for every
    // realm's walks, as a node carries its stamp into another realm's tree.
    pub(crate) layout_epoch: std::cell::Cell<u64>,
    // …and those of its changes that may move a scroller (scroll_stirs.rs).
    pub(crate) stirs: crate::scroll_stirs::Stirs,
    // The layouts begun, every realm's: what numbers each (`RealmState::layout_pass`), so one realm's never equals
    // another's — a node carries its `laid_at` into another realm's tree.
    layouts: u64,
}

// The state epochs (`RealmState::state_epoch`) `from` (exclusive) to `to` (inclusive) were all moves of the focus, the
// hover or the press (STATE_FOCUSED / STATE_HOVERED / STATE_ACTIVE) — whose state reaches an element and its flat-tree
// ancestors (a shadow host whose tree holds the focus among them), and a label's labeled control —
// and `ids` the elements they were written on: what the style
// engine looks at for the states that moved instead of every element (style.rs `snapshot_moved_states`). Bounded: past
// `MAX_POINTER_MARKS` a run starts afresh, and the engine looks at every element once.
#[derive(Default)]
pub(crate) struct PointerMarks {
    pub(crate) from: u64,
    pub(crate) to: u64,
    pub(crate) ids: Vec<NodeId>,
}
const MAX_POINTER_MARKS: usize = 256;
impl PointerMarks {
    // A pointer move made `epoch`, written on `id`.
    fn note(&mut self, epoch: u64, id: NodeId) {
        if self.to + 1 != epoch || self.ids.len() >= MAX_POINTER_MARKS {
            self.from = epoch - 1;
            self.ids.clear();
        }
        self.to = epoch;
        self.ids.push(id);
    }
    // …and the labeled controls whose state followed it — past the bound, the run given up: the engine looks at every
    // element.
    fn mark(&mut self, old: &[NodeId], new: &[NodeId]) {
        if self.ids.len() + old.len() + new.len() > MAX_POINTER_MARKS {
            self.from = self.to;
            self.ids.clear();
            return;
        }
        self.ids.extend_from_slice(old);
        self.ids.extend_from_slice(new);
    }
}

// A document's target element (HTML "the target element"), as its fragment was last scrolled to: the element its
// fragments indicated — whether they are still being tried, as a parse of the document runs, and whether the element was
// adopted into another document since, whose node it is then (`target_adopted`).
#[derive(PartialEq)]
pub(crate) struct DocumentTarget {
    pub(crate) doc: NodeId,
    pub(crate) fragments: Vec<String>,
    pub(crate) element: Option<NodeId>,
    pub(crate) tries: bool,
    pub(crate) adopted_out: bool,
}

// A realm's own state (`RealmArena`): its document's.
#[derive(Default)]
pub(crate) struct RealmState {
    // A service worker's script resource map (Service Workers §3.1.4: its imported scripts, by URL — each its source text,
    // whether its errors are muted and its base URL), which a repeated `importScripts` of one runs again from, before any
    // fetch (worker_import.rs `workerImport`).
    pub(crate) script_resources: std::collections::HashMap<String, (Vec<u16>, bool, String)>,
    // …and, a service worker's realm, what its spawn gave it (service_worker.rs `swGlobalInit`).
    pub(crate) service_worker: Option<crate::service_worker::ServiceWorkerGlobal>,
    // …and who it is to the host: its client id, its window key, a worker's handle (realm_identity.rs).
    pub(crate) identity: crate::realm_identity::RealmIdentity,
    // …the requests it made that its service worker answers hop by hop (sw_request.rs).
    pub(crate) sw_chains: crate::sw_request::Chains,
    // …and its own of its sheets' fetches (sheet_fetch.rs).
    pub(crate) sheet_fetches: crate::sheet_fetch::RealmSheets,
    // …and what blocks its rendering (render_blocking.rs).
    pub(crate) render_blocking: crate::render_blocking::RenderBlocking,
    // …and what it has told of its paints (paint_timing.rs).
    pub(crate) paint_timing: crate::paint_timing::PaintTiming,
    // …and the loads of its `<link>`s and `<style>`s (link_loads.rs).
    pub(crate) link_loads: crate::link_loads::LinkLoads,
    // Whether its document's load event is delayed — fired once nothing delays it — and, where it is, its container's
    // load owed to the parent after it (frame_navigation.rs `LOAD_DELAYED`, `CONTAINER_LOAD_OWED`).
    pub(crate) load_delay: u8,
    // …and how many `javascript:` URLs its navigable was navigated to are to run still, a frame's holding its container's
    // document's load till they have (javascript_urls.rs `done_op`).
    pub(crate) javascript_due: u32,
    // …and the `javascript:` URLs whose tasks are queued.
    pub(crate) javascript_queued: Vec<crate::javascript_urls::Queued>,
    // …and the work it waits for that is a task of its own (load_gates.rs).
    pub(crate) load_gates: crate::load_gates::LoadGates,
    // …and the frames its global shows as its own properties (window_indices.rs).
    pub(crate) window_indices: crate::window_indices::WindowIndices,
    // Its window viewport and its resize steps' (viewport.rs).
    pub(crate) window_viewport: crate::viewport::Viewport,
    // The media generation (`GEN_MEDIA`) its images selected their sources by (image_requests.rs `react_op`).
    pub(crate) images_media: u32,
    // What its navigator says of the user agent (navigator.rs).
    pub(crate) navigator: crate::navigator::Navigator,
    // Its Geolocation's watch ids and cached position (geolocation.rs).
    pub(crate) geolocation: crate::geolocation::Geolocation,
    // …and its document's active WebAuthn request (webauthn.rs).
    pub(crate) webauthn_request: Option<Box<crate::webauthn::ActiveRequest>>,
    // Whether the window it was made for was opened at no other document than its initial about:blank, whose Window the
    // next document doesn't keep (document_init.rs `keeps_window`).
    pub(crate) opened_blank: bool,
    // What its document planned for its navigable, for the host to take (navigation_plan.rs).
    pub(crate) navigation_plan: crate::navigation_plan::NavigationPlan,
    // Its parse's list of scripts to execute after parsing (script.rs `list_parser_script`), until "the end" takes it.
    pub(crate) parser_list: Vec<NodeId>,
    // Whether the parser has waited on a fetch (script.rs `parser_waits`).
    pub(crate) parser_waited: bool,
    // …and what its end tag decided each listed one is, until it is prepared out of the list (script.rs `Listed`).
    pub(crate) parser_decided: rustc_hash::FxHashMap<NodeId, crate::script::Listed>,
    // The script fetches its document's elements began — a classic script's, a module graph's entry's (script_fetch.rs) —
    // and the places in the event loop's
    // sequence its document's parse kept for their responses as it began (`parserBegins`).
    pub(crate) script_fetches: crate::script_fetch::ScriptFetches,
    // …and the lists its scripts land on, and the style sheets that block them (script_lists.rs).
    pub(crate) script_lists: crate::script_lists::ScriptLists,
    // Its module map, import map and resolved module set, and the module graphs its scripts fetch (module_map.rs).
    pub(crate) modules: crate::module_map::ModuleMap,
    // Its document's declarative refresh, to come — let go of as its next document begins — and how many it has had
    // (declarative_refresh.rs).
    pub(crate) refresh: Option<crate::declarative_refresh::Refresh>,
    pub(crate) refreshes: u32,
    // What the document about to load into it begins with, told before it loads and taken as it does
    // (document_lifecycle.rs `pend_document`, `docLoadBegin`).
    pub(crate) pending_document: crate::document_lifecycle::PendingDocument,
    // …and whether that document was reported a service-worker client as it was created, its load's report then none
    // (sw_registry.rs `swClientFacts`).
    pub(crate) client_reported: bool,
    pub(crate) speculative: Option<std::ops::Range<u64>>,
    // …and the event loop's clock as it began, which those fetches began at.
    pub(crate) parse_began_at: f64,
    // What its document's cascade was made of when last handed to its style engine (sheet_owners.rs `cascade_rekey`), and
    // the rule-set generation each shadow root's sheets were last handed it at (sheet_feed.rs `feed_shadows`).
    pub(crate) cascade_key: Option<crate::sheet_owners::CascadeKey>,
    pub(crate) shadow_sheets_fed: rustc_hash::FxHashMap<NodeId, u32>,
    // The parents its document's parse changed since its last layout pass began (mutation_observers.rs `noteParsed`).
    pub(crate) parsed: crate::mutation_observers::ParsedMarks,
    // What its reads of its elements' rendered-ness and text answered since its generations were last as they are now
    // (rendered.rs `Answered`, displayed.rs `Kept`).
    pub(crate) answered: crate::rendered::Answered,
    pub(crate) displayed: crate::displayed::Kept,
    // …and what the command queries of its selection found (command_state.rs `Kept`).
    pub(crate) command_reads: crate::editing_terms::Kept,
    // The generations its document was last laid out as of (walk_ops.rs `laid_out`), none where it is to be laid out
    // whatever they are — how often it was — and whether each layout is checked against one that reuses nothing.
    pub(crate) laid_out_at: Option<[u32; 3]>,
    // …and whether a question asked of the arena is to be put again once it is laid out (rendered.rs `with_engine_in`).
    pub(crate) layout_asked: std::cell::Cell<bool>,
    pub(crate) layout_counts: crate::walk_ops::LayoutCounts,
    pub(crate) verify_layout_reuse: bool,
    // Moves with every write to the realm's nodes that can change an element's STATE (`:checked`, `:focus`, `:valid`, `:default`, …): a
    // state write, a value, a tree change (form owners, radio groups, fieldsets), an attribute a state reads.
    pub(crate) state_epoch: u64,
    // …and, where its last moves were the pointer's and the focus's alone, the elements they were written on (`PointerMarks`).
    pub(crate) pointer_marks: PointerMarks,
    // The realm document's focused and hovered element — the one carrying STATE_FOCUSED / STATE_HOVERED — from which
    // `:focus-within` and `:hover` walk up.
    pub(crate) focus: Option<NodeId>,
    // …whether that one does NOT have the focus, `:focus` matching it not: its document off the focus chain, or it a
    // container of one on it (navigables.rs `refresh_focus_hidden`).
    pub(crate) focus_hidden: bool,
    // …the container it was, where that itself was focused, not what it contains (focus_update.rs `Moves::hears`)…
    pub(crate) container_focused: Option<NodeId>,
    // …and whether the last its Window heard of the focus is that it lost it.
    pub(crate) window_blurred: bool,
    pub(crate) hover: Option<NodeId>,
    // …whether that is the parent of what was, which was taken out of the document since the pointer came to it; what was
    // under the pointer as it last came into the document, with where the document's boxes were then (pointer.rs `places`);
    // and whether a rendering update was asked for to look again (`owe_look`).
    pub(crate) hover_lost: bool,
    pub(crate) pointed: Option<NodeId>,
    pub(crate) pointed_at: Option<u32>,
    pub(crate) look_asked: bool,
    // Whether any animation is on a scroll-driven timeline, and the geometry generation a rendering update last looked at those
    // on (scroll_timelines.rs).
    pub(crate) follows_scrolls: std::cell::Cell<bool>,
    pub(crate) timelines_looked: Option<u32>,
    // How many changes may have moved a box from under a pointer that stays, or one there (`note_felt`).
    pub(crate) felt: std::cell::Cell<u32>,
    // …and what the last hit test found, with what it saw (hit_test.rs `topmost`).
    pub(crate) last_hit: Option<(crate::hit_test::Seen, Option<NodeId>)>,
    // …and the boxes in tree order, as the last painting of a layout that keeps them found them (`TreeOrder::of`).
    pub(crate) tree_order: std::cell::RefCell<crate::hit_test::KeptOrder>,
    // …and the one being activated — carrying STATE_ACTIVE — from which `:active` walks up. Each with the labeled controls
    // of the labels among them, which match too (HTML §4.16.3: "any element that is the labeled control of a label element
    // that is currently matching :hover / :active"; Chrome, Firefox), as they were when it was set (`set_state`).
    pub(crate) active: Option<NodeId>,
    pub(crate) hover_controls: Vec<NodeId>,
    pub(crate) active_controls: Vec<NodeId>,
    // Its "sequential focus navigation starting point" (HTML §6.6.3), where Tab goes on from when nothing is focused:
    // the element focus last moved to — kept as focus leaves it for the viewport (Chrome: Tab after `blur()` goes on
    // from the blurred element) — the node a press that focused nothing landed on (focus_update.rs `press_focus`), the
    // target a fragment navigation scrolled to, or where such a node was in the tree as it was removed (focus.rs
    // `StartingPoint`).
    pub(crate) focus_start: Option<crate::focus::StartingPoint>,
    // Its documents' TOP LAYER: the modal dialogs, showing popovers and fullscreen elements, in the order they went in
    // — the last rendered over the rest (hit_test.rs), the last modal one blocking its document (`is_inert`).
    pub(crate) top_layer: Vec<NodeId>,
    // …and the elements that an animation or a transition alone shows, which are inert (top_layer.rs).
    pub(crate) shown_by_animation: std::cell::RefCell<rustc_hash::FxHashSet<NodeId>>,
    // Its document's active view transition.
    pub(crate) view_transition: Option<Box<crate::view_transitions::ViewTransition>>,
    // Its document's list of pending fullscreen events: a `fullscreenchange` (true) or a `fullscreenerror`, and its
    // element.
    pub(crate) fullscreen_events: Vec<(bool, NodeId)>,
    // Whether a shadow root of the realm's trees has had a host — its tree and attribute writes run the slot steps only
    // then (`slot_steps`): a web component in a frame costs the page around it nothing.
    pub(crate) shadow_hosts: bool,
    // Whether the focus shows its ring (`:focus-visible`): `RING_SHOWN`; `RING_POINTER`, none — the focus a pointer's —
    // but on a text entry, whose ring a browser shows however the focus came to it, what the element is as it is matched
    // (an input whose type a click changed to text shows its ring: WPT css/selectors focus-visible-027); `RING_HIDDEN`,
    // none at all (`focus({focusVisible: false})`).
    pub(crate) focus_ring: u8,
    // Whether the user's last driven input in it was a pointer's (a press) rather than the keyboard's (Tab, keys sent),
    // which a focus it moves shows no ring for (focus_update.rs `latch_focus_ring`).
    pub(crate) pointer_modality: bool,
    // The realm document's target element, when a fragment was scrolled to — what `:target` matches (`is_target`).
    pub(crate) target: Option<DocumentTarget>,
    // What its document's load scrolled its viewport to, nothing having scrolled it since (document_scroll.rs).
    pub(crate) load_scrolled: Option<crate::document_scroll::LoadScroll>,
    // How many frames of each name the document's parser made (session_history.rs `FramePlace`).
    pub(crate) placed_frames: rustc_hash::FxHashMap<Vec<u16>, usize>,
    // The realm's URL, as its `Location` reads it, and its document's target fragment (realm_location.rs).
    pub(crate) location: crate::realm_location::RealmLocation,
    // Its document's CSP list, and the violations its checks found still to be reported (csp.rs).
    pub(crate) csp: crate::csp::Csp,
    // …the list set aside while a media document's elements are made (media_document.rs).
    pub(crate) media_document_csp: Option<crate::csp::Csp>,
    // …and its response's URL and body, for the element it is shown in to take.
    pub(crate) media_document_body: Option<(String, Vec<u8>)>,
    // The endpoints its response named for its reports (reporting.rs).
    pub(crate) reporting: crate::reporting::Reporting,
    // …and that response's status, a document's.
    pub(crate) response_status: Option<u32>,
    // The font files its faces' sources gave (font_files.rs).
    pub(crate) font_files: crate::font_files::FontFiles,
    // The realm's style sheets, parsed under the arena's lock (sheets.rs): what its engine cascades and CSSOM reads.
    pub(crate) sheets: crate::sheets::SheetStore,
    // The generations its bindings key their memos on (`Generations`).
    pub(crate) generations: Generations,
    // The `marginwidth` / `marginheight` of the frame this realm's document sits in, which its body takes its margins
    // from where it declares none (HTML §15.3.2) — pushed in by the parent realm (`setContainerMargins`).
    pub(crate) container_margins: [Option<String>; 2],
    // Its timers and the tasks the platform queues on their list (timers.rs) — a page's, which a new one's realm state
    // starts without.
    pub(crate) timers: crate::timers::Timers,
    // …and its time origin, which its high resolution time counts from (agent_clock.rs): none until it is first read.
    pub(crate) time_origin: Option<crate::agent_clock::TimeOrigin>,
    // …and what its clock reads beside its agent's: where it is held, a worker's catching up with its window.
    pub(crate) clock: crate::agent_clock::RealmClock,
    // …and its crossing queue: what other agents sent it, run at the times they were sent at (timers.rs `Crossings`).
    pub(crate) crossings: crate::timers::Crossings,
    // Its Window's user activation (user_activation.rs): its last activation timestamp — None for positive infinity, a
    // window never activated — and whether it has history-action activation…
    pub(crate) last_activation: Option<f64>,
    pub(crate) history_action: bool,
    // …and whether its `navigation` was read, which its navigations tell from then on (session_history/navigation_api.rs).
    pub(crate) navigation_made: bool,
    // …and the URL its document was at as each inline script of it ran, by the name that ran as: what its errors are reported
    // at, whatever URL a pushState gave the document since (script.rs `exceptionSite`).
    pub(crate) inline_scripts: rustc_hash::FxHashMap<String, std::rc::Rc<str>>,
    // …with whether its document's focused area changed since that was asked last ("focus changed during ongoing navigation").
    pub(crate) focus_moved: bool,
    // …and its close watcher manager (close_watchers.rs).
    pub(crate) close_watchers: crate::close_watchers::Manager,
    // Its ResizeObservers that observe anything, and their observations (resize_observers.rs).
    pub(crate) resize_observers: crate::resize_observers::ResizeObservers,
    // …and its IntersectionObservers that observe anything, and their registrations (intersection_observers.rs).
    pub(crate) intersection_observers: crate::intersection_observers::IntersectionObservers,
    // (…the `<object>`s and `<embed>`s whose resource waits for them to be rendered: plugins.rs)
    pub(crate) waiting_plugins: Vec<NodeId>,
    // (…the `<meta name=color-scheme>`s it has had: color_scheme.rs)
    pub(crate) color_scheme_metas: Vec<NodeId>,
    // The faces its families resolve to, which its walks and its style engine's font metrics read (`SharedFaces`).
    pub(crate) faces: crate::walk::SharedFaces,
    // The images restyled content uses that no rendering update has fetched yet (rendered.rs `note_css_images`).
    pub(crate) css_images: std::cell::RefCell<crate::rendered::CssImages>,
    // …the shapes of its floats (`shape-outside`).
    pub(crate) float_shapes: std::cell::RefCell<crate::float_shapes::FloatShapes>,
    // …and the resources connecting an element fetched, by initiator and URL (subresources.rs).
    pub(crate) timed_resources: crate::subresources::TimedResources,
    // …the responses still to land of its `<use>`s and its links, and what each `<use>` waits for (subresources.rs).
    pub(crate) landings: crate::subresources::Landings,
    // …and the documents its `<use>`s reference pieces of, by their URLs (sprites.rs).
    pub(crate) sprites: crate::sprites::Sprites,
    // The root element the last layout laid out and the viewport it laid it out against, `[width, height]`: what the
    // geometry (geometry.rs) reads every box of that layout in.
    pub(crate) layout_root: Option<NodeId>,
    pub(crate) viewport: [f64; 2],
    // …and which layout that is (numbered across every realm's: `RealmArena::layouts`): a node laid out by an earlier one
    // has no box in this one.
    pub(crate) layout_pass: u64,
    // The event loop's time as its document's load event began, none until then: its `<svg>`s' timelines begin there.
    pub(crate) loaded_at: Option<f64>,
    // Its animation elements (smil.rs).
    pub(crate) smil: crate::smil::Smil,
    // …whether it laid out any `<foreignObject>`: a box inside elements that have none.
    pub(crate) foreign_laid: bool,
    // …and whether it laid out a box that has a transform (`layout::TRAIT_TRANSFORMS`): the geometry of a page of none maps
    // no point through one (geometry.rs `transform_chain`).
    pub(crate) transform_laid: bool,
    // …and the tracks it sized each grid container's grid with, by the container (`layout::grid::UsedTracks`): what
    // `getComputedStyle` reports of its `grid-template-columns` / `-rows` (resolved.rs). Empty on a page with no grid.
    pub(crate) grid_tracks: rustc_hash::FxHashMap<NodeId, crate::layout::grid::UsedTracks>,
    // …and how far, `[left, top, right, bottom]`, the glyphs of the lines of an element's own reach where they reach past
    // the lines (`walk_ops::tall_glyphs`): scrollable overflow, geometry.rs `extent`.
    pub(crate) tall_glyphs: rustc_hash::FxHashMap<NodeId, [f64; 4]>,
    // …and how far each inline box with preserved white space that hangs at the end of a line reaches without that.
    pub(crate) unhung: rustc_hash::FxHashMap<NodeId, [f64; 4]>,
    // …and how many of the fragments of each inline box, its first ones, are on a first line a `::first-line` styles.
    pub(crate) on_first_line: rustc_hash::FxHashMap<NodeId, usize>,
    // …and those of each inline box broken around blocks that are around a run of them (`layout::BLOCK_RUN`).
    pub(crate) block_runs: rustc_hash::FxHashMap<NodeId, Vec<[f64; 4]>>,
    // …and the gaps between the columns of each multi-column container, on the page: where its `column-rule` is painted — and
    // the boxes in them with the columns one after the other in one (`layout::LaidColumns`). Empty on a page with none.
    pub(crate) column_gaps: rustc_hash::FxHashMap<NodeId, Vec<[f64; 4]>>,
    pub(crate) stitched: rustc_hash::FxHashMap<NodeId, crate::layout::Stitched>,
    // Moves with anything a geometry read reads (`boxes_moved`, `scrolled`): what its memo is kept against (`geometry::Memo`) —
    // and `boxes_epoch` with all of it but a scroll, which moves no box: what the parts of it no scroll offset enters are.
    pub(crate) geometry_epoch: std::cell::Cell<u64>,
    pub(crate) boxes_epoch: std::cell::Cell<u64>,
    pub(crate) geometry_memo: std::cell::RefCell<crate::geometry::Memo>,
    // Where the text of the last layout is (text_geometry.rs) — a caret from a point's.
    pub(crate) text_geometry: std::cell::RefCell<Option<crate::text_geometry::TextGeometry>>,
    // …and the text pieces of the last pass that painted, as the painter draws them (paint.rs).
    pub(crate) painted: std::cell::RefCell<Option<crate::paint::Painted>>,
    // Whether any style the layout walk has read is of a vertical writing mode, once ever: until one is, every box is laid out
    // in the page's own frame and the walk reads its styles as they are (walk.rs `style`, writing_modes.rs).
    pub(crate) vertical_seen: std::cell::Cell<bool>,
    // …and whether any style text of the realm's has named `scroll-snap-type`, a sheet's apart (`snaps_named`).
    pub(crate) snap_seen: std::cell::Cell<bool>,
    // …and whether any element of its document has been styled with one: a scroll container each layout may bring back to where
    // it snaps, which a rendering update lays out for (observations.rs `POST_LAYOUT`).
    pub(crate) snap_styled: std::cell::Cell<bool>,
    // …and whether any INLINE box it has read is sticky, which has no record to say so of (geometry.rs `sticky_box`).
    pub(crate) sticky_inline_seen: std::cell::Cell<bool>,
    // The texts of generated content that read the tree — counters, quote depth — as the last pass that needed them made
    // them (counters.rs), standing until a change is stamped after it.
    pub(crate) counted: std::cell::RefCell<Option<std::rc::Rc<crate::counters::Counted>>>,
    // Each list item's `::marker` style, by the item, as a layout walk computed it, and the walk's epoch — standing until the
    // item is stamped later (`NodeData::stamp`): the style engine keeps no style of a marker, and computing one is a cascade
    // of its own. What the geometry's readers take a marker box's style from too (`geometry::box_style`).
    pub(crate) marker_styles: std::cell::RefCell<rustc_hash::FxHashMap<NodeId, (u64, Option<style::servo_arc::Arc<style::properties::ComputedValues>>)>>,
    // Each `::first-letter`'s, by its box — one the last layout has no more too, until its slot is freed.
    pub(crate) first_letters: std::cell::RefCell<rustc_hash::FxHashMap<NodeId, LetterBox>>,
    // …and that of each image in one.
    pub(crate) content_images: std::cell::RefCell<rustc_hash::FxHashMap<NodeId, crate::content_images::ImageBox>>,
    // …and how much of each text the first lines a `::first-line` styles have, by the layout pass it was asked of, and whether
    // the text read last goes by those and by the letters (rendered.rs `place_firsts`).
    pub(crate) first_line_ends: (u64, rustc_hash::FxHashMap<NodeId, usize>),
    pub(crate) firsts_apart: bool,
    // The selects the last flush found of another appearance than the one they are rendered in (pickers.rs).
    pub(crate) unsettled_selects: std::cell::RefCell<Vec<NodeId>>,
    // The selected option last found in each select (validity.rs `disabling_runs_selectedness`), to be asked whether it still
    // is one.
    pub(crate) last_selected: std::cell::RefCell<rustc_hash::FxHashMap<NodeId, NodeId>>,
    // Its anchors, and the boxes placed by them (anchors.rs).
    pub(crate) anchors: crate::anchors::Anchors,
    // …its elements that name timelines (scroll_timelines.rs).
    pub(crate) timeline_names: crate::scroll_timelines::TimelineNames,
    // …its boxes that skip their contents away from the viewport, and the sizes remembered (content_visibility.rs).
    pub(crate) content_visibility: crate::content_visibility::ContentVisibility,
    // …and what its containers of scroll states are shown in (scroll_state.rs).
    pub(crate) scroll_states: crate::scroll_state::ScrollStates,
    // The nodes holding a scroll offset (`NodeData::scroll`), which every layout clamps to the range its box has then
    // (`geometry::clamped_scrolls`) and a removal from the tree drops (`detach`).
    pub(crate) scrolled_nodes: Vec<NodeId>,
    // …the anchor node each of them keeps in view as the layout moves, and the suppression triggers fired since the last
    // layout (scroll_anchoring.rs).
    pub(crate) scroll_anchors: crate::scroll_anchoring::ScrollAnchors,
    // …the changes that may move one that the last layout has seen (`RealmArena::stirs`), and the boxes turned since
    // (scroll_stirs.rs).
    pub(crate) scrolls_settled: u64,
    pub(crate) turned: crate::scroll_stirs::Turned,
    // …and the boxes of the last layout that snap, and those they snap to (scroll_snap.rs).
    pub(crate) scroll_snaps: crate::scroll_snap::ScrollSnaps,
    // …and, while a layout is settling, where each of those rested before its first pass (walk_ops.rs `settle_scrolls`).
    pub(crate) scroll_rests: Option<Vec<crate::scroll_snap::Rest>>,
    // …and those of either whose move waits for someone to see it (skipped_scrollers.rs).
    pub(crate) waiting_scrollers: crate::skipped_scrollers::Waiting,
    // The document's `@font-face`s, as the page side last listed them (font_faces.rs) — and the faces of the rules its
    // sheets hold, as the style engine last listed them (`current_rule_faces`), which that list begins with.
    pub(crate) font_faces: Vec<crate::font_faces::FaceRecord>,
    pub(crate) rule_faces: Vec<crate::font_faces::FaceRecord>,
    // …and what a FontFaceSet makes of each of those rules (`font_faces::rule_face`), by its identity, with the referrer
    // of its downloads — and the generation of that list, which moves as it changes: what a set's CSS-connected faces are
    // connected for (font_face_set.rs `fsConnect`), and the document's face list handed for (font_faces.rs `hand`).
    pub(crate) rule_rows: Vec<(u32, crate::font_faces::RuleFace, String)>,
    pub(crate) rule_rows_gen: u32,
    // …and the rule set's generation (`GEN_CASCADE`) they were made current at (`current_rule_faces`).
    pub(crate) rule_faces_at: Option<u32>,
    // …and what the document's face list was last made of (font_faces.rs `hand`): the rules' generation (none for a
    // document no engine styles), its FontFaceSet (by its handle) and that set's generation — and the rule each of its
    // first faces is of, by its identity: the faces of the rules, before those script added.
    pub(crate) faces_handed: Option<(Option<u32>, usize, u32)>,
    pub(crate) face_rules: Vec<u32>,
    // The realm's FontFaceSet, the faces script added are its — its document's (`document.fonts`), a worker's own
    // (`self.fonts`) — by its state's object (font_face_set.rs), once its bindings made it (`fontSetOfRealm`).
    pub(crate) font_set: Option<v8::Global<v8::Object>>,
    // …and the generation of that list, which moves as it is made again: what a face's place in it is good for
    // (font.rs `StackMember::wanted`).
    pub(crate) face_list_gen: u32,
    // …and the faces of it a stack took as its own before any character asked for them, their files there already
    // (font_resolve.rs `family_face`), and those it is to take no more, none having asked.
    pub(crate) own_tentative: Vec<usize>,
    pub(crate) own_refused: Vec<usize>,
    // What a face of that list came to, once asked (font_resolve.rs `indexed_file`) — its download under way, or the file
    // it is read from — and the face each family stack takes at a styling (`family_face`), with whether a layout pass took
    // its own face tentatively: both forgotten when the list moves, or a download lands.
    pub(crate) face_files: Vec<Option<crate::font_files::FaceFile>>,
    pub(crate) family_faces: std::collections::HashMap<String, std::collections::HashMap<crate::font_faces::Styling, (crate::font_resolve::Resolved, bool)>>,
    // The custom properties its document's scripts registered (registered_properties.rs).
    pub(crate) registered_properties: Vec<style::properties_and_values::registry::PropertyRegistration>,
    // Its performance timeline's entry buffers, ids and registered observers (perf_timeline.rs).
    pub(crate) perf_timeline: crate::perf_timeline::PerfTimeline,
}

impl std::ops::Deref for RealmArena {
    type Target = RealmState;
    fn deref(&self) -> &RealmState {
        &self.state
    }
}
impl std::ops::DerefMut for RealmArena {
    fn deref_mut(&mut self) -> &mut RealmState {
        &mut self.state
    }
}

impl RealmArena {
    // The arena with realm `cid`'s state the one it holds (made afresh for a realm it has not seen).
    #[inline]
    pub(crate) fn enter(&mut self, cid: i32) -> &mut RealmArena {
        if cid != self.cur {
            self.change_realm(cid);
        }
        self
    }
    // (…out of line: nearly every op enters the realm there is, and a state is kilobytes to move)
    #[inline(never)]
    fn change_realm(&mut self, cid: i32) {
        let incoming = self.parked.remove(&cid).unwrap_or_default();
        let left = std::mem::replace(&mut self.state, incoming);
        if !self.dropped.contains(&self.cur) {
            self.parked.insert(self.cur, left);
        }
        self.cur = cid;
    }
    // The realms it has seen, and has not dropped.
    pub(crate) fn known_realms(&self) -> Vec<i32> {
        std::iter::once(self.cur).chain(self.parked.keys().copied()).filter(|cid| !self.dropped.contains(cid)).collect()
    }
    // …every node of theirs `wanted`.
    pub(crate) fn nodes_where(&self, wanted: impl Fn(&NodeData) -> bool) -> Vec<NodeId> {
        let found = |(idx, slot): (usize, &Slot)| slot.data.as_ref().filter(|n| wanted(n)).map(|_| NodeId { idx: idx as u32, generation: slot.generation });
        self.slots.iter().enumerate().filter_map(found).collect()
    }
    // …for a realm it has seen, and has not dropped.
    pub(crate) fn enter_known(&mut self, cid: i32) -> Option<&mut RealmArena> {
        let known = (cid == self.cur || self.parked.contains_key(&cid)) && !self.dropped.contains(&cid);
        known.then(|| self.enter(cid))
    }
    // `id` and everything it holds — its children, shadow tree, template contents and generated boxes, theirs — are the
    // held realm's now: they joined a tree of it, and its page load frees them, not the one of the realm that made them.
    // A form the parser gave a control among them that is left in another realm's tree is its form owner no more (a
    // pointer void once the control moved: following it would drag the form out of its own tree). Whether a shadow host
    // was among them.
    pub(crate) fn adopt(&mut self, id: NodeId) -> bool {
        let cur = self.cur;
        let (mut stack, mut owned, mut hosts) = (vec![id], Vec::new(), false);
        while let Some(n) = stack.pop() {
            let Some(node) = self.get(n) else { continue };
            if !self.parser_form_owners.is_empty() && self.parser_form_owners.get(n).is_some() {
                owned.push(n);
            }
            if node.realm != cur {
                let was = node.realm;
                if let Some(known) = self.parked.get_mut(&was).and_then(|state| state.content_visibility.give_up(n)) {
                    self.state.content_visibility.take_over(n, known);
                    self.state.owe_content_visibility();
                }
                self.unlist(n.idx);
                let list = self.realm_nodes.entry(cur).or_default();
                let pos = list.len() as u32;
                list.push(n.idx);
                let node = self.get_mut_quietly(n).expect("a live node");
                node.realm = cur;
                node.realm_pos = pos;
            }
            let node = self.get(n).expect("a live node");
            // (…a shadow host among them makes the realm one whose writes run the slot steps)
            let host = node.shadow_root.is_some();
            stack.extend(node.children.iter().copied());
            stack.extend(node.shadow_root.into_iter().chain(node.template_content).chain(node.generated_boxes()));
            hosts |= host;
        }
        self.state.shadow_hosts |= hosts;
        for control in owned {
            let form = self.parser_form_owners.get(control);
            if form.and_then(|f| self.get(f)).is_none_or(|f| f.realm != cur) {
                self.set_parser_form_owner(control, None);
            }
        }
        hosts
    }
    // A new context is realm `cid`: whatever an earlier context of that id made is unreachable, and its state with it.
    pub(crate) fn realm_begins(&mut self, cid: i32) {
        // (…the blob URLs its last document made revoked: File API's unloading document cleanup steps — and the old
        // context's objects let go of, which an entry rooted)
        self.blob_urls.forget_realm(cid);
        if cid != self.cur && !self.parked.contains_key(&cid) {
            return;
        }
        self.enter(cid);
        self.timers_begin(cid);
        // (…and the adopted sheet lists its last page's sheets made: their ids are none of the next page's)
        self.adopted_sheets.retain(|_, list| list.realm != cid);
        // (…afresh, but its faces table and sheet store in place: the realm's style engine, which outlives the context,
        // holds the one, and the ids the other hands out are never to be handed out again — a late drop of the old
        // context's sheet would free the new page's)
        let RealmState { faces, mut sheets, state_epoch, .. } = std::mem::take(&mut self.state);
        sheets.reset();
        faces.with(|f| *f = Default::default());
        self.state = RealmState { faces, sheets, state_epoch: state_epoch + 1, ..RealmState::default() };
        self.forget_timing_events();
        self.observers.drop_realm(cid);
        self.free_realm_nodes(cid);
        if cid == 0 {
            self.pages_gone += 1;
            if self.pages_gone >= SHED_AFTER_PAGES {
                self.shed_slots();
            }
        }
        self.forget_image_fetches_of(cid);
        self.forget_navigables_of(cid, true);
        self.forget_freed_scroll_events();
        self.forget_freed_frame_navigations();
        self.forget_freed_document_states();
        self.forget_freed_toggle_tasks();
        self.forget_freed_selected_coordinates();
        self.forget_freed_list_boxes();
        self.forget_made_sheets_of(cid);
        self.forget_freed_made_sheets();
        self.forget_dead_focus_records();
        // (…and what the isolate latched for any realm's page, where this is the only realm left)
        if self.parked.is_empty() {
            // (…the contexts retired before: none of them is reachable from this one, the only realm left)
            self.navigables.retired.set(0);
            self.has_shadow_hosts = false;
            self.direction_sources = false;
            self.inert_sources = false;
            self.editing_sources = false;
            self.forget_foreign_observations(None);
            // (…and the selects whose `<selectedcontent>` waited for a microtask a navigation dropped: one stuck in the list
            // would keep the next from being queued)
            self.pending_selected_content.clear();
        }
    }
    pub(crate) fn is_dropped(&self, cid: i32) -> bool {
        self.dropped.contains(&cid)
    }
    // The realm whose state is entered, and a realm's parked state (none for the entered one, or one it has none of).
    pub(crate) fn cur(&self) -> i32 {
        self.cur
    }
    pub(crate) fn parked_state(&mut self, cid: i32) -> Option<&mut RealmState> {
        self.parked.get_mut(&cid)
    }
    // Realm `cid`'s context is disposed — a frame removed or navigated, a window reloaded — while what its nodes are may
    // live on in another realm's tree: what nothing can run any more goes — its mutation observers, and its timers,
    // whose handlers held its global (as the step running in it ends, where one is).
    pub(crate) fn discard_realm(&mut self, cid: i32) {
        self.observers.drop_realm(cid);
        // (…its image fetches aborted, as a discarded document's are: their elements let go)
        self.forget_image_fetches_of(cid);
        self.forget_navigables_of(cid, false);
        self.discard_timers(cid);
        self.discard_resize_observers(cid);
        self.discard_intersection_observers(cid);
        self.forget_foreign_observations(Some(cid));
        self.forget_reactions_of(cid);
        self.blob_urls.forget_realm(cid);
        self.obtains.retain(|_, request| !request.of_realm(cid));
        // (…and what its documents and controls have to undo, whose steps hold the nodes they took out)
        let slots = &self.slots;
        self.histories.retain(|&id| live_node_realm(slots, id).is_some_and(|realm| realm != cid));
    }
    // The custom element reactions owed to realm `cid`'s elements — or to a node already freed — let go of
    // (ce_reactions.rs `forget`).
    pub(crate) fn forget_reactions_of(&mut self, cid: i32) {
        let slots = &self.slots;
        self.ce_reactions.forget(|id| live_node_realm(slots, id).is_none_or(|realm| realm == cid));
        // (…and its documents' open dialogs lists: a page of it begins with none)
        self.open_dialogs.retain(|&doc, _| live_node_realm(slots, doc).is_some_and(|realm| realm != cid));
        self.popovers.retain(|&id| live_node_realm(slots, id).is_some_and(|realm| realm != cid));
        self.ce_reactions.forget_definitions_of(cid);
    }
    // The elements of the backup element queue realm `cid` made, taken (ce_reactions.rs `take_backup`).
    pub(crate) fn take_backup_of(&mut self, cid: i32) -> Vec<(NodeId, v8::Global<v8::Value>)> {
        let slots = &self.slots;
        self.ce_reactions.take_backup(|id| live_node_realm(slots, id) == Some(cid))
    }
    // Realm `cid` is gone: its state, and the nodes it made.
    pub(crate) fn drop_realm(&mut self, cid: i32) {
        // (…Fullscreen's unloading document cleanup steps, where its navigable went on to no other: `set_frame_realm`)
        self.fully_exit_fullscreen(cid);
        // (…and its timers, now and from then on: `is_dropped` refuses it any, where a disposal's mark did)
        self.drop_timers(cid);
        self.forget_reactions_of(cid);
        self.blob_urls.forget_realm(cid);
        self.task_keys.discarded.remove(&cid);
        self.adopted_sheets.retain(|_, list| list.realm != cid);
        self.dropped.insert(cid);
        self.parked.remove(&cid);
        if self.cur == cid {
            self.state = RealmState::default();
        }
        self.forget_timing_events();
        self.observers.drop_realm(cid);
        self.free_realm_nodes(cid);
        self.forget_image_fetches_of(cid);
        self.forget_navigables_of(cid, true);
        self.forget_freed_scroll_events();
        self.forget_freed_frame_navigations();
        self.forget_freed_document_states();
        self.forget_freed_toggle_tasks();
        self.forget_freed_selected_coordinates();
        self.forget_freed_list_boxes();
        self.forget_made_sheets_of(cid);
        self.forget_freed_made_sheets();
        self.forget_foreign_observations(Some(cid));
        self.forget_dead_focus_records();
        self.trusted_types_over();
    }
    // How many nodes the realm an op works in has made and not freed.
    pub(crate) fn realm_node_count(&self) -> usize {
        self.realm_nodes.get(&self.cur).map_or(0, Vec::len)
    }
    // Of the slots, the free ones at the end given back where the last pages used less than a quarter of what there is
    // room for: down to twice what they used, and never below `KEPT_SLOTS`. An id of a node one held reads absent past the
    // end, and once a slot is made there again too: that one's generation is `first_generation`, which none held reached.
    fn shed_slots(&mut self) {
        self.pages_gone = 0;
        let keep = KEPT_SLOTS.max(std::mem::take(&mut self.most_nodes) * 2);
        if self.slots.capacity() <= keep * 2 {
            return;
        }
        while self.slots.len() > keep {
            // (…a node another realm's holds stops it, and so does a slot past its last generation, never to be used again)
            let Some(slot) = self.slots.pop_if(|slot| slot.data.is_none() && slot.generation < GEN_MAX) else { break };
            self.first_generation = self.first_generation.max(slot.generation);
        }
        let end = self.slots.len();
        self.free.retain(|&idx| (idx as usize) < end);
        self.free.shrink_to(keep);
        self.slots.shrink_to(keep);
    }
    // Free every node realm `cid` made.
    fn free_realm_nodes(&mut self, cid: i32) {
        self.mutations += 1;
        self.id_epoch += 1;
        self.base_epoch += 1;
        self.most_nodes = self.most_nodes.max(self.slots.len() - self.free.len());
        for idx in self.realm_nodes.remove(&cid).unwrap_or_default() {
            let slot = &mut self.slots[idx as usize];
            if let Some(n) = slot.data.take() {
                self.external -= NODE_WEIGHT;
                // (…the `<base>` and `<title>` elements the arena counts going with it)
                if n.is_html_named("base") {
                    self.base_elements = self.base_elements.saturating_sub(1);
                }
                if n.is_html_named("title") {
                    self.title_elements = self.title_elements.saturating_sub(1);
                }
                if n.is_html_named("details") {
                    self.details_elements = self.details_elements.saturating_sub(1);
                }
            }
            if slot.generation < GEN_MAX {
                slot.generation += 1;
                self.free.push(idx);
            }
        }
        // (…and what the arena kept of them by their ids)
        let live = |slots: &[Slot], id: &NodeId| slots.get(id.idx as usize).is_some_and(|s| s.generation == id.generation && s.data.is_some());
        let slots = &self.slots;
        self.parser_form_owners.retain(|id| live(slots, id));
        self.form_past_names.retain(|form, past| {
            past.retain(|(_, el)| live(slots, el));
            live(slots, form) && !past.is_empty()
        });
        self.custom_states.retain(|id, _| live(slots, id));
        self.chosen_files.retain(|id, _| live(slots, id));
        self.walked_lazily.get_mut().retain(|id, _| live(slots, id));
        self.part_styles.get_mut().retain(|(id, _), _| live(slots, id));
        self.custom_validity.retain(|id, _| live(slots, id));
        self.temporal_edits.retain(|id, _| live(slots, id));
        self.text_lines.retain(|id, _| live(slots, id));
        self.script_bases.retain(|id, _| live(slots, id));
        if let Some(texts) = &mut self.script_texts {
            texts.retain(|id, _| live(slots, id));
        }
        self.handler_lines.retain(|id, _| live(slots, id));
        self.adopted_sheets.retain(|id, _| live(slots, id));
        self.text_selections.retain(|id, _| live(slots, id));
        self.svg_timelines.retain(|id, _| live(slots, id));
        self.svg_views.retain(|id, _| live(slots, id));
        self.histories.retain(|id| live(slots, id));
        self.change_baselines.retain(|id, _| live(slots, id));
        self.explicit_elements.retain(|(id, _), _| live(slots, id));
        self.internal_attributes.retain(|id, _| live(slots, id));
        self.previously_focused.retain(|dialog, focused| live(slots, dialog) && live(slots, focused));
        self.nonces.retain(|id, _| live(slots, id));
        self.explicitly_enabled.retain(|id| live(slots, id));
        self.manual_slots.retain(|id, _| live(slots, id));
        self.owner_sheets.retain(|id, _| live(slots, id));
        self.dialog_return_values.retain(|id, _| live(slots, id));
        self.dialog_requests.retain(|id, _| live(slots, id));
        self.iframe_fullscreen.retain(|id| live(slots, id));
        self.media.retain(|id, _| live(slots, id));
        self.media_arrived.retain(|id, _| live(slots, id));
        self.text_tracks.retain(|id| live(slots, id));
        self.preloads.retain(|key, _| live(slots, &key.doc()));
        self.obtains.retain(|_, request| request.doc().is_none_or(|doc| live(slots, &doc)));
        self.link_preloads.retain(|id, _| live(slots, id));
        self.sheet_requests.retain(|id, _| live(slots, id));
        self.video_frames.retain(|id, _| live(slots, id));
        self.canvas_contexts.retain(|id, _| live(slots, id));
        self.images.retain(|id, _| live(slots, id));
        self.lazy_images.retain(|(id, _)| live(slots, id));
        self.element_watchers.retain(|id, _| live(slots, id));
        self.referrer_policies.retain(|doc, _| live(slots, doc));
        self.request_policies.retain(|id, _| live(slots, id));
        self.link_timings.retain(|id, _| live(slots, id));
        self.option_sources.retain(|copy, source| live(slots, copy) && live(slots, source));
        self.popovers.retain(|id| live(slots, id));
        self.open_dialogs.retain(|doc, list| {
            list.retain(|d| live(slots, d));
            live(slots, doc) && !list.is_empty()
        });
        self.checked_radios.retain(|_, ids| {
            ids.retain(|id| live(slots, id));
            !ids.is_empty()
        });
        self.observers.retain(|id| live(slots, id));
    }
}

impl RealmArena {
    // `id` changed in a way a layout walk reads: it and every node its flat subtree is part of — its parent, a shadow
    // root's host, a slotted node's slot, and theirs — are stamped with the current layout epoch, up to the first
    // stamped already, whose own ancestors are too. (…and its `::before` / `::after` boxes, whose styles and text are its
    // to give: a box of an earlier layout's was put back as it had been, whatever its height became)
    pub(crate) fn stamp_change(&self, id: NodeId) {
        self.stir(id);
        self.stamp(id);
    }
    // …to be walked again, and nothing else: what it holds moves no box out of it.
    pub(crate) fn stamp(&self, id: NodeId) {
        self.boxes_moved();
        let epoch = self.layout_epoch.get();
        let generated = self.get(id).into_iter().flat_map(NodeData::generated_boxes);
        for held in generated.filter_map(|b| self.get(b)) {
            held.stamp.set(epoch);
            held.image_boxes(self).filter_map(|image| self.get(image)).for_each(|image| image.stamp.set(epoch));
        }
        // (…up through the parents, what else it is part of aside: most have a parent alone, and nothing to keep)
        let (mut up, mut stack) = (Some(id), Vec::new());
        while let Some(n) = up.take().or_else(|| stack.pop()) {
            let Some(node) = self.get(n) else { continue };
            if node.stamp.get() == epoch {
                continue;
            }
            node.stamp.set(epoch);
            up = node.parent;
            stack.extend(node.host);
            stack.extend(node.assigned_slot);
        }
    }
    // The attributes of `id` that `written` names written: whether what they say of its style — its `style`, or a
    // presentation attribute of an SVG element (its `d` aside, whose path has no unit in it) — may ask (`note_style`).
    fn note_style_attributes(&self, id: NodeId, written: impl Fn(&str) -> bool) {
        let Some(node) = self.get(id).filter(|_| self.generations.get(GEN_CONTAINERS) == 0 || !self.snap_seen.get()) else { return };
        let svg = node.ns == ns!(svg);
        for (name, value) in &node.attributes {
            if (name == "style" || svg && name != "d") && written(name) {
                self.note_style(value);
            }
        }
    }
    // …and one the style engine RESTYLED: stamped, as a write is, and marked to be laid out again with its subtree — the
    // engine decides what a class, a state or a sheet reaches.
    pub(crate) fn note_restyled(&self, id: NodeId) {
        self.mark_restyled(id, |arena| arena.stir(id));
        self.note_felt();
    }
    // …by a change that `stirs` its scrollers, or not (scroll_stirs.rs), and that a pointer that stays may not feel (style.rs
    // `unfelt_change`).
    pub(crate) fn mark_restyled(&self, id: NodeId, stirs: impl FnOnce(&RealmArena)) {
        if crate::svg_geometry::only_drawn(self, id, None) {
            self.drawing_moved();
        } else {
            stirs(self);
            self.stamp(id);
        }
        self.mark_shown(1);
    }
    // The style text `css` is the realm's: what it may ask of a page that asks nothing of it otherwise.
    pub(crate) fn note_style(&self, css: &str) {
        self.generations.note_style(css);
        if !self.snap_seen.get() && crate::scroll_snap::named(css) {
            self.snap_seen.set(true);
        }
    }
    // Whether any style of the realm's may be of a `scroll-snap-type`.
    pub(crate) fn snaps_named(&self) -> bool {
        self.snap_seen.get() || self.sheets.names_snaps
    }
    // Something a geometry read reads moved: its memo is no longer the page's — `boxes_moved` where it may have moved a
    // box, `scrolled` where it moved a scroll offset alone.
    pub(crate) fn boxes_moved(&self) {
        self.boxes_epoch.set(self.boxes_epoch.get() + 1);
        self.scrolled();
    }
    // …or what an `<svg>` draws in the box it has, which places what is anchored to it.
    fn drawing_moved(&self) {
        self.boxes_moved();
        self.content_visibility.drawing_moved();
        self.anchors.moved();
    }
    pub(crate) fn scrolled(&self) {
        self.geometry_epoch.set(self.geometry_epoch.get() + 1);
    }
    // A layout of `root` against `viewport` begins: the boxes it writes are the page's from now on, and no earlier one's.
    pub(crate) fn begin_layout(&mut self, root: NodeId, viewport: [f64; 2]) {
        self.layout_root = Some(root);
        self.viewport = viewport;
        self.layouts += 1;
        self.state.layout_pass = self.layouts;
        self.state.foreign_laid = false;
        self.state.transform_laid = false;
        self.state.grid_tracks.clear();
        self.state.column_gaps.clear();
        self.state.tall_glyphs.clear();
        self.state.unhung.clear();
        self.state.on_first_line.clear();
        self.state.block_runs.clear();
        self.state.stitched.clear();
        self.state.content_visibility.keep_left_out(std::iter::empty());
        self.boxes_moved();
    }
    // Whether node `id` holds a scroll offset from now on: with any that does, a rendering update lays the document out for a
    // change that may move it (scroll_stirs.rs).
    pub(crate) fn note_scrolled_node(&mut self, id: NodeId, scrolled: bool) {
        match self.scrolled_nodes.iter().position(|&n| n == id) {
            None if scrolled => self.scrolled_nodes.push(id),
            Some(at) if !scrolled => {
                self.scrolled_nodes.remove(at);
            }
            _ => return,
        }
        self.note_observers();
    }
    // The start of a layout walk: the epoch it walks at, the clock moved on past it.
    pub(crate) fn begin_layout_walk(&self) -> u64 {
        let walked = self.layout_epoch.get();
        self.layout_epoch.set(walked + 1);
        walked
    }
    // The live node for `id`, or None if the slot was freed / reused (its gen moved past id.generation) or the
    // index is out of range. The one deref both the ops and the matcher route through.
    pub(crate) fn get(&self, id: NodeId) -> Option<&NodeData> {
        let slot = self.slots.get(id.idx as usize)?;
        if slot.generation == id.generation {
            slot.data.as_ref()
        } else {
            None
        }
    }
    // A write to the node: it moves `mutations`, which the memos of the arena key on, and stamps its flat subtree's
    // change for the layout walk (`stamp_change`).
    pub(crate) fn get_mut(&mut self, id: NodeId) -> Option<&mut NodeData> {
        self.mutations += 1;
        self.stamp_change(id);
        self.get_mut_quietly(id)
    }
    // …and one of what a layout walk reads through the element's STYLE alone — a class, a declaration, a hover
    // (`attribute_reads_state`, `POINTER_STATES`) — whose change the style engine stamps where the restyle comes to one
    // (`note_restyled`), so a class no rule names lays nothing out again. But an element with a generated box
    // (no element-backed one) is stamped as any: that one's text may read the attribute (`attr()`), and its `::marker`
    // style is kept by the stamp (`counters::marker_style`).
    pub(crate) fn get_mut_styled(&mut self, id: NodeId) -> Option<&mut NodeData> {
        let boxes = self.get(id)?.pseudo_boxes.as_ref();
        if boxes.is_some_and(|boxes| boxes.iter().enumerate().any(|(which, b)| b.is_some() && !is_element_backed(which))) {
            return self.get_mut(id);
        }
        self.mutations += 1;
        self.get_mut_quietly(id)
    }
    // …the write of the attribute `name`: no layout walk's to read where an `<svg>` only draws by it.
    fn get_mut_attribute(&mut self, id: NodeId, name: &str) -> Option<&mut NodeData> {
        // (…a control's `form` written resets its form owner, the parser's gone)
        if name == "form" && self.parser_form_owners.get(id).is_some() && !self.get(id).is_some_and(|n| n.is_html_named("img")) {
            self.set_parser_form_owner(id, None);
        }
        // (…a `title` being drawn by an image button alone: walk.rs `fallback_text`)
        let undrawn = || name == "title" && self.get(id).is_some_and(|n| !n.is_html_named("input"));
        if !attribute_reads_state(name) || undrawn() {
            self.get_mut_styled(id)
        } else if crate::svg_geometry::only_drawn(self, id, Some(name)) {
            self.mutations += 1;
            self.drawing_moved();
            self.get_mut_quietly(id)
        } else {
            self.get_mut(id)
        }
    }
    // What its animation elements show of the element `id` is `shown` from now on: each attribute of it that moved as one
    // written is — of the elements that name it by a class, with the engine told ahead.
    pub(crate) fn show_animated(&mut self, engine: Option<&mut crate::style::StyleEngine>, id: NodeId, shown: Option<crate::smil::WithCopies<crate::smil::Shown>>) {
        let Some(n) = self.get(id) else { return };
        if n.shown.as_deref() == shown.as_ref() {
            return;
        }
        let was = n.shown.as_deref().cloned().unwrap_or_default();
        let is = shown.clone().unwrap_or_default();
        let names = was.own.attributes.iter().chain(&is.own.attributes).map(|(name, _)| name.as_str());
        let mut moved: Vec<&str> = names.filter(|name| was.map(|shown| shown.attribute(name)) != is.map(|shown| shown.attribute(name))).collect();
        moved.sort_unstable();
        moved.dedup();
        // (…a motion drawn by as a `transform`)
        if was.map(|shown| shown.motion) != is.map(|shown| shown.motion) && !moved.contains(&"transform") {
            moved.push("transform");
        }
        if moved.contains(&"class") {
            before_attribute_write(self, engine, id, &["class"]);
        }
        for name in moved {
            if let Some(n) = self.get_mut_attribute(id, name) {
                n.attr_changed(Some(name));
            }
        }
        if let Some(n) = self.get_mut_quietly(id) {
            let linked = n.is_hyperlink();
            n.shown = shown.map(Box::new);
            if n.is_hyperlink() != linked {
                self.note_state_of(id);
            }
        }
        self.mark_retargeted(&[id]);
    }
    // The element `id`'s namespace prefix becomes `prefix` (and its exact units `units`, where it carries a lone
    // surrogate).
    pub(crate) fn set_prefix(&mut self, id: NodeId, prefix: Option<String>, units: Option<Vec<u16>>) {
        let Some(n) = self.get_mut(id) else { return };
        let exact = units.or_else(|| n.name_u16.as_ref().and(prefix.as_ref()).map(|p| p.encode_utf16().collect()));
        if let Some(name) = n.name_u16.as_mut() {
            name.prefix = exact;
        } else if let Some(units) = exact {
            n.name_u16 = Some(Box::new(ExactName {
                local: n.local_name.encode_utf16().collect(),
                ns: n.ns.encode_utf16().collect(),
                prefix: Some(units),
            }));
        }
        n.prefix = prefix.map(String::into_boxed_str);
    }
    // …and one that does not — a layout pass writing its boxes: a box is no input to any of those memos, and a pass
    // writing one per node would throw them all away every time.
    pub(crate) fn get_mut_quietly(&mut self, id: NodeId) -> Option<&mut NodeData> {
        let slot = self.slots.get_mut(id.idx as usize)?;
        if slot.generation == id.generation {
            slot.data.as_mut()
        } else {
            None
        }
    }

    // Put `data` in a free slot (reusing a recycled index when one is listed, else growing), returning
    // its NodeId at the slot's CURRENT generation. A recycled slot's gen was already bumped at free.
    pub(crate) fn alloc(&mut self, mut data: NodeData) -> NodeId {
        self.mutations += 1;
        if data.is_html_named("base") {
            self.base_elements += 1;
        }
        if data.is_html_named("title") {
            self.title_elements += 1;
        }
        if data.is_html_named("details") {
            self.details_elements += 1;
        }
        let marker = crate::content_patching::is_marker(&data);
        self.external += NODE_WEIGHT;
        data.stamp.set(self.layout_epoch.get());
        let list = self.realm_nodes.entry(data.realm).or_default();
        data.realm_pos = list.len() as u32;
        let idx = self.free.pop().unwrap_or(self.slots.len() as u32);
        list.push(idx);
        let id = if (idx as usize) < self.slots.len() {
            let slot = &mut self.slots[idx as usize];
            slot.data = Some(data);
            NodeId { idx, generation: slot.generation }
        } else {
            let idx = self.slots.len() as u32;
            // The index must fit in INDEX_BITS or it would overflow into the generation bits when packed
            // (to_f64), silently ALIASING a different node — the very corruption this arena prevents. The
            // ceiling (~67M live slots in one realm) is astronomically above any real page, so this is a
            // loud dev-time tripwire on a can't-happen breach, not a production branch.
            debug_assert!((idx as i64) <= INDEX_MASK, "arena index overflowed INDEX_BITS ({idx} > {INDEX_MASK})");
            self.slots.push(Slot { generation: self.first_generation, data: Some(data) });
            NodeId { idx, generation: self.first_generation }
        };
        if marker {
            self.note_marker(id);
        }
        id
    }
    // Take slot `idx`'s node out of its realm's list (the last one moved into its place).
    fn unlist(&mut self, idx: u32) {
        let Some((realm, pos)) = self.slots[idx as usize].data.as_ref().map(|n| (n.realm, n.realm_pos as usize)) else { return };
        let Some(list) = self.realm_nodes.get_mut(&realm) else { return };
        list.swap_remove(pos);
        if let Some(&moved) = list.get(pos) {
            if let Some(n) = self.slots[moved as usize].data.as_mut() {
                n.realm_pos = pos as u32;
            }
        }
    }

    // Free `id`'s slot: drop the node, bump the gen (so every surviving reference — the JS nid, an
    // attrsView holder, a stale tree edge — now reads absent), and list the index for reuse. A gen at
    // the pack ceiling RETIRES the slot instead (dropped but not recycled) so its index can never be
    // handed out with a gen that would collide with an outstanding reference; a no-op if `id` is
    // already stale (double-free / a FinalizationRegistry callback for a slot resetArena already
    // recycled). Idempotent and safe against any wire id.
    pub(crate) fn free_node(&mut self, id: NodeId) {
        let Some(slot) = self.slots.get_mut(id.idx as usize) else {
            return;
        };
        if slot.generation != id.generation || slot.data.is_none() {
            return;
        }
        self.mutations += 1;
        if self.get(id).is_some_and(|n| n.plain_attr("id").is_some()) {
            self.id_epoch += 1;
        }
        if self.get(id).is_some_and(|n| n.is_html_named("base")) {
            self.base_elements = self.base_elements.saturating_sub(1);
            self.base_epoch += 1;
        }
        if self.get(id).is_some_and(|n| n.is_html_named("title")) {
            self.title_elements = self.title_elements.saturating_sub(1);
        }
        if self.get(id).is_some_and(|n| n.is_html_named("details")) {
            self.details_elements = self.details_elements.saturating_sub(1);
        }
        if self.get(id).is_some_and(crate::content_patching::is_marker) {
            self.markers.forget(id);
        }
        self.id_index.get_mut().forget(id);
        self.ce_reactions.forget_node(id);
        // (…and what a focused text control armed for its blur)
        if !self.frame_navigations.is_empty() {
            self.frame_navigations.forget(id);
        }
        if !self.document_states.is_empty() {
            self.document_states.forget(id);
        }
        if !self.toggle_tasks.is_empty() {
            self.toggle_tasks.forget(id);
        }
        if !self.selected_coordinates.is_empty() {
            self.selected_coordinates.forget(id);
        }
        if !self.list_boxes.is_empty() {
            self.list_boxes.forget(id);
        }
        self.forget_made_sheet(id);
        if !self.change_baselines.is_empty() {
            self.change_baselines.remove(&id);
        }
        // (…and a link's or a sheet owner's fetches: what its preload plan, its sheet's readers and its entries kept)
        if !self.sheet_requests.is_empty() {
            self.sheet_requests.remove(&id);
        }
        if !self.link_preloads.is_empty() {
            self.link_preloads.remove(&id);
        }
        if !self.link_timings.is_empty() {
            self.link_timings.remove(&id);
        }
        // (…and a select whose `<selectedcontent>` waited for the agent's microtask)
        if !self.pending_selected_content.is_empty() {
            self.pending_selected_content.retain(|&n| n != id);
        }
        // (…and a copy of an option, or an option it is of)
        if !self.option_sources.is_empty() {
            self.option_sources.retain(|&copy, &mut source| copy != id && source != id);
        }
        // (…and a `selectionchange` scheduled at it, whose task went with its realm)
        if !self.selection_change_scheduled.is_empty() {
            self.selection_change_scheduled.retain(|&(_, n)| n != id);
        }
        // (…and the elements set as its references, and its internal content attribute map)
        self.forget_all_explicit_elements(id);
        // (…and an open dialog's or a showing popover's close watcher)
        if !self.element_watchers.is_empty() {
            self.destroy_element_close_watcher(id);
        }
        if !self.nonces.is_empty() {
            self.nonces.remove(&id);
        }
        if !self.text_lines.is_empty() {
            self.text_lines.remove(&id);
        }
        if !self.script_bases.is_empty() {
            self.script_bases.remove(&id);
        }
        if let Some(texts) = &mut self.script_texts {
            texts.remove(&id);
        }
        if !self.handler_lines.is_empty() {
            self.handler_lines.remove(&id);
        }
        if !self.explicitly_enabled.is_empty() {
            self.explicitly_enabled.remove(&id);
        }
        if !self.manual_slots.is_empty() {
            self.manual_slots.remove(&id);
        }
        if !self.owner_sheets.is_empty() {
            self.owner_sheets.remove(&id);
        }
        if !self.dialog_return_values.is_empty() {
            self.dialog_return_values.remove(&id);
        }
        if !self.dialog_requests.is_empty() {
            self.dialog_requests.remove(&id);
        }
        if !self.iframe_fullscreen.is_empty() {
            self.iframe_fullscreen.remove(&id);
        }
        if !self.media.is_empty() {
            self.media.remove(&id);
            self.media_arrived.remove(&id);
            self.video_frames.remove(&id);
        }
        self.landings.forget(id);
        self.text_tracks.forget(id);
        if !self.canvas_contexts.is_empty() {
            self.canvas_contexts.remove(&id);
        }
        if !self.form_past_names.is_empty() {
            self.form_past_names.remove(&id);
            for past in self.form_past_names.values_mut() {
                past.retain(|&(_, el)| el != id);
            }
        }
        if !self.images.is_empty() {
            self.images.remove(&id);
        }
        self.popovers.forget(id);
        self.anchors.forget(id);
        self.timeline_names.forget(id);
        self.scroll_states.forget(id);
        self.content_visibility.forget(id);
        if !self.open_dialogs.is_empty() {
            self.open_dialogs.remove(&id);
            for list in self.open_dialogs.values_mut() {
                list.retain(|&d| d != id);
            }
        }
        // (…and a checked radio's entry, under its name)
        if !self.checked_radios.is_empty() {
            if let Some(name) = self.get(id).filter(|n| n.is_html_named("input")).and_then(|n| n.plain_attr_units("name")) {
                self.checked_radios.retain(|(n, _), ids| {
                    if *n == name {
                        ids.retain(|&o| o != id);
                    }
                    !ids.is_empty()
                });
            }
        }
        self.unlist(id.idx);
        let slot = &mut self.slots[id.idx as usize];
        let (assigned_slot, pseudo_boxes) = slot.data.as_mut().map_or((None, None), |n| (n.assigned_slot, n.pseudo_boxes.take()));
        slot.data = None;
        self.external -= NODE_WEIGHT;
        if slot.generation < GEN_MAX {
            slot.generation += 1;
            self.free.push(id.idx);
        }
        if !self.parser_form_owners.is_empty() {
            self.parser_form_owners.remove(id);
        }
        if !self.svg_timelines.is_empty() {
            self.svg_timelines.remove(&id);
        }
        if !self.svg_views.is_empty() {
            self.svg_views.remove(&id);
        }
        if !self.text_selections.is_empty() {
            self.text_selections.remove(&id);
        }
        if !self.histories.is_empty() {
            self.histories.forget(id);
        }
        if !self.custom_states.is_empty() {
            self.custom_states.remove(&id);
        }
        if !self.chosen_files.is_empty() {
            self.chosen_files.remove(&id);
        }
        if !self.walked_lazily.get_mut().is_empty() {
            self.walked_lazily.get_mut().remove(&id);
        }
        if !self.part_styles.get_mut().is_empty() {
            for which in [CHECKMARK, PICKER_ICON] {
                self.part_styles.get_mut().remove(&(id, which));
            }
        }
        if !self.content_images.get_mut().is_empty() {
            self.content_images.get_mut().remove(&id);
        }
        if !self.last_selected.get_mut().is_empty() {
            self.last_selected.get_mut().remove(&id);
        }
        if !self.first_letters.get_mut().is_empty() {
            self.first_letters.get_mut().remove(&id);
        }
        if !self.custom_validity.is_empty() {
            self.custom_validity.remove(&id);
        }
        if !self.temporal_edits.is_empty() {
            self.temporal_edits.remove(&id);
        }
        if !self.adopted_sheets.is_empty() {
            self.adopted_sheets.remove(&id);
        }
        self.observers.forget(id);
        // …and the slot it was assigned to no longer lists it: a change to the slot's flat children.
        if let Some(s) = assigned_slot.and_then(|s| self.get_mut(s)) {
            s.assigned.retain(|&n| n != id);
        }
        // …and its generated boxes' slots go with it: a `::before` / `::after` is no node of its own, held by nothing but
        // its element (`link_generated`)
        for b in pseudo_boxes.into_iter().flat_map(|boxes| *boxes).flatten() {
            self.free_node(b);
        }
    }

    // Drop every node, bumping each occupied slot's gen and listing it for reuse. This is the per-page
    // reset (a navigation) — NOT a Vec clear: bumping (rather than restarting gens from 0) means a
    // detached element from the previous page, still held across the navigation, carries a nid whose
    // gen no longer matches, so it reads absent instead of ALIASING whichever new-page node reused its
    // index. Growth stays bounded because the freed indices feed the next page's allocations.
    // A page load in the realm it holds the state of: that state, and what the style engine kept on the realm's nodes —
    // the engine starts the page afresh (`StyleEngine::reset`). The nodes stay: a node the old page's script still
    // holds, or that the new page reuses, is a node yet; the rest go as V8 collects them (node_handle.rs).
    fn reset(&mut self) {
        let cur = self.cur;
        self.forget_preferred_sets(cur);
        // (…nor is there anything of it to undo: the nodes its history holds)
        let slots = &self.slots;
        self.histories.retain(|&id| live_node_realm(slots, id).is_some_and(|realm| realm != cur));
        self.focus = None;
        self.focus_start = None;
        self.hover = None;
        self.hover_lost = false;
        self.pointed = None;
        self.pointed_at = None;
        self.look_asked = false;
        self.follows_scrolls.set(false);
        self.timelines_looked = None;
        self.last_hit = None;
        self.tree_order = Default::default();
        self.active = None;
        self.hover_controls.clear();
        self.active_controls.clear();
        self.target = None;
        self.load_scrolled = None;
        self.placed_frames.clear();
        // (…what the old page's parse changed has no pass left to correct: the next page's are kept from its first)
        self.parsed = Default::default();
        // (…nor is a list of scripts to execute after the old page's parse, one it left before its end, the new one's)
        self.parser_list.clear();
        self.parser_waited = false;
        self.parser_decided.clear();
        // (…nor its script fetches, which land in no document now (the host's slots left to the session's end) — its parse's
        // speculative places its own, `parserBegins`, which the new parse takes before this runs)
        self.script_fetches = Default::default();
        self.script_lists.reset();
        self.render_blocking = Default::default();
        self.paint_timing = Default::default();
        // (…nor its module map: the new document's is its own)
        self.modules = Default::default();
        // (…nor what the old page planned for its navigable, which the host took or let go — and the form it held with it)
        self.navigation_plan = Default::default();
        self.laid_out_at = None;
        self.images_media = self.generations.get(GEN_MEDIA);
        self.layout_counts = Default::default();
        self.generations.set(GEN_CONTAINERS, 0);
        self.form_facts.get_mut().clear();
        self.directionality.get_mut().1.clear();
        self.sheets.reset();
        self.registered_properties.clear();
        self.content_visibility.reset();
        *self.css_images.get_mut() = Default::default();
        *self.float_shapes.get_mut() = Default::default();
        self.timed_resources.clear();
        self.landings = Default::default();
        self.sprites = Default::default();
        self.faces_handed = None;
        // (…in place: the style engine holds the same table, and outlives the page)
        self.faces.with(|faces| *faces = Default::default());
        self.mutations += 1;
        for &i in self.realm_nodes.get(&self.cur).into_iter().flatten() {
            if let Some(node) = self.slots[i as usize].data.as_mut() {
                node.style.take();
            }
        }
    }

    // `id`'s subtree moves between trees, or within one: the id maps (collections.rs `IdIndex`) are stale where it holds
    // an element with an id — an id joins or leaves a tree, or moves in its order — and NOT otherwise, so a page appending
    // id-less nodes one by one between named-access reads (`d.appendChild(…)` in a loop, `d` the window's named property)
    // keeps one map, where each append threw it away and each read walked the whole tree.
    // (…and no walk where no map is made: the walks' answers keep nothing)
    // …and `id`'s subtree moving, a `<base>` among it: the base epoch moved (no walk where the arena holds none).
    fn bases_moved(&mut self, id: NodeId) {
        if self.base_elements == 0 {
            return;
        }
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            let Some(node) = self.get(n) else { continue };
            if node.is_html_named("base") {
                self.base_moves();
                self.base_epoch += 1;
                return;
            }
            stack.extend(node.children.iter().copied());
        }
    }
    fn ids_moved(&mut self, id: NodeId) {
        if self.id_index.borrow().is_empty() {
            return;
        }
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            let Some(node) = self.get(n) else { continue };
            if node.kind == NodeKind::Element && node.plain_attr("id").is_some() {
                self.id_epoch += 1;
                return;
            }
            stack.extend(node.children.iter().copied());
        }
    }

    // Append `child` at the end of `parent`'s children, recording its position so prev/next-sibling
    // nav is O(1). The one place children are linked (create / import), so a position can never drift
    // from the list.
    pub(crate) fn link_child(&mut self, parent: NodeId, child: NodeId) {
        let (pos, first) = match self.get(parent) {
            Some(p) => (p.children.len(), p.first_position),
            None => return,
        };
        if let Some(p) = self.get_mut(parent) {
            p.children.push(child);
        }
        if let Some(c) = self.get_mut(child) {
            c.position = first + pos as i64;
        }
        self.relink(parent, pos.saturating_sub(1), usize::MAX);
        self.details_child_inserted(parent, child);
        self.keep_transition_tree(parent);
    }

    // The handles' tree edges for `parent`'s children from `from` on (`node_handle::relink`).
    fn relink(&self, parent: NodeId, from: usize, to: usize) {
        let Some(p) = self.get(parent) else { return };
        crate::node_handle::relink(Some(&p.link), &p.children, from, to, |k| self.get(k).map(|n| &n.link));
    }
    // For verify mode: where `id`'s handle's edges disagree with the slot's tree — its parent (a root's owner), its first
    // child, its next sibling and the tree it owns, each the one the slot has where that one has a handle too — or where
    // its position does not find it in its parent's list; else None.
    pub(crate) fn edge_mismatch(&self, id: NodeId) -> Option<String> {
        let n = self.get(id)?;
        // (…and its position, handle or none, where it is listed: its parent's list holds it at the index it says)
        if let Some(p) = n.parent.and_then(|p| self.get(p)) {
            if n.index_in(p).and_then(|i| p.children.get(i)) != Some(&id) && p.children.contains(&id) {
                return Some(format!("position {} under first {}, listed at {:?}", n.position, p.first_position, p.children.iter().position(|&c| c == id)));
            }
        }
        let got = crate::node_handle::edges(&n.link)?;
        let handled = |k: NodeId| self.get(k).is_some_and(|d| crate::node_handle::edges(&d.link).is_some());
        let parent = n.parent.or(n.host).or(n.template_host).filter(|&p| handled(p));
        let first = n.children.first().copied().filter(|&c| handled(c));
        let next = n.parent.and_then(|p| self.get(p)).and_then(|p| n.index_in(p).and_then(|i| p.children.get(i + 1)).copied()).filter(|&c| handled(c));
        let owned = n.shadow_root.or(n.template_content).filter(|&c| handled(c));
        let want = [parent, first, next, owned];
        (got != want).then(|| format!("handle edges {got:?}, tree {want:?}"))
    }
    // `id`'s handle is `link`: its edges written where it is — under its parent, and over its children.
    pub(crate) fn set_link(&mut self, id: NodeId, link: crate::node_handle::Link) {
        let at = self.child_index(id);
        let Some(node) = self.get_mut_quietly(id) else { return };
        node.link = link;
        let parent = node.parent;
        match parent {
            Some(p) => self.relink(p, at.saturating_sub(1), usize::MAX),
            // (…a root here: whatever tree the handle was in before is no edge of it now)
            None => crate::node_handle::unlink(&self.get(id).expect("the node just linked").link),
        }
        self.relink(id, 0, usize::MAX);
        // …and the trees it owns, or is owned by
        self.reown(id);
    }

    // A new node, appended to `parent` when that is live (a stale parent nid leaves it a detached root).
    // (A node made in place under `parent` is linked with none of DOM "insert"'s steps — `insert_nodes`' slot and
    // insertion steps — which a node made for a parse or a clone and then inserted gets: the bindings make every node
    // with no parent.)
    pub(crate) fn create(&mut self, data: NodeData, parent: Option<NodeId>) -> NodeId {
        self.direction_sources |= notes_direction(&data);
        self.inert_sources |= notes_inert(&data);
        self.editing_sources |= notes_editing(&data);
        if data.kind == NodeKind::Element && data.plain_attr("autofocus").is_some() {
            self.autofocus.note_source();
        }
        let parent = parent.filter(|&p| self.get(p).is_some());
        if parent.is_some() {
            self.state_epoch += 1;
        }
        let details = data.is_html_named("details");
        let id = self.alloc(NodeData { parent, realm: self.cur, ..data });
        if details {
            self.make_details_content(id);
        }
        if let Some(p) = parent {
            // (…a node made in place — the one move whose detach has not walked it: `insert_child`'s did)
            self.ids_moved(id);
            self.bases_moved(id);
            self.link_child(p, id);
        }
        id
    }

    // The slot of `el`'s generated box `which` (`BEFORE`, `AFTER`, `MARKER`…), made the first time it renders
    // and kept for the element's life, in its realm: no part of the DOM, and no object holds it — it is freed with its
    // element (`free_node`), and adopted with it — but a box like any other, which the walk names its record by and the
    // geometry keeps.
    pub(crate) fn link_generated(&mut self, el: NodeId, which: usize) -> NodeId {
        if let Some(at) = self.get(el).and_then(|n| n.pseudo_box(which)).filter(|&b| self.get(b).is_some()) {
            return at;
        }
        let at = self.generated_slot(el, which);
        if let Some(node) = self.get_mut_quietly(el) {
            node.pseudo_boxes.get_or_insert_default()[which] = Some(at);
        }
        at
    }
    // …and the slots of the `count` images in it, each linked to the one before it (`NodeData::image_boxes`).
    pub(crate) fn link_images(&mut self, holder: NodeId, count: usize) {
        let mut last = holder;
        for _ in 0..count {
            last = match self.get(last).and_then(|n| n.pseudo_box(IMAGE)).filter(|&at| self.get(at).is_some()) {
                Some(at) => at,
                None => {
                    let at = self.generated_slot(holder, IMAGE);
                    if let Some(node) = self.get_mut_quietly(last) {
                        node.pseudo_boxes.get_or_insert_default()[IMAGE] = Some(at);
                    }
                    at
                }
            };
        }
    }
    fn generated_slot(&mut self, el: NodeId, which: usize) -> NodeId {
        let name = format!("::{}", GENERATED_NAMES[which]);
        let realm = self.get(el).map_or(self.cur, |n| n.realm);
        self.alloc(NodeData {
            local_name: LocalName::from(name.as_str()),
            ns: ns!(html),
            realm,
            // (…an element-backed one's parent, which has it for no child: the events and the states of what is in it go on
            // there)
            parent: is_element_backed(which).then_some(el),
            generated_of: Some((el, which as u8)),
            ..NodeData::of_kind(NodeKind::Element, Vec::new())
        })
    }
    // …and let go of, one the element has no more.
    pub(crate) fn unlink_generated(&mut self, el: NodeId, which: usize) {
        let taken = self.get_mut_quietly(el).and_then(|node| node.pseudo_boxes.as_mut()?[which].take());
        taken.into_iter().for_each(|at| self.free_node(at));
    }

    // An observable change the engine made — an element's checkedness or selectedness written, a radio group's others
    // unchecked, a form owner reset, a control's value reset with its type, the realm's URL, the marks a parse left for
    // the next layout pass — the settle generation moved (Capybara's settle and the memos of what is shown key on it, as
    // on the tree's) and a rendering update's observations asked for.
    // (…of what may lay a box out anew with no restyle: a select's selectedness, which its width may go by)
    pub(crate) fn note_state_changed(&mut self) {
        self.note_changed();
        self.note_felt();
    }
    // …one that moves no box by itself: an attribute's whose rules alone may (attributes.rs `felt_by_rules_alone`).
    pub(crate) fn note_changed(&mut self) {
        for which in [GEN_SETTLE, GEN_TREE, GEN_NODES] {
            self.generations.bump(which);
        }
        self.observers.note_observations(self.cur);
    }

    // …and what one shows moved too: `subtrees` boxes and what is under them to be laid out again — each a SUBTREE mark,
    // which the diagnostics count (`hostSteps.subtreeMarks`). Each in the realm whose tree the node is in, whose memos of it
    // key on its generations (a node another realm's code writes: an adopted one).
    pub(crate) fn note_shown_changed(&mut self, subtrees: u32) {
        self.mark_shown(subtrees);
        self.note_state_changed();
    }
    // …the marks alone, for a change no settle follows: what an animation's set moved — none that a pointer feels, which hears
    // of the restyle that moves a box (`note_restyled`).
    pub(crate) fn mark_shown(&self, subtrees: u32) {
        self.generations.bump_by(GEN_SUBTREE_MARKS, subtrees);
        self.generations.bump(GEN_DIRTY);
    }
    // A change that may have moved a box, which a pointer that stays is told of (pointer.rs `places`): any observable one, and
    // any of the layout's dirty marks, but those of an animation that moves none, of an attribute that its rules alone read, and
    // of a node that lays nothing out (mutation.rs `lays_out`).
    pub(crate) fn note_felt(&self) {
        self.felt.update(|n| n.wrapping_add(1));
    }
    // …those of `retargeted`, the elements whose animations' properties a style flush changed (a CSS animation made or
    // let go, an effect moved) in something a layout reads: each one in a tree a document roots — its own or a shadow tree
    // of it — with its subtree.
    pub(crate) fn mark_retargeted(&self, retargeted: &[NodeId]) {
        let shown = retargeted.iter().filter(|&&n| self.get(self.shadow_including_root(n)).is_some_and(|r| r.kind == NodeKind::Document)).count();
        if shown > 0 {
            self.mark_shown(shown as u32);
        }
    }

    // Whether each realm's focused area has NOT the focus (navigables.rs `on_focus_chain`), for `:focus` (HTML §4.16.3:
    // "it is not itself a navigable container; and … it is one of the elements listed in the current focus chain of the
    // top-level traversable"): a document's focused area stays its own when the focus goes elsewhere (the focus update
    // steps designate only the new chain's), and matches only while its document is on the chain and it is no container
    // of a document that is.
    pub(crate) fn refresh_focus_hidden(&mut self) {
        let realms: Vec<i32> = std::iter::once(self.cur).chain(self.parked.keys().copied()).collect();
        for realm in realms {
            let focus = self.realm_state(realm).and_then(|st| st.focus);
            let hidden = !self.on_focus_chain(realm) || focus.is_some_and(|f| self.frame_realm(f).is_some());
            let Some(st) = self.realm_state_mut(realm) else { continue };
            if st.focus_hidden != hidden {
                st.focus_hidden = hidden;
                st.state_epoch += 1;
                if let Some(f) = focus {
                    let epoch = st.state_epoch;
                    st.pointer_marks.note(epoch, f);
                }
                // (…which the arena's memo of each element's state keys on too)
                self.mutations += 1;
                self.generations.bump(crate::dom::GEN_STYLE_STATE);
            }
        }
    }
    // `id`'s state bits become `bits`. The realm's focused and hovered element is whichever carries that bit last.
    pub(crate) fn set_state(&mut self, id: NodeId, mut bits: u32) {
        self.state_epoch += 1;
        let Some(had) = self.get(id).map(|n| n.state) else { return };
        if bits & STATE_TOP_LAYER != 0 {
            bits &= !STATE_LEAVING_TOP_LAYER;
        } else if had & STATE_TOP_LAYER != 0 && self.may_linger(id) {
            bits |= STATE_LEAVING_TOP_LAYER;
        }
        let pointed = (had ^ bits) & !POINTER_STATES == 0;
        let Some(node) = (if pointed { self.get_mut_styled(id) } else { self.get_mut(id) }) else { return };
        let (entered, left) = (bits & !had, had & !bits);
        node.state = bits;
        self.editing_sources |= bits & STATE_DESIGN_MODE != 0;
        // (…what a dynamic pseudo-class reads moved: the style-state generation the memos of what it shows key on —
        // whoever wrote it, a click's activation, a script's `.checked`, the selectedness algorithm, focus — and where it
        // is a control's checkedness or an option's selectedness, what a form submits and a select shows: an observable
        // change, as a tree's is, which a focus or a hover is not)
        if had != bits {
            self.generations.bump(GEN_STYLE_STATE);
        }
        if (had ^ bits) & (STATE_CHECKED | STATE_CHECKED_DIRTY | STATE_SELECTED) != 0 {
            self.note_state_changed();
        }
        if bits & !had & STATE_SELECTED != 0 {
            self.reveal_option(id);
        }
        let state = &mut self.state;
        for (bit, slot) in [(STATE_FOCUSED, &mut state.focus), (STATE_HOVERED, &mut state.hover), (STATE_ACTIVE, &mut state.active)] {
            if bits & bit != 0 {
                *slot = Some(id);
            } else if *slot == Some(id) {
                *slot = None;
            }
        }
        // (…the starting point where the focus moves to it — not at every write of another bit of the element it is on,
        // which would take back a starting point moved since: the start a Tab past the last left)
        let focus_moved = (had ^ bits) & STATE_FOCUSED != 0;
        if focus_moved && bits & STATE_FOCUSED != 0 {
            state.focus_start = Some(crate::focus::StartingPoint::Node(id));
        } else if focus_moved {
            if let Some(edit) = self.temporal_edits.get_mut(&id) {
                edit.leave();
            }
        }
        // (…and a dialog shown modally or a popover shown goes on top of the top layer, one closed or hidden out of it)
        let was_top = had & STATE_TOP_LAYER != 0;
        if was_top != (bits & STATE_TOP_LAYER != 0) || left & STATE_LEAVING_TOP_LAYER != 0 {
            if bits & STATE_LEAVING_TOP_LAYER == 0 {
                state.top_layer.retain(|&m| m != id);
            }
            if bits & STATE_TOP_LAYER != 0 {
                state.top_layer.push(id);
            }
            // (…which says what is over what, and what may place a box anchors place)
            self.generations.bump(GEN_DIRTY);
            self.note_felt();
            self.anchors.moved();
        }
        // (…what it holds relevant to the user at once — but what left the top layer, at the next rendering update)
        if focus_moved || entered & STATE_TOP_LAYER != 0 {
            self.hold_content();
        } else if left & (STATE_TOP_LAYER | STATE_LEAVING_TOP_LAYER) != 0 {
            self.release_content(id);
        }
        let moved = had ^ bits;
        // (…a move of the focus, the hover or the press alone: where it was written, for the style engine to look at what
        // its state reaches — the element and its ancestors — rather than at every element)
        let epoch = self.state.state_epoch;
        if pointed {
            self.state.pointer_marks.note(epoch, id);
        }
        if moved & STATE_HOVERED != 0 {
            let controls = self.state.hover.map_or_else(Vec::new, |h| self.label_controls(h));
            let old = std::mem::replace(&mut self.state.hover_controls, controls);
            self.state.pointer_marks.mark(&old, &self.state.hover_controls);
        }
        if moved & STATE_ACTIVE != 0 {
            let controls = self.state.active.map_or_else(Vec::new, |a| self.label_controls(a));
            let old = std::mem::replace(&mut self.state.active_controls, controls);
            self.state.pointer_marks.mark(&old, &self.state.active_controls);
        }
        // (…and whether a focused area just designated has the focus: its document on the chain, it no container)
        if focus_moved {
            self.refresh_focus_hidden();
        }
    }

    // What a dynamic pseudo-class reads of `id` moved, kept elsewhere than in its state bits: a view transition its document has.
    pub(crate) fn note_state_of(&mut self, id: NodeId) {
        self.state_epoch += 1;
        let epoch = self.state.state_epoch;
        self.state.pointer_marks.note(epoch, id);
        self.get_mut_styled(id);
        self.generations.bump(GEN_STYLE_STATE);
    }

    // A form control's live value written — `units`, or none back to its default — and whether it changed (the state
    // its pseudo-classes read with it: `:placeholder-shown`, `:valid`, …). (…its dirty value flag set by a value,
    // whatever it was: `keep_clean_value` the one write that leaves it false)
    // (…the flag alone a write of the value it holds: nothing a memo or the layout reads)
    pub(crate) fn write_live_value(&mut self, id: NodeId, units: Option<Box<[u16]>>) -> bool {
        let Some(node) = self.get_mut_quietly(id) else { return false };
        node.state &= !STATE_CLEAN_VALUE;
        let same = node.value == units;
        // (…a date's or a time's fields half typed left by the value they made: Chrome, Firefox)
        if !same || units.as_ref().is_none_or(|units| units.is_empty()) {
            self.forget_temporal_numbers(id);
        }
        if same {
            return false;
        }
        let Some(node) = self.get_mut(id) else { return false };
        node.value = units;
        // (…a script's write: the user's edits put the history back, edit_history.rs `edit_value`)
        self.histories.forget(id);
        self.state_epoch += 1;
        self.generations.bump(GEN_STYLE_STATE);
        // (…one of `field-sizing: content` sized by it)
        self.note_felt();
        true
    }

    // The form the parser gave `id`, or none.
    pub(crate) fn set_parser_form_owner(&mut self, id: NodeId, form: Option<NodeId>) {
        let had = match form {
            Some(f) => self.parser_form_owners.insert(id, f),
            None => self.parser_form_owners.remove(id),
        };
        // (…a write that changes nothing — a script's insertion of a control the parser gave none — moves no memo)
        if had != form {
            self.mutations += 1;
            self.state_epoch += 1;
        }
    }
    pub(crate) fn parser_form_owner(&self, id: NodeId) -> Option<NodeId> {
        self.parser_form_owners.get(id)
    }
    // …and the controls it gave `form`.
    pub(crate) fn parser_form_controls(&self, form: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.parser_form_owners.of(form)
    }

    // `id`'s custom states become `states`.
    pub(crate) fn set_custom_states(&mut self, id: NodeId, states: Vec<String>) {
        if self.get(id).is_none() {
            return;
        }
        self.mutations += 1;
        self.state_epoch += 1;
        self.generations.bump(GEN_STYLE_STATE);
        if states.is_empty() {
            self.custom_states.remove(&id);
        } else {
            self.custom_states.insert(id, states);
        }
    }
    // `:state(name)`.
    pub(crate) fn has_custom_state(&self, id: NodeId, name: &str) -> bool {
        self.custom_states.get(&id).is_some_and(|s| s.iter().any(|n| n == name))
    }

    // The document `doc` scrolled to its target fragments (as it stands, then decoded; none: nothing is the target): its
    // target element their indicated part now — and where there is none yet and its parser runs, whatever they indicate
    // until it stops (`settle_target`): HTML "try to scroll to the fragment", tried again while the indicated part is
    // null. (Once found it stops in HTML; here an id moved under a parse still running before it stops is followed.)
    pub(crate) fn set_target(&mut self, doc: NodeId, fragments: Vec<String>) {
        let target = (!fragments.is_empty()).then(|| {
            let element = self.indicated_part(doc, &fragments);
            let tries = element.is_none() && self.document_states.lifecycle(doc).is_parsing();
            DocumentTarget { doc, fragments, element, tries, adopted_out: false }
        });
        if self.target == target {
            return;
        }
        self.mutations += 1;
        self.state_epoch += 1;
        self.generations.bump(GEN_STYLE_STATE);
        self.target = target;
    }
    // Realm `owner`'s target element `id` adopted into the document `into`: its node document is that one now.
    pub(crate) fn target_adopted(&mut self, owner: i32, id: NodeId, into: Option<NodeId>) {
        let Some(target) = self.realm_state_mut(owner).and_then(|s| s.target.as_mut()).filter(|t| t.element == Some(id)) else { return };
        let adopted_out = into != Some(target.doc);
        if target.adopted_out == adopted_out {
            return;
        }
        target.adopted_out = adopted_out;
        self.mutations += 1;
        self.state_epoch += 1;
        self.generations.bump(GEN_STYLE_STATE);
    }
    // What an element of realm `realm` matches moved with no state bit of its own (`set_state`) nor an attribute written: the
    // memos of its states, and its realm's styles, are to be looked at again.
    pub(crate) fn pseudo_class_moved(&mut self, realm: i32) {
        self.mutations += 1;
        if let Some(state) = self.realm_state_mut(realm) {
            state.state_epoch += 1;
            state.generations.bump(GEN_STYLE_STATE);
        }
    }
    // `doc`'s parser stopped (its "the end" begun, or it was aborted): the fragment is tried no more, so the target element is
    // what it indicates now, and stays it.
    pub(crate) fn settle_target(&mut self, doc: NodeId) {
        let Some(target) = self.target.as_ref().filter(|t| t.doc == doc && t.tries) else { return };
        let element = self.indicated_part(doc, &target.fragments);
        if let Some(target) = self.target.as_mut() {
            target.element = element;
            target.tries = false;
        }
    }
    // …but once more, its `DOMContentLoaded` fired, where it indicated nothing (document_scroll.rs `scroll_content_loaded`):
    // whether it indicates an element now, the target from then on.
    pub(crate) fn retry_target(&mut self, doc: NodeId) -> bool {
        let Some(target) = self.target.as_ref().filter(|t| t.doc == doc && t.element.is_none()) else { return false };
        let fragments = target.fragments.clone();
        self.set_target(doc, fragments);
        self.target.as_ref().is_some_and(|t| t.element.is_some())
    }
    // Whether the focus shows its ring (`focus_ring`).
    pub(crate) fn set_focus_ring(&mut self, ring: u8) {
        if self.focus_ring != ring {
            self.mutations += 1;
            self.state_epoch += 1;
            self.focus_ring = ring;
            // (…a state no other generation moves: `:focus-visible` against `:focus` on the same focused element)
            self.generations.bump(GEN_STYLE_STATE);
        }
    }

    // `root` is the shadow root of `host`, delegating focus or not.
    pub(crate) fn set_shadow_host(&mut self, root: NodeId, host: NodeId, init: u8) {
        if self.get(host).is_none() {
            return;
        }
        if let Some(node) = self.get_mut(root) {
            node.host = Some(host);
            node.shadow_init = init;
            self.has_shadow_hosts = true;
            self.state.shadow_hosts = true;
        }
        if let Some(node) = self.get_mut(host) {
            node.shadow_root = Some(root);
        }
        // (…its light children out of the flat tree, a hovered or focused one's `:hover` / `:focus-within` chain with them)
        self.state_epoch += 1;
        self.reown(host);
    }

    // `id` and its ancestors, root first — in its node tree (a shadow root is a root).
    pub(crate) fn chain(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = vec![id];
        while let Some(p) = self.parent_of(*out.last().expect("never empty")) {
            out.push(p);
        }
        out.reverse();
        out
    }
    // Where `a` is against `b` in their node tree — None where they are in different trees.
    pub(crate) fn relation(&self, a: NodeId, b: NodeId) -> Option<Relation> {
        if a == b {
            return Some(Relation::Same);
        }
        let (ca, cb) = (self.chain(a), self.chain(b));
        if ca[0] != cb[0] {
            return None;
        }
        let shared = ca.iter().zip(&cb).take_while(|(x, y)| x == y).count();
        let (Some(&xa), Some(&xb)) = (ca.get(shared), cb.get(shared)) else {
            return Some(if shared == ca.len() { Relation::Ancestor } else { Relation::Descendant });
        };
        let position = |n: NodeId| self.get(n).map_or(0, |d| d.position);
        Some(if position(xa) < position(xb) { Relation::Before } else { Relation::After })
    }
    // …as tree order: an ancestor before what it contains.
    pub(crate) fn tree_order(&self, a: NodeId, b: NodeId) -> Option<std::cmp::Ordering> {
        use std::cmp::Ordering::*;
        self.relation(a, b).map(|r| match r {
            Relation::Same => Equal,
            Relation::Ancestor | Relation::Before => Less,
            Relation::Descendant | Relation::After => Greater,
        })
    }
    // Whether `ancestor` is a shadow-including inclusive ancestor of `id` (a shadow root's host its parent).
    pub(crate) fn shadow_including_ancestor(&self, ancestor: NodeId, id: NodeId) -> bool {
        let mut cur = Some(id);
        while let Some(n) = cur {
            if n == ancestor {
                return true;
            }
            cur = self.parent_of(n).or_else(|| self.get(n).and_then(|d| d.host));
        }
        false
    }
    // Realm `cid`'s document timeline's time: the event loop's (`EventLoop::now`) since the realm's time origin (Web
    // Animations §4.4.2: a document timeline's current time is zero at its document's time origin, as
    // `performance.now()` is) — a frame's made 2 s into the page's read 2,000 ms ahead of its `performance.now()` once
    // the clock was the agent's. (Without the script time `performance.now()` adds: the timeline moves with the
    // rendering updates alone.)
    pub(crate) fn timeline_time(&self, cid: i32) -> f64 {
        let origin = self.realm_state(cid).and_then(|s| s.time_origin).map_or(0.0, |o| o.clock());
        self.event_loop.now() - origin
    }
    // Realm `cid`'s state, whichever realm the arena is in.
    pub(crate) fn realm_state(&self, cid: i32) -> Option<&RealmState> {
        if cid == self.cur { Some(&self.state) } else { self.parked.get(&cid) }
    }
    pub(crate) fn realm_state_mut(&mut self, cid: i32) -> Option<&mut RealmState> {
        if cid == self.cur { Some(&mut self.state) } else { self.parked.get_mut(&cid) }
    }
    // Every realm there is, the entered one first.
    pub(crate) fn realm_ids(&self) -> Vec<i32> {
        std::iter::once(self.cur).chain(self.parked.keys().copied()).collect()
    }
    // …and every realm's, the entered one's first.
    pub(crate) fn realm_states_mut(&mut self) -> impl Iterator<Item = &mut RealmState> {
        std::iter::once(&mut self.state).chain(self.parked.values_mut())
    }
    // The root of `id`'s tree, shadow-including: a shadow root's host is its parent here (not a template's contents':
    // they are a tree of their own). (`root_of`, element_state.rs, is the plain one.)
    pub(crate) fn shadow_including_root(&self, mut id: NodeId) -> NodeId {
        loop {
            id = self.root_of(id);
            match self.get(id).and_then(|n| n.host) {
                Some(h) => id = h,
                None => return id,
            }
        }
    }
    // `template`'s contents are `content` (or none) — and the handles' edges between them.
    pub(crate) fn set_template_content(&mut self, template: NodeId, content: Option<NodeId>) {
        let content = content.filter(|&c| self.get(c).is_some());
        let Some(old) = self.get_mut_quietly(template).map(|t| std::mem::replace(&mut t.template_content, content)) else { return };
        if let Some(old) = old.filter(|&o| Some(o) != content) {
            if let Some(o) = self.get_mut_quietly(old) {
                o.template_host = None;
            }
            self.reown(old);
        }
        if let Some(c) = content.and_then(|c| self.get_mut_quietly(c)) {
            c.template_host = Some(template);
        }
        self.reown(template);
    }
    // The handles' edges between `id` and the tree it owns outside its children (a shadow root, a template's contents)
    // and between `id` and its owner where it is such a tree's root — written from the slots' (`node_handle::own`).
    fn reown(&self, id: NodeId) {
        let Some(n) = self.get(id) else { return };
        let link = |k: Option<NodeId>| k.and_then(|k| self.get(k)).map(|d| &d.link);
        let owned = link(n.shadow_root.or(n.template_content));
        crate::node_handle::own(&n.link, owned);
        if let Some(owned) = owned {
            crate::node_handle::owned_by(owned, Some(&n.link));
        }
        if n.parent.is_none() {
            crate::node_handle::owned_by(&n.link, link(n.host.or(n.template_host)));
        }
    }

    // `slot`'s assigned nodes are `nodes` now; the ones it had and no longer has leave it. Returns the ones it had.
    pub(crate) fn set_assigned_nodes(&mut self, slot: NodeId, nodes: Vec<NodeId>) -> Vec<NodeId> {
        let Some(old) = self.get_mut(slot).map(|s| std::mem::take(&mut s.assigned)) else { return Vec::new() };
        for &n in &old {
            if let Some(node) = self.get_mut(n).filter(|node| node.assigned_slot == Some(slot)) {
                node.assigned_slot = None;
            }
        }
        let nodes: Vec<NodeId> = nodes.into_iter().filter(|&n| self.get(n).is_some()).collect();
        for &n in &nodes {
            if let Some(node) = self.get_mut(n) {
                node.assigned_slot = Some(slot);
            }
        }
        if let Some(s) = self.get_mut(slot) {
            s.assigned = nodes;
        }
        // (…which a `dir=auto` slot's direction reads)
        self.state_epoch += 1;
        old
    }

    // …and of the slots given: those whose nodes changed, and the nodes that came to one or left it — what is between the
    // nodes it begins and ends with as before, so that one added to many is the one looked at.
    pub(crate) fn reassign(&mut self, slots: Vec<(NodeId, Vec<NodeId>)>) -> (Vec<NodeId>, Vec<NodeId>) {
        let (mut changed, mut moved, mut came) = (Vec::new(), Vec::new(), Vec::new());
        for (slot, nodes) in slots {
            let Some(old) = self.get(slot).map(|s| &s.assigned).filter(|old| **old != nodes) else { continue };
            let before = old.iter().zip(&nodes).take_while(|(a, b)| a == b).count();
            let after = old[before..].iter().rev().zip(nodes[before..].iter().rev()).take_while(|(a, b)| a == b).count();
            let left = old[before..old.len() - after].to_vec();
            came.extend(nodes[before..nodes.len() - after].iter().map(|&n| (slot, n)));
            for &n in &left {
                if let Some(node) = self.get_mut(n).filter(|node| node.assigned_slot == Some(slot)) {
                    node.assigned_slot = None;
                }
            }
            moved.extend(left);
            if let Some(s) = self.get_mut(slot) {
                s.assigned = nodes;
            }
            changed.push(slot);
            self.state_epoch += 1;
        }
        for (slot, n) in came {
            if let Some(node) = self.get_mut(n) {
                node.assigned_slot = Some(slot);
            }
            moved.push(n);
        }
        (changed, moved)
    }

    // Take `child` out of its parent's children (its own subtree goes with it).
    pub(crate) fn detach(&mut self, child: NodeId) {
        self.detach_all(&[child]);
    }
    // …and each of `nodes`: a run of one parent's children, in their order, all at once.
    pub(crate) fn detach_all(&mut self, nodes: &[NodeId]) {
        let mut rest = nodes;
        while let Some(&child) = rest.first() {
            let parent = self.get(child).and_then(|n| n.parent);
            let at = self.child_index(child);
            let listed = parent.and_then(|p| self.get(p)).and_then(|p| p.children.get(at..)).unwrap_or_default();
            let count = listed.iter().zip(rest).take_while(|(a, b)| a == b).count();
            // (…one its parent does not list leaves it all the same)
            let (run, after) = rest.split_at(count.max(1));
            self.detach_run(parent, at, count, run);
            rest = after;
        }
    }
    // …`run`, the `listed` children of `parent` from index `at` on.
    fn detach_run(&mut self, parent: Option<NodeId>, at: usize, listed: usize, run: &[NodeId]) {
        self.state_epoch += 1;
        for &child in run {
            self.ids_moved(child);
            self.bases_moved(child);
        }
        let Some(old) = parent else { return };
        self.edge_gen.bump();
        if self.media.contains_key(&old) {
            self.media_children_detached(old, run, at);
        }
        if listed > 0 {
            self.shift_children(old, at, 0, |children| children.remove(at, listed));
            self.details_children_left(old, run);
            self.keep_transition_tree(old);
        }
        for &child in run {
            if let Some(c) = self.get_mut(child) {
                c.parent = None;
                crate::node_handle::unlink(&c.link);
            }
        }
        // (…and the scroll offsets its subtree held go with its boxes: one put back in the tree starts at 0, Chrome's
        // answer for a scroller removed and inserted again — where one only `display: none` keeps its offset)
        if !self.scrolled_nodes.is_empty() {
            self.scroll_anchors.detached(run);
            let run: rustc_hash::FxHashSet<NodeId> = run.iter().copied().collect();
            let (gone, kept): (Vec<NodeId>, Vec<NodeId>) =
                std::mem::take(&mut self.scrolled_nodes).into_iter().partition(|&n| run.contains(&self.shadow_including_root(n)));
            self.scrolled_nodes = kept;
            self.note_observers();
            for n in gone {
                if let Some(node) = self.get_mut_quietly(n) {
                    node.scroll = [0.0; 2];
                }
            }
        }
        // (…and the way each was scrolled by, back at 0 or not)
        if !self.scroll_states.scrolled.is_empty() {
            let mut scrolled = std::mem::take(&mut self.scroll_states.scrolled);
            scrolled.retain(|&n, _| !run.contains(&self.shadow_including_root(n)));
            self.scroll_states.scrolled = scrolled;
        }
    }
    // The scroll offsets held in `root`'s shadow-including subtree, which an atomic move takes along (`moveBefore`).
    pub(crate) fn scrolls_in(&self, root: NodeId) -> Vec<(NodeId, [f64; 2])> {
        let held = self.scrolled_nodes.iter().filter(|&&n| self.shadow_including_ancestor(root, n));
        held.filter_map(|&n| Some((n, self.get(n)?.scroll))).collect()
    }
    // …and as they were, once it is where it goes.
    pub(crate) fn scrolls_kept(&mut self, held: Vec<(NodeId, [f64; 2])>) {
        for (n, scroll) in held {
            if let Some(node) = self.get_mut_quietly(n) {
                node.scroll = scroll;
                self.note_scrolled_node(n, true);
            }
        }
    }
    // `change` made to the list of `parent`'s children at index `at`, where it puts `put` of them, none or all: the
    // positions of those it put and of those on the side that moved are written again — the list starting later, or
    // earlier, where that is the front one — and the edges around the place.
    //
    // Quietly: the index is where to find a child in its parent's list, read by nothing a layout walk or a memo keys on
    // — the change itself is the parent's, which `get_mut` stamped. Stamped as a change of each, every sibling after a
    // removed child was walked again rather than spliced back (a 400-item list, `remove()` of the 200th: 203 records
    // walked, 3 once it is not).
    fn shift_children(&mut self, parent: NodeId, at: usize, put: usize, change: impl FnOnce(&mut ChildList) -> Shift) {
        let Some(p) = self.get_mut(parent) else { return };
        let before = p.children.len();
        let shift = change(&mut p.children);
        let len = p.children.len();
        if shift.front {
            p.first_position += before as i64 - len as i64;
        }
        let first = p.first_position;
        let renumbered = if shift.front { 0..at + put } else { at..len };
        self.child_entries_moved += (shift.moved + renumbered.len()) as u64;
        for i in renumbered {
            let Some(c) = self.get(parent).and_then(|p| p.children.get(i).copied()) else { break };
            if let Some(node) = self.get_mut_quietly(c) {
                node.position = first + i as i64;
            }
        }
        self.relink(parent, at.saturating_sub(1), (at + put).max(1));
    }
    // HTML's removing and moving steps of the form-associated elements that `root`, taken out of its tree or moved, parts
    // from the form the parser's form element pointer gave them — one of the two in its subtree, the other left behind:
    // that form is their owner no more ("reset the form owner", which unsets the parser inserted flag: from now on the
    // owner derives from the ancestors and the `form` attribute alone).
    pub(crate) fn parser_form_owners_removed(&mut self, root: NodeId) {
        if self.parser_form_owners.is_empty() {
            return;
        }
        let (mut stack, mut parted, mut forms) = (vec![root], Vec::new(), Vec::new());
        while let Some(n) = stack.pop() {
            let Some(node) = self.get(n) else { continue };
            stack.extend(node.children.iter().copied());
            stack.extend(node.shadow_root);
            if let Some(form) = self.parser_form_owners.get(n) {
                if !self.shadow_including_ancestor(root, form) {
                    parted.push(n);
                }
            } else if node.is_html_named("form") {
                forms.push(n);
            }
        }
        let owned = forms.into_iter().flat_map(|form| self.parser_form_owners.of(form));
        parted.extend(owned.filter(|&control| !self.shadow_including_ancestor(root, control)));
        for control in parted {
            self.set_parser_form_owner(control, None);
        }
    }
    // A child `parent` had moved elsewhere: its style block updated (sheet_owners.rs), its text entry cursor clamped to
    // the text left (text_selection.rs) — as a removal of it does (`take_out`).
    pub(crate) fn children_removed(&mut self, parent: NodeId) {
        self.style_block_changed(parent);
        self.clamp_text_entry_cursor(parent);
    }
    // The elements of `id`'s shadow-including subtree whose removing steps a subtree leaving its document runs, in tree
    // order (`leavingElements`): those an element state is on, or (`frames`) the containers of navigables — an
    // `<object>` or an `<embed>` whose resource, still to come, may yet make it one among them.
    pub(crate) fn leaving_elements(&self, id: NodeId, frames: bool) -> Vec<NodeId> {
        let mut found = Vec::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            let Some(node) = self.get(n) else { continue };
            let wanted = if frames { node.is_frame() || (node.is_plugin() && (self.holds_navigable(n, node) || self.frame_navigations.contains(n))) } else { node.state != 0 };
            if wanted {
                found.push(n);
            }
            stack.extend(node.children.iter().rev().copied());
            stack.extend(node.shadow_root);
        }
        found
    }

    // Move `child` under `parent`, before `before` when that is one of its children, else last. Refused when it would
    // make a cycle (`child` is `parent` or one of its ancestors) — the matcher's ancestor walks assume none.
    pub(crate) fn insert_child(&mut self, parent: NodeId, child: NodeId, before: Option<NodeId>) {
        if self.get(parent).is_none() || self.get(child).is_none() {
            return;
        }
        self.state_epoch += 1;
        if self.is_inclusive_ancestor(child, parent) {
            return;
        }
        self.detach(child);
        self.edge_gen.bump();
        self.markers_moved(&[child]);
        let at = before.filter(|&b| self.parent_of(b) == Some(parent)).map(|b| self.child_index(b));
        if let Some(c) = self.get_mut(child) {
            c.parent = Some(parent);
        }
        match at {
            Some(at) => {
                self.shift_children(parent, at, 1, |children| children.insert(at, &[child]));
                self.details_child_inserted(parent, child);
                self.keep_transition_tree(parent);
            }
            None => self.link_child(parent, child),
        }
    }

    // `nodes`, in order, `parent`'s children before `before` (the last, where it is none or no child of it) — each taken
    // from where it is first: one splice of the list, where an insertion each moved the list after it each time; and the
    // nodes it inserted. A node that is the parent or an ancestor of it, or a second time, is left out.
    pub(crate) fn insert_children(&mut self, parent: NodeId, nodes: &[NodeId], before: Option<NodeId>) -> Vec<NodeId> {
        if self.get(parent).is_none() {
            return Vec::new();
        }
        self.state_epoch += 1;
        let mut seen = std::collections::HashSet::with_capacity(nodes.len());
        let nodes: Vec<NodeId> =
            nodes.iter().copied().filter(|&n| self.get(n).is_some() && !self.is_inclusive_ancestor(n, parent) && seen.insert(n)).collect();
        self.detach_all(&nodes);
        self.edge_gen.bump();
        self.markers_moved(&nodes);
        let len = self.get(parent).map_or(0, |p| p.children.len());
        let at = before.filter(|&b| self.parent_of(b) == Some(parent)).map_or(len, |b| self.child_index(b));
        for &n in &nodes {
            if let Some(c) = self.get_mut(n) {
                c.parent = Some(parent);
            }
        }
        if !nodes.is_empty() {
            self.shift_children(parent, at, nodes.len(), |children| children.insert(at, &nodes));
            self.assign_details(parent);
            self.keep_transition_tree(parent);
        }
        nodes
    }

    // ── element-tree navigation (all gen-checked: a stale edge is skipped, never followed) ──
    // The ELEMENT view the matcher walks: a child, a sibling, is the nearest ELEMENT one — text, comments and doctypes
    // between elements are stepped over, as `firstElementChild` / `nextElementSibling` step over them.

    // `id`'s index in its parent's children (0 for a node with none).
    pub(crate) fn child_index(&self, id: NodeId) -> usize {
        let Some(n) = self.get(id) else { return 0 };
        // (…by its position, or where that drifted, by looking)
        n.parent.and_then(|p| self.get(p)).map_or(0, |p| {
            n.index_in(p).filter(|&i| p.children[i] == id).or_else(|| p.children.iter().position(|&c| c == id)).unwrap_or(0)
        })
    }
    // Whether `node` is an inclusive ancestor of `of` in its node tree — not across a shadow root, whose tree is its own (a
    // range inside one is not disturbed by its host's removal). (…a node with no children is one only of itself: no walk
    // up a tree as deep as `of` is, which a node made and appended at the bottom of one would walk each time)
    pub(crate) fn is_inclusive_ancestor(&self, node: NodeId, of: NodeId) -> bool {
        if self.get(node).is_some_and(|n| n.children.is_empty()) {
            return node == of;
        }
        let mut cur = Some(of);
        while let Some(n) = cur {
            if n == node {
                return true;
            }
            cur = self.parent_of(n);
        }
        false
    }
    pub(crate) fn parent_of(&self, id: NodeId) -> Option<NodeId> {
        let parent = self.get(id)?.parent?;
        // Only report a parent whose slot still holds that gen — a stale upward edge (parent freed +
        // reused) reads as no parent, so the node matches as a detached root rather than under an alias.
        self.get(parent).map(|_| parent)
    }
    pub(crate) fn first_element_child(&self, id: NodeId) -> Option<NodeId> {
        let node = self.get(id)?;
        node.children.iter().copied().find(|&c| self.is_element(c))
    }
    pub(crate) fn prev_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let node = self.get(id)?;
        let parent = self.get(node.parent?)?;
        // Step back from this child's position, skipping any stale edge, to the nearest live sibling.
        // With no stale edges (the synced document tree) this is the single `index - 1` step.
        let mut i = node.index_in(parent)?;
        while i > 0 {
            i -= 1;
            if let Some(&c) = parent.children.get(i) {
                if self.is_element(c) {
                    return Some(c);
                }
            }
        }
        None
    }
    pub(crate) fn next_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let node = self.get(id)?;
        let parent = self.get(node.parent?)?;
        let mut i = node.index_in(parent)? + 1;
        while let Some(&c) = parent.children.get(i) {
            if self.is_element(c) {
                return Some(c);
            }
            i += 1;
        }
        None
    }
    // …and the node view's: a sibling or child of any kind.
    // (…the nearest live one, a stale edge stepped over, as the element view steps over them)
    pub(crate) fn sibling(&self, id: NodeId, step: isize) -> Option<NodeId> {
        let node = self.get(id)?;
        let parent = self.get(node.parent?)?;
        let mut at = node.index_in(parent).filter(|&i| parent.children[i] == id).or_else(|| parent.children.iter().position(|&c| c == id))?;
        loop {
            at = at.checked_add_signed(step)?;
            let &c = parent.children.get(at)?;
            if self.get(c).is_some() {
                return Some(c);
            }
        }
    }
    pub(crate) fn child_count(&self, id: NodeId, elements: bool) -> u32 {
        let Some(n) = self.get(id) else { return 0 };
        // (…all of them, at once: a node a page holds has no stale child — its children's handles are its handle's
        // edges, so none was collected under it — and the count is read in a loop that changes the list)
        if elements { n.children.iter().filter(|&&c| self.is_element(c)).count() as u32 } else { n.children.len() as u32 }
    }
    pub(crate) fn last_element_child(&self, id: NodeId) -> Option<NodeId> {
        let node = self.get(id)?;
        node.children.iter().rev().copied().find(|&c| self.is_element(c))
    }
    // The node DOM's tree accessors name from `id` (`relativeNode`'s kinds).
    pub(crate) fn relative(&self, id: NodeId, kind: u32) -> Option<NodeId> {
        // (…the live ones, a stale edge stepped over)
        let first_child = |n: &NodeData| n.children.iter().copied().find(|&c| self.get(c).is_some());
        let last_child = |n: &NodeData| n.children.iter().rev().copied().find(|&c| self.get(c).is_some());
        match kind {
            RELATIVE_PARENT => self.parent_of(id),
            RELATIVE_PARENT_ELEMENT => self.parent_of(id).filter(|&p| self.is_element(p)),
            RELATIVE_FIRST_CHILD => self.get(id).and_then(first_child),
            RELATIVE_LAST_CHILD => self.get(id).and_then(last_child),
            RELATIVE_PREVIOUS => self.sibling(id, -1),
            RELATIVE_NEXT => self.sibling(id, 1),
            RELATIVE_FIRST_ELEMENT => self.first_element_child(id),
            RELATIVE_LAST_ELEMENT => self.last_element_child(id),
            RELATIVE_PREVIOUS_ELEMENT => self.prev_element_sibling(id),
            RELATIVE_NEXT_ELEMENT => self.next_element_sibling(id),
            RELATIVE_PARENT_OR_HOST => self.parent_of(id).or_else(|| self.get(id)?.host),
            RELATIVE_ROOT => self.get(id).map(|_| self.root_of(id)),
            RELATIVE_SHADOW_INCLUDING_ROOT => self.get(id).map(|_| self.shadow_including_root(id)),
            // (…the document element's first HTML `head` child; its first HTML `body` or `frameset` child, where it is an
            // HTML `html`)
            RELATIVE_HEAD => self.head_element(id),
            RELATIVE_BODY => self.body_element(id),
            RELATIVE_SHADOW_ROOT => self.get(id)?.shadow_root.filter(|&s| self.get(s).is_some()),
            RELATIVE_HOST => self.get(id).and_then(|n| n.host.or(n.template_host)).filter(|&h| self.get(h).is_some()),
            RELATIVE_TEMPLATE_CONTENT => self.get(id)?.template_content.filter(|&c| self.get(c).is_some()),
            // (…a document's doctype child)
            RELATIVE_DOCTYPE => self.get(id)?.children.iter().copied().find(|&c| self.get(c).is_some_and(|c| c.kind == NodeKind::Other)),
            _ => None,
        }
    }
    // HTML's "the body element" of `doc`: its document element's first `body` or `frameset` child, where that is an HTML
    // `html`.
    pub(crate) fn body_element(&self, doc: NodeId) -> Option<NodeId> {
        self.document_part(doc, true, &|n| n.is_html_named("body") || n.is_html_named("frameset"))
    }
    // …and "the head element": the document element's first HTML `head` child.
    pub(crate) fn head_element(&self, doc: NodeId) -> Option<NodeId> {
        self.document_part(doc, false, &|n| n.is_html_named("head"))
    }
    fn document_part(&self, doc: NodeId, in_html: bool, is: &dyn Fn(&NodeData) -> bool) -> Option<NodeId> {
        let root = self.first_element_child(doc)?;
        let root = self.get(root).filter(|r| !in_html || r.is_html_named("html"))?;
        root.children.iter().copied().find(|&c| self.get(c).is_some_and(is))
    }
    // Every element of the realm it holds the state of, whichever of its trees it is in.
    pub(crate) fn element_ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.realm_nodes.get(&self.cur).into_iter().flatten().filter_map(|&i| {
            let slot = &self.slots[i as usize];
            let node = slot.data.as_ref()?;
            (node.kind == NodeKind::Element).then_some(NodeId { idx: i, generation: slot.generation })
        })
    }
    // An element's style slot, made on first use.
    pub(crate) fn style_slot(&self, id: NodeId) -> Option<&crate::style::StyleSlot> {
        self.get(id).filter(|n| n.kind == NodeKind::Element).map(NodeData::style_slot)
    }
    // Any node's style slot, made on first use — a shadow root's and a document's hold their children's selector flags.
    pub(crate) fn node_style_slot(&self, id: NodeId) -> Option<&crate::style::StyleSlot> {
        self.get(id).map(NodeData::style_slot)
    }
    // An element's style slot if the engine ever made it — none for an element it never styled.
    pub(crate) fn existing_style_slot(&self, id: NodeId) -> Option<&crate::style::StyleSlot> {
        self.get(id).filter(|n| n.kind == NodeKind::Element).and_then(|n| n.style.get()).map(|b| &**b)
    }
    // Is `id` a Document? (the matcher's `:root` is an element whose parent is one.)
    pub(crate) fn is_document(&self, id: NodeId) -> bool {
        self.get(id).is_some_and(|n| n.kind == NodeKind::Document)
    }
    pub(crate) fn is_element(&self, id: NodeId) -> bool {
        self.get(id).is_some_and(|n| n.kind == NodeKind::Element)
    }
    // `:empty`: no element child and no Text child with any data (comments and processing instructions do not count).
    pub(crate) fn is_empty(&self, id: NodeId) -> bool {
        let Some(node) = self.get(id) else { return true };
        node.children.iter().all(|&c| match self.get(c) {
            Some(child) => match child.kind {
                NodeKind::Element => false,
                NodeKind::Text => child.data.is_empty(),
                _ => true,
            },
            None => true,
        })
    }
    // The live element children of `root`, for the matcher's descendant walk (preorder seed).
    pub(crate) fn element_children(&self, id: NodeId) -> Vec<NodeId> {
        match self.get(id) {
            Some(node) => node.children.iter().copied().filter(|&c| self.is_element(c)).collect(),
            None => Vec::new(),
        }
    }
    // A stable count for the matcher's cycle backstop (see selector::query).
    pub(crate) fn slot_count(&self) -> usize {
        self.slots.len()
    }
}

// The per-isolate DOM: the node arena, with each realm's state (keyed by rusty_racer's context_id — main = 0,
// frames 1,2,…), plus the isolate-scoped instance templates every wrapper is stamped from. Reached from any
// callback via dom(scope); an op works in its realm's state by the context_id the context it runs in carries — its
// function's realm's (see `realm_id` / `realm` / `install`). Templates serve every realm.
#[derive(Default)]
pub(crate) struct Dom {
    // The slots of the nodes V8 collected, to be freed (`node_handle::reclaim`).
    pub(crate) reclaim: std::sync::Arc<crate::node_handle::Reclaim>,
    // Every realm's nodes, and each realm's state (`RealmArena`).
    pub(crate) arena: RealmArena,
    // The store-flip's native-backed attribute store (`attrsOf`): a full named-interceptor view over a node's
    // attributes Vec (get/set/query/delete/enumerate/descriptor), so `attrsOf(el).foo`, `for..in`,
    // `hasOwnProperty`, `Object.keys`, `delete` all work against the arena in C++ — faster than a
    // JS Proxy and a faithful stand-in for the native-backed endgame.
    attrs_view_template: Option<v8::Global<v8::ObjectTemplate>>,
    // The template every node's object is made from (`node_handle`, `__dom.NodeBase`), and the one External each of them
    // holds in its internal field — its brand, which a node's object is told by (`node_handle::handle_of`).
    pub(crate) node_template: Option<v8::Global<v8::FunctionTemplate>>,
    pub(crate) node_brand: Option<v8::Global<v8::External>>,
    // The private key each realm's global carries its realm id under (`realm_of_global`) — a property no script sees.
    // (Its context carries it too, for its ops, in V8's own embedder data — `realm_id` — never in a rusty_v8 context slot:
    // that gives V8 a finalizer to run at teardown, as rusty_racer's `id_of_context` says.)
    realm_key: Option<v8::Global<v8::Private>>,
    // Each live realm's context, by its id, as it was installed: what `retire_context` marks as its document goes.
    pub(crate) realm_contexts: rustc_hash::FxHashMap<i32, v8::Global<v8::Context>>,
    // …and the one it carries its engine ops under (`engine_of`): another realm's code holding the window reaches them so.
    engine_key: Option<v8::Global<v8::Private>>,
    // …and the mark of a bound function that is the platform's (`platform_key`).
    platform_key: Option<v8::Global<v8::Private>>,
    // The ids of the snapshot's script as each realm's deserialized it — the bindings' and the vendor bundle's one script,
    // taken off the bindings' `__csimTakeEngine` as the realm is installed — which a platform function is one of
    // (`is_platform_function`).
    snapshot_scripts: rustc_hash::FxHashSet<i32>,
    // …whose frames no error's stack shows (error_stacks.rs).
    pub(crate) error_stacks: crate::error_stacks::ErrorStacks,
    // The ops every realm's `__dom` holds, by name (`register`)…
    op_entries: rustc_hash::FxHashMap<&'static str, OpEntry>,
    // …and the function template of each but a fast one, made once an isolate, by the number its realms' `__dom` find
    // it under (`op_function`).
    op_templates: Vec<v8::Global<v8::FunctionTemplate>>,
    // The template a legacy platform object with an indexed getter is made from (legacy.rs).
    pub(crate) indexed_template: Option<v8::Global<v8::ObjectTemplate>>,
    // …and the one an HTMLAllCollection is (legacy.rs `allCollectionObject`).
    pub(crate) all_template: Option<v8::Global<v8::ObjectTemplate>>,
    // …and the one a window's named properties object is (legacy.rs `named_properties_object`).
    pub(crate) named_properties_template: Option<v8::Global<v8::FunctionTemplate>>,
    // The values serialized and not yet read back or let go, by their numbers (clone.rs).
    pub(crate) serialized: rustc_hash::FxHashMap<u32, crate::clone::Serialized>,
    pub(crate) next_serialized: u32,
    // The WebAssembly promise resolutions queued as tasks and not yet run, by their numbers (wasm.rs).
    pub(crate) wasm_resolutions: rustc_hash::FxHashMap<u32, crate::wasm::Pending>,
    pub(crate) next_wasm_resolution: u32,
    // …and the streams a `compileStreaming()` awaits the bytes of.
    pub(crate) wasm_streams: rustc_hash::FxHashMap<u32, crate::wasm::Stream>,
    pub(crate) next_wasm_stream: u32,
    // Whether any document of the isolate has had a CSP list (csp.rs `csim_codegen_blocked`): what lets `eval` on a page with no policy ask nothing more.
    pub(crate) csp_seen: bool,
    // The realm a script of the test's runs in (csp.rs `asDriverScript`), none where none does.
    pub(crate) driver_script: Option<i32>,
    // Every live range's boundary points (ranges.rs).
    pub(crate) ranges: crate::ranges::Ranges,
    // Each realm's hook a clone of a shadow host attaches the copy's shadow root through (cloning.rs
    // `clone_shadow_root`) — weakly, as its realm holds it — and what one threw in the op cloning now, which the bindings
    // rethrow once they have finished what it changed (`takeCloneException`).
    pub(crate) clone_shadow_hooks: rustc_hash::FxHashMap<i32, v8::Weak<v8::Function>>,
    pub(crate) clone_exception: Option<v8::Global<v8::Value>>,
    // The template a canvas context's state object is made from (canvas_state.rs), once per isolate.
    pub(crate) canvas_state_template: Option<v8::Global<v8::FunctionTemplate>>,
    pub(crate) image_bitmap_state_template: Option<v8::Global<v8::FunctionTemplate>>,
    pub(crate) offscreen_canvas_state_template: Option<v8::Global<v8::FunctionTemplate>>,
    pub(crate) crypto_key_template: Option<v8::Global<v8::ObjectTemplate>>,
    pub(crate) blob_data_template: Option<v8::Global<v8::ObjectTemplate>>,
    // …and that a TrustedScript is made from, with the last of them read as a string (trusted_types.rs).
    pub(crate) trusted_script_template: Option<v8::Global<v8::ObjectTemplate>>,
    pub(crate) trusted_script_reads: std::collections::VecDeque<Vec<u16>>,
    // The mouse pointer and the gesture it plays (pointer.rs), the driver's drag (drag_and_drop.rs), and the keyboard's
    // (keys.rs).
    pub(crate) mouse: crate::pointer::MousePointer,
    // The commands being carried out (editing_commands.rs), innermost last: a document's own from a listener of
    // another's.
    pub(crate) commands: Vec<crate::editing_commands::Command>,
    pub(crate) keyboard: crate::keys::Keyboard,
    // …and a header list's (headers.rs).
    pub(crate) headers_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and an XMLHttpRequest's state's (xhr_state.rs).
    pub(crate) xhr_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and a selection's (selection.rs).
    pub(crate) selection_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and a gradient's or a pattern's (canvas_paint.rs).
    pub(crate) canvas_paint_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and a DataTransfer's drag data store's (drag_data_store.rs).
    pub(crate) drag_data_store_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and a URLSearchParams object's list's (search_params.rs).
    pub(crate) search_params_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and a Request object's request's (request_state.rs).
    pub(crate) request_state_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and a Response object's response's (response_state.rs).
    pub(crate) response_state_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and a WebSocket's connection's (ws_state.rs).
    pub(crate) ws_state_template: Option<v8::Global<v8::FunctionTemplate>>,
    pub(crate) event_source_state_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and an ExtendableEvent's lifetime's (extendable_events.rs).
    pub(crate) extendable_event_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and the connections each realm's EventSources and WebSockets hold open (connections.rs).
    pub(crate) event_sources: crate::connections::Registry,
    pub(crate) web_sockets: crate::connections::Registry,
    // …and a FontFace's (font_face_state.rs) and a FontFaceSet's (font_face_set.rs).
    pub(crate) font_face_state_template: Option<v8::Global<v8::FunctionTemplate>>,
    pub(crate) font_face_set_template: Option<v8::Global<v8::FunctionTemplate>>,
    pub(crate) text_track_template: Option<v8::Global<v8::ObjectTemplate>>,
    // …and a URLPattern's (url_pattern.rs).
    pub(crate) url_pattern_template: Option<v8::Global<v8::FunctionTemplate>>,
    // …and the accessors of CSSStyleProperties' attribute for every supported CSS property (css_attributes.rs).
    pub(crate) css_attribute_templates: crate::css_attributes::Templates,
    // A service worker realm's static router rules (sw_router.rs), by realm.
    pub(crate) sw_router_rules: rustc_hash::FxHashMap<i32, Vec<crate::sw_router::Rule>>,
    pub(crate) iterators: crate::node_iterators::Iterators,
    // Each realm's style engine (made by `styleSheets`).
    pub(crate) styles: rustc_hash::FxHashMap<i32, crate::style::StyleEngine>,
    // Each realm's Rust walk's last pass and the measures kept of it (`walk_reuse`).
    pub(crate) walk_reuse: rustc_hash::FxHashMap<i32, crate::walk_reuse::WalkReuse>,
    // Each realm's last line-wise caret move (text_geometry.rs `CaretMove`), until anything else sets its selection.
    pub(crate) caret_moves: rustc_hash::FxHashMap<i32, crate::text_geometry::CaretMove>,
    // Whether the session's pointer is a touchscreen (`setHostWindow`): what every realm's device answers `pointer` /
    // `hover` by (style.rs `Screen`).
    pub(crate) touch_input: bool,
    // Each realm's arena object — its `__dom` and the realm's answers about its own nodes — which a reader in another
    // realm holding one of them asks through (`setArena` / `arenaOf`; native-query-shadow.js `liveArenaOf`). Held
    // weakly: the realm holds its own, and one navigated away from is collected with it.
    pub(crate) arenas: rustc_hash::FxHashMap<i32, v8::Weak<v8::Object>>,
    // Each realm's node factory (`setNodeFactory`), which makes the object of a node the engine made — weakly, as its
    // arena object is held — and the handle of the one it is making (node_handle.rs `object_of`, `construct`).
    pub(crate) factories: rustc_hash::FxHashMap<i32, v8::Weak<v8::Function>>,
    pub(crate) wrap_pending: Option<v8::cppgc::Persistent<crate::node_handle::NodeHandle>>,
    // Whether a factory threw (at the stack's limit, say) since `nodes_value` / `node_value` began asking for objects.
    pub(crate) factory_threw: bool,
    // The AbortSignals' state and graph (abort_signal.rs) and the MessagePorts' (message_ports.rs), every realm's.
    pub(crate) abort_signals: crate::abort_signal::AbortSignals,
    pub(crate) message_ports: crate::message_ports::Ports,
    pub(crate) broadcast_channels: crate::broadcast_channels::BroadcastChannels,
    pub(crate) media_query_lists: crate::media_query_lists::MediaQueryLists,
    // The real time the agent's scripts have run for, beside the virtual clocks (agent_clock.rs).
    pub(crate) agent_time: crate::agent_clock::AgentTime,
    // The classic scripts compiled in this isolate from the host's bytecode cache, by label and length (script.rs
    // `scriptCompiledBefore`): every realm's, whichever document — the isolate's compilation cache has their code.
    pub(crate) compiled_scripts: std::collections::HashSet<(String, u32)>,
    // …as long as the isolate's compilation cache has stood since this many collections cleared one
    // (script.rs `compilation_cache_clears`)
    pub(crate) compiled_scripts_clears: u64,
    // The value that is no Error the page's code threw last, until its report asks where (script.rs `watched`).
    pub(crate) thrown: Option<crate::script::Thrown>,
    // …and the texts of classic scripts the host answers by number, by it — the order they were held in beside them, with
    // each one's length, and their code units all told (subresource_obtain.rs `held_text_in`).
    pub(crate) held_texts: rustc_hash::FxHashMap<u32, v8::Global<v8::String>>,
    pub(crate) held_text_order: std::collections::VecDeque<(u32, usize)>,
    pub(crate) held_text_units: usize,
}

// The isolate's slots go BEFORE V8's teardown GC (`OwnedIsolate`'s drop: `prepare_annex_for_dispose`, then `dispose`), its
// thread-safe handle already null. A weak handle dropped then sees no isolate, so it frees its `WeakData` and leaves its
// node weak, and the teardown GC calls `first_pass_callback` with the freed memory for its parameter: a process crash when
// a Context is finalized, wherever the allocator has reused that memory by then (`Check failed: node->IsInUse()`, an unwrap on
// None, a SIGSEGV). So what holds weak handles is let go of whole, leaked: every
// field of this struct and of its arena that holds one, as spec/isolate_teardown_spec.rb checks.
impl Drop for Dom {
    fn drop(&mut self) {
        std::mem::forget(std::mem::take(&mut self.arenas));
        std::mem::forget(std::mem::take(&mut self.factories));
        std::mem::forget(std::mem::take(&mut self.clone_shadow_hooks));
        std::mem::forget(std::mem::take(&mut self.arena.canvas_contexts));
        self.arena.ce_reactions.leak_weak_handles();
        self.abort_signals.leak_weak_handles();
        self.message_ports.leak_weak_handles();
        self.broadcast_channels.leak_weak_handles();
        self.media_query_lists.leak_handles();
    }
}

impl Dom {
    // A page begins in realm `cid`: what is kept beside the arena of the one before it names nodes gone with it — its
    // walk's kept pass and measures, its caret's moves, and its style engine's styles and animations, which would have the
    // host told of frames due (the engine's sheets stay until the new page sets its own). `window_kept`: in the Window of
    // the one before, whose context it is.
    pub(crate) fn page_begins(&mut self, cid: i32, window_kept: bool) {
        self.walk_reuse.remove(&cid);
        self.caret_moves.remove(&cid);
        if let Some(engine) = self.styles.get_mut(&cid) {
            engine.reset(window_kept);
        }
    }
    // The serializations of the port messages no delivery will read (message_ports.rs `release`), dropped.
    pub(crate) fn let_go_of_messages(&mut self) {
        for serialized in self.message_ports.take_let_go() {
            self.serialized.remove(&serialized);
        }
    }
    // A realm's MessagePorts, BroadcastChannels, MediaQueryLists, WebAssembly compiles and connections let go of with
    // its context — a frame's removed or disposed, the main realm's retired (`forgetRealmObjects`) — so a page that
    // reuses its id, and the channel names it makes again, never reaches one of the context before. Not as its arena
    // resets: a load into the same realm (a `javascript:` URL's result) keeps the Window, and what its script made with
    // it.
    pub(crate) fn forget_realm_objects(&mut self, cid: i32) {
        self.message_ports.drop_realm(cid);
        self.let_go_of_messages();
        crate::wasm::drop_realm(self, cid);
        self.broadcast_channels.drop_realm(cid);
        self.media_query_lists.drop_realm(cid);
        self.event_sources.drop_realm(cid);
        self.web_sockets.drop_realm(cid);
    }
}

// Borrow the isolate's Dom, lazily creating the slot on first touch. rusty_v8
// stores slots in a TypeId->value map, so this `Dom` coexists with rusty_racer's
// own IsolateState slot without either knowing about the other. Used in SHORT
// bursts (the borrow is released before any V8 call), the same discipline
// rusty_racer's istate! macro follows — and, like it, the borrow checker enforces
// it: the borrow is of the scope, which every V8 call also needs.
#[inline]
pub(crate) fn dom<'s>(scope: &'s mut v8::PinScope<'_, '_>) -> &'s mut Dom {
    // SAFETY: borrowed as long as the scope is.
    match unsafe { held_dom(scope).as_mut() } {
        Some(d) if d.arena.external.abs() < EXTERNAL_STEP => d,
        // (…and what the arena's nodes weigh told V8 as it changes by a step: `RealmArena::external`)
        Some(d) => {
            let delta = std::mem::take(&mut d.arena.external);
            scope.adjust_amount_of_external_allocated_memory(delta);
            d
        }
        None => make_dom(scope),
    }
}
// The isolate's data slot — none of rusty_racer's, which keeps to rusty_v8's map — that says where that map has the `Dom`,
// in a box of its own for as long as the isolate runs any code: every op asks for it, most more than once. (An isolate being
// disposed drops the map first, and nothing asks from then on: what V8 calls as it goes, a hook of its own, asks the map, and
// a finalizer nothing.)
const DOM_DATA: u32 = 0;
#[inline]
fn held_dom(isolate: &v8::Isolate) -> *mut Dom {
    isolate.get_data(DOM_DATA).cast()
}
#[cold]
fn make_dom<'s>(scope: &'s mut v8::PinScope<'_, '_>) -> &'s mut Dom {
    scope.set_slot(Dom::default());
    let made = std::ptr::from_mut(scope.get_slot_mut::<Dom>().expect("Dom slot was just set"));
    scope.set_data(DOM_DATA, made.cast());
    crate::script::count_compilation_cache_clears(scope);
    // SAFETY: as `dom`'s.
    unsafe { &mut *made }
}
// What a node weighs as V8 is told (`RealmArena::external`) — its slot's data, which a collection gives back to be made
// again (the slot is reused, not shrunk); its handle is the C++ heap's, which V8 counts itself; a text's own data and an
// element's attributes left out — and the change in that which is worth telling it of.
const NODE_WEIGHT: i64 = std::mem::size_of::<NodeData>() as i64;
const EXTERNAL_STEP: i64 = 1 << 20;

// The context_id of the realm whose `__dom` invoked this callback, so an op works in its OWN realm's state: the realm
// its function was made in, whose context V8 enters as it calls it — which carries its id in its embedder data
// (`install`). `0` (main) where it carries none. This is how the isolate-global `Dom` is partitioned per realm without
// threading a realm id through the JS op signatures, or giving each realm its own op functions' templates to carry it.
// It means that only inside an op's callback: Rust that has entered another realm's context answers for that one, so a
// helper that holds its realm's id passes it on (`with_engine_in`, `rules_moved_in` …) rather than asking again.
pub(crate) fn realm_id(scope: &mut v8::PinScope<'_, '_>) -> i32 {
    // SAFETY: the shim reads the isolate's current context, in a callback's handle scope, on the isolate's thread.
    unsafe { csim_current_realm(scope.as_raw_isolate_ptr(), REALM_FIELD, 0) }
}
// The embedder data field of a realm's context its id is in (`realm_id`), past rusty_v8's own two: index 1 its context
// slots' annex, which a field past it has the shim hold null (`csim_context_set_field`). rusty_v8's
// `Context::set_embedder_data(0, …)` writes this very field, and its context slots make an annex: neither is used.
const REALM_FIELD: i32 = 2;
const ANNEX_FIELD: i32 = 1;
// …and the one that says the context is retired (`retire_context`), set on none of a live realm's.
const RETIRED_FIELD: i32 = 3;
// (…and the next the shim's, which holds the realm's Error: v8_shim.cc `kErrorField`)
// src/v8_shim.cc: a context's realm, set and read; and whether an object's realm is retired.
unsafe extern "C" {
    fn csim_context_set_field(isolate: v8::UnsafeRawIsolatePtr, context: *const v8::Context, annex: i32, index: i32, value: i32);
    fn csim_current_realm(isolate: v8::UnsafeRawIsolatePtr, index: i32, fallback: i32) -> i32;
    fn csim_realm_field_set(isolate: v8::UnsafeRawIsolatePtr, obj: *const v8::Object, index: i32) -> bool;
}

// Realm `cid`'s context retired — its document fully active no more: its frame removed, a navigation replacing it, its
// window closed, the page's realm made anew for the next document — marked so in its own embedder data
// (`RETIRED_FIELD`), which a callback of it, wherever it is held, is told by from then on (`callbackRetired`); and the
// isolate's count of them moved on, which the bindings ask before that (navigables.rs `retired`).
pub(crate) fn retire_context(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    crate::media::document_inactive(scope, cid);
    // (…nor the value its code last threw, which may be of it)
    dom(scope).thrown = None;
    if let Some(context) = dom(scope).realm_contexts.remove(&cid) {
        mark_retired(scope, &context);
    }
    // (…whose function the state would keep it alive by)
    if let Some(state) = dom(scope).arena.realm_state_mut(cid) {
        state.window_indices = Default::default();
    }
}
fn mark_retired(scope: &mut v8::PinScope<'_, '_>, context: &v8::Global<v8::Context>) {
    let context = v8::Local::new(scope, context);
    // SAFETY: `context` is a context of this isolate, on its thread.
    unsafe { csim_context_set_field(scope.as_raw_isolate_ptr(), &*context, ANNEX_FIELD, RETIRED_FIELD, 1) };
    dom(scope).arena.navigables.retired.bump();
}
// Whether the calling realm's id is a later document's by now: the page's is every next page's too, and a window the page
// opened may still call what it holds of it, which is to ask, and move, nothing of the page there is.
pub(crate) fn realm_succeeded(scope: &mut v8::PinScope<'_, '_>) -> bool {
    // SAFETY: as `realm_id`'s.
    let retired = unsafe { csim_current_realm(scope.as_raw_isolate_ptr(), RETIRED_FIELD, 0) } != 0;
    retired && {
        let cid = realm_id(scope);
        dom(scope).realm_contexts.contains_key(&cid)
    }
}
// __dom.callbackRetired(callback) -> whether `callback`'s realm (a function's through its binds and proxies) is retired
// (`retire_context`): its document not fully active, whose callbacks Chrome and Firefox run none of — a listener, a
// timer's handler, a microtask, an observer's or an animation frame's callback (webidl.js `callbackRetired`) — the
// bindings ask it of what a page handed them, never of their own steps.
fn callback_retired(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(callback) = v8::Local::<v8::Object>::try_from(args.get(0)) else { return rv.set_bool(false) };
    // SAFETY: `callback` is a handle of this callback's scope, on the isolate's thread.
    rv.set_bool(unsafe { csim_realm_field_set(scope.as_raw_isolate_ptr(), &*callback, RETIRED_FIELD) });
}

// The arena, holding realm `cid`'s state (`RealmArena::enter`) — the realm whose `__dom` an op was called through.
pub(crate) fn realm<'s>(scope: &'s mut v8::PinScope<'_, '_>, cid: i32) -> &'s mut RealmArena {
    dom(scope).arena.enter(cid)
}

// A bindings' record's member `k` — none for null or undefined, nor where reading it threw.
pub(crate) fn member<'s>(scope: &mut v8::PinScope<'s, '_>, obj: v8::Local<'_, v8::Object>, k: &str) -> Option<v8::Local<'s, v8::Value>> {
    let k = v8::String::new(scope, k)?;
    obj.get(scope, k.into()).filter(|v| !v.is_null_or_undefined())
}

// Nodes the engine answers with, to the page side: their objects, which their handles hold from their making
// (node_handle.rs) — `null` for one whose object V8 dropped (none is yet: node_handle.rs says why).
pub(crate) fn nodes_value<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32, ids: &[NodeId]) -> v8::Local<'s, v8::Value> {
    let arena = realm(scope, cid);
    let held: Vec<Option<crate::node_handle::HeldObject>> =
        ids.iter().map(|&id| arena.get(id).and_then(|n| crate::node_handle::held(&n.link))).collect();
    // (…the objects read before anything is allocated: a collection in between could take a handle)
    let mut objects: Vec<Option<v8::Local<'s, v8::Object>>> = held.iter().map(|h| h.as_ref().and_then(|h| h.get(scope))).collect();
    // (…and the objects of nodes the engine made, which the realm's factory makes now: node_handle.rs `object_of` —
    // none past one that threw, whose exception is what the op ends with)
    dom(scope).factory_threw = false;
    for (k, &id) in ids.iter().enumerate() {
        if objects[k].is_none() && held[k].is_some() && !dom(scope).factory_threw {
            objects[k] = crate::node_handle::object_of(scope, id);
        }
    }
    let values: Vec<v8::Local<'s, v8::Value>> = objects.into_iter().map(|o| o.map_or_else(|| v8::null(scope).into(), Into::into)).collect();
    v8::Array::new_with_elements(scope, &values).into()
}
// …and one node, or none: its object, or null.
pub(crate) fn node_value<'s>(scope: &mut v8::PinScope<'s, '_>, id: Option<NodeId>) -> v8::Local<'s, v8::Value> {
    dom(scope).factory_threw = false;
    let held = id.and_then(|id| dom(scope).arena.get(id).and_then(|n| crate::node_handle::held(&n.link)));
    let object = match (held.as_ref().and_then(|h| h.get(scope)), id) {
        (None, Some(id)) if held.is_some() => crate::node_handle::object_of(scope, id),
        (object, _) => object,
    };
    object.map_or_else(|| v8::null(scope).into(), Into::into)
}

// Whether a node factory threw making an answer of the last `nodes_value` / `node_value` (node_handle.rs `object_of`) —
// what an op that makes more than one answer asks after each: past one, it returns at once, the factory's exception what
// it ends with (any call into V8 between could lose it).
pub(crate) fn factory_threw(scope: &mut v8::PinScope<'_, '_>) -> bool {
    dom(scope).factory_threw
}

// The arena for realm `cid` and its style engine, for a change the engine has to hear of — the engine's change hooks
// (`attributes_will_change`, `children_changed`, `node_left`, …) are Firefox's restyle manager, called where the DOM changes.
pub(crate) fn arena_and_engine<'s>(
    scope: &'s mut v8::PinScope<'_, '_>,
    cid: i32,
) -> (&'s mut RealmArena, Option<&'s mut crate::style::StyleEngine>) {
    let d = dom(scope);
    (d.arena.enter(cid), d.styles.get_mut(&cid))
}

// Whether a node can decide a directionality of its own (`is_rtl`): a `dir` on it, or its being a `<bdi>` or a telephone
// `<input>` — a telephone one only: almost every app page has an input, and each one latched the whole realm into the
// per-element walk (a 1500-row append 290 → 530 ms).
pub(crate) fn notes_inert(n: &NodeData) -> bool {
    n.is_html() && n.plain_attr("inert").is_some()
}
fn notes_editing(n: &NodeData) -> bool {
    n.kind == NodeKind::Element && n.plain_attr("contenteditable").is_some()
}
fn notes_direction(n: &NodeData) -> bool {
    n.kind == NodeKind::Element
        && (n.plain_attr("dir").is_some() || n.is_html_named("bdi") || (n.is_html_named("input") && n.input_type() == "tel"))
}

// An attribute write to `id` of the attributes `names`, about to land: the style engine hears of it first, and a name
// a state can read moves the state epoch (a class, a style and data / ARIA attributes are read by none).
fn before_attribute_write(arena: &mut RealmArena, engine: Option<&mut crate::style::StyleEngine>, id: NodeId, names: &[&str]) {
    // (…and a `type` written may make an input a telephone one: latched on the write, as the value lands after this)
    arena.direction_sources |= names.contains(&"dir") || (names.contains(&"type") && arena.get(id).is_some_and(|n| n.is_html_named("input")));
    arena.inert_sources |= names.contains(&"inert");
    arena.editing_sources |= names.contains(&"contenteditable");
    if names.contains(&"autofocus") {
        arena.autofocus.note_source();
    }
    if names.iter().any(|n| attribute_reads_state(n)) {
        arena.state_epoch += 1;
    }
    if names.iter().any(|n| store_key_names(n, "id")) {
        arena.id_epoch += 1;
    }
    if names.contains(&"href") && arena.get(id).is_some_and(|n| n.is_html_named("base")) {
        arena.base_moves();
        arena.base_epoch += 1;
    }
    if let Some(engine) = engine {
        engine.attributes_will_change(arena, id, names);
    }
}
// …of the one attribute under `key`, to hold `value` (None: removed). Where it holds that already the engine hears of
// no change, there being none for a style to read — as Gecko's restyle manager hears of no same-value set — so a
// router writing the root's `lang` again on every render (Turbo) restyles nothing, where a `lang` reaches the whole
// document.
fn before_one_attribute_write(
    arena: &mut RealmArena,
    engine: Option<&mut crate::style::StyleEngine>,
    id: NodeId,
    key: &str,
    value: Option<(&str, Option<&[u16]>)>,
) {
    let holds = arena.get(id).is_some_and(|n| n.holds_attr(key, value));
    before_attribute_write(arena, engine.filter(|_| !holds), id, &[key]);
}

// Can an element's state read the attribute `name`? Any but a class, a style and data / ARIA attributes can — an id
// included: `:target` names one, and `<input form=…>` finds its form owner by one.
pub(crate) fn attribute_reads_state(name: &str) -> bool {
    !(matches!(name, "class" | "style") || name.starts_with("data-") || name.starts_with("aria-"))
}

// A NodeId argument off the JS wire: reads arg `i` as a Number and unpacks it, or None for a negative
// sentinel / non-number. Does NOT check liveness — the op does that via `realm(...).get(id)`.
pub(crate) fn nid_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> Option<NodeId> {
    // (…a number only: `null` or `undefined` — a node with no slot — is no node, not slot 0)
    let v = args.get(i);
    if !v.is_number() {
        return None;
    }
    v.integer_value(scope).and_then(NodeId::from_i64)
}

// Set a NodeId return value as its packed JS Number.
fn set_nid(scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>, id: NodeId) {
    rv.set(v8::Number::new(scope, id.to_f64()).into());
}

// Read a flat [name, value, name, value, …] attributes array into (attributes, attr_u16 override).
fn read_attrs_flat(scope: &mut v8::PinScope<'_, '_>, val: v8::Local<'_, v8::Value>) -> (Vec<(String, String)>, Vec<(String, Vec<u16>)>) {
    let mut attributes = Vec::new();
    let mut attr_u16: Vec<(String, Vec<u16>)> = Vec::new();
    if let Ok(arr) = v8::Local::<v8::Array>::try_from(val) {
        let len = arr.length();
        let mut i = 0;
        while i + 1 < len {
            let name = arr.get_index(scope, i).map(|v| v.to_rust_string_lossy(scope));
            let value = arr.get_index(scope, i + 1);
            if let (Some(name), Some(value)) = (name, value) {
                let (utf8, u16) = read_v8_value(scope, value);
                if let Some(u) = u16 {
                    attr_u16.push((name.clone(), u));
                }
                attributes.push((name, utf8));
            }
            i += 2;
        }
    }
    (attributes, attr_u16)
}

// The private key a realm's global carries its realm id under.
fn realm_key<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Private> {
    private_key(scope, "csim#realm", |state| &mut state.realm_key)
}
// …the key its engine ops are under.
fn engine_key<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Private> {
    private_key(scope, "csim#engine", |state| &mut state.engine_key)
}
// …and the key a bound function that is a platform function is marked under (`mark_platform_function`).
fn platform_key<'s>(scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Private> {
    private_key(scope, "csim#platform", |state| &mut state.platform_key)
}
// The private key `name`, made once per isolate and kept at `slot`.
fn private_key<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    slot: fn(&mut Dom) -> &mut Option<v8::Global<v8::Private>>,
) -> v8::Local<'s, v8::Private> {
    if let Some(key) = slot(dom(scope)).clone() {
        return v8::Local::new(scope, key);
    }
    let name = v8::String::new(scope, name).expect("a short string");
    let key = v8::Private::for_api(scope, Some(name));
    *slot(dom(scope)) = Some(v8::Global::new(scope, key));
    key
}
// __dom.engineOf(global) -> the engine ops of the realm whose global `global` is (its raw global: a JS Proxy of it, a
// WindowProxy, has none), or undefined.
fn engine_of(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(global) = v8::Local::<v8::Object>::try_from(args.get(0)) else { return };
    let key = engine_key(scope);
    if let Some(ops) = global.get_private(scope, key).filter(|v| v.is_object()) {
        rv.set(ops);
    }
}
// __dom.functionRealm(f) -> the global of GetFunctionRealm(f) (ECMA-262 §7.3.24): a proxy's target's — a TypeError for a
// revoked one — a bound function's target's, any other function's own realm's (V8's creation context); the current
// realm's for anything else.
fn function_realm(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let mut f = args.get(0);
    while let Ok(proxy) = v8::Local::<v8::Proxy>::try_from(f) {
        if proxy.is_revoked() {
            let message = v8::String::new(scope, "Cannot perform 'GetFunctionRealm' on a proxy that has been revoked").unwrap();
            let error = v8::Exception::type_error(scope, message);
            scope.throw_exception(error);
            return;
        }
        f = proxy.get_target(scope);
    }
    let context = v8::Local::<v8::Function>::try_from(f).ok().and_then(|f| f.get_creation_context(scope)).unwrap_or_else(|| scope.get_current_context());
    rv.set(context.global(scope).into());
}
// __dom.defineLazyData(o, names, make, attributes): each of `names` a property of `o` of `attributes` (V8's
// `PropertyAttribute`: none a property as an assignment makes it), its value `make(name)`'s, asked the first time it is
// read — a data property all along, as V8 makes it (`SetLazyDataProperty`), keeping the place among `o`'s properties of
// one it replaces: what a realm need not be made with until a page reads it.
fn define_lazy_data(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (Ok(o), Ok(names), Ok(make)) = (
        v8::Local::<v8::Object>::try_from(args.get(0)),
        v8::Local::<v8::Array>::try_from(args.get(1)),
        v8::Local::<v8::Function>::try_from(args.get(2)),
    ) else {
        return;
    };
    let given = args.get(3).uint32_value(scope).unwrap_or(0);
    let attributes = || {
        [(1, v8::PropertyAttribute::READ_ONLY), (2, v8::PropertyAttribute::DONT_ENUM), (4, v8::PropertyAttribute::DONT_DELETE)]
            .into_iter()
            .filter(|(bit, _)| given & bit != 0)
            .fold(v8::PropertyAttribute::NONE, |all, (_, attribute)| all | attribute)
    };
    for i in 0..names.length() {
        let Some(name) = names.get_index(scope, i).and_then(|n| v8::Local::<v8::Name>::try_from(n).ok()) else { continue };
        o.set_lazy_data_property_with_data(
            scope,
            name,
            lazy_data,
            make.into(),
            attributes(),
            v8::SideEffectType::HasSideEffect,
            v8::SideEffectType::HasSideEffect,
        );
    }
}
fn lazy_data<'s>(scope: &mut v8::PinScope<'s, '_>, name: v8::Local<'s, v8::Name>, args: v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<v8::Value>) {
    let Ok(make) = v8::Local::<v8::Function>::try_from(args.data()) else { return };
    let undefined = v8::undefined(scope).into();
    if let Some(value) = make.call(scope, undefined, &[name.into()]) {
        rv.set(value);
    }
}
// __dom.realmOfGlobal(global) -> the realm whose global `global` is, as `install` stamped it (`realm_of_global`), or
// undefined — a JS Proxy of one, a WindowProxy, none.
fn realm_of_global_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(global) = v8::Local::<v8::Object>::try_from(args.get(0)) else { return };
    if global.is_proxy() {
        return;
    }
    if let Some(id) = realm_of_global(scope, global) {
        rv.set(v8::Integer::new(scope, id).into());
    }
}
// __dom.isProxy(o) -> whether `o` is a JS Proxy: what no script can ask without running the Proxy's traps.
fn is_proxy(_scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(args.get(0).is_proxy());
}
// __dom.proxyTarget(o) -> the target of `o` where it is a JS Proxy, else undefined: what no script can ask without running
// the Proxy's traps — the bindings' to find, behind an object of theirs that is a Proxy, the state they stamped on its
// target (style-proxy.js `Declaration`), where a field stamped on the Proxy itself costs a runtime call to add.
fn proxy_target(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    if let Ok(proxy) = v8::Local::<v8::Proxy>::try_from(args.get(0)) {
        rv.set(proxy.get_target(scope));
    }
}
// __dom.isPlatformFunction(fn) -> whether `fn` is one the snapshot's script made — the bindings' (and the vendor
// bundle's) as the realm was made from it, every realm's alike: what `Function.prototype.toString` answers native code
// for (engine.js `installPlatformToString`). A page's function — a script's, an `eval`'s, a handler compiled from its
// markup — is another script's. So is one marked (`markPlatformFunction`): a function bound to one of the bindings', which
// has no script of its own.
fn is_platform_function(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(function) = v8::Local::<v8::Function>::try_from(args.get(0)) else {
        rv.set_bool(false);
        return;
    };
    // (…by the script's id, never its name: a page names its own script anything, `//# sourceURL=<snapshot>` too)
    let bound = |scope: &mut v8::PinScope<'_, '_>| {
        let key = platform_key(scope);
        function.has_private(scope, key).unwrap_or(false)
    };
    rv.set_bool(dom(scope).snapshot_scripts.contains(&function.script_id()) || bound(scope));
}
// __dom.markPlatformFunction(fn): `fn`, a function bound to one of the bindings', a platform function too
// (interface-objects.js).
fn mark_platform_function(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(function) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let (key, mark) = (platform_key(scope), v8::Boolean::new(scope, true));
    function.set_private(scope, key, mark.into());
}
// Whether a realm's global names its engine ops `__dom` besides (`Native.engine_global=`): for a spec that reads the
// engine's own state off a page — never a page's of an app, whose scripts it would hand every op of the engine.
pub(crate) static ENGINE_GLOBAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) fn set_engine_global(on: bool) {
    ENGINE_GLOBAL.store(on, std::sync::atomic::Ordering::Relaxed);
}
// The realm whose global `global` is — a context's (`v8::Context::global`) — as `install` stamped it: none for a context
// no realm's `__dom` was installed into.
pub(crate) fn realm_of_global(scope: &mut v8::PinScope<'_, '_>, global: v8::Local<'_, v8::Object>) -> Option<i32> {
    let key = realm_key(scope);
    global.get_private(scope, key).filter(|v| v.is_int32()).and_then(|v| v.int32_value(scope))
}
// …and the realm of the context the engine runs in now: the realm whose bindings' steps `host_step` finds — as its
// context carries it (`install`), none for a context no realm's `__dom` was installed into.
pub(crate) fn current_realm(scope: &mut v8::PinScope<'_, '_>) -> Option<i32> {
    // SAFETY: as `realm_id`'s.
    let realm = unsafe { csim_current_realm(scope.as_raw_isolate_ptr(), REALM_FIELD, -1) };
    (realm >= 0).then_some(realm)
}
// A node's node document: the document its object holds, else — a node of its realm's own document, whose objects
// default to it — the root of its tree, where that is a document.
pub(crate) fn node_document(scope: &mut v8::PinScope<'_, '_>, id: NodeId) -> Option<NodeId> {
    let doc = crate::editing::document_of(scope, id)?;
    crate::node_handle::nid_of(scope, doc.into())
}

// The step `name` of the current realm's bindings that the engine calls (engine.js `hostSteps`, on the realm's host
// object, which no script of a page's can reach): none where the realm has none of that name — no bindings, or none yet.
pub(crate) fn host_step<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str) -> Option<v8::Local<'s, v8::Function>> {
    let host = rusty_racer::host_object(scope);
    let key = v8::String::new(scope, "steps")?;
    let steps = v8::Local::<v8::Object>::try_from(host.get(scope, key.into())?).ok()?;
    let key = v8::String::new(scope, name)?;
    v8::Local::<v8::Function>::try_from(steps.get(scope, key.into())?).ok()
}

// …called with `args`: its answer — None where it threw, which the bindings' steps do only as a script is terminated
// (a listener's exception they report), or the realm has none.
pub(crate) fn call_host_step<'s>(scope: &mut v8::PinScope<'s, '_>, name: &str, args: &[v8::Local<'_, v8::Value>]) -> Option<v8::Local<'s, v8::Value>> {
    let step = host_step(scope, name)?;
    let recv = v8::undefined(scope).into();
    step.call(scope, recv, args)
}

// Install the realm's engine ops (`__dom`: the arena build / query / match surface + attrsView) into |ctx|, building
// the isolate-shared templates on first call. Mirrors install_host_namespace's shape (its own
// HandleScope + ContextScope, safe to re-run per realm — each realm gets its own functions, made from the isolate's
// templates, which find their realm by its context: its id in its embedder data, `realm_id`).
pub(crate) fn install(scope: &mut v8::PinScope<'_, '_, ()>, ctx: &v8::Global<v8::Context>, context_id: i32) {
    v8::scope!(let scope, &mut *scope);
    let context = v8::Local::new(scope, ctx);
    let scope = &mut v8::ContextScope::new(scope, context);

    ensure_templates(scope);
    crate::module_map::key_generated_code(scope, context);
    // (…its global stamped with its realm id: `realm_of_global`)
    let global = context.global(scope);
    let key = realm_key(scope);
    let id = v8::Integer::new(scope, context_id);
    global.set_private(scope, key, id.into());
    // (…and its context, the one its ops run in: `realm_id`)
    // SAFETY: `context` is a live context of this isolate, entered on its thread.
    unsafe { csim_context_set_field(scope.as_raw_isolate_ptr(), &*context, ANNEX_FIELD, REALM_FIELD, context_id) };
    crate::error_stacks::hide_bindings(scope, context);
    // (…the context it replaces, a realm id's last — main's, at every warm reset — retired)
    if let Some(old) = dom(scope).realm_contexts.insert(context_id, ctx.clone()).filter(|old| old != ctx) {
        mark_retired(scope, &old);
    }
    // A new context for a realm id the arena has seen (main's, at every warm reset): nothing of the old context is
    // reachable from it any more, so its nodes go now, as they would one by one as V8 collected them.
    crate::pointer::realm_gone(scope, context_id);
    let d = dom(scope);
    d.arena.realm_begins(context_id);
    d.arena.trusted_types_over();
    d.arenas.remove(&context_id);
    d.page_begins(context_id, false);
    // What the style engine parses — a property, a selector — is what a page's CSSOM may ask about before any style is
    // computed (an inline script runs before the first flush), so the switches that decide it are set first.
    crate::style::enable_properties();

    // The arena for this realm is created lazily (realm(scope, cid) on first touch) and cleared per
    // page by resetArena, so a re-installed realm (main = context_id 0 on every reset) reuses its slot
    // rather than accumulating. Each op below works in the state of the realm whose context it runs in: THIS realm's.
    // The object holding them is made a dictionary from the start, as its ~1500 properties would make it anyway: no
    // realm makes the ~1000 maps its first properties would each add a transition to the realm's Object maps for.
    let object_prototype = v8::Object::new(scope).get_prototype(scope).expect("an object's prototype");
    let ns = v8::Object::with_prototype_and_properties(scope, object_prototype, &[], &[]);
    // The constructor every node's object is made through (node_handle.rs).
    if let Some(base) = crate::node_handle::base_function(scope) {
        let key = v8::String::new(scope, "NodeBase").expect("a short string");
        ns.set(scope, key.into(), base.into());
    }
    // …the constructor every live range's object is made through, and the ops on its boundary points (ranges.rs)
    if let Some(base) = crate::ranges::base_function(scope) {
        let key = v8::String::new(scope, "RangeBase").expect("a short string");
        ns.set(scope, key.into(), base.into());
    }
    crate::ranges::install(scope, ns);
    // …the constructor every NodeIterator's state is held by, and its ops (node_iterators.rs)
    if let Some(base) = crate::node_iterators::base_function(scope) {
        let key = v8::String::new(scope, "NodeIteratorBase").expect("a short string");
        ns.set(scope, key.into(), base.into());
    }
    crate::node_iterators::install(scope, ns);
    // …and an attribute's token set (token_list.rs)
    crate::token_list::install(scope, ns);
    // …and the element lists named by a filter (collections.rs)
    crate::collections::install(scope, ns, context_id);
    crate::mutation_observers::install(scope, ns);
    crate::navigables::install(scope, ns);
    crate::window_indices::install(scope, ns);
    crate::unload_walks::install(scope, ns);
    crate::frame_navigation::install(scope, ns);
    crate::frame_response::install(scope, ns);
    crate::pickers::install(scope, ns);
    crate::plugins::install(scope, ns);
    crate::color_scheme::install(scope, ns);
    crate::worker_import::install(scope, ns);
    crate::load_gates::install(scope, ns);
    crate::document_state::install(scope, ns, context_id);
    crate::document_lifecycle::install(scope, ns);
    crate::document_members::install(scope, ns);
    crate::documents::install(scope, ns);
    crate::toggle_tasks::install(scope, ns);
    crate::selected_coordinates::install(scope, ns);
    crate::realm_location::install(scope, ns);
    crate::document_init::install(scope, ns);
    crate::referrer::install(scope, ns);
    crate::font_resolve::install(scope, ns);
    crate::subresource_obtain::install(scope, ns);
    crate::sheet_feed::install(scope, ns);
    crate::geolocation::install(scope, ns);
    crate::resize_observers::install(scope, ns);
    crate::perf_timeline::install(scope, ns);
    crate::navigation_timing::install(scope, ns);
    crate::xhr_state::install(scope, ns);
    crate::element_flags::install(scope, ns);
    crate::foreign_observations::install(scope, ns);
    crate::observations::install(scope, ns);
    crate::content_visibility::install(scope, ns);
    crate::scroll_timelines::install(scope, ns);
    crate::intersection_observers::install(scope, ns);
    crate::scroll_events::install(scope, ns);
    crate::timers::install(scope, ns, context_id);
    crate::agent_clock::install(scope, ns, context_id, context);
    crate::ce_reactions::install(scope, ns);
    crate::scroll_boxes::install(scope, ns);
    crate::document_scroll::install(scope, ns);
    crate::form_entries::install(scope, ns);
    crate::caret::install(scope, ns);
    crate::text_geometry::install(scope, ns);
    // …and the tree mutation algorithms' checks (mutation.rs)
    crate::mutation::install(scope, ns);
    // …and where one node is against another (traversal.rs)
    crate::traversal::install(scope, ns);
    // …and the namespace lookups (namespaces.rs)
    crate::namespaces::install(scope, ns);
    // …and the event path through shadow trees (event_path.rs)
    crate::event_handlers::install(scope, ns);
    crate::event_path::install(scope, ns);
    // …and the realm's id, which spaces its nodes' handle ids apart from every other realm's (dom-nodes.js `Node`).
    let key = v8::String::new(scope, "realmId").expect("a short string");
    let id = v8::Integer::new(scope, context_id);
    ns.set(scope, key.into(), id.into());
    // A node's making, and the id-level queries over the tree (query / matchesId).
    register(scope, ns, "importNode", import_node);
    register(scope, ns, "setElementPrefix", set_element_prefix);
    // Every other node kind, character-data changes, and the parser's per-node tree steps.
    register(scope, ns, "createNode", create_node);
    register(scope, ns, "setData", set_data);
    register(scope, ns, "appendData", append_data);
    register(scope, ns, "insertChild", insert_child);
    register(scope, ns, "removeChildren", remove_children);
    register(scope, ns, "inspectNode", inspect_node);
    // Element state no attribute carries, for the state pseudo-classes (`:checked`, `:focus`, `:hover`, …).
    register(scope, ns, "setState", set_state);
    register_fast(scope, ns, "state", state, STATE_FAST, context_id);
    register_fast(scope, ns, "realmOf", realm_of, REALM_OF_FAST, context_id);
    register_fast(scope, ns, "isConnected", is_connected, IS_CONNECTED_FAST, context_id);
    register(scope, ns, "relativeNode", relative_node);
    register(scope, ns, "childAt", child_at);
    register(scope, ns, "nodeOf", node_of);
    register(scope, ns, "childNodes", child_nodes);
    register_fast(scope, ns, "childCount", child_count, CHILD_COUNT_FAST, context_id);
    register_fast(scope, ns, "childIndex", child_index_op, CHILD_INDEX_FAST, context_id);
    register_fast(scope, ns, "contains", contains, CONTAINS_FAST, context_id);
    register(scope, ns, "setArena", set_arena);
    register(scope, ns, "setNodeFactory", set_node_factory);
    register(scope, ns, "arenaOf", arena_of);
    register(scope, ns, "pseudoBox", pseudo_box);
    register(scope, ns, "directionality", directionality);
    register(scope, ns, "setTemplateContent", set_template_content);
    register(scope, ns, "doctypeField", doctype_field);
    register(scope, ns, "setIsValue", set_is_value);
    register(scope, ns, "setContainerMargins", set_container_margins);
    register(scope, ns, "setShadowHost", set_shadow_host);
    register(scope, ns, "shadowInit", shadow_init);
    register(scope, ns, "setShadowInit", set_shadow_init);
    // Slot assignment (slots.rs): what each slot is assigned, run over a shadow tree as what it depends on changes, and
    // read back by its slots and its slottables.
    register(scope, ns, "slotAssign", slot_assign);
    register(scope, ns, "assignedSlotOf", assigned_slot_of);
    register(scope, ns, "assignedNodesOf", assigned_nodes_of);
    register(scope, ns, "setCustomStates", set_custom_states);
    register(scope, ns, "query", query);
    register(scope, ns, "matches", matches);
    register(scope, ns, "closest", closest);
    register(scope, ns, "pseudoElementSelector", pseudo_element_selector);
    register(scope, ns, "effectPseudoElement", effect_pseudo_element);
    register(scope, ns, "xpathPrefixes", xpath_prefixes);
    register(scope, ns, "xpathEvaluate", xpath_evaluate);
    register(scope, ns, "nodePath", node_path_op);
    register(scope, ns, "resetArena", reset_arena);
    // The style engine (stylo): the `@font-face` rules of a document's sheets (which sheet_feed.rs hands it).
    // …the realm's sheets they are made of (sheets.rs).
    register(scope, ns, "sheetDrop", sheet_drop);
    crate::style_sheet_object::install(scope, ns);
    // …and CSSOM's rules over them (cssom_rule.rs).
    crate::font_feature_rule::install(scope, ns);
    register(scope, ns, "ruleRules", rule_rules);
    register(scope, ns, "ruleText", rule_text);
    register(scope, ns, "ruleGet", rule_get);
    register(scope, ns, "ruleItems", rule_items);
    register(scope, ns, "ruleSet", rule_set);
    register(scope, ns, "ruleInsert", rule_insert);
    register(scope, ns, "ruleDelete", rule_delete);
    register(scope, ns, "keyframeAppend", keyframe_append);
    register(scope, ns, "keyframeFind", keyframe_find);
    register(scope, ns, "keyframeDelete", keyframe_delete);
    register(scope, ns, "importSheet", import_sheet);
    register(scope, ns, "ruleDrop", rule_drop);
    register(scope, ns, "sheetMedia", sheet_media);
    register(scope, ns, "sheetDisabled", sheet_disabled);
    register(scope, ns, "mediaText", media_text);
    register(scope, ns, "sheetMediaText", sheet_media_text);
    crate::adopted_sheets::install(scope, ns);
    register(scope, ns, "mediaQueries", media_queries);
    register(scope, ns, "mediaAppend", media_append);
    register(scope, ns, "mediaDelete", media_delete);
    register(scope, ns, "styleValue", style_value);
    register(scope, ns, "styleProperties", style_properties);
    // CSSOM's declaration blocks, over the engine's (cssom_decl.rs): each takes the block's TEXT, its kind and the
    // document's mode.
    register(scope, ns, "styleDeclarations", style_declarations);
    register(scope, ns, "declValue", decl_value);
    register(scope, ns, "declImportant", decl_important);
    register(scope, ns, "declText", decl_text);
    register(scope, ns, "declNames", decl_names);
    register(scope, ns, "declSet", decl_set);
    register(scope, ns, "declRemove", decl_remove);
    register(scope, ns, "declReplace", decl_replace);
    register(scope, ns, "declSupports", decl_supports);
    register(scope, ns, "declSupportsCondition", decl_supports_condition);
    register(scope, ns, "cssNumber", css_number);
    register(scope, ns, "mediaMatches", media_matches);
    register(scope, ns, "cssEscape", css_escape);
    register(scope, ns, "styleTick", style_tick);
    register(scope, ns, "styleCommitPending", style_commit_pending);
    register(scope, ns, "styleTakeAnimationEvents", style_take_animation_events);
    crate::animation_ops::install(scope, ns);
    crate::walk_ops::install(scope, ns);
    crate::geometry::install(scope, ns);
    crate::highlights::install(scope, ns);
    crate::hit_test::install(scope, ns);
    crate::scroll_into_view::install(scope, ns);
    crate::rendered::install(scope, ns);
    crate::displayed::install(scope, ns);
    crate::interactable::install(scope, ns);
    crate::focus::install(scope, ns);
    crate::focus_update::install(scope, ns);
    crate::autofocus::install(scope, ns);
    crate::sheet_owners::install(scope, ns);
    crate::link_resource::install(scope, ns);
    crate::link_header::install(scope, ns);
    crate::link_loads::install(scope, ns);
    crate::css_attributes::install(scope, ns);
    crate::blob_urls::install(scope, ns);
    crate::blob_rules::install(scope, ns);
    let edges = dom(scope).arena.edge_gen.store();
    view_word(scope, ns, "edgeGen", edges);
    let changes = dom(scope).arena.change_flags.store();
    view_word(scope, ns, "changeFlags", changes);
    // (…and the realm's generations, its own)
    let arena = realm(scope, context_id);
    let trusted_types = arena.script_texts.is_some();
    let generations = arena.generations.store(trusted_types);
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &generations);
    if let (Some(view), Some(key)) = (v8::Uint32Array::new(scope, buffer, 0, GENERATIONS), v8::String::new(scope, "generations")) {
        ns.set(scope, key.into(), view.into());
    }
    crate::change_on_blur::install(scope, ns);
    crate::character_data::install(scope, ns);
    crate::trusted_types::install(scope, ns);
    crate::element_references::install(scope, ns);
    crate::svg_geometry::install(scope, ns);
    crate::svg_timelines::install(scope, ns);
    crate::smil::install(scope, ns);
    crate::svg_text::install(scope, ns);
    crate::svg_values::install(scope, ns);
    crate::cloning::install(scope, ns);
    crate::range_contents::install(scope, ns);
    crate::editing_commands::install(scope, ns);
    crate::edit_history::install(scope, ns);
    crate::editing_delete::install(scope, ns);
    crate::editing_insert::install(scope, ns);
    crate::xml_parse::install(scope, ns);
    crate::custom_elements::install(scope, ns);
    crate::details::install(scope, ns);
    crate::adopt::install(scope, ns);
    crate::script::install(scope, ns);
    crate::script_fetch::install(scope, ns);
    crate::script_lists::install(scope, ns);
    crate::dialogs::install(scope, ns);
    crate::fullscreen::install(scope, ns);
    crate::connection_steps::install(scope, ns, context_id);
    crate::text_selection::install(scope, ns);
    crate::intersection::install(scope, ns);
    crate::node_handle::install_listeners(scope, ns);
    crate::resolved::install(scope, ns);
    crate::typed_om::install(scope, ns);
    crate::registered_properties::install(scope, ns);
    crate::mime::install(scope, ns);
    crate::media_document::install(scope, ns);
    crate::font_faces::install(scope, ns);
    crate::canvas::install(scope, ns);
    crate::canvas_state::install(scope, ns);
    crate::selection::install(scope, ns);
    crate::canvas_text::install(scope, ns);
    crate::canvas_paint::install(scope, ns);
    crate::media::install(scope, ns);
    crate::text_tracks::install(scope, ns);
    crate::realm_identity::install(scope, ns);
    crate::select_options::install(scope, ns);
    crate::text_setters::install(scope, ns);
    crate::user_activation::install(scope, ns);
    crate::system_clipboard::install(scope, ns);
    crate::blob_registry::install(scope, ns);
    crate::image_requests::install(scope, ns);
    crate::command_state::install(scope, ns);
    crate::drag_and_drop::install(scope, ns);
    crate::drag_data_store::install(scope, ns);
    crate::search_params::install(scope, ns);
    crate::request_state::install(scope, ns);
    crate::response_state::install(scope, ns);
    crate::url_pattern::install(scope, ns);
    crate::sw_router::install(scope, ns);
    crate::ws_state::install(scope, ns);
    crate::event_source_state::install(scope, ns);
    crate::extendable_events::install(scope, ns);
    crate::font_face_state::install(scope, ns);
    crate::font_face_set::install(scope, ns);
    crate::service_worker::install(scope, ns);
    crate::storage_areas::install(scope, ns);
    crate::storage_manager::install(scope, ns);
    crate::paint::install(scope, ns);
    crate::keys::install(scope, ns);
    crate::cache_storage::install(scope, ns);
    crate::cache_matching::install(scope, ns);
    crate::webcrypto::install(scope, ns);
    crate::webauthn::install(scope, ns);
    crate::integrity::install(scope, ns);
    crate::pointer::install(scope, ns);
    crate::viewport::install(scope, ns);
    crate::navigator::install(scope, ns);
    crate::navigation_plan::install(scope, ns);
    crate::location_navigation::install(scope, ns);
    crate::javascript_urls::install(scope, ns);
    crate::module_map::install(scope, ns);
    crate::canvas_path::install(scope, ns);
    crate::dom_matrix::install(scope, ns);
    crate::validity::install(scope, ns);
    crate::form_state::install(scope, ns);
    crate::combobox::install(scope, ns);
    crate::input_types::install(scope, ns);
    crate::data_url::install(scope, ns);
    crate::declarative_refresh::install(scope, ns);
    crate::event_stream::install(scope, ns);
    crate::fetch_request::install(scope, ns);
    crate::sw_request::install(scope, ns);
    crate::sw_registry::install(scope, ns);
    crate::sw_objects::install(scope, ns);
    crate::worker_creation::install(scope, ns);
    crate::fetch_rules::install(scope, ns);
    crate::subresource_plan::install(scope, ns);
    crate::headers::install(scope, ns);
    crate::resource_timing::install(scope, ns);
    crate::multipart::install(scope, ns);
    crate::idb::install(scope, ns);
    crate::wasm::install(scope, ns);
    crate::session_history::install(scope, ns);
    crate::agents::install(scope, ns);
    crate::idb_databases::install(scope, ns);
    crate::web_locks::install(scope, ns);
    crate::abort_signal::install(scope, ns, context_id);
    crate::message_ports::install(scope, ns);
    crate::broadcast_channels::install(scope, ns);
    crate::window_mail::install(scope, ns);
    crate::media_query_lists::install(scope, ns);
    crate::image_bitmaps::install(scope, ns);
    crate::offscreen_canvas::install(scope, ns);
    crate::canvas_image::install(scope, ns);
    crate::caret_moves::install(scope, ns);
    crate::blob_data::install(scope, ns);
    crate::tables::install(scope, ns);
    crate::attributes::install(scope, ns);
    crate::selected_content::install(scope, ns);
    crate::nonce::install(scope, ns);
    crate::csp::install(scope, ns);
    crate::reporting::install(scope, ns);
    crate::popovers::install(scope, ns);
    crate::close_watchers::install(scope, ns);
    crate::activation::install(scope, ns);
    crate::input_value::install(scope, ns);
    crate::image_encode::install(scope, ns);
    crate::serialize::install(scope, ns);
    crate::html_parse::install(scope, ns);
    crate::html_stream::install(scope, ns);
    crate::sanitizer::install(scope, ns);
    crate::hyperlinks::install(scope, ns);
    crate::url_ops::install(scope, ns);
    crate::language::install(scope, ns);
    crate::text_codec::install(scope, ns);
    crate::compression_streams::install(scope, ns);
    crate::view_transitions::install(scope, ns);
    crate::values::install(scope, ns);
    crate::clone::install(scope, ns);
    crate::legacy::install(scope, ns);
    crate::reflect::install(scope, ns);
    crate::host_reads::install(scope, ns);
    crate::document_encoding::install(scope, ns);
    register(scope, ns, "nowNanos", now_nanos);
    // A node's attributes written wholesale, and their namespaces.
    // The store-flip's native-backed attribute store: __dom.attrsView(nid) -> an interceptor object over
    // that node's attributes (the Element constructor installs it in place of the JS `{}`).
    register(scope, ns, "attrsView", attrs_view);
    register(scope, ns, "adoptSubtree", adopt_subtree);
    // …and a node's object, held by its handle from its making (node_handle.rs)
    register(scope, ns, "setNodeObject", crate::node_handle::set_node_object);
    register(scope, ns, "leavingElements", leaving_elements);
    register(scope, ns, "nodesUnder", nodes_under);
    register(scope, ns, "handleEdgesMismatch", handle_edges_mismatch);
    // Free a disposed realm's state and nodes — csim calls this before tearing down a frame realm (main
    // reuses id 0). Takes an explicit id (the realm being dropped), not the caller's own.
    register(scope, ns, "dropRealm", drop_realm);
    register(scope, ns, "discardRealm", discard_realm_op);
    register(scope, ns, "callbackRetired", callback_retired);
    register(scope, ns, "forgetRealmObjects", forget_realm_objects);
    // The layout walk's reuse counts (the pass itself, `ensureLayout`, is walk_ops.rs's).
    register(scope, ns, "layoutMeasureCounts", layout_measure_counts);
    register(scope, ns, "childEntriesMoved", child_entries_moved);
    register(scope, ns, "ruleNodeCount", rule_node_count);
    register(scope, ns, "engineOf", engine_of);
    register(scope, ns, "functionRealm", function_realm);
    register(scope, ns, "defineLazyData", define_lazy_data);
    register(scope, ns, "realmOfGlobal", realm_of_global_op);
    register(scope, ns, "isProxy", is_proxy);
    register(scope, ns, "proxyTarget", proxy_target);
    register(scope, ns, "isPlatformFunction", is_platform_function);
    register(scope, ns, "markPlatformFunction", mark_platform_function);
    // The ops are no property of the global: the realm's bindings take them as the realm is made, before any script of a
    // page's runs (engine.js `__csimTakeEngine`, which the snapshot's global holds until then and loses as it is called),
    // with the realm's host object — rusty_racer's namespace and the host's procs on it, no global's, where the bindings
    // put the steps the host calls — and whether a spec asked for them on the global (`ENGINE_GLOBAL`); and its global
    // keeps them under a private key, for another realm's code holding the window (`engine_of`).
    let global = context.global(scope);
    let key = engine_key(scope);
    global.set_private(scope, key, ns.into());
    let take = v8::String::new(scope, "__csimTakeEngine").expect("a short string");
    if let Some(take) = global.get(scope, take.into()).and_then(|f| v8::Local::<v8::Function>::try_from(f).ok()) {
        let script = take.script_id();
        dom(scope).snapshot_scripts.insert(script);
        let host = rusty_racer::host_object(scope);
        let exposed = v8::Boolean::new(scope, ENGINE_GLOBAL.load(std::sync::atomic::Ordering::Relaxed));
        v8::tc_scope!(let tc, scope);
        let _ = take.call(tc, global.into(), &[ns.into(), host.into(), exposed.into()]);
        if let Some(e) = tc.exception() {
            eprintln!("[csim] realm {context_id}'s bindings refused its engine: {}", e.to_rust_string_lossy(tc));
        }
    }
}

// Register one `__dom.<name>` for a realm — `__dom` the name of a realm's ops object, which its bindings hold as `dom`
// (engine.js): a function of the realm's own, made from the op's template, which the isolate makes once, as its first
// realm registers the op (`op_entry`) — so what V8 makes of a template, its SharedFunctionInfo, is made once too, and a
// realm makes no more than the function itself. Every realm's function is the same op: it finds the realm it works in
// by the context it runs in (`realm_id`). No constructor — an op is called, never `new`ed — so no `prototype` object is
// made with each.
// …and made as the realm's bindings first read it (`op_function`): a realm reads some 150 of its ~1500 ops on a page of
// no script of its own, and making a function from a template — the realm's instantiations cache it — costs some ten
// times what holding the op's place does, a lazy data property (V8's `SetLazyDataProperty`), which its function
// replaces as it is first read: a data property all along, as it always was.
pub(crate) fn register<F: Op>(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, name: &'static str, _callback: F) {
    let callback = v8::MapFnTo::<v8::FunctionCallback>::map_fn_to(guarded_op::<F>);
    let (key, index) = op_entry(scope, ns, name, callback, false, |scope| {
        let template = v8::FunctionTemplate::builder_raw(callback).constructor_behavior(v8::ConstructorBehavior::Throw).build(scope);
        let template = v8::Global::new(scope, template);
        let templates = &mut dom(scope).op_templates;
        templates.push(template);
        Some(templates.len() as i32 - 1)
    });
    let Some(index) = index else { return };
    let index = v8::Integer::new(scope, index);
    ns.set_lazy_data_property_with_data(
        scope,
        key.into(),
        op_function,
        index.into(),
        v8::PropertyAttribute::NONE,
        v8::SideEffectType::HasSideEffect,
        v8::SideEffectType::HasSideEffect,
    );
}
// …the function of the op `__dom` holds the place of under its number, of the realm whose `__dom` it is — which another
// realm's bindings may be the first to read (`engine_of`). (…an error thrown where there is none to make: V8 replaces
// the place with whatever the getter answers, and an op read as undefined would be undefined for good)
fn op_function<'s>(scope: &mut v8::PinScope<'s, '_>, name: v8::Local<'s, v8::Name>, args: v8::PropertyCallbackArguments<'s>, mut rv: v8::ReturnValue<v8::Value>) {
    let index = v8::Local::<v8::Int32>::try_from(args.data()).ok();
    let context = args.holder().get_creation_context(scope);
    let template = index.and_then(|i| scope.get_slot::<Dom>().and_then(|d| d.op_templates.get(i.value() as usize)).map(|t| v8::Local::new(scope, t)));
    let (Some(context), Some(template)) = (context, template) else {
        let message = format!("csim: __dom.{} has no function to make", name.to_rust_string_lossy(scope));
        if let Some(m) = v8::String::new(scope, &message) {
            let error = v8::Exception::error(scope, m);
            scope.throw_exception(error);
        }
        return;
    };
    let scope = &mut v8::ContextScope::new(scope, context);
    if let Some(f) = template.get_function(scope) {
        rv.set(f.into());
    }
}

// …and one with a FAST path (V8's fast API calls): optimised code calls `fast` directly, with no handle scope and no
// arguments object — for an op a hot loop asks of plain numbers, answering a number. Its callback options give it the
// isolate, and so the engine's state, but no context to find its realm by: the template carries `context_id` as its
// data (`fast_dom_mut`), so each realm's is its own. Anything the fast signature does not take falls back to `callback`.
pub(crate) fn register_fast<F: Op>(
    scope: &mut v8::PinScope<'_, '_>,
    ns: v8::Local<'_, v8::Object>,
    name: &'static str,
    _callback: F,
    fast: &'static [v8::fast_api::CFunction],
    context_id: i32,
) {
    let callback = v8::MapFnTo::<v8::FunctionCallback>::map_fn_to(guarded_op::<F>);
    let (key, _) = op_entry(scope, ns, name, callback, true, |_| None);
    let data: v8::Local<v8::Value> = v8::Integer::new(scope, context_id).into();
    let template = v8::FunctionTemplate::builder_raw(callback).data(data).build_fast(scope, fast);
    if let Some(f) = template.get_function(scope) {
        ns.set(scope, key.into(), f.into());
    }
}

// An op's callback: a function item, of no size — the ops are what `register` and `register_fast` take.
pub(crate) trait Op: Copy + for<'s, 'i> Fn(&mut v8::PinScope<'s, 'i>, v8::FunctionCallbackArguments<'s>, v8::ReturnValue<'s, v8::Value>) {}
impl<F> Op for F where F: Copy + for<'s, 'i> Fn(&mut v8::PinScope<'s, 'i>, v8::FunctionCallbackArguments<'s>, v8::ReturnValue<'s, v8::Value>) {}

// The op `F` run with a panic — a bug — caught, where it would otherwise unwind into V8's callback frame and abort the
// process, and the whole suite run with it: thrown to the page as an Error instead, and told on stderr with the op's
// name (after the panic hook's own line, which has its location). The page may catch the Error, and an op that panicked
// halfway through changing the arena leaves it as it was then — nothing here puts it right or poisons it — so the
// example is not certain to fail: the stderr line is the report that always survives. (The style engine's ops and the
// parser's do put their own state right: `style_op`, html_parse.rs `guarded`.) Unwinding costs nothing until there is a
// panic to unwind: the op inlines into the wrapper, its landing pad out of line. Ops registered otherwise — the fast
// API's C functions, the classes' constructors, `Function::builder` callbacks, the indexed property handlers, the getters
// of a lazy data property (`op_function`, `lazy_data`) — are not wrapped.
pub(crate) fn guarded_op<'s, 'i, F: Op>(scope: &mut v8::PinScope<'s, 'i>, args: v8::FunctionCallbackArguments<'s>, rv: v8::ReturnValue<'s, v8::Value>) {
    const { assert!(std::mem::size_of::<F>() == 0, "an op is a function item") };
    // SAFETY: `F` has no bytes for a value to be made of (above), as V8's own callback mapping makes one.
    let op: F = unsafe { std::mem::zeroed() };
    let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| op(scope, args, rv))) else { return };
    let what = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned());
    let message = format!("csim: {} panicked: {}", std::any::type_name::<F>(), what.unwrap_or_default());
    eprintln!("{message}");
    if let Some(m) = v8::String::new(scope, &message) {
        let error = v8::Exception::error(scope, m);
        scope.throw_exception(error);
    }
}

// An op the isolate's realms register (`register`): the callback it was registered with, the name its function is
// under, and the number of its template (`op_templates`) — none for a fast one's, whose realm's is its own
// (`register_fast`).
pub(crate) struct OpEntry {
    callback: v8::FunctionCallback,
    fast: bool,
    key: v8::Global<v8::String>,
    template_index: Option<i32>,
}
// …op `name`'s key and the number of its template, made (`template`) as the isolate's first realm registers it. (…one op
// to a name: a second module registering a name it shares replaced the first's silently — `rangeText`, Range's
// stringifier, once answered as a text control's `setRangeText` — so a name is refused another callback, or another kind,
// than it was first registered with; and, where a build checks itself, a name the realm's `__dom` holds already, as
// anything else set on it.)
fn op_entry<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    ns: v8::Local<'_, v8::Object>,
    name: &'static str,
    callback: v8::FunctionCallback,
    fast: bool,
    template: impl FnOnce(&mut v8::PinScope<'s, '_>) -> Option<i32>,
) -> (v8::Local<'s, v8::String>, Option<i32>) {
    let held = scope.get_slot::<Dom>().and_then(|d| d.op_entries.get(name)).map(|op| {
        assert!(std::ptr::fn_addr_eq(op.callback, callback) && op.fast == fast, "__dom.{name} registered twice");
        (v8::Local::new(scope, &op.key), op.template_index)
    });
    let (key, index) = match held {
        Some(held) => held,
        None => {
            let key = v8::String::new_from_utf8(scope, name.as_bytes(), v8::NewStringType::Internalized).expect("a short string");
            let index = template(scope);
            let entry = OpEntry { callback, fast, key: v8::Global::new(scope, key), template_index: index };
            dom(scope).op_entries.insert(name, entry);
            (key, index)
        }
    };
    debug_assert!(!ns.has_own_property(scope, key.into()).unwrap_or(false), "__dom.{name} registered twice");
    (key, index)
}
// The engine's state, for a fast path (`register_fast`).
pub(crate) fn fast_dom<'a>(options: *mut v8::fast_api::FastApiCallbackOptions<'a>) -> Option<&'a Dom> {
    // SAFETY: V8 hands a fast call its options, whose isolate is the one calling, on its thread.
    unsafe { held_dom((*options).isolate_unchecked()).as_ref() }
}
// …to change, with the calling realm: a fast op's function data is its realm's id (`register_fast`).
pub(crate) fn fast_dom_mut<'a>(options: *mut v8::fast_api::FastApiCallbackOptions<'a>) -> Option<(&'a mut Dom, i32)> {
    // SAFETY: as `fast_dom`, with no borrow of the engine's state held across the call.
    let options = unsafe { &*options };
    let cid = v8::Local::<v8::Int32>::try_from(options.data).map_or(0, |i| i.value());
    unsafe { held_dom(options.isolate_unchecked()).as_mut() }.map(|d| (d, cid))
}

// __dom.realmOf(nid) -> the realm whose tree the node is in, whose state answers for it (-1 for none).
fn realm_of(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let realm = nid_arg(scope, &args, 0).and_then(|id| dom(scope).arena.get(id).map(|n| n.realm));
    rv.set_int32(realm.unwrap_or(-1));
}
fn realm_of_fast(_receiver: v8::Local<v8::Value>, nid: f64, options: *mut v8::fast_api::FastApiCallbackOptions) -> i32 {
    let id = if nid >= 0.0 { NodeId::from_i64(nid as i64) } else { None };
    fast_dom(options).and_then(|d| d.arena.get(id?)).map_or(-1, |n| n.realm)
}
const REALM_OF_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(
    realm_of_fast as _,
    &v8::fast_api::CFunctionInfo::new(
        v8::fast_api::Type::Int32.as_info(),
        &[v8::fast_api::Type::V8Value.as_info(), v8::fast_api::Type::Float64.as_info(), v8::fast_api::Type::CallbackOptions.as_info()],
        v8::fast_api::Int64Representation::Number,
    ),
)];
// __dom.isConnected(nid) -> whether the node is connected (DOM §4.4): its shadow-including root a document.
fn is_connected(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = nid_arg(scope, &args, 0);
    rv.set_bool(id.is_some_and(|id| dom(scope).arena.is_connected(id)));
}
fn is_connected_fast(_receiver: v8::Local<v8::Value>, nid: f64, options: *mut v8::fast_api::FastApiCallbackOptions) -> bool {
    let id = if nid >= 0.0 { NodeId::from_i64(nid as i64) } else { None };
    fast_dom(options).zip(id).is_some_and(|(d, id)| d.arena.is_connected(id))
}
const IS_CONNECTED_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(
    is_connected_fast as _,
    &v8::fast_api::CFunctionInfo::new(
        v8::fast_api::Type::Bool.as_info(),
        &[v8::fast_api::Type::V8Value.as_info(), v8::fast_api::Type::Float64.as_info(), v8::fast_api::Type::CallbackOptions.as_info()],
        v8::fast_api::Int64Representation::Number,
    ),
)];
// __dom.relativeNode(node, kind) -> the node DOM's accessor of `kind` names of `node` (`relative`; the realm's document
// by its slot: `node_arg`), as `node_value` answers it — null for a node with no slot (an Attr); undefined for what is no
// node's object, which Node's tree accessors take for their `this` check (`selfChecked`, gen_bindings.mjs).
fn relative_node(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = match args.get(0).is_number() {
        true => crate::node_handle::node_arg(scope, args.get(0)),
        false => {
            let Some(ptr) = crate::node_handle::handle_of(scope, args.get(0)) else { return };
            // SAFETY: the handle lives while its object, an argument, does.
            unsafe { ptr.as_ref() }.nid()
        }
    };
    let Some(id) = id else { return rv.set_null() };
    let kind = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    let found = dom(scope).arena.relative(id, kind);
    rv.set(node_value(scope, found));
}
// __dom.childAt(nid, index) -> the node's index-th child (a `childNodes` item), as `node_value` answers it — null past
// the last.
fn child_at(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let index = args.get(1).uint32_value(scope).unwrap_or(u32::MAX) as usize;
    let arena = &dom(scope).arena;
    let found = arena.get(id).and_then(|n| n.children.get(index).copied());
    rv.set(node_value(scope, found));
}
// __dom.nodeOf(nid) -> the node with the nid, as `node_value` answers it — for an answer that names nodes by nid (a
// geometry read's offset parent, a scroll plan's scrollers).
fn node_of(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = nid_arg(scope, &args, 0);
    rv.set(node_value(scope, id));
}
// __dom.leavingElements(nid, kind) -> the elements of the node's shadow-including subtree whose removing steps a subtree
// leaving its document runs, in tree order: (kind 0) those an element state is on (`STATE_*`), which may have state to
// undo; (kind 1) the HTML `<iframe>`s and `<frame>`s, whose browsing contexts are discarded — or undefined for none.
fn leaving_elements(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let frames = args.get(1).int32_value(scope) == Some(1);
    let cid = realm_id(scope);
    let found = realm(scope, cid).leaving_elements(id, frames);
    if !found.is_empty() {
        rv.set(nodes_value(scope, cid, &found));
    }
}
// __dom.childNodes(nid) -> the node's children, as `nodes_value` answers.
fn child_nodes(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let kids = realm(scope, cid).get(id).map(|n| n.children.to_vec()).unwrap_or_default();
    rv.set(nodes_value(scope, cid, &kids));
}
// __dom.childIndex(parentNid, childNid) -> the child's index among the parent's children, -1 for no child of it (a
// fast call: the arena keeps each child's position).
fn child_index_of(arena: &RealmArena, parent: NodeId, child: NodeId) -> i32 {
    match arena.get(child) {
        Some(c) if c.parent == Some(parent) => arena.child_index(child) as i32,
        _ => -1,
    }
}
fn child_index_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (parent, child) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1));
    rv.set_int32(parent.zip(child).map_or(-1, |(p, c)| child_index_of(&dom(scope).arena, p, c)));
}
fn child_index_fast(_receiver: v8::Local<v8::Value>, parent: f64, child: f64, options: *mut v8::fast_api::FastApiCallbackOptions) -> i32 {
    fast_dom(options).zip(fast_pair(parent, child)).map_or(-1, |(d, (p, c))| child_index_of(&d.arena, p, c))
}
const CHILD_INDEX_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(
    child_index_fast as _,
    &v8::fast_api::CFunctionInfo::new(
        v8::fast_api::Type::Int32.as_info(),
        &[
            v8::fast_api::Type::V8Value.as_info(),
            v8::fast_api::Type::Float64.as_info(),
            v8::fast_api::Type::Float64.as_info(),
            v8::fast_api::Type::CallbackOptions.as_info(),
        ],
        v8::fast_api::Int64Representation::Number,
    ),
)];
// __dom.childCount(nid, elements) -> how many children the node has — element ones alone, with `elements`.
fn child_count(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = nid_arg(scope, &args, 0);
    let elements = args.get(1).is_true();
    rv.set_uint32(id.map_or(0, |id| dom(scope).arena.child_count(id, elements)));
}
fn child_count_fast(_receiver: v8::Local<v8::Value>, nid: f64, elements: bool, options: *mut v8::fast_api::FastApiCallbackOptions) -> u32 {
    let id = if nid >= 0.0 { NodeId::from_i64(nid as i64) } else { None };
    fast_dom(options).zip(id).map_or(0, |(d, id)| d.arena.child_count(id, elements))
}
const CHILD_COUNT_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(
    child_count_fast as _,
    &v8::fast_api::CFunctionInfo::new(
        v8::fast_api::Type::Uint32.as_info(),
        &[
            v8::fast_api::Type::V8Value.as_info(),
            v8::fast_api::Type::Float64.as_info(),
            v8::fast_api::Type::Bool.as_info(),
            v8::fast_api::Type::CallbackOptions.as_info(),
        ],
        v8::fast_api::Int64Representation::Number,
    ),
)];
// __dom.contains(nid, otherNid) -> whether the other node is the node or one of its descendants (DOM §4.2.1 "inclusive
// descendant": a shadow tree's nodes are no host's).
fn contains(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (a, b) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1));
    rv.set_bool(a.zip(b).is_some_and(|(a, b)| dom(scope).arena.is_inclusive_ancestor(a, b)));
}
fn fast_pair(a: f64, b: f64) -> Option<(NodeId, NodeId)> {
    let id = |n: f64| if n >= 0.0 { NodeId::from_i64(n as i64) } else { None };
    id(a).zip(id(b))
}
fn contains_fast(_receiver: v8::Local<v8::Value>, a: f64, b: f64, options: *mut v8::fast_api::FastApiCallbackOptions) -> bool {
    fast_dom(options).zip(fast_pair(a, b)).is_some_and(|(d, (a, b))| d.arena.is_inclusive_ancestor(a, b))
}
const PAIR_PREDICATE: v8::fast_api::CFunctionInfo = v8::fast_api::CFunctionInfo::new(
    v8::fast_api::Type::Bool.as_info(),
    &[
        v8::fast_api::Type::V8Value.as_info(),
        v8::fast_api::Type::Float64.as_info(),
        v8::fast_api::Type::Float64.as_info(),
        v8::fast_api::Type::CallbackOptions.as_info(),
    ],
    v8::fast_api::Int64Representation::Number,
);
const CONTAINS_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(contains_fast as _, &PAIR_PREDICATE)];
// __dom.setArena(arena) / __dom.arenaOf(realm) -> the calling realm's arena object, for as long as the realm keeps it
// and sets no other; a realm's, or undefined for one that set none or is gone.
fn set_arena(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(arena) = v8::Local::<v8::Object>::try_from(args.get(0)) else { return };
    let cid = realm_id(scope);
    let weak = v8::Weak::new(scope, arena);
    let arenas = &mut dom(scope).arenas;
    arenas.retain(|_, w| !w.is_empty());
    arenas.insert(cid, weak);
}
// __dom.setNodeFactory(factory): the calling realm's node factory — `factory(nid, nodeType, localName, namespace,
// prefix)` makes the object of a node the engine made, of its interface (node_handle.rs `object_of`) — held while the
// realm holds it.
fn set_node_factory(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Ok(factory) = v8::Local::<v8::Function>::try_from(args.get(0)) else { return };
    let cid = realm_id(scope);
    let weak = v8::Weak::new(scope, factory);
    let factories = &mut dom(scope).factories;
    factories.retain(|_, w| !w.is_empty());
    factories.insert(cid, weak);
}
fn arena_of(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(cid) = args.get(0).int32_value(scope) else { return };
    let Some(weak) = dom(scope).arenas.get(&cid).cloned() else { return };
    if let Some(arena) = weak.to_local(scope) {
        rv.set(arena.into());
    }
}

// __dom.importNode(localName, ns, parentNid, attrsFlat, prefix, node) -> nid. Adds an ELEMENT to the arena — the eager
// create at construction, and a spec's bulk build. `attrsFlat` is a flat [name, value, name, value, …] array;
// `parentNid` < 0 makes a root, else the node is appended to that (live) parent; `prefix` a string, or none; `node`
// the element's object, whose handle holds the slot from now on (`node_handle::bind`).
fn import_node(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let (local, local_u16) = read_v8_value(scope, args.get(0));
    let (ns, ns_u16) = read_v8_value(scope, args.get(1));
    let parent = nid_arg(scope, &args, 2);
    let (attributes, attr_u16) = read_attrs_flat(scope, args.get(3));
    let (prefix, prefix_u16) = match args.get(4).is_string() {
        true => {
            let (lossy, exact) = read_v8_value(scope, args.get(4));
            (Some(lossy), exact)
        }
        false => (None, None),
    };
    // (…exactly, beside, where either lost a lone surrogate)
    let name_u16 = (local_u16.is_some() || ns_u16.is_some() || prefix_u16.is_some()).then(|| {
        Box::new(ExactName {
            local: local_u16.unwrap_or_else(|| local.encode_utf16().collect()),
            ns: ns_u16.unwrap_or_else(|| ns.encode_utf16().collect()),
            prefix: prefix.as_ref().map(|p| prefix_u16.unwrap_or_else(|| p.encode_utf16().collect())),
        })
    });
    let (local_name, ns, prefix) = (LocalName::from(local), Namespace::from(ns), prefix.map(String::into_boxed_str));
    let cid = realm_id(scope);
    crate::node_handle::reclaim(dom(scope));
    let (arena, engine) = arena_and_engine(scope, cid);
    let id = arena.create(
        NodeData { local_name, ns, prefix, name_u16, attributes, attr_u16, ..NodeData::of_kind(NodeKind::Element, Vec::new()) },
        parent,
    );
    if let (Some(engine), Some(p)) = (engine, parent) {
        engine.children_changed(arena, p, arena.child_index(id));
        engine.nodes_inserted(arena, &[id]);
    }
    crate::node_handle::bind(scope, args.get(5), id, cid);
    set_nid(scope, &mut rv, id);
}

// __dom.setElementPrefix(node, prefix): the element `node` is the object of has the namespace prefix `prefix` (a string,
// or none) — a custom element "create an element" constructed synchronously, given its prefix after its constructor
// returns (DOM "create an element" 5.1.3.9).
fn set_element_prefix(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let (prefix, units) = match args.get(1).is_string() {
        true => {
            let (lossy, exact) = read_v8_value(scope, args.get(1));
            (Some(lossy), exact)
        }
        false => (None, None),
    };
    dom(scope).arena.set_prefix(id, prefix, units);
}

// __dom.createNode(nodeType, data, parentNid, target, systemId, node) -> nid. Adds any other node — a Text / CDATA /
// Comment / PI with its data (and a PI its target), a Document, a DocumentFragment or ShadowRoot, a DocumentType (its
// name the data, its public identifier the target) — appended to `parentNid` when that is live; `node` its object, as
// importNode's.
fn create_node(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let node_type = args.get(0).uint32_value(scope).unwrap_or(0);
    let kind = NodeKind::from_node_type(node_type);
    let data = utf16_arg(scope, args.get(1));
    let doctype_ids = (node_type == DOCUMENT_TYPE_NODE)
        .then(|| Box::new((utf16_arg(scope, args.get(3)), utf16_arg(scope, args.get(4)))));
    let parent = nid_arg(scope, &args, 2);
    let local_name = if kind == NodeKind::ProcessingInstruction {
        LocalName::from(args.get(3).to_rust_string_lossy(scope))
    } else {
        LocalName::default()
    };
    let cid = realm_id(scope);
    crate::node_handle::reclaim(dom(scope));
    let (arena, engine) = arena_and_engine(scope, cid);
    let id = arena.create(NodeData { local_name, cdata: node_type == CDATA_SECTION_NODE, doctype_ids, ..NodeData::of_kind(kind, data) }, parent);
    if let (Some(engine), Some(p)) = (engine, parent) {
        engine.children_changed(arena, p, arena.child_index(id));
    }
    crate::node_handle::bind(scope, args.get(5), id, cid);
    set_nid(scope, &mut rv, id);
}

// A string argument's UTF-16 code units, exactly (empty for a non-string).
pub(crate) fn utf16_arg(scope: &mut v8::PinScope<'_, '_>, val: v8::Local<'_, v8::Value>) -> Vec<u16> {
    let Ok(s) = v8::Local::<v8::String>::try_from(val) else { return Vec::new() };
    let mut u = vec![0u16; s.length()];
    s.write_v2(scope, 0, &mut u, v8::WriteFlags::empty());
    u
}

// __dom.setData(node, data): a character data node's data became `data` (a string) — the one the node holds from now on
// (node_handle.rs `wrote_data`).
fn set_data(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    write_data(scope, &args, false);
}

// A text node's data moved: all a selector can see of it is whether there is any (`:empty`, and a `:has()` asking
// that), so only a change between none and some is a change to its parent's children as the style engine counts them.
// Anything else restyles nothing — a text edit under a page with a `:has()` rule anywhere restyled the whole document.
fn text_changed(arena: &mut RealmArena, engine: Option<&mut crate::style::StyleEngine>, id: NodeId, had_text: bool) {
    let has_text = arena.get(id).is_some_and(|n| !n.data.is_empty());
    let (Some(engine), Some(p)) = (engine, arena.parent_of(id)) else { return };
    if has_text == had_text {
        // (…but a quirks-mode margin, by whether it is white space alone)
        engine.text_changed(arena, p, id);
    } else {
        engine.children_changed(arena, p, arena.child_index(id));
    }
}

// __dom.appendData(node, data): `data` was appended to a character data node's data — the parser's text coalescing and
// `appendData`, which a whole-string setData per append made quadratic (the string it holds is the two strings joined, a
// cons string, which no append copies either).
fn append_data(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    write_data(scope, &args, true);
}
// …both, in the realm the node's slot is in, whose style engine hears of it.
fn write_data(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, appended: bool) {
    let Some(data) = args.get(1).to_string(scope) else { return };
    write_data_of(scope, args.get(0), data, appended);
}
// …or `units` spliced over `count` code units at `offset` of node `id`'s data, in the arena alone (its handle's string
// made again when next read: node_handle.rs `forget_data`) — its parent's style block the caller's to update.
pub(crate) fn splice_data(scope: &mut v8::PinScope<'_, '_>, id: NodeId, offset: usize, count: usize, units: &[u16]) {
    let Some(cid) = dom(scope).arena.get(id).map(|n| n.realm) else { return };
    let (arena, engine) = arena_and_engine(scope, cid);
    arena.state_epoch += 1;
    let mut had_text = false;
    if let Some(node) = arena.get_mut(id) {
        had_text = !node.data.is_empty();
        node.data.splice(offset..offset + count, units.iter().copied());
    }
    arena.note_marker(id);
    text_changed(arena, engine, id, had_text);
}
// …`node`'s (the object): the node's data, or `appended` to it. Whether that changed it.
pub(crate) fn write_data_of(scope: &mut v8::PinScope<'_, '_>, node: v8::Local<'_, v8::Value>, data: v8::Local<'_, v8::String>, appended: bool) -> bool {
    let Some(id) = crate::node_handle::wrote_data(scope, node, data, appended) else { return false };
    let units = utf16_arg(scope, data.into());
    let Some(cid) = dom(scope).arena.get(id).map(|n| n.realm) else { return false };
    let (arena, engine) = arena_and_engine(scope, cid);
    // (…data written as it was changes no text — but a `<style>`'s block is updated all the same, as by any write)
    let unchanged = if appended { units.is_empty() } else { arena.get(id).is_some_and(|n| n.data == units) };
    if !unchanged {
        // (Text is a state input: a textarea's default value, an option's.)
        arena.state_epoch += 1;
        let mut had_text = false;
        if let Some(node) = arena.get_mut(id) {
            had_text = !node.data.is_empty();
            if appended {
                node.data.extend_from_slice(&units);
            } else {
                node.data = units;
            }
        }
        arena.note_marker(id);
        text_changed(arena, engine, id, had_text);
    }
    if let Some(p) = arena.parent_of(id) {
        arena.style_block_changed(p);
    }
    !unchanged
}

// __dom.insertChild(parentNid, childNid, beforeNid): the child is moved to `parentNid`, before `beforeNid` (a live child
// of it) or at the end. The parser's per-node step — one call per inserted node instead of re-listing the parent.
fn insert_child(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    let (Some(parent), Some(child)) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else {
        return;
    };
    let before = nid_arg(scope, &args, 2);
    let cid = realm_id(scope);
    insert_nodes(scope, cid, parent, &[child], before);
}

// DOM "insert"'s edges: `nodes` the children of `parent` before `before` (last where it is none) — taken from where they
// are first — and the live ranges' insert steps for them, the style engine told of each list that changed, and the slot
// steps of each parent they left and of `parent` (`slot_steps`).
pub(crate) fn insert_nodes(scope: &mut v8::PinScope<'_, '_>, cid: i32, parent: NodeId, nodes: &[NodeId], before: Option<NodeId>) {
    let (arena, mut engine) = arena_and_engine(scope, cid);
    // (…one — the commonest insertion, a node at a time — allocating nothing)
    if let [node] = *nodes {
        let old = arena.parent_of(node);
        let was_at = arena.child_index(node);
        if let (Some(engine), Some(_)) = (engine.as_deref_mut(), old) {
            engine.node_left(arena, node);
        }
        arena.insert_child(parent, node, before);
        if let Some(engine) = engine {
            let at = arena.child_index(node);
            match old {
                Some(o) if o != parent => engine.children_changed(arena, o, was_at),
                Some(_) => engine.children_changed(arena, parent, at.min(was_at)),
                None => {}
            }
            if old != Some(parent) {
                engine.children_changed(arena, parent, at);
            }
            engine.nodes_inserted(arena, nodes);
        }
        if let Some(o) = old.filter(|&o| o != parent) {
            arena.children_removed(o);
        }
        arena.sheet_owners_moved(parent, nodes);
        if before.is_some() && arena.parent_of(node) == Some(parent) {
            let index = arena.child_index(node) as u32;
            crate::ranges::inserted(scope, parent, index, 1);
        }
        if let Some(o) = old.filter(|&o| o != parent) {
            slot_steps(scope, cid, o, nodes, true);
        }
        slot_steps(scope, cid, parent, nodes, false);
        insertion_steps(scope, cid, nodes);
        return;
    }
    let old: Vec<(NodeId, NodeId)> = nodes.iter().filter_map(|&n| arena.parent_of(n).map(|p| (p, n))).collect();
    // (…the first place each parent they leave loses one at)
    let mut first_left: Vec<(NodeId, usize)> = Vec::new();
    for &(o, n) in &old {
        let at = arena.child_index(n);
        match first_left.iter_mut().find(|(p, _)| *p == o) {
            Some((_, first)) => *first = (*first).min(at),
            None => first_left.push((o, at)),
        }
    }
    if let Some(engine) = engine.as_deref_mut() {
        for &n in nodes.iter().filter(|&&n| arena.parent_of(n).is_some()) {
            engine.node_left(arena, n);
        }
    }
    let inserted = arena.insert_children(parent, nodes, before);
    // (…where they went, past the first: a boundary in the parent after it moves by them)
    let index = inserted.first().map(|&n| arena.child_index(n));
    // (…each parent they left, with the ones that left it)
    let mut left: Vec<(NodeId, Vec<NodeId>)> = Vec::new();
    for (o, n) in old.into_iter().filter(|&(o, _)| o != parent) {
        match left.iter_mut().find(|(p, _)| *p == o) {
            Some((_, from)) => from.push(n),
            None => left.push((o, vec![n])),
        }
    }
    if let Some(engine) = engine {
        let from = |p: NodeId| first_left.iter().find(|&&(o, _)| o == p).map_or(usize::MAX, |&(_, at)| at);
        for (o, _) in &left {
            engine.children_changed(arena, *o, from(*o));
        }
        engine.children_changed(arena, parent, index.unwrap_or(usize::MAX).min(from(parent)));
        engine.nodes_inserted(arena, &inserted);
    }
    for (o, _) in &left {
        arena.children_removed(*o);
    }
    arena.sheet_owners_moved(parent, &inserted);
    if let Some(index) = index.filter(|_| before.is_some()) {
        crate::ranges::inserted(scope, parent, index as u32, inserted.len() as u32);
    }
    for (o, from) in left {
        slot_steps(scope, cid, o, &from, true);
    }
    slot_steps(scope, cid, parent, &inserted, false);
    insertion_steps(scope, cid, &inserted);
}
// The insertion steps of the inserted nodes' elements the engine runs (`element_insertion_steps`).
fn insertion_steps(scope: &mut v8::PinScope<'_, '_>, cid: i32, nodes: &[NodeId]) {
    let arena = realm(scope, cid);
    arena.element_insertion_steps(nodes);
    let released = arena.registry_insertion_steps(nodes);
    arena.scoped_document_steps(nodes);
    if !released.is_empty() {
        crate::ce_reactions::release_registries(scope, released);
    }
}

// __dom.setState(nid, mask, bits) -> the bits it had: the element's state bits (`STATE_*`) under `mask` become `bits`.
fn set_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    let mask = args.get(1).uint32_value(scope).unwrap_or(0);
    let bits = args.get(2).uint32_value(scope).unwrap_or(0);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let had = arena.get(id).map_or(0, |n| n.state);
    let next = (had & !mask) | (bits & mask);
    if next != had {
        // (…a radio's checkedness set to true unchecks the rest of its group, whatever set it — a click, `.checked`, a
        // form's reset — §4.10.5.1.15: where it was not checked, as Chrome and Firefox)
        let was_checked = mask & (STATE_CHECKED | STATE_CHECKED_DIRTY) != 0 && arena.is_checked(id);
        arena.set_state(id, next);
        if mask & (STATE_CHECKED | STATE_CHECKED_DIRTY) != 0 && !was_checked && arena.is_checked(id) {
            arena.radio_steps(id);
        }
    }
    rv.set_uint32(had);
}

// __dom.state(nid) -> the element's state bits (`STATE_*`): what a script or the user did to it that no attribute
// records, the engine's alone. (A node's slot is the isolate's, whichever realm asks.)
fn state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    rv.set_uint32(dom(scope).arena.get(id).map_or(0, |n| n.state));
}
fn state_fast(_receiver: v8::Local<v8::Value>, nid: f64, options: *mut v8::fast_api::FastApiCallbackOptions) -> u32 {
    let id = if nid >= 0.0 { NodeId::from_i64(nid as i64) } else { None };
    fast_dom(options).and_then(|d| d.arena.get(id?)).map_or(0, |n| n.state)
}
const STATE_FAST: &[v8::fast_api::CFunction] = &[v8::fast_api::CFunction::new(
    state_fast as _,
    &v8::fast_api::CFunctionInfo::new(
        v8::fast_api::Type::Uint32.as_info(),
        &[v8::fast_api::Type::V8Value.as_info(), v8::fast_api::Type::Float64.as_info(), v8::fast_api::Type::CallbackOptions.as_info()],
        v8::fast_api::Int64Representation::Number,
    ),
)];

// __dom.doctypeField(nid, field) -> a doctype's name (0), public identifier (1) or system identifier (2), exactly as
// the DOM holds them — '' for a node that is no doctype.
fn doctype_field(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let field = args.get(1).uint32_value(scope).unwrap_or(u32::MAX);
    // (…the node wherever it is — the arena is every realm's)
    let id = nid_arg(scope, &args, 0);
    let units = id.and_then(|id| dom(scope).arena.get(id)).and_then(|n| {
        let (public, system) = n.doctype_ids.as_deref()?;
        Some(match field {
            0 => n.data.clone(),
            1 => public.clone(),
            2 => system.clone(),
            _ => Vec::new(),
        })
    });
    rv.set(utf16_value(scope, &units.unwrap_or_default()));
}

// __dom.setTemplateContent(nid, contentNid): a `<template>`'s contents, the fragment `contentNid` (-1 for none).
fn set_template_content(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let content = nid_arg(scope, &args, 1);
    let cid = realm_id(scope);
    realm(scope, cid).set_template_content(id, content);
}

// __dom.setIsValue(nid, value): the `is` value an element was made with (null for none).
fn set_is_value(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let v = args.get(1);
    let value = (!v.is_null_or_undefined()).then(|| utf16_arg(scope, v).into_boxed_slice());
    let cid = realm_id(scope);
    if let Some(node) = realm(scope, cid).get_mut_quietly(id) {
        node.is_value = value;
    }
}

// An image's natural dimensions and ratio (CSS Images 3 §4.1): a raster image's width and height; an SVG image's from
// its root's `width` and `height` (absolute lengths) and `viewBox` — any of which it may not have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NaturalSize {
    pub(crate) width: Option<f64>,
    pub(crate) height: Option<f64>,
    pub(crate) view_box: Option<(f64, f64)>,
}

// The density an infinite one — an image's of a source size of 0 — divides a natural size by: one that leaves it 0 to the
// layout (`NaturalSize::own`), and its ratio, which both browsers go on sizing and fitting the image by.
const DENSEST: f64 = 1e30;
// …and the largest dimension a sparse one leaves an image, Chrome's (2³¹ - 1 64ths of a pixel), which keeps its ratio.
const LARGEST: f64 = i32::MAX as f64 / 64.0;

// The default object size of a replaced element (CSS Images 3 §5.1: "300px × 150px").
pub(crate) const DEFAULT_OBJECT_SIZE: [f64; 2] = [300.0, 150.0];

impl NaturalSize {
    // The length `v`, a natural dimension, is on its own: 0 where it is one of an image infinitely dense.
    pub(crate) fn own(v: f64) -> f64 {
        if v < 1e-15 { 0.0 } else { v }
    }
    // A raster image's.
    pub(crate) fn sized(width: f64, height: f64) -> NaturalSize {
        NaturalSize { width: Some(width), height: Some(height), view_box: None }
    }
    // …of a source of the pixel density `density` (a `2x` candidate's 100x50 bitmap is 50x25: HTML's density-corrected natural
    // size, which lays the image out).
    pub(crate) fn over(self, density: f64) -> NaturalSize {
        let largest = self.width.unwrap_or(0.0).max(self.height.unwrap_or(0.0));
        let density = density.clamp((largest / LARGEST).min(DENSEST), DENSEST);
        let of = |v: Option<f64>| v.map(|v| v / density);
        NaturalSize { width: of(self.width), height: of(self.height), view_box: self.view_box }
    }
    // …of a box of the used `zoom` `zoom`, which "multiplies the natural size of all replaced elements, background images, and
    // nested frames" (CSS Viewport 1).
    pub(crate) fn zoomed(self, zoom: f64) -> NaturalSize {
        if zoom == 1.0 { self } else { self.over(1.0 / zoom) }
    }
    // Its natural ratio, its width over its height: that of its dimensions, else its view box's — none for a gradient, or an SVG
    // image of neither.
    pub(crate) fn ratio(self) -> Option<f64> {
        match (self.width, self.height) {
            (Some(w), Some(h)) => (w > 0.0 && h > 0.0).then(|| w / h),
            _ => self.view_box.map(|(w, h)| w / h),
        }
    }
    // The size of that ratio that just fits in `[w, h]`, or, to `cover` it, just covers it (CSS Images 3 §5.3): the whole of
    // it for one of none.
    pub(crate) fn fitted(self, [w, h]: [f64; 2], cover: bool) -> [f64; 2] {
        match self.ratio() {
            Some(ratio) if (w / h > ratio) == cover => [w, w / ratio],
            Some(ratio) => [h * ratio, h],
            None => [w, h],
        }
    }
    // The concrete size it is drawn at where nothing else sizes it (CSS Images 3 §5.2, the default sizing algorithm
    // with no specified size): its own dimensions, a missing one from the other through its ratio, else the default object
    // size's — contained in that, keeping the ratio, where only a ratio is known.
    pub(crate) fn sized_in(self, default: [f64; 2]) -> [f64; 2] {
        match (self.width, self.height, self.ratio()) {
            (Some(w), Some(h), _) => [w, h],
            (Some(w), None, ratio) => [w, ratio.map_or(default[1], |r| w / r)],
            (None, Some(h), ratio) => [ratio.map_or(default[0], |r| h * r), h],
            (None, None, _) => self.fitted(default, false),
        }
    }
    // …that of an `<svg>` with a dimension of 0, which has no ratio of its own, by its view box's: 0 to the layout, but where
    // its inline size, its height in a `vertical` writing mode, is none.
    pub(crate) fn by_view_box(self, vertical: bool) -> NaturalSize {
        let Some((w, h)) = self.view_box.filter(|_| self.width == Some(0.0) || self.height == Some(0.0)) else { return self };
        let least = if vertical { h } else { w } / DENSEST;
        let inline = if vertical { self.height } else { self.width }.filter(|&size| size > 0.0).unwrap_or(least);
        let [width, height] = if vertical { [inline * w / h, inline] } else { [inline, inline * h / w] };
        NaturalSize { width: Some(width), height: Some(height), ..self }
    }
    // …by the default object size of a replaced element.
    pub(crate) fn concrete(self) -> (f64, f64) {
        self.sized_in(DEFAULT_OBJECT_SIZE).into()
    }
}

// An `<img>`'s or a plugin's decoded image's natural size (`NaturalSize`: image_requests.rs, its current request's;
// plugins.rs `shows`) — or none: nothing decoded.
impl RealmArena {
    // …element `id`'s, a dimension of no finite size none, nor a view box of no positive one.
    pub(crate) fn set_natural_size(&mut self, id: NodeId, natural: Option<NaturalSize>) {
        let size = |v: Option<f64>| v.filter(|v| v.is_finite() && *v >= 0.0);
        let natural = natural.map(|n| {
            let view_box = n.view_box.filter(|&(vw, vh)| vw > 0.0 && vh > 0.0);
            NaturalSize { width: size(n.width), height: size(n.height), view_box }.over(self.image_density(id))
        });
        if let Some(node) = self.get_mut(id) {
            node.natural_size = natural;
        }
    }
}

// __dom.directionality(element) -> whether its directionality is rtl (`element_state::is_rtl`, what `:dir()` matches).
fn directionality(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    let Some(id) = crate::node_handle::nid_of(scope, args.get(0)) else { return rv.set_bool(false) };
    rv.set_bool(realm(scope, cid).is_rtl(id));
}

// __dom.setContainerMargins(bodyNid, marginwidth, marginheight): the frame's two attributes as they stand (`null` for
// one it lacks), and the body to restyle where they changed (-1 before the document has one).
fn set_container_margins(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    let mut margins = [None, None];
    for (i, m) in margins.iter_mut().enumerate() {
        let v = args.get(i as i32 + 1);
        if !v.is_null_or_undefined() {
            *m = Some(v.to_rust_string_lossy(scope));
        }
    }
    let body = nid_arg(scope, &args, 0);
    let cid = realm_id(scope);
    let (arena, engine) = arena_and_engine(scope, cid);
    if arena.container_margins == margins {
        return;
    }
    if let Some(id) = body {
        before_attribute_write(arena, engine, id, &["marginwidth", "marginheight"]);
    }
    arena.container_margins = margins;
    if let Some(node) = body.and_then(|id| arena.get_mut(id)) {
        node.attr_changed(Some("marginwidth"));
    }
}

// The strings of an array argument, none for anything else.
pub(crate) fn string_list_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Vec<String> {
    let Ok(list) = v8::Local::<v8::Array>::try_from(value) else { return Vec::new() };
    (0..list.length()).filter_map(|i| list.get_index(scope, i).map(|v| v.to_rust_string_lossy(scope))).collect()
}

// __dom.pseudoBox(nid, which) -> the slot of the box an element's `::before` (0) or `::after` (1) generates — -1 for one
// that never rendered.
fn pseudo_box(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let which = (args.get(1).number_value(scope).unwrap_or(0.0) as usize).min(1);
    let at = nid_arg(scope, &args, 0).and_then(|id| dom(scope).arena.get(id)?.pseudo_box(which));
    match at.filter(|&b| dom(scope).arena.get(b).is_some()) {
        Some(b) => set_nid(scope, &mut rv, b),
        None => rv.set_int32(-1),
    }
}

// __dom.setCustomStates(nid, names): the element's custom states (`ElementInternals.states`) become `names`.
fn set_custom_states(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Some(id) = nid_arg(scope, &args, 0) else {
        return;
    };
    let states = string_list_arg(scope, args.get(1));
    let cid = realm_id(scope);
    let (arena, engine) = arena_and_engine(scope, cid);
    arena.set_custom_states(id, states);
    if let Some(engine) = engine {
        engine.custom_states_changed(arena, id);
    }
}

// __dom.shadowInit(root) -> a shadow root's init bits (`SHADOW_*`), 0 for anything else.
fn shadow_init(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = crate::node_handle::nid_of(scope, args.get(0));
    rv.set_uint32(id.and_then(|id| dom(scope).arena.get(id)).map_or(0, |n| u32::from(n.shadow_init)));
}
// __dom.setShadowInit(root, bit, on): one of its bits set or cleared — a declarative root reused, a root made available
// to element internals.
fn set_shadow_init(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let bit = args.get(1).uint32_value(scope).unwrap_or(0) as u8;
    let on = args.get(2).is_true();
    if let Some(n) = dom(scope).arena.get_mut_quietly(id) {
        n.shadow_init = if on { n.shadow_init | bit } else { n.shadow_init & !bit };
    }
}
// __dom.setShadowHost(rootNid, hostNid, init): the shadow root `rootNid` is attached to `hostNid`, with the init
// (`SHADOW_*`) `attachShadow` was told.
fn set_shadow_host(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    let (Some(root), Some(host)) = (nid_arg(scope, &args, 0), nid_arg(scope, &args, 1)) else {
        return;
    };
    let cid = realm_id(scope);
    let init = args.get(2).uint32_value(scope).unwrap_or(0) as u8;
    let (arena, engine) = arena_and_engine(scope, cid);
    arena.set_shadow_host(root, host, init);
    if let Some(engine) = engine {
        engine.shadow_attached(arena, host);
    }
    // (…the host rendering its empty shadow tree now, every light child out of the flat tree until a slot takes it — no
    // DOM mutation says so: Chrome drops `<div id=h><div style="height:50px">` to 0 the moment the root is attached — and
    // the host's text "" where a memo kept its children's)
    let children = arena.get(host).map_or(0, |n| n.children.len() as u32);
    arena.note_shown_changed(1 + children);
}

// The nids a JS array lists (an entry that is none skipped).
pub(crate) fn nids_arg(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Vec<NodeId> {
    let Ok(arr) = v8::Local::<v8::Array>::try_from(value) else { return Vec::new() };
    (0..arr.length())
        .filter_map(|i| arr.get_index(scope, i).and_then(|v| v.integer_value(scope)).and_then(NodeId::from_i64))
        .collect()
}
// The slots of the shadow tree `root` assigned for an `assign()`, each one whose assigned nodes changed signaled and what it
// shows marked.
fn assign_tree(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId) {
    let changed = assign_slots_in(scope, cid, Some(root), &[]);
    // (…each slot whose assigned nodes changed, and the nodes that LEFT it: the flat tree changed shape under it — what it
    // lays out is its new assigned set, inheriting from it, which no DOM mutation marks, the light node that moved being
    // under the host — and the nodes that left move with nothing above them that the change marks; the text memos
    // (`innerText`, Capybara's text) key on the settle generation, which an `assign()` moves nothing else of)
    let arena = realm(scope, cid);
    for c in &changed {
        arena.note_shown_changed(1 + c.left.len() as u32);
    }
}

// "Assign slottables for a tree" of the shadow tree `root` and the slots `extra` (`slots::assign`), the style engine told
// of each slot whose assigned nodes changed, and each signaled.
pub(crate) fn assign_slots_in(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: Option<NodeId>, extra: &[NodeId]) -> Vec<crate::slots::Changed> {
    let (arena, mut engine) = arena_and_engine(scope, cid);
    let changed = crate::slots::assign(arena, root, extra, |arena, slot, old, now| {
        if let Some(engine) = engine.as_deref_mut() {
            for &n in old.iter().filter(|n| !now.contains(n)).chain(now.iter().filter(|n| !old.contains(n))) {
                engine.node_left(arena, n);
            }
            engine.slot_assignment_changed(arena, slot);
        }
    });
    for c in &changed {
        crate::mutation_observers::signal(scope, c.slot);
    }
    changed
}
// DOM "insert" and "remove"'s slot steps, as `nodes` were inserted into `parent` or (`removed`) removed from it: a
// host's children changed, so its shadow tree is assigned anew; a slot came into or left a shadow tree, so its tree is
// (and a slot that left, with it); and a slot showing its fallback content — its children — had them change, so it is
// signaled (DOM insert step 7.5, remove step 9: the parent alone, whose `slotchange` an enclosing slot sees bubble).
// Nothing in a realm with no shadow host.
fn slot_steps(scope: &mut v8::PinScope<'_, '_>, cid: i32, parent: NodeId, nodes: &[NodeId], removed: bool) {
    let (arena, mut engine) = arena_and_engine(scope, cid);
    arena.assign_picker(engine.as_deref_mut(), parent);
    if let Some(engine) = engine {
        arena.tell_details_moved(engine);
    }
    if !arena.shadow_hosts {
        return;
    }
    let host_tree = arena.get(parent).and_then(|p| p.shadow_root);
    let slots: Vec<NodeId> = nodes.iter().flat_map(|&n| crate::slots::slots_in(arena, n)).collect();
    let slot_tree = (!slots.is_empty()).then(|| crate::slots::enclosing_shadow_root(arena, parent));
    if host_tree.is_some() {
        assign_slots_in(scope, cid, host_tree, &[]);
    }
    if let Some(root) = slot_tree {
        assign_slots_in(scope, cid, root, if removed { &slots } else { &[] });
    }
    let arena = realm(scope, cid);
    let showing_fallback = crate::slots::is_slot(arena, parent)
        && arena.get(parent).is_some_and(|p| p.assigned.is_empty())
        && crate::slots::enclosing_shadow_root(arena, parent).is_some();
    if showing_fallback {
        crate::mutation_observers::signal(scope, parent);
    }
}
// The steps of an attribute write the engine runs after it: the slot steps (`slot_attribute_steps`), an element
// reference's (its explicitly set elements forgotten, element_references.rs), and a radio button's (`radio_steps`) — as
// its `name`, `type` or `form` written changed its group, or its `checked` its checkedness from false (`was_checked`) to
// true: one dirty has a checkedness of its own, which its attribute no longer sets.
fn attribute_steps(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, names: &[&str], was_checked: bool) {
    slot_attribute_steps(scope, cid, id, names);
    let arena = realm(scope, cid);
    arena.forget_explicit_elements(id, names);
    let regrouped = names.iter().any(|n| matches!(*n, "name" | "type" | "form"));
    let checked = names.contains(&"checked") && !was_checked && arena.is_checked(id);
    if regrouped || checked {
        arena.radio_steps(id);
    }
    if names.iter().any(|n| matches!(*n, "name" | "content")) {
        arena.meta_referrer_steps(id);
        arena.meta_color_scheme_steps(id);
    }
    if names.iter().any(|n| matches!(*n, "begin" | "end")) {
        arena.smil_timing_steps(id);
    }
    arena.note_style_attributes(id, |name| names.contains(&name));
}
// …and the attribute change steps': a slottable's `slot` changed, so the slot it was assigned is assigned anew and then
// the one that takes it now (DOM "slottable" attribute change steps: its old slot's `slotchange` first) — the rest of
// its parent's shadow tree is; and a slot's `name`, so its tree is.
fn slot_attribute_steps(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, names: &[&str]) {
    let arena = realm(scope, cid);
    if !arena.shadow_hosts {
        return;
    }
    if names.contains(&"slot") {
        let was = arena.get(id).and_then(|n| n.assigned_slot).filter(|&s| arena.get(s).is_some());
        let tree = arena.parent_of(id).and_then(|p| arena.get(p)).and_then(|p| p.shadow_root);
        if let Some(was) = was {
            assign_slots_in(scope, cid, None, &[was]);
        }
        if tree.is_some() {
            assign_slots_in(scope, cid, tree, &[]);
        }
    }
    let arena = realm(scope, cid);
    if names.contains(&"name") && crate::slots::is_slot(arena, id) {
        let tree = crate::slots::enclosing_shadow_root(arena, id);
        if tree.is_some() {
            assign_slots_in(scope, cid, tree, &[]);
        }
    }
}

// __dom.slotAssign(slotNid, [nid, …]): HTML's `slot.assign(...nodes)` (slots.rs `assign_manual`), and the slots of the
// shadow trees that moved assigned (DOM "assign slottables for a tree"). A slot in a shadow tree given other nodes than it
// was last given is signaled where those are not the ones assigned to it — one is not its host's child, or its tree assigns by
// name — which DOM does where its assigned nodes changed alone (Chrome 159, Firefox 162). Not one given the very nodes it has by
// name, nor none, where the two part.
fn slot_assign(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(slot) = nid_arg(scope, &args, 0) else { return };
    let nodes = nids_arg(scope, args.get(1));
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let given = |arena: &RealmArena| arena.get(slot).map_or_else(Vec::new, |s| s.manual_assigned.clone());
    let had = given(arena);
    let roots = arena.assign_manual(slot, &nodes);
    let now = given(arena);
    for root in roots {
        assign_tree(scope, cid, root);
    }
    let arena = realm(scope, cid);
    let differs = arena.get(slot).is_some_and(|s| now != s.assigned);
    if !now.is_empty() && now != had && differs && crate::slots::enclosing_shadow_root(arena, slot).is_some() {
        crate::mutation_observers::signal(scope, slot);
    }
}

// __dom.assignedSlotOf(nid) -> the slot a slottable is assigned to (HTML "find a slot"), none or it, as `nodes_value`
// answers.
fn assigned_slot_of(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let slot = crate::event_path::assigned_slot(arena, id);
    let answer = nodes_value(scope, cid, slot.as_slice());
    rv.set(answer);
}

// __dom.assignedNodesOf(slotNid, flatten) -> a slot's assigned nodes ("find slottables"), or with `flatten` its flattened
// ones ("find flattened slottables"), as `nodes_value` answers them.
fn assigned_nodes_of(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Some(slot) = nid_arg(scope, &args, 0) else { return };
    let flatten = args.get(1).is_true();
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let ids = if flatten {
        let mut out = Vec::new();
        crate::slots::flattened(arena, slot, &mut out);
        out
    } else {
        arena.get(slot).map_or(Vec::new(), |s| s.assigned.clone())
    };
    let answer = nodes_value(scope, cid, &ids);
    rv.set(answer);
}

// __dom.inspectNode(nid) -> [kind, localName, data, parentNid, state, hostNid, value, childNid, …] (`value` undefined
// while clean), or null for a dead nid.
// The arena as it stands, for the verify mode that holds it against the JS tree (`CSIM_ARENA_VERIFY`); nothing else
// reads it.
fn inspect_node(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Some(id) = nid_arg(scope, &args, 0) else {
        return;
    };
    let cid = realm_id(scope);
    let Some((kind, local_name, data, parent, state, host, value, children)) = realm(scope, cid).get(id).map(|n| {
        let kind = match n.kind {
            NodeKind::Element => ELEMENT_NODE,
            NodeKind::Text => TEXT_NODE,
            NodeKind::ProcessingInstruction => PROCESSING_INSTRUCTION_NODE,
            NodeKind::Comment => COMMENT_NODE,
            NodeKind::Document => DOCUMENT_NODE,
            NodeKind::Fragment => DOCUMENT_FRAGMENT_NODE,
            NodeKind::Other => 0,
        };
        (kind, n.local_name.clone(), n.data.clone(), n.parent, n.state, n.host, n.value.clone(), n.children.to_vec())
    }) else {
        rv.set_null();
        return;
    };
    let mut vals: Vec<v8::Local<v8::Value>> = vec![
        v8::Integer::new_from_unsigned(scope, kind).into(),
        v8::String::new(scope, &local_name).map_or_else(|| v8::undefined(scope).into(), |s| s.into()),
        utf16_value(scope, &data),
        v8::Number::new(scope, parent.map_or(-1.0, |p| p.to_f64())).into(),
        v8::Integer::new_from_unsigned(scope, state).into(),
        v8::Number::new(scope, host.map_or(-1.0, |h| h.to_f64())).into(),
        match value.as_deref() {
            Some(v) => utf16_value(scope, v),
            None => v8::undefined(scope).into(),
        },
    ];
    for c in &children {
        vals.push(v8::Number::new(scope, c.to_f64()).into());
    }
    rv.set(v8::Array::new_with_elements(scope, &vals).into());
}

// A record for the bindings and the host: an object of `fields`, made as an object literal makes one (CreateDataProperty:
// no setter of the page's runs), its names internalized, as a literal's are: no string of a name made anew per record.
pub(crate) fn record<'s>(scope: &mut v8::PinScope<'s, '_>, fields: &[(&str, v8::Local<'s, v8::Value>)]) -> v8::Local<'s, v8::Object> {
    let obj = v8::Object::new(scope);
    for (name, value) in fields {
        if let Some(name) = v8::String::new_from_one_byte(scope, name.as_bytes(), v8::NewStringType::Internalized) {
            obj.create_data_property(scope, name.into(), *value);
        }
    }
    obj
}

// A JS string of these UTF-16 code units.
pub(crate) fn utf16_value<'s>(scope: &mut v8::PinScope<'s, '_>, units: &[u16]) -> v8::Local<'s, v8::Value> {
    // (…a one-byte string where every unit fits one, as V8 makes of a Latin-1 literal: half the memory, and the fast
    // paths a `JSON.parse` or a regex takes over one)
    // (…the test an OR over every unit, which vectorizes where a short-circuiting `all` does not)
    let made = if units.iter().fold(0, |any, &u| any | u) <= 0xFF {
        let bytes: Vec<u8> = units.iter().map(|&u| u as u8).collect();
        v8::String::new_from_one_byte(scope, &bytes, v8::NewStringType::Normal)
    } else {
        v8::String::new_from_two_byte(scope, units, v8::NewStringType::Normal)
    };
    made.map_or_else(|| v8::undefined(scope).into(), Into::into)
}
// A text as the arena holds it, taken out of a node's borrow to be made a string of: UTF-16 where it must be (a value
// carrying a lone surrogate, one computed), else the UTF-8 an attribute keeps — which V8 makes a string of with no
// re-encoding.
pub(crate) enum Text {
    Units(Vec<u16>),
    Utf8(String),
}
impl Text {
    pub(crate) fn units(&self) -> std::borrow::Cow<'_, [u16]> {
        match self {
            Text::Units(u) => u.into(),
            Text::Utf8(s) => s.encode_utf16().collect(),
        }
    }
    pub(crate) fn into_units(self) -> Vec<u16> {
        match self {
            Text::Units(u) => u,
            Text::Utf8(s) => s.encode_utf16().collect(),
        }
    }
    pub(crate) fn value<'s>(&self, scope: &mut v8::PinScope<'s, '_>) -> v8::Local<'s, v8::Value> {
        match self {
            Text::Units(u) => utf16_value(scope, u),
            Text::Utf8(s) => v8::String::new(scope, s).map_or_else(|| v8::undefined(scope).into(), Into::into),
        }
    }
}

// DOM "remove"'s steps and edge (mutation.rs `change_children`), `child` leaving its parent and keeping its own
// subtree: the NodeIterators' pre-removing steps and the live ranges' removing steps, with the node still where it was;
// the node unlinked, which its style engine hears of; the sheets it and the parent it left obtain (sheet_owners.rs) and
// that parent's text entry cursor (a textarea's); the mutation observers' transient registrations it takes, which make
// them pending; and the slot steps of the parent it left (`slot_steps`).
pub(crate) fn take_out(scope: &mut v8::PinScope<'_, '_>, cid: i32, child: NodeId) {
    crate::node_iterators::removing(scope, cid, child);
    let at = {
        let arena = realm(scope, cid);
        arena.parent_of(child).map(|p| (p, arena.child_index(child) as u32))
    };
    if let Some((parent, index)) = at {
        crate::ranges::removing(scope, cid, parent, child, index);
        realm(scope, cid).starting_point_removing(parent, child);
    }
    let (arena, mut engine) = arena_and_engine(scope, cid);
    let old = arena.parent_of(child);
    if let Some(engine) = engine.as_deref_mut() {
        engine.node_left(arena, child);
    }
    arena.detach(child);
    if let (Some(engine), Some((o, at))) = (engine, at) {
        engine.children_changed(arena, o, at as usize);
    }
    if let Some(o) = old {
        arena.sheet_owners_moved(o, &[child]);
        arena.clamp_text_entry_cursor(o);
        arena.add_transient_observers(child, o);
        slot_steps(scope, cid, o, &[child], true);
    }
}

// __dom.removeChildren(parentNid) -> the children, as `nodes_value` answers them: every child of the parent removed, one
// after another, as "replace all" removes them — the NodeIterators' and live ranges' steps for them, the mutation
// observers' transient registrations they take, and the parent's slot steps for them (`slot_steps`).
fn remove_children(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(parent) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    let kids = take_all(scope, cid, parent);
    rv.set(nodes_value(scope, cid, &kids));
}
// …the children taken out.
pub(crate) fn take_all(scope: &mut v8::PinScope<'_, '_>, cid: i32, parent: NodeId) -> Vec<NodeId> {
    let arena = realm(scope, cid);
    let kids = arena.get(parent).map_or_else(Vec::new, |p| p.children.to_vec());
    crate::mutation_observers::transients_of_children(arena, parent);
    if !kids.is_empty() {
        crate::node_iterators::removing_all(scope, cid, parent);
        crate::ranges::removing_all(scope, cid, parent);
        for &child in kids.iter().rev() {
            realm(scope, cid).starting_point_removing(parent, child);
        }
        let (arena, mut engine) = arena_and_engine(scope, cid);
        // (…from the last: each leaves the end of the list, which moves no other)
        for &child in kids.iter().rev() {
            if let Some(engine) = engine.as_deref_mut() {
                engine.node_left(arena, child);
            }
            arena.detach(child);
        }
        if let Some(engine) = engine {
            engine.children_changed(arena, parent, 0);
        }
        arena.sheet_owners_moved(parent, &kids);
        arena.clamp_text_entry_cursor(parent);
        slot_steps(scope, cid, parent, &kids, true);
    }
    kids
}

// The namespaced attributes' records (`NodeData::attr_ns`, and those that lost a lone surrogate exactly beside).
pub(crate) type AttrNamespaces = (Vec<(String, String, String)>, Vec<(String, Vec<u16>, Vec<u16>)>);
// An element's attributes replaced wholesale — their values, those that lost a lone surrogate exactly beside, and the
// namespaced ones' records (`ns`; with none, the records of the names it keeps are kept) — and what moves with them.
pub(crate) fn replace_attributes(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    id: NodeId,
    attributes: Vec<(String, String)>,
    attr_u16: Vec<(String, Vec<u16>)>,
    ns: Option<AttrNamespaces>,
) {
    let (arena, engine) = arena_and_engine(scope, cid);
    // (…and whether it had or will have a `slot` or a `name`, which a shadow tree's assignment reads)
    let slotting = |attrs: &[(String, String)]| attrs.iter().any(|(k, _)| k == "slot" || k == "name");
    let reassigns = arena.shadow_hosts && (slotting(&attributes) || arena.get(id).is_some_and(|n| slotting(&n.attributes)));
    // (…which can write or drop an id, whichever the names — and a base element's `href`)
    arena.id_epoch += 1;
    if arena.get(id).is_some_and(|n| n.is_html_named("base")) {
        arena.base_moves();
        arena.base_epoch += 1;
    }
    // Every name the element had or will have — a wholesale write can add, drop or change any of them — listed only
    // for an engine to hear of: this is the parser's per-element write, which allocates nothing more without one.
    match engine {
        None => {
            if attributes.iter().any(|(k, _)| attribute_reads_state(k)) {
                arena.state_epoch += 1;
            }
        }
        Some(engine) => {
            let old: Vec<String> =
                arena.get(id).map_or(Vec::new(), |n| n.attributes.iter().map(|(k, _)| k.clone()).collect());
            let mut names: Vec<&str> = old.iter().map(String::as_str).collect();
            names.extend(attributes.iter().map(|(k, _)| k.as_str()).filter(|k| !old.iter().any(|o| o == k)));
            before_attribute_write(arena, Some(engine), id, &names);
        }
    }
    if let Some(node) = arena.get_mut(id) {
        node.attributes = attributes;
        node.attr_u16 = attr_u16;
        match ns {
            Some((attr_ns, attr_ns_u16)) => {
                node.attr_ns = attr_ns;
                node.attr_ns_u16 = attr_ns_u16;
            }
            None => {
                let attrs = std::mem::take(&mut node.attributes);
                node.retain_attr_ns(|k| attrs.iter().any(|(a, _)| a == k));
                node.attributes = attrs;
            }
        }
        node.attr_changed(None);
        // (…with or without an engine to hear of it: the parser's `dir` is what `is_rtl` must not miss)
        let (direction, inert, editing) = (notes_direction(node), notes_inert(node), notes_editing(node));
        let autofocus = node.plain_attr("autofocus").is_some();
        arena.direction_sources |= direction;
        arena.inert_sources |= inert;
        arena.editing_sources |= editing;
        if autofocus {
            arena.autofocus.note_source();
        }
    }
    arena.note_style_attributes(id, |_| true);
    if reassigns {
        slot_attribute_steps(scope, cid, id, &["slot", "name"]);
    }
    realm(scope, cid).note_radio(id);
}

// …the attribute stored under `old` of `id` stored under `new` from now on, where it is in the list (one taking its
// place under another qualified name).
pub(crate) fn rename_attribute(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, old: &str, new: &str) {
    let (arena, engine) = arena_and_engine(scope, cid);
    before_attribute_write(arena, engine, id, &[old, new]);
    if let Some(node) = arena.get_mut(id) {
        for (k, _) in node.attributes.iter_mut().filter(|(k, _)| k == old) {
            *k = new.to_owned();
        }
        for (k, _) in node.attr_u16.iter_mut().filter(|(k, _)| k == old) {
            *k = new.to_owned();
        }
        for (k, _, _) in node.attr_ns.iter_mut().filter(|(k, _, _)| k == old) {
            *k = new.to_owned();
        }
        for (k, _, _) in node.attr_ns_u16.iter_mut().filter(|(k, _, _)| k == old) {
            *k = new.to_owned();
        }
        node.attr_changed(None);
    }
    if [old, new].iter().any(|n| matches!(*n, "name" | "content")) {
        arena.meta_referrer_steps(id);
        arena.meta_color_scheme_steps(id);
    }
}
// The attribute stored under `key` of `id` written — `value` set, or (None) removed — and, for one new in a namespace, its
// record (`ns`: the namespace and local name): the engine's steps before and after it (`before_one_attribute_write`,
// `attribute_steps`) run.
pub(crate) fn store_attribute(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, key: &str, value: Option<&[u16]>, ns: Option<(&[u16], &[u16])>) {
    let (arena, engine) = arena_and_engine(scope, cid);
    let was_checked = arena.is_checked(id);
    // (…its lossy UTF-8, and its exact units where that lost a lone surrogate)
    let written = value.map(|units| {
        let lossy = String::from_utf16_lossy(units);
        let exact = (!lossy.encode_utf16().eq(units.iter().copied())).then(|| units.to_vec());
        (lossy, exact)
    });
    before_one_attribute_write(arena, engine, id, key, written.as_ref().map(|(lossy, exact)| (lossy.as_str(), exact.as_deref())));
    if let Some(node) = arena.get_mut_attribute(id, key) {
        match written {
            Some((lossy, exact)) => node.set_attr_full(key, lossy, exact),
            None => node.remove_attr(key),
        }
        if ns.is_some() {
            node.set_attr_record(key, ns);
        }
    }
    attribute_steps(scope, cid, id, &[key], was_checked);
}

// The node a selector op is handed — its slot, the realm whose tree it is in (whose state the match reads), and its
// document's mode (`document_mode`: quirks, HTML) — or none for an object that is no node of a live realm's.
fn selector_node(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>) -> Option<(NodeId, i32, bool, bool)> {
    let (id, doc) = crate::node_handle::node_and_document(scope, value)?;
    let cid = dom(scope).arena.get(id).map(|n| n.realm).filter(|&r| r >= 0)?;
    let (quirks, html_doc) = realm(scope, cid).document_mode(doc);
    Some((id, cid, quirks, html_doc))
}

// __dom.query(container, selector, firstOnly, scopeEl) -> querySelector(All) on `container`: the matching descendant
// elements, as `nodes_value` answers them — the first alone with `firstOnly` — `:scope` the element `scopeEl` (none:
// the container); `null` for an invalid selector (the caller's SyntaxError), `undefined` for no node of a live realm's.
fn query(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Some((root, cid, quirks, html_doc)) = selector_node(scope, args.get(0)) else { return };
    let selector = args.get(1).to_rust_string_lossy(scope);
    let first_only = args.get(2).is_true();
    let scope_el = crate::node_handle::nid_of(scope, args.get(3)).unwrap_or(root);
    match crate::selector::query_text(realm(scope, cid), root, scope_el, &selector, first_only, quirks, html_doc) {
        Some(ids) => {
            let answer = nodes_value(scope, cid, &ids);
            rv.set(answer);
        }
        None => rv.set_null(),
    }
}

// __dom.matches(el, selector) -> Element.matches, `:scope` the element: false for a node that is no element, `null` for
// an invalid selector, `undefined` as query.
fn matches(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Some((id, cid, quirks, html_doc)) = selector_node(scope, args.get(0)) else { return };
    if dom(scope).arena.get(id).is_none_or(|n| n.kind != NodeKind::Element) {
        return rv.set_bool(false);
    }
    let selector = args.get(1).to_rust_string_lossy(scope);
    match crate::selector::matches_text(realm(scope, cid), id, &selector, None, quirks, html_doc, true, false) {
        Some(hit) => rv.set_bool(hit.is_some()),
        None => rv.set_null(),
    }
}

// __dom.closest(el, selector) -> the nearest inclusive ancestor element matching (Element.closest, `:scope` the element
// itself), as `node_value` answers it, -1 for none; `false` for an invalid selector (the caller's SyntaxError),
// `undefined` as query.
fn closest(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Some((id, cid, quirks, html_doc)) = selector_node(scope, args.get(0)) else { return };
    let selector = args.get(1).to_rust_string_lossy(scope);
    match crate::selector::matches_text(realm(scope, cid), id, &selector, None, quirks, html_doc, true, true) {
        Some(Some(hit)) => rv.set(node_value(scope, Some(hit))),
        Some(None) => rv.set_int32(-1),
        None => rv.set_bool(false),
    }
}

// __dom.pseudoElementSelector(text) -> the name of the pseudo-element `text` is (`selector::pseudo_element_selector`), or
// null.
fn pseudo_element_selector(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = args.get(0).to_rust_string_lossy(scope);
    match crate::selector::pseudo_element_selector(&text).and_then(|n| v8::String::new(scope, &n)) {
        Some(name) => rv.set(name.into()),
        None => rv.set_null(),
    }
}
// __dom.effectPseudoElement(text) -> the pseudo-element `text` names an animation effect's target by, as it reads back
// (`selector::effect_pseudo_element`), or null.
fn effect_pseudo_element(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = args.get(0).to_rust_string_lossy(scope);
    match crate::selector::effect_pseudo_element(&text).and_then(|n| v8::String::new(scope, &n)) {
        Some(pseudo) => rv.set(pseudo.into()),
        None => rv.set_null(),
    }
}

// ---- CSSOM rules over the realm's sheets (cssom_rule.rs): a rule is named by its handle, a sheet by its id ----

// `[handle, interface, …]` for a list of handed-out rules (cssom_rule.rs `kind` names the interface) — a sheet's after its
// `version`.
pub(crate) fn rule_array<'s>(scope: &mut v8::PinScope<'s, '_>, version: Option<u32>, rules: &[(u32, &'static str)]) -> v8::Local<'s, v8::Value> {
    let mut items: Vec<v8::Local<v8::Value>> = Vec::with_capacity(rules.len() * 2 + 1);
    items.extend(version.map(|v| v8::Local::<v8::Value>::from(v8::Integer::new_from_unsigned(scope, v))));
    for &(handle, kind) in rules {
        items.push(v8::Integer::new_from_unsigned(scope, handle).into());
        items.push(v8::String::new(scope, kind).unwrap().into());
    }
    v8::Array::new_with_elements(scope, &items).into()
}
// An argument that names a handle or an id: a non-negative integer (-1 for none).
pub(crate) fn handle_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, at: i32) -> Option<u32> {
    let v = args.get(at);
    v.is_number().then(|| v.number_value(scope)).flatten().filter(|n| *n >= 0.0).map(|n| n as u32)
}
// `f` over the realm's sheets and the lock they are read under; and — after a mutation — its engine told the rules moved.
pub(crate) fn with_sheets<R>(
    scope: &mut v8::PinScope<'_, '_>,
    f: impl FnOnce(&mut crate::sheets::SheetStore, &style::shared_lock::SharedRwLock) -> R,
) -> R {
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let lock = arena.style_lock.0.clone();
    f(&mut arena.sheets, &lock)
}
// CSSOM is about to reach the sheet `id`'s rules: one sharing a kept parse takes a copy of its own (sheets.rs `own`),
// which the engine cascades in its place.
pub(crate) fn own_sheet(scope: &mut v8::PinScope<'_, '_>, id: u32) {
    let cid = realm_id(scope);
    own_sheet_in(scope, cid, id);
}
pub(crate) fn own_sheet_in(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: u32) {
    let Some((old, new, version)) = realm(scope, cid).sheets.own(id) else { return };
    if let Some(engine) = dom(scope).styles.get_mut(&cid) {
        engine.swap_sheet(&old, &new, version, false);
    }
}
// The sheet an insertion or a removal is in: the one given — or, for a rule a sheet no longer holds (a grouping rule
// removed from it, whose own list CSSOM still edits), the one its parent rule was made in.
fn sheet_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, parent: Option<u32>) -> Option<u32> {
    handle_arg(scope, args, 0).or_else(|| sheet_of(scope, parent?))
}
// The id of the sheet the rule `handle` is in.
fn sheet_of(scope: &mut v8::PinScope<'_, '_>, handle: u32) -> Option<u32> {
    with_sheets(scope, |store, _| store.rule(handle).map(|r| r.sheet))
}
// …the sheet `sheet`'s rules moved by a CSSOM write: the cascade stale and its rule set another (sheet_feed.rs
// `stale_cascade`), a shadow root's sheet's as much as the document's.
pub(crate) fn rules_moved(scope: &mut v8::PinScope<'_, '_>, sheet: Option<u32>) {
    let cid = realm_id(scope);
    rules_moved_in(scope, cid, sheet);
    let arena = realm(scope, cid);
    arena.stale_cascade(cid, false);
    arena.stale_cascade(cid, true);
}
// …and its engine told: it restyles where it cascades that sheet (an `@import`ed one is the sheet that imports it —
// `None`, any sheet), and is left alone for one no document has.
pub(crate) fn rules_moved_in(scope: &mut v8::PinScope<'_, '_>, cid: i32, sheet: Option<u32>) {
    let d = dom(scope);
    let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return };
    let used = match sheet.and_then(|id| arena.sheets.get(id)) {
        Some(s) => s.imported || engine.uses_sheet(&s.sheet),
        None => true,
    };
    if used {
        engine.sheets_changed();
    }
}

// __dom.ruleRules(handle) -> [handle, interface, …]: the rules (or keyframes) the rule holds; null where it holds none.
fn rule_rules(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = handle_arg(scope, &args, 0) else { return rv.set_null() };
    match with_sheets(scope, |store, lock| crate::cssom_rule::child_rules(store, lock, handle)) {
        Some(rules) => rv.set(rule_array(scope, None, &rules)),
        None => rv.set_null(),
    }
}
// __dom.ruleText(handle) -> the rule's `cssText`.
fn rule_text(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = handle_arg(scope, &args, 0) else { return };
    if let Some(css) = with_sheets(scope, |store, lock| crate::cssom_rule::css_text(store, lock, handle)) {
        set_str(scope, &mut rv, &css);
    }
}
// __dom.ruleGet(handle, what) -> one of the rule's attributes (cssom_rule.rs `get`), null where it has none.
fn rule_get(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = handle_arg(scope, &args, 0) else { return rv.set_null() };
    let what = args.get(1).to_rust_string_lossy(scope);
    match with_sheets(scope, |store, lock| crate::cssom_rule::get(store, lock, handle, &what)) {
        Some(value) => set_str(scope, &mut rv, &value),
        None => rv.set_null(),
    }
}
// __dom.ruleItems(handle, what) -> one of a rule's list attributes, flat (cssom_rule.rs `items`): each string a string,
// each declaration's values an array of numbers; null for none.
fn rule_items(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_null();
    let Some(handle) = handle_arg(scope, &args, 0) else { return };
    let what = args.get(1).to_rust_string_lossy(scope);
    let Some(items) = with_sheets(scope, |store, lock| crate::cssom_rule::items(store, lock, handle, &what)) else { return };
    let values: Vec<v8::Local<v8::Value>> = items
        .iter()
        .map(|item| match item {
            crate::cssom_rule::Item::Text(text) => v8::String::new(scope, text).map_or_else(|| v8::undefined(scope).into(), Into::into),
            crate::cssom_rule::Item::Numbers(numbers) => {
                let numbers: Vec<v8::Local<v8::Value>> = numbers.iter().map(|&n| v8::Number::new(scope, n).into()).collect();
                v8::Array::new_with_elements(scope, &numbers).into()
            }
        })
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &values).into());
}
// __dom.ruleSet(handle, what, value): one of the rule's attributes set, where the rule takes the value (cssom_rule.rs `set`)
// — a keyframe's key it does not take a SyntaxError (css-animations-1 §CSSKeyframeRule).
fn rule_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = handle_arg(scope, &args, 0) else { return };
    let what = args.get(1).to_rust_string_lossy(scope);
    let value = args.get(2).to_rust_string_lossy(scope);
    let took = with_sheets(scope, |store, lock| crate::cssom_rule::set(store, lock, handle, &what, &value));
    if took {
        let sheet = sheet_of(scope, handle);
        rules_moved(scope, sheet);
    } else if what == "key" {
        let words = format!("Failed to set the 'keyText' property on 'CSSKeyframeRule': The key '{value}' is invalid and cannot be parsed");
        crate::clone::throw_named(scope, "SyntaxError", &words);
    }
}
// __dom.ruleInsert(sheetId, parentHandle, css, index, host) -> [handle, interface] of the rule inserted (cssom_rule.rs
// `insert`), what an `@import` in it waits for fetched through `host` (sheet_fetch.rs `resolve_imports`) — decoded in the
// sheet's encoding, a fetched one's as it decoded (CSS Cascade 5 §2.2) — or the DOMException it is refused with, thrown.
// `parentHandle` -1: the sheet's own list.
fn rule_insert(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let parent = handle_arg(scope, &args, 1);
    let Some(sheet) = sheet_arg(scope, &args, parent) else { return };
    own_sheet(scope, sheet);
    let css = args.get(2).to_rust_string_lossy(scope);
    let index = args.get(3).uint32_value(scope).unwrap_or(0) as usize;
    let cid = realm_id(scope);
    realm(scope, cid).note_style(&css);
    match with_sheets(scope, |store, lock| crate::cssom_rule::insert(store, lock, sheet, parent, &css, index)) {
        Ok((handle, kind, pending)) => {
            rules_moved(scope, Some(sheet));
            if let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(4)) {
                let location = with_sheets(scope, |store, lock| store.location(lock, sheet));
                let arena = realm(scope, cid);
                let environment = location.and_then(|url| crate::sheet_fetch::encoding_of(arena, cid, &url)).map(str::to_owned);
                let doc = arena.realm_document(cid);
                if crate::sheet_fetch::resolve_imports(scope, cid, host, pending, doc, environment, None).is_err() {
                    return;
                }
            }
            rv.set(rule_array(scope, None, &[(handle, kind)]));
        }
        Err(name) => crate::clone::throw_named(scope, name, &format!("Failed to insert the rule: {name}")),
    }
}
// __dom.ruleDelete(sheetId, parentHandle, index): the rule at `index` removed, or the DOMException it is refused with thrown
// (a sheet id of -1: the parent's, `sheet_arg`).
fn rule_delete(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let parent = handle_arg(scope, &args, 1);
    let Some(sheet) = sheet_arg(scope, &args, parent) else { return };
    own_sheet(scope, sheet);
    let index = args.get(2).uint32_value(scope).unwrap_or(u32::MAX) as usize;
    match with_sheets(scope, |store, lock| crate::cssom_rule::delete(store, lock, sheet, parent, index)) {
        Ok(()) => rules_moved(scope, Some(sheet)),
        Err(name) => crate::clone::throw_named(scope, name, &format!("Failed to delete the rule: {name}")),
    }
}
// __dom.keyframeAppend(handle, css) -> the appended keyframe's handle, or null where `css` is no keyframe.
fn keyframe_append(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = handle_arg(scope, &args, 0) else { return rv.set_null() };
    let css = args.get(1).to_rust_string_lossy(scope);
    match with_sheets(scope, |store, lock| crate::cssom_rule::append_keyframe(store, lock, handle, &css)) {
        Some(keyframe) => {
            let sheet = sheet_of(scope, handle);
            rules_moved(scope, sheet);
            rv.set_uint32(keyframe);
        }
        None => rv.set_null(),
    }
}
// __dom.keyframeFind(handle, key) -> the index of the last keyframe whose selector is `key`, -1 for none.
fn keyframe_find(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = handle_arg(scope, &args, 0) else { return rv.set_int32(-1) };
    let key = args.get(1).to_rust_string_lossy(scope);
    let index = with_sheets(scope, |store, lock| crate::cssom_rule::find_keyframe(store, lock, handle, &key));
    rv.set_int32(index.map_or(-1, |i| i as i32));
}
// __dom.keyframeDelete(handle, index): the keyframe at `index` removed.
fn keyframe_delete(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (Some(handle), Some(index)) = (handle_arg(scope, &args, 0), handle_arg(scope, &args, 1)) else { return };
    with_sheets(scope, |store, lock| crate::cssom_rule::delete_keyframe(store, lock, handle, index as usize));
    let sheet = sheet_of(scope, handle);
    rules_moved(scope, sheet);
}
// __dom.importSheet(handle) -> the id of an `@import`'s sheet, null while it has none.
fn import_sheet(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = handle_arg(scope, &args, 0) else { return rv.set_null() };
    match with_sheets(scope, |store, lock| crate::cssom_rule::imported_sheet(store, lock, handle)) {
        Some(id) => rv.set_uint32(id),
        None => rv.set_null(),
    }
}
// __dom.sheetMedia(sheetId, media, docNid): the sheet's media list is `media` (serialized: its MediaList's text) and it
// applies under it now (its rules kept).
fn sheet_media(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(sheet) = handle_arg(scope, &args, 0) else { return };
    own_sheet(scope, sheet);
    let text = utf16_arg(scope, args.get(1));
    let media = String::from_utf16_lossy(&text);
    let quirks = quirks_arg(scope, &args, 2);
    with_sheets(scope, |store, lock| {
        if let Some(stored) = store.stored_mut(sheet) {
            stored.media_text = text;
        }
        store.set_media(lock, sheet, &media, quirks);
    });
    rules_moved(scope, Some(sheet));
}
// __dom.sheetDisabled(handle[, disabled]) -> whether the sheet is disabled (`sheet_disabled_in`); with `disabled`, that set
// first, where it is another — which sheets take part is the document's to say again.
fn sheet_disabled(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(sheet) = handle_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    let disabled = sheet_disabled_in(arena, sheet);
    if args.length() < 2 || args.get(1).is_true() == disabled {
        return rv.set_bool(disabled);
    }
    // (…the sheet's own flag — an owner's sheet enabled takes part whatever its set, an alternate one too, until the
    // owner has another sheet, which is added anew; the owner's explicitly enabled state the element's alone)
    let owned = arena.owner_of_sheet(sheet).is_some();
    if let Some(stored) = arena.sheets.stored_mut(sheet) {
        stored.disabled = !disabled;
        stored.enabled = disabled && owned;
        stored.set_excluded = false;
    }
    arena.sheet_epoch += 1;
    rv.set_bool(sheet_disabled_in(arena, sheet));
    rules_moved(scope, Some(sheet));
}
// …an owner's sheet disabled where its document's sets leave it out — an alternate one, one of a set not selected — or its
// flag says so, that kept once the owner lets it go; any other by its flag.
fn sheet_disabled_in(arena: &mut RealmArena, sheet: u32) -> bool {
    match arena.owner_of_sheet(sheet).and_then(|o| arena.owner_sheet_takes_part(o)) {
        Some(takes_part) => !takes_part,
        None => arena.sheets.get(sheet).is_some_and(|s| s.disabled || s.set_excluded),
    }
}
// __dom.sheetMediaText(handle[, text]) -> the sheet's media list as CSSOM serializes it (sheets.rs `media_text`); with
// `text`, that set (the media the engine applies it under is `sheetMedia`'s to set).
fn sheet_media_text(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(sheet) = handle_arg(scope, &args, 0) else { return };
    let text = (args.length() > 1).then(|| utf16_arg(scope, args.get(1)));
    let current = with_sheets(scope, |store, _| {
        let stored = store.stored_mut(sheet)?;
        if let Some(text) = text {
            stored.media_text = text;
        }
        Some(stored.media_text.clone())
    });
    rv.set(utf16_value(scope, &current.unwrap_or_default()));
}
// __dom.mediaText(text) -> `text` as a media list, as the engine serializes one.
fn media_text(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = args.get(0).to_rust_string_lossy(scope);
    set_str(scope, &mut rv, &crate::cssom_rule::media_text(&text));
}
// __dom.mediaQueries(text) -> the media queries `text` parses to as a media list, each serialized.
fn media_queries(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = args.get(0).to_rust_string_lossy(scope);
    let items: Vec<v8::Local<v8::Value>> = crate::cssom_rule::media_queries(&text)
        .iter()
        .filter_map(|q| v8::String::new(scope, q).map(Into::into))
        .collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.mediaAppend(list, medium) -> the media list's text once `medium` is appended (`cssom_rule::media_append`), or
// null for no change.
fn media_append(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (list, medium) = (args.get(0).to_rust_string_lossy(scope), args.get(1).to_rust_string_lossy(scope));
    match crate::cssom_rule::media_append(&list, &medium) {
        Some(text) => set_str(scope, &mut rv, &text),
        None => rv.set_null(),
    }
}
// __dom.mediaDelete(list, medium) -> the media list's text once `medium` is removed (`cssom_rule::media_delete`), or null for
// no change — a NotFoundError where the list holds none of it.
fn media_delete(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (list, medium) = (args.get(0).to_rust_string_lossy(scope), args.get(1).to_rust_string_lossy(scope));
    match crate::cssom_rule::media_delete(&list, &medium) {
        Ok(None) => rv.set_null(),
        Ok(Some(text)) => set_str(scope, &mut rv, &text),
        Err(missing) => {
            let words = format!("Failed to execute 'deleteMedium' on 'MediaList': Failed to delete '{missing}'.");
            crate::clone::throw_named(scope, "NotFoundError", &words);
        }
    }
}
// __dom.ruleDrop(handle): the CSSOM object naming the rule is gone.
fn rule_drop(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(handle) = handle_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    if let Some(arena) = dom(scope).arena.enter_known(cid) {
        arena.sheets.drop_rule(handle);
    }
}

// __dom.nodePath(element) -> its path as Capybara reports one (xpath.rs `node_path`), or null in a shadow tree.
fn node_path_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_null() };
    let cid = realm_id(scope);
    match crate::xpath::node_path(realm(scope, cid), id).and_then(|p| v8::String::new(scope, &p)) {
        Some(path) => rv.set(path.into()),
        None => rv.set_null(),
    }
}

// __dom.xpathPrefixes(expression) -> the namespace prefixes its name tests name (for the caller to resolve before
// evaluating); a SyntaxError thrown for one that is no XPath expression.
fn xpath_prefixes(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let text = utf16_arg(scope, args.get(0));
    match crate::xpath::prefixes(&text) {
        Ok(prefixes) => {
            let values: Vec<v8::Local<v8::Value>> =
                prefixes.iter().map(|p| v8::String::new(scope, p).map_or_else(|| v8::undefined(scope).into(), Into::into)).collect();
            rv.set(v8::Array::new_with_elements(scope, &values).into());
        }
        Err(message) => {
            let message = format!("The string '{}' is not a valid XPath expression: {message}", String::from_utf16_lossy(&text));
            crate::clone::throw_named(scope, "SyntaxError", &message);
        }
    }
}

// __dom.xpathEvaluate(expression, context, attrKey, namespaces, resultType, detached) -> [type, value, keys]: the value
// as `resultType` asks for it and the type of XPathResult it makes — a number, a string, a boolean, or a node-set, its
// nodes in document order (as `nodes_value` answers them) and beside each the store key of an attribute of it, null for
// the node itself. The context is the node `context` (its nid; one whose realm is gone is in no tree), or its attribute
// stored under `attrKey` (a string); or the attribute `detached` is of, of no element: `[object, namespace, local name,
// value]`, its name `attrKey`. `namespaces` a flat [prefix, uri, …] array. Throws a NotSupportedError for a context node
// DOM XPath doesn't take — a DocumentType, a DocumentFragment (a shadow root too) — and a TypeError for a type it can't
// make.
fn xpath_evaluate(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let result_type = args.get(4).uint32_value(scope).unwrap_or(0);
    if result_type > crate::xpath::FIRST_ORDERED_NODE_TYPE {
        return crate::clone::throw_type_error(scope, &format!("Unknown XPathResult type {result_type}."));
    }
    let cid = realm_id(scope);
    let attr_key = args.get(2).is_string().then(|| args.get(2).to_rust_string_lossy(scope));
    // (…an attribute of no element held, as it is evaluated, by a node of no kind)
    let detached = v8::Local::<v8::Array>::try_from(args.get(5)).ok().zip(attr_key.as_ref()).map(|(of, key)| {
        let [object, ns, local, value, document] = std::array::from_fn(|i| of.get_index(scope, i as u32).unwrap_or_else(|| v8::undefined(scope).into()));
        let ns = (!ns.is_null_or_undefined()).then(|| [utf16_arg(scope, ns), utf16_arg(scope, local)]);
        let mut holder = NodeData::of_kind(NodeKind::Other, Vec::new());
        let (text, exact) = read_v8_value(scope, value);
        holder.set_attr_full(key, text, exact);
        holder.set_attr_record(key, ns.as_ref().map(|[ns, local]| (&ns[..], &local[..])));
        (object, realm(scope, cid).create(holder, None), crate::node_handle::nid_of(scope, document))
    });
    let holder = detached.map(|(_, holder, _)| holder);
    let Some(id) = holder.or_else(|| nid_arg(scope, &args, 1)).filter(|&id| dom(scope).arena.get(id).is_some()) else {
        return crate::clone::throw_named(scope, "NotSupportedError", "The context node is in a tree that is gone.");
    };
    if let Some(n) = dom(scope).arena.get(id).map(NodeData::node_type).filter(|n| matches!(*n, DOCUMENT_FRAGMENT_NODE | DOCUMENT_TYPE_NODE)) {
        let message = format!("A node of type {n} is not a valid XPath context node.");
        return crate::clone::throw_named(scope, "NotSupportedError", &message);
    }
    let text = utf16_arg(scope, args.get(0));
    // (…in the context node's document: an HTML document's name tests fold case)
    let doc = match dom(scope).arena.get(id) {
        Some(n) if n.kind == NodeKind::Document => Some(id),
        _ => detached.map_or_else(|| node_document(scope, id), |(_, _, document)| document),
    };
    let html = doc.is_some() && dom(scope).arena.document_mode(doc).1;
    let mut namespaces = std::collections::HashMap::new();
    if let Ok(flat) = v8::Local::<v8::Array>::try_from(args.get(3)) {
        let mut i = 0;
        while i + 1 < flat.length() {
            let prefix = flat.get_index(scope, i).map(|v| v.to_rust_string_lossy(scope)).unwrap_or_default();
            let uri = flat.get_index(scope, i + 1).map(|v| v.to_rust_string_lossy(scope)).unwrap_or_default();
            namespaces.insert(prefix, uri);
            i += 2;
        }
    }
    let arena = realm(scope, cid);
    let context = match &attr_key {
        Some(key) => match crate::xpath::attribute_node(arena, id, key) {
            Some(x) => x,
            None => return,
        },
        None => crate::xpath::XNode::Node(id),
    };
    let answer = crate::xpath::evaluate(arena, &text, context, doc, html, &namespaces, result_type);
    // (…the node-set as (node, key) pairs, read while the arena is borrowed)
    let answer = answer.map(|a| match a {
        crate::xpath::Answer::Nodes(nodes) => {
            let pairs: Vec<_> = nodes
                .iter()
                .map(|x| match *x {
                    crate::xpath::XNode::Node(n) => (n, None),
                    crate::xpath::XNode::Attr(n, i) => (n, crate::xpath::attribute_key(arena, n, i).map(str::to_owned)),
                })
                .collect();
            Err(pairs)
        }
        other => Ok(other),
    });
    if let Some(holder) = holder {
        arena.free_node(holder);
    }
    let (made, value, keys): (_, v8::Local<v8::Value>, v8::Local<v8::Value>) = match answer {
        Err(crate::xpath::XError::Syntax(m) | crate::xpath::XError::Type(m) | crate::xpath::XError::Namespace(m)) => return crate::clone::throw_type_error(scope, &m),
        Ok(Err(pairs)) => {
            let ids: Vec<NodeId> = pairs.iter().map(|&(n, _)| n).collect();
            let mut keys: Vec<v8::Local<v8::Value>> = pairs
                .iter()
                .map(|(_, key)| match key.as_deref().and_then(|k| v8::String::new(scope, k)) {
                    Some(k) => k.into(),
                    None => v8::null(scope).into(),
                })
                .collect();
            let nodes = nodes_value(scope, cid, &ids);
            // (…an attribute of no element as it is itself, no element's attribute of its key)
            if let Some(((object, holder, _), nodes)) = detached.zip(v8::Local::<v8::Array>::try_from(nodes).ok()) {
                for at in (0..ids.len()).filter(|&at| ids[at] == holder) {
                    nodes.set_index(scope, at as u32, object);
                    keys[at] = v8::null(scope).into();
                }
            }
            let keys = v8::Array::new_with_elements(scope, &keys).into();
            (crate::xpath::UNORDERED_NODE_ITERATOR_TYPE, nodes, keys)
        }
        Ok(Ok(crate::xpath::Answer::Number(n))) => (crate::xpath::NUMBER_TYPE, v8::Number::new(scope, n).into(), v8::undefined(scope).into()),
        Ok(Ok(crate::xpath::Answer::Bool(b))) => (crate::xpath::BOOLEAN_TYPE, v8::Boolean::new(scope, b).into(), v8::undefined(scope).into()),
        Ok(Ok(crate::xpath::Answer::Str(s))) => (crate::xpath::STRING_TYPE, utf16_value(scope, &s), v8::undefined(scope).into()),
        Ok(Ok(crate::xpath::Answer::Nodes(_))) => unreachable!(),
    };
    let made = if result_type == crate::xpath::ANY_TYPE { made } else { result_type };
    let made = v8::Integer::new_from_unsigned(scope, made).into();
    rv.set(v8::Array::new_with_elements(scope, &[made, value, keys]).into());
}

// Run a style-engine op, catching a panic (a bug) where it would otherwise unwind into V8's callback frame and abort
// the process: the realm's engine is dropped with every style it made, so the next op starts from a clean one.
pub(crate) fn style_op(scope: &mut v8::PinScope<'_, '_>, cid: i32, op: impl FnOnce(&mut v8::PinScope<'_, '_>)) {
    // …and an engine a change hook left poisoned is dropped before it is asked anything.
    let poisoned = dom(scope).styles.get(&cid).is_some_and(|e| e.poisoned());
    let panicked = if poisoned {
        Some(Box::new("a change hook panicked") as Box<dyn std::any::Any + Send>)
    } else {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| op(scope))).err()
    };
    let Some(panic) = panicked else { return };
    let what = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned());
    let d = dom(scope);
    let verifies = d.styles.get(&cid).is_some_and(|e| e.verifies());
    d.styles.remove(&cid);
    if let Some(arena) = d.arena.enter_known(cid) {
        for id in arena.element_ids().collect::<Vec<_>>() {
            if let Some(slot) = arena.existing_style_slot(id) {
                slot.forget_style();
            }
        }
    }
    // Loud where the engine is being verified; elsewhere the bug goes to stderr and the next op starts from a clean
    // engine.
    let message = format!("style engine panicked: {}", what.unwrap_or_default());
    if !verifies {
        eprintln!("csim: {message}");
        return;
    }
    if let Some(m) = v8::String::new(scope, &message) {
        let error = v8::Exception::error(scope, m);
        scope.throw_exception(error);
    }
}

// The realm document's sheets `ids` (the realm's: sheet_feed.rs), in document order, and after them its adopted ones
// that apply (adopted_sheets.rs `applying`), handed to its style engine — which is made again only when the document's base URL
// `base`, mode, kind (an HTML document or not: `document_mode`) or viewport moved.
pub(crate) fn set_document_sheets(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: NodeId, base: &str, mut ids: Vec<u32>) {
    let screen = crate::viewport::screen(scope, cid);
    let d = dom(scope);
    if d.arena.is_dropped(cid) {
        return;
    }
    let (quirks, html_document) = d.arena.document_mode(Some(doc));
    let arena = d.arena.enter(cid);
    // (…its owned sheets, then its adopted ones that apply)
    ids.extend(crate::adopted_sheets::applying(d.styles.get(&cid), arena, screen, doc, cid));
    let mut engine = crate::style::StyleEngine::for_document(d.styles.remove(&cid), arena, base, quirks, html_document, screen);
    let sheets: Vec<_> = ids.iter().filter_map(|&id| arena.sheets.get(id)).collect();
    engine.set_sheets(doc, &sheets);
    d.styles.insert(cid, engine);
}

// …and a shadow root's own sheets `ids` (the realm's), in its tree order, and after them its adopted ones that apply at
// the realm's viewport (adopted_sheets.rs `applying`).
pub(crate) fn set_shadow_sheets(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, mut ids: Vec<u32>) {
    {
        let screen = crate::viewport::screen(scope, cid);
        let d = dom(scope);
        if let Some(arena) = d.arena.enter_known(cid) {
            ids.extend(crate::adopted_sheets::applying(d.styles.get(&cid), arena, screen, root, cid));
        }
    }
    let (arena, engine) = arena_and_engine(scope, cid);
    let Some(engine) = engine else { return };
    let sheets: Vec<_> = ids.iter().filter_map(|&id| arena.sheets.get(id)).collect();
    engine.set_shadow_sheets(arena, root, &sheets);
}

// Whether realm `cid`'s document is one its style engine styles — a document element in it — its `@font-face` rules that
// apply made current where it is (`StyleEngine::font_rules`: inside an `@media` / `@supports` that holds and through an
// `@import`, in the order of their sheets): their faces kept for the document's face list (`RealmArena::rule_faces`,
// font_faces.rs `hand`) and what a FontFaceSet makes of each (`rule_rows`) — the generation of them moving only as they
// change: the face list handed again, a set's faces connected again. Made again once the rule set's generation moves
// (the engine's sheets handed first: font_faces.rs `hand`).
pub(crate) fn current_rule_faces(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> bool {
    let arena = realm(scope, cid);
    let styled = arena.realm_document(cid).is_some_and(|doc| arena.first_element_child(doc).is_some());
    let at = arena.generations.get(GEN_CASCADE);
    if !styled || !dom(scope).styles.contains_key(&cid) {
        return false;
    }
    if realm(scope, cid).rule_faces_at == Some(at) {
        return true;
    }
    let mut made = false;
    style_op(scope, cid, |scope| {
        let d = dom(scope);
        let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return };
        let crate::style::FontRules { faces, palettes } = engine.font_rules(&arena.sheets);
        arena.faces.with(|known| known.palettes = palettes);
        let records: Vec<crate::font_faces::FaceRecord> = faces.iter().map(|face| face.record.clone().unwrap_or_default()).collect();
        let rows: Vec<(u32, crate::font_faces::RuleFace, String)> = faces.iter().map(|face| {
            let referrer = face.record.as_ref().and_then(|r| r.referrer.clone()).unwrap_or_default();
            (face.id, crate::font_faces::rule_face(&face.declared), referrer)
        }).collect();
        if arena.rule_rows != rows || arena.rule_faces != records {
            arena.rule_rows = rows;
            arena.rule_faces = records;
            arena.rule_rows_gen = arena.rule_rows_gen.wrapping_add(1);
        }
        arena.rule_faces_at = Some(at);
        made = true;
    });
    made
}

// The sheet of `url` an `@import` (referred by `referrer`) waits for handed to realm `cid`'s engine — `css`, none for
// one no sheet is made for — at `location`: what ITS `@import`s wait for now. (A sheet whose imports all answered as those of
// the kept parse of its text did is that parse now, which the engine cascades in its place: sheets.rs `import`.)
#[allow(clippy::too_many_arguments)]
pub(crate) fn style_import_in(
    scope: &mut v8::PinScope<'_, '_>,
    cid: i32,
    url: &str,
    referrer: Option<&str>,
    css: Option<&str>,
    quirks: bool,
    clean: bool,
    location: &str,
) -> Vec<(String, Option<String>)> {
    let d = dom(scope);
    let arena = d.arena.enter(cid);
    let lock = arena.style_lock.0.clone();
    let (pending, kept) = arena.sheets.import(&lock, url, referrer, location, css, quirks, clean);
    if let Some(engine) = d.styles.get_mut(&cid) {
        for (was, is, version) in &kept {
            engine.swap_sheet(was, is, *version, true);
        }
        engine.sheets_changed();
    }
    pending
}

// __dom.sheetDrop(sheetId): the page let go of the sheet.
fn sheet_drop(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = args.get(0).uint32_value(scope) else { return };
    let cid = realm_id(scope);
    if let Some(arena) = dom(scope).arena.enter_known(cid) {
        arena.sheets.drop_sheet(id);
    }
}

// __dom.styleValue(nid, property) — at the event loop's clock, where its animations are — the element's computed value of
// that longhand, or undefined (a shorthand, an unknown property, an element the style engine did not style).
fn style_value(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    rv: v8::ReturnValue<'_, v8::Value>,
) {
    let cid = realm_id(scope);
    style_op(scope, cid, |scope| style_value_unguarded(scope, args, rv));
}
fn style_value_unguarded(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let name = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let now = realm_clock(scope);
    let read = |scope: &mut v8::PinScope<'_, '_>| {
        let d = dom(scope);
        let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return Err(()) };
        let value = engine.value(arena, id, &name, None, now);
        let failures = engine.take_verify_failures();
        if threw_verify_failures(scope, failures) {
            return Err(());
        }
        Ok(value)
    };
    let Ok(mut value) = read(scope) else { return };
    // (…read again once the faces a font metric was computed without are told: font_resolve.rs `teach_style_faces`)
    if crate::font_resolve::teach_style_faces(scope, cid) {
        let Ok(again) = read(scope) else { return };
        value = again;
    }
    let Some(value) = value else { return };
    if let Some(s) = v8::String::new(scope, &value) {
        rv.set(s.into());
    }
}

// __dom.styleSupports(property) -> whether the style engine implements the property: one it computes a value of for
// every element it styles.
// __dom.styleProperties() -> every property a page can name, as `[name, property, longhand]` (cssom_decl.rs
// `properties`): what script/gen_css_properties.rb writes js/src/css-properties.js from.
fn style_properties(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let mut rows = Vec::new();
    for p in crate::cssom_decl::properties() {
        let row: [v8::Local<v8::Value>; 3] = [
            v8::String::new(scope, p.name).unwrap().into(),
            v8::String::new(scope, p.property).unwrap().into(),
            v8::Boolean::new(scope, p.longhand).into(),
        ];
        rows.push(v8::Array::new_with_elements(scope, &row).into());
    }
    rv.set(v8::Array::new_with_elements(scope, &rows).into());
}

// The declaration-block ops (cssom_decl.rs): `(text, kind, quirks, base, …, nid, rule)` — `kind` 0 a style rule's block
// (an element's `style` attribute is one), 1 a keyframe's, 2 a page's, 3 an `@font-face` rule's descriptors; `base` the
// document's base URL; `nid` the element whose `style` attribute it is and `rule` the handle of the rule whose block it
// is (cssom_rule.rs), -1 for neither.
pub(crate) fn decl_key(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> crate::cssom_decl::Key {
    let text = args.get(0).to_rust_string_lossy(scope);
    let kind = crate::cssom_decl::Kind::from_u32(args.get(1).uint32_value(scope).unwrap_or(0));
    let base = args.get(3).to_rust_string_lossy(scope);
    let quirks = quirks_arg(scope, args, 2);
    crate::cssom_decl::Key::new(&text, kind, quirks, &base)
}
// …of a write: a rule's — argument `rule` its handle — at the base its sheet was parsed at, wherever its document's base URL has
// gone since.
fn written_key(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, rule: i32) -> crate::cssom_decl::Key {
    let key = decl_key(scope, args);
    let rule = handle_arg(scope, args, rule);
    match rule.and_then(|rule| with_sheets(scope, |store, lock| store.base(lock, store.rule(rule)?.sheet))) {
        Some(base) => key.at(base),
        None => key,
    }
}
// …and the quirks mode a declaration or a sheet parses in: that of the document argument `i` names by its nid
// (`document_mode`; none, -1, an HTML no-quirks one's).
pub(crate) fn quirks_arg(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, i: i32) -> bool {
    let doc = nid_arg(scope, args, i);
    dom(scope).arena.document_mode(doc).0
}
fn set_str(scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>, s: &str) {
    if let Some(s) = v8::String::new(scope, s) {
        rv.set(s.into());
    }
}
// __dom.styleDeclarations(nid) -> the text an element's `style` attribute declares: '' for none, and for one a CSP list
// blocked (`NodeData::style_declarations`).
fn style_declarations(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = nid_arg(scope, &args, 0).and_then(|id| dom(scope).arena.get(id)).and_then(NodeData::style_declarations).unwrap_or_default().to_owned();
    set_str(scope, &mut rv, &text);
}
// __dom.declValue(text, kind, docNid, base, name, nid) -> `getPropertyValue(name)`.
fn decl_value(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = decl_key(scope, &args);
    let made = written_style(scope, &args, &key, 5);
    let name = args.get(4).to_rust_string_lossy(scope);
    let value = crate::cssom_decl::value(&key, made, &name);
    set_str(scope, &mut rv, &value);
}
// __dom.declImportant(text, kind, docNid, base, name, nid) -> whether `getPropertyPriority(name)` is `important`.
fn decl_important(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = decl_key(scope, &args);
    let made = written_style(scope, &args, &key, 5);
    let name = args.get(4).to_rust_string_lossy(scope);
    rv.set_bool(crate::cssom_decl::important(&key, made, &name));
}
// __dom.declText(text, kind, docNid, base, nid) -> `cssText`.
fn decl_text(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = decl_key(scope, &args);
    let made = written_style(scope, &args, &key, 4);
    let css = crate::cssom_decl::css_text(&key, made);
    set_str(scope, &mut rv, &css);
}
// __dom.declNames(text, kind, docNid, base, nid) -> the declared longhand and custom property names, in order.
fn decl_names(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = decl_key(scope, &args);
    let made = written_style(scope, &args, &key, 4);
    let names = crate::cssom_decl::names(&key, made);
    let items: Vec<v8::Local<v8::Value>> = names.iter().filter_map(|n| v8::String::new(scope, n)).map(Into::into).collect();
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.declSet(text, kind, docNid, base, name, value, important, nid, rule) -> the new text, or null where the block did not
// change.
fn decl_set(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = written_key(scope, &args, 8);
    let name = args.get(4).to_rust_string_lossy(scope);
    let value = args.get(5).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    let arena = realm(scope, cid);
    arena.note_style(&name);
    arena.note_style(&value);
    let made = written_style(scope, &args, &key, 7);
    match crate::cssom_decl::set(&key, made, &name, &value, args.get(6).is_true()) {
        Some(written) => {
            set_str(scope, &mut rv, &written.text);
            keep_written_style(scope, &args, &key, 7, written);
        }
        None => rv.set_null(),
    }
}
// __dom.declRemove(text, kind, docNid, base, name, nid) -> [the value it had, the new text or null where it set nothing].
fn decl_remove(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = decl_key(scope, &args);
    let name = args.get(4).to_rust_string_lossy(scope);
    let made = written_style(scope, &args, &key, 5);
    let (old, written) = crate::cssom_decl::remove(&key, made, &name);
    let old: v8::Local<v8::Value> = v8::String::new(scope, &old).map(Into::into).unwrap_or_else(|| v8::null(scope).into());
    let css: v8::Local<v8::Value> = match &written {
        Some(written) => v8::String::new(scope, &written.text).map(Into::into).unwrap_or_else(|| v8::null(scope).into()),
        None => v8::null(scope).into(),
    };
    rv.set(v8::Array::new_with_elements(scope, &[old, css]).into());
    if let Some(written) = written {
        keep_written_style(scope, &args, &key, 5, written);
    }
}
// __dom.declReplace(text, kind, docNid, base, nid, rule) -> the block `text` parses to, serialized: `cssText`'s setter.
fn decl_replace(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = written_key(scope, &args, 5);
    let written = crate::cssom_decl::replace(&key);
    let cid = realm_id(scope);
    realm(scope, cid).note_style(&written.text);
    set_str(scope, &mut rv, &written.text);
    keep_written_style(scope, &args, &key, 4, written);
}
// The block a read or a write is of where it is not the parse of the text: argument `at + 1` a rule's handle — the
// rule's own block (cssom_rule.rs) — or argument `at` an element's nid, while its `style` attribute still declares the
// block its last write made (cssom_decl.rs `WrittenStyle`); -1 for neither.
pub(crate) fn written_style(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    key: &crate::cssom_decl::Key,
    at: i32,
) -> Option<std::rc::Rc<crate::cssom_decl::Block>> {
    if let Some(rule) = handle_arg(scope, args, at + 1) {
        return with_sheets(scope, |store, lock| crate::cssom_rule::rule_block(store, lock, rule)).map(std::rc::Rc::new);
    }
    let id = nid_arg(scope, args, at)?;
    let cid = realm_id(scope);
    realm(scope, cid).get(id)?.written_style.as_ref()?.for_key(key)
}
// …and the block a write made, put in its place: the rule's, or kept on the element.
fn keep_written_style(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    key: &crate::cssom_decl::Key,
    at: i32,
    written: crate::cssom_decl::Written,
) {
    if let Some(rule) = handle_arg(scope, args, at + 1) {
        if with_sheets(scope, |store, lock| crate::cssom_rule::set_rule_block(store, lock, rule, written.into_block())) {
            let sheet = sheet_of(scope, rule);
            rules_moved(scope, sheet);
        }
        return;
    }
    let Some(id) = nid_arg(scope, args, at) else { return };
    let cid = realm_id(scope);
    keep_inline_style(scope, cid, id, key, written);
}
fn keep_inline_style(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, key: &crate::cssom_decl::Key, written: crate::cssom_decl::Written) {
    let Some(style) = crate::cssom_decl::WrittenStyle::new(key, written) else { return };
    let (arena, engine) = arena_and_engine(scope, cid);
    // (…a block the attribute's text spells the same already — a `url()` of another base — a change its write tells the
    // engine nothing of: `before_one_attribute_write`)
    if let Some(engine) = engine.filter(|_| arena.get(id).is_some_and(|n| n.plain_attr("style") == Some(style.text()))) {
        engine.attributes_will_change(arena, id, &["style"]);
    }
    if let Some(node) = arena.get_mut_styled(id) {
        node.written_style = Some(Box::new(style));
    }
}
// The property `name` of the inline style of `id` set to `value`, or — none — removed, by an algorithm of the engine's own
// (an editing command): the text its `style` attribute is to have, for the caller to write; none where that changes nothing.
pub(crate) fn write_inline_style(scope: &mut v8::PinScope<'_, '_>, cid: i32, id: NodeId, name: &str, value: Option<&str>) -> Option<String> {
    let doc = node_document(scope, id);
    let arena = realm(scope, cid);
    let base = doc.map_or_else(String::new, |doc| arena.document_base_url(doc));
    let quirks = arena.document_mode(doc).0;
    let node = arena.get(id)?;
    let key = crate::cssom_decl::Key::new(node.style_declarations().unwrap_or_default(), crate::cssom_decl::Kind::Style, quirks, &base);
    let made = node.written_style.as_ref().and_then(|w| w.for_key(&key));
    let written = match value {
        Some(value) => {
            arena.note_style(value);
            crate::cssom_decl::set(&key, made, name, value, false)?
        }
        None => crate::cssom_decl::remove(&key, made, name).1?,
    };
    let text = written.text.clone();
    keep_inline_style(scope, cid, id, &key, written);
    Some(text)
}
// __dom.declSupports(name, value) -> `CSS.supports(name, value)`.
fn decl_supports(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let name = args.get(0).to_rust_string_lossy(scope);
    let value = args.get(1).to_rust_string_lossy(scope);
    rv.set_bool(crate::cssom_decl::supports(&name, &value));
}

// __dom.cssNumber(text) -> the `<number>` the text is (`cssom_decl::number`), NaN where it is none.
fn css_number(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = args.get(0).to_rust_string_lossy(scope);
    rv.set_double(crate::cssom_decl::number(&text).unwrap_or(f64::NAN));
}

// __dom.mediaMatches(text, width, height) -> whether the media query list matches on a viewport of that size
// (`style::media_matches`).
fn media_matches(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = args.get(0).to_rust_string_lossy(scope);
    let cid = realm_id(scope);
    rv.set_bool(crate::media_query_lists::matches(scope, cid, &text));
}

// CSSOM's "serialize an identifier" (§2.1), over UTF-16 units — a lone surrogate kept as it is, as any unit past U+007F:
// NUL a U+FFFD; a control, or a digit first (or second after a hyphen), escaped as code point; a lone hyphen escaped; a
// hyphen, an underscore, an ASCII alphanumeric or one past U+007F as it is; anything else escaped as itself.
fn serialize_identifier(s: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(s.len());
    let first = s.first().copied();
    if s.len() == 1 && first == Some(0x2d) {
        return "\\-".encode_utf16().collect();
    }
    for (i, &c) in s.iter().enumerate() {
        let digit = (0x30..=0x39).contains(&c);
        if c == 0 {
            out.push(0xfffd);
        } else if (0x01..=0x1f).contains(&c) || c == 0x7f || (i == 0 && digit) || (i == 1 && digit && first == Some(0x2d)) {
            out.extend(format!("\\{c:x} ").encode_utf16());
        } else if c >= 0x80 || c == 0x2d || c == 0x5f || digit || matches!(c, 0x41..=0x5a | 0x61..=0x7a) {
            out.push(c);
        } else {
            out.push(0x5c);
            out.push(c);
        }
    }
    out
}
// __dom.cssEscape(value) -> `CSS.escape(value)`: its identifier serialization (`serialize_identifier`).
fn css_escape(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let units = utf16_arg(scope, args.get(0));
    rv.set(utf16_value(scope, &serialize_identifier(&units)));
}

// __dom.declSupportsCondition(text) -> `CSS.supports(conditionText)`.
fn decl_supports_condition(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = args.get(0).to_rust_string_lossy(scope);
    rv.set_bool(crate::cssom_decl::supports_condition(&text));
}

// The time the calling realm's style engine answers an op's question at — where its animations are sampled: its
// document timeline's (`RealmArena::timeline_time`).
pub(crate) fn realm_clock(scope: &mut v8::PinScope<'_, '_>) -> f64 {
    let cid = realm_id(scope);
    dom(scope).arena.timeline_time(cid)
}

// Under CSIM_STYLE_VERIFY, what the engine's last restyles disagreed with a full one about (`failures`), thrown as the
// error the op ends with; whether there was any.
pub(crate) fn threw_verify_failures(scope: &mut v8::PinScope<'_, '_>, failures: Vec<String>) -> bool {
    if failures.is_empty() {
        return false;
    }
    let message = format!("style verify: {}", failures.join("; "));
    if let Some(m) = v8::String::new(scope, &message) {
        let error = v8::Exception::error(scope, m);
        scope.throw_exception(error);
    }
    true
}

// A style flush at the event loop's clock: the style engine's animations move to it and the document is styled, starting
// the animations and transitions a change since the last one owes, and the elements whose animations' properties changed
// marked (`mark_retargeted`). The events wait for the rendering update (`styleTakeAnimationEvents`). Err where the verify
// mode threw what it found.
pub(crate) fn flush_style(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> Result<(), crate::font_files::Terminated> {
    let now = dom(scope).arena.timeline_time(cid);
    let mut threw = false;
    let mut flush = |scope: &mut v8::PinScope<'_, '_>| {
        style_op(scope, cid, |scope| {
            let d = dom(scope);
            let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return };
            crate::pickers::flush(engine, arena, now);
            let failures = engine.take_verify_failures();
            let retargeted = engine.web_animations.take_retargeted();
            // (…what the retargeted elements' animations set looked at again, here: the engine keeps it)
            let (rekeyed, laid_out) = engine.reconcile_animated(arena, &retargeted);
            if rekeyed {
                arena.generations.bump(GEN_CASCADE);
            }
            arena.mark_retargeted(&laid_out);
            threw |= threw_verify_failures(scope, failures);
        });
    };
    flush(scope);
    // …and once more where a font metric (`ex`, `ch`) was computed with a stand-in for a face not resolved yet: telling
    // the faces restyles what used them (font_resolve.rs `teach_style_faces`).
    if crate::font_resolve::teach_style_faces(scope, cid) {
        flush(scope);
    }
    if threw { Err(crate::font_files::Terminated) } else { Ok(()) }
}

// __dom.styleTick(): a rendering update at the event loop's clock: the Web Animations' frame, then a style flush — the
// elements whose animations' properties changed marked, as `flush_style` marks them. The events the update owes stay
// queued for `styleTakeAnimationEvents`.
fn style_tick(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    rv: v8::ReturnValue<'_, v8::Value>,
) {
    let cid = realm_id(scope);
    style_op(scope, cid, |scope| style_tick_unguarded(scope, args, rv));
}
fn style_tick_unguarded(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    let now = realm_clock(scope);
    let cid = realm_id(scope);
    crate::scroll_timelines::update(scope, cid, false);
    let d = dom(scope);
    let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return };
    // (The Web Animations' frame first: it moves their timeline, and the flush composes what it moved — those of an owner
    // gone from the document since the last canceled or let go before it sends their events, by the timeline as it moved.)
    engine.timeline_to(arena, now);
    engine.cancel_unstyled(arena);
    engine.find_skipped_animations(arena);
    engine.web_animations_op(|animations| animations.tick(now));
    // (…the transitions it saw end their owners' still past this flush, which precedes their events: until the next)
    let ended = engine.web_animations.ended_transitions.clone();
    crate::pickers::flush(engine, arena, now);
    if !ended.is_empty() {
        engine.web_animations_op(|animations| animations.ended_transitions = ended);
    }
    // (…and then the animations it replaced are removed: what their effects animate, as the flush computed it, is what
    // decides — §4.4 "update animations and send events")
    engine.remove_replaced_animations(arena);
    let failures = engine.take_verify_failures();
    let retargeted = engine.web_animations.take_retargeted();
    let (rekeyed, laid_out) = engine.reconcile_animated(arena, &retargeted);
    if rekeyed {
        arena.generations.bump(GEN_CASCADE);
    }
    arena.mark_retargeted(&laid_out);
    threw_verify_failures(scope, failures);
}

// __dom.styleCommitPending(): the animations made since the rendering update moved the timeline started at its time
// (`Animations::commit_pending`), and the style flushed with them — the events they owe left to the next update's.
fn style_commit_pending(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    let cid = realm_id(scope);
    style_op(scope, cid, |scope| {
        let now = realm_clock(scope);
        crate::scroll_timelines::update(scope, cid, true);
        let d = dom(scope);
        let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return };
        engine.find_skipped_animations(arena);
        engine.web_animations_op(|animations| animations.commit_pending(now));
        crate::pickers::flush(engine, arena, now);
        let failures = engine.take_verify_failures();
        let retargeted = engine.web_animations.take_retargeted();
        let (rekeyed, laid_out) = engine.reconcile_animated(arena, &retargeted);
        if rekeyed {
            arena.generations.bump(GEN_CASCADE);
        }
        arena.mark_retargeted(&laid_out);
        threw_verify_failures(scope, failures);
    });
}

// __dom.styleTakeAnimationEvents() -> [type, target, pseudo, name, time, animation, timelineTime, …]: the document's
// pending animation events, taken in the order the rendering update dispatches them (`take_animation_events`) — after
// its microtask checkpoint, so what a script queued there (a `cancel()` in a `ready` reaction) is due in the same update
// (web-animations §4.2 step 4). A CSS animation's or transition's: the element it is fired at — itself, connected or
// not: one a reaction in that checkpoint removed is owed it still, as one a style change removed is its cancel event
// (Chrome) — `pseudo` null for an element's own, the animation's name or the transition's property, its `elapsedTime`
// (`time`); a playback event's (`finish`, `cancel`, `remove`): target null, its `currentTime` (`time`) and
// `timelineTime`, null for none, and `name` their unit: `ms`, or `percent` on a progress timeline. `animation` the engine's id of
// the animation it is about.
fn style_take_animation_events(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let cid = realm_id(scope);
    let d = dom(scope);
    let (Some(engine), Some(arena)) = (d.styles.get_mut(&cid), d.arena.enter_known(cid)) else { return };
    let events = engine.take_animation_events(arena);
    let mut items: Vec<v8::Local<v8::Value>> = Vec::with_capacity(events.len() * 7);
    for e in events {
        let target = node_value(scope, e.node);
        if factory_threw(scope) {
            return;
        }
        // (…a CSS event's element gone from the arena, which nothing held, none to fire it at)
        if e.node.is_some() && target.is_null() {
            continue;
        }
        items.push(v8::String::new(scope, e.kind).map_or_else(|| v8::undefined(scope).into(), Into::into));
        items.push(target);
        items.push(match e.pseudo.as_deref().and_then(|p| v8::String::new(scope, p)) {
            Some(p) => p.into(),
            None => v8::null(scope).into(),
        });
        items.push(v8::String::new(scope, &e.name).map_or_else(|| v8::undefined(scope).into(), Into::into));
        items.push(e.time.map_or_else(|| v8::null(scope).into(), |t| v8::Number::new(scope, t).into()));
        items.push(v8::Number::new(scope, e.animation as f64).into());
        items.push(e.timeline_time.map_or_else(|| v8::null(scope).into(), |t| v8::Number::new(scope, t).into()));
    }
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// __dom.resetArena() — the CALLING REALM starts a new page (a navigation): its state afresh (`RealmArena::reset`), and
// what is kept of the old page beside it (`Dom::page_begins`).
fn reset_arena(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    let cid = realm_id(scope);
    realm(scope, cid).reset();
    // (…and the custom element reactions it is owed: the backup element queue ran first — `invalidateArena` — as the old
    // page's microtask would have before it went; and a page of the main realm's begins with no call running)
    if cid == 0 {
        dom(scope).arena.ce_reactions.unwind();
        dom(scope).arena.forget_own_opener();
    }
    dom(scope).arena.forget_reactions_of(cid);
    crate::text_codec::drop_realm(scope, cid);   // (…a page's stream decoders die with it)
    crate::compression_streams::drop_realm(scope, cid);   // (…and its compression contexts)
    crate::html_parse::drop_realm(scope, cid, false);   // (…and its parses, a script-created one never closed among them)
    crate::agents::drop_realm(scope, cid);   // (…and the agent it was: its IndexedDB connections closed, its locks let go)
    dom(scope).page_begins(cid, true);
    dom(scope).sw_router_rules.remove(&cid);   // (…a service worker's static router rules, which a new script registers anew)
}

// __dom.adoptSubtree(nid) -> whether a shadow host was among it: a subtree another realm made joined a tree of this realm,
// in the slots it has (`RealmArena::adopt`).
fn adopt_subtree(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let cid = realm_id(scope);
    let hosts = realm(scope, cid).adopt(id);
    rv.set_bool(hosts);
}

// __dom.handleEdgesMismatch(nid) -> where the node's handle's tree edges, or its position, disagree with its slot's tree
// (`RealmArena::edge_mismatch`), or undefined — verify mode's check on what keeps the node alive.
fn handle_edges_mismatch(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Some(id) = nid_arg(scope, &args, 0) else { return };
    let cid = realm_id(scope);
    if let Some(message) = realm(scope, cid).edge_mismatch(id) {
        let s = v8::String::new(scope, &message).expect("a short string");
        rv.set(s.into());
    }
}

// __dom.dropRealm(id) — free realm `id`'s state and nodes entirely (not the caller's own). csim calls this as it
// disposes a frame realm, so a page's frames don't accumulate across visits. Main (id 0) is not dropped — it reuses
// its id across resets, cleared per page by resetArena.
// __dom.discardRealm(cid) — realm `cid`'s context is disposed (`RealmArena::discard_realm`).
// __dom.forgetRealmObjects(cid) — realm `cid`'s context retired (the main realm's, as the host resets it for the next
// page): its ports and channels let go of (`Dom::forget_realm_objects`).
fn forget_realm_objects(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(cid) = args.get(0).int32_value(scope) {
        dom(scope).forget_realm_objects(cid);
    }
}
fn discard_realm_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    if let Some(cid) = args.get(0).int32_value(scope) {
        discard_realm(scope, cid);
    }
}
pub(crate) fn discard_realm(scope: &mut v8::PinScope<'_, '_>, cid: i32) {
    crate::pointer::realm_gone(scope, cid);
    retire_context(scope, cid);
    dom(scope).arena.discard_realm(cid);
    crate::observations::owe_foreign(scope);
    if let Some(engine) = dom(scope).styles.get_mut(&cid) {
        engine.web_animations_op(|model| model.document_inactive());
    }
    // (…its channels and ports, which a document no longer fully active delivers nothing to — its signals stay: a
    // removed frame's script, which its parent may still call, aborts what it made as before)
    dom(scope).forget_realm_objects(cid);
    crate::agents::drop_realm(scope, cid);   // (…and the agent it was: nothing of it can run any more)
    crate::html_parse::drop_realm(scope, cid, true);   // (…and its parses, aborted: its document is destroyed)
}
fn drop_realm(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, v8::Value>,
) {
    if let Some(id) = args.get(0).integer_value(scope) {
        let id = id as i32;
        crate::pointer::realm_gone(scope, id);
        retire_context(scope, id);
        let d = dom(scope);
        d.arena.drop_realm(id);
        d.styles.remove(&id);          // (…and its style engine)
        d.walk_reuse.remove(&id);      // (…and its Rust walk's last pass)
        d.caret_moves.remove(&id);     // (…and its caret's last line-wise move)
        d.sw_router_rules.remove(&id); // (…and its static router rules)
        d.arenas.remove(&id);          // (…and its arena object, which holds its global's `__dom`)
        d.clone_shadow_hooks.remove(&id);   // (…and its shadow root cloning hook)
        d.forget_realm_objects(id);         // (…and its ports and channels, and its signals)
        d.abort_signals.drop_realm(id);
        crate::text_codec::drop_realm(scope, id);   // (…and the stream decoders it left open)
        crate::compression_streams::drop_realm(scope, id);   // (…and its compression contexts)
        crate::html_parse::drop_realm(scope, id, true);   // (…and its parses, aborted)
        crate::agents::drop_realm(scope, id);   // (…and the agent it was)
    }
}

// A Float64Array argument's values, read IN PLACE rather than copied out twice through a byte vector. Copied only
// where the view is not aligned for f64 (a view at an odd byte offset, which no caller makes). The borrow is sound
// because nothing between here and the op's answer runs JS or allocates on V8's heap, so nothing can move the data;
// the answer is made after the last read.
pub(crate) enum F64Arg<'a> {
    Borrowed(&'a [f64]),
    Owned(Vec<f64>),
}
impl std::ops::Deref for F64Arg<'_> {
    type Target = [f64];
    fn deref(&self) -> &[f64] {
        match self {
            F64Arg::Borrowed(s) => s,
            F64Arg::Owned(v) => v,
        }
    }
}
pub(crate) fn f64_arg<'a>(val: v8::Local<'a, v8::Value>) -> F64Arg<'a> {
    let Ok(arr) = v8::Local::<v8::Float64Array>::try_from(val) else {
        return F64Arg::Owned(Vec::new());
    };
    let n = arr.length();
    let ptr = arr.data() as *const f64;
    if n == 0 || ptr.is_null() {
        return F64Arg::Owned(Vec::new());
    }
    if (ptr as usize) % std::mem::align_of::<f64>() == 0 {
        // SAFETY: `n` f64s of the view's own data (V8 hands the pointer past its byte offset), valid and unmoved for the
        // borrow as argued above.
        return F64Arg::Borrowed(unsafe { std::slice::from_raw_parts(ptr, n) });
    }
    let mut bytes = vec![0u8; n * 8];
    arr.copy_contents(&mut bytes);
    F64Arg::Owned(bytes.chunks_exact(8).map(|c| f64::from_ne_bytes(c.try_into().unwrap())).collect())
}

// Write `vals` into the Float64Array `val` (as many as it holds) — how an op answers a few numbers without making an
// array for them on every call.
pub(crate) fn write_f64s(val: v8::Local<'_, v8::Value>, vals: &[f64]) {
    let Ok(arr) = v8::Local::<v8::Float64Array>::try_from(val) else { return };
    let n = arr.length().min(vals.len());
    let ptr = arr.data() as *mut f64;
    if n == 0 || ptr.is_null() || (ptr as usize) % std::mem::align_of::<f64>() != 0 {
        return;
    }
    // SAFETY: the view's own data past its byte offset, `n` f64s of it, aligned, and no Rust reference to it is held.
    unsafe { std::ptr::copy_nonoverlapping(vals.as_ptr(), ptr, n) };
}

// __dom.childEntriesMoved() -> how many entries the lists of children moved or renumbered so far, for a spec
// (`RealmArena::shift_children`).
fn child_entries_moved(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_double(realm(scope, cid).child_entries_moved as f64);
}

// __dom.ruleNodeCount() -> how many nodes the rule tree of the realm's style engine holds, for a spec
// (`StyleEngine::rule_node_count`).
fn rule_node_count(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope);
    rv.set_double(dom(scope).styles.get(&cid).map_or(0, |engine| engine.rule_node_count()) as f64);
}

// __dom.layoutMeasureCounts() -> [put back, kept, rows held, records spliced, records walked, boxes laid out]: the Rust
// walk's kept measures (`layout::MeasureCache` in `walk_reuse`), the records it spliced back from its last pass rather
// than built (`Walk::splice`) and those it built, and how many times its passes laid a box out, for a spec and the perf
// gate.
fn layout_measure_counts(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let cid = realm_id(scope);
    let d = dom(scope);
    let mut counts = [0.0; 6];
    if let Some(m) = d.walk_reuse.get(&cid).map(|r| &r.measure) {
        counts[0] = m.put_back as f64;
        counts[1] = m.kept as f64;
        counts[2] = m.rows() as f64;
        counts[5] = m.laid_out as f64;
    }
    counts[3] = d.walk_reuse.get(&cid).map_or(0.0, |r| r.spliced_records as f64);
    counts[4] = d.walk_reuse.get(&cid).map_or(0.0, |r| r.walked_records as f64);
    let values: Vec<v8::Local<v8::Value>> = counts.into_iter().map(|n| v8::Number::new(scope, n).into()).collect();
    rv.set(v8::Array::new_with_elements(scope, &values).into());
}

// A Float64Array holding `vals` — how a pass hands a flat table back to JS in one crossing.
// A Uint8Array of `bytes`, which it takes over.
pub(crate) fn u8_array<'s>(scope: &mut v8::PinScope<'s, '_>, bytes: Vec<u8>) -> v8::Local<'s, v8::Value> {
    let len = bytes.len();
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, len).map_or_else(|| v8::undefined(scope).into(), Into::into)
}
// src/v8_shim.cc: an ArrayBuffer V8 allocates, or null.
unsafe extern "C" {
    fn csim_array_buffer_maybe_new(isolate: v8::UnsafeRawIsolatePtr, n: usize) -> *const v8::ArrayBuffer;
}
// …and a Uint8ClampedArray of `n` zero bytes, as `new Uint8ClampedArray(n)` makes one: a page that churns through bitmaps
// has the heap collect for room as it allocates them, so its dead ones go. None where V8 answers that they cannot be had.
fn zeroed_buffer<'s>(scope: &mut v8::PinScope<'s, '_>, bytes: usize) -> Option<v8::Local<'s, v8::ArrayBuffer>> {
    // SAFETY: the shim answers a handle of this callback's scope (a `Local`'s representation) or null.
    unsafe { std::mem::transmute(csim_array_buffer_maybe_new(scope.as_raw_isolate_ptr(), bytes)) }
}
pub(crate) fn zeroed_clamped_array<'s>(scope: &mut v8::PinScope<'s, '_>, n: usize) -> Option<v8::Local<'s, v8::Value>> {
    let buffer = zeroed_buffer(scope, n)?;
    v8::Uint8ClampedArray::new(scope, buffer, 0, n).map(Into::into)
}
// …and a Float16Array of `n` zero components, whichever `Float16Array` the page's global holds.
pub(crate) fn zeroed_float16_array<'s>(scope: &mut v8::PinScope<'s, '_>, n: usize) -> Option<v8::Local<'s, v8::Value>> {
    let buffer = zeroed_buffer(scope, n * 2)?;
    float16_array(scope, buffer, 0, n)
}
// …over `n` components of a buffer. (The crate has no conversion of one to a Value, which it is: a handle's the same either
// way.)
pub(crate) fn float16_array<'s>(scope: &mut v8::PinScope<'s, '_>, buffer: v8::Local<'_, v8::ArrayBuffer>, offset: usize, n: usize) -> Option<v8::Local<'s, v8::Value>> {
    let array = v8::Float16Array::new(scope, buffer, offset, n)?;
    // SAFETY: a Float16Array is a Value, and a `Local` of either is a pointer to the same handle.
    Some(unsafe { std::mem::transmute::<v8::Local<'s, v8::Float16Array>, v8::Local<'s, v8::Value>>(array) })
}
// …of `bytes`: pixels. Undefined where they cannot be had.
pub(crate) fn u8_clamped_array<'s>(scope: &mut v8::PinScope<'s, '_>, bytes: Vec<u8>) -> v8::Local<'s, v8::Value> {
    let Some(array) = zeroed_clamped_array(scope, bytes.len()) else { return v8::undefined(scope).into() };
    if let Some(data) = crate::canvas::bytes_mut(array) {
        data.copy_from_slice(&bytes);
    }
    array
}
pub(crate) fn f64_array<'s>(scope: &mut v8::PinScope<'s, '_>, vals: &[f64]) -> v8::Local<'s, v8::Float64Array> {
    let mut bytes = Vec::with_capacity(vals.len() * 8);
    vals.iter().for_each(|v| bytes.extend_from_slice(&v.to_ne_bytes()));
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let buf = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Float64Array::new(scope, buf, 0, vals.len()).expect("a Float64Array over its own backing store")
}

// __dom.nowNanos() -> a process-monotonic wall time in nanoseconds (as a Number). csim's own clock (Date.now /
// performance.now) is the VIRTUAL event-loop clock, which no amount of work inside one synchronous JS turn moves as a
// wall clock would — so a timing taken from INSIDE JS (a scaling spec, a benchmark) reads this one. Not a web API.
// Anchored to the first call so the value stays a small integer that an f64 represents exactly (nanos fit exactly
// below 2^53 ≈ 104 days of uptime).
fn now_nanos(
    scope: &mut v8::PinScope<'_, '_>,
    _args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let origin = ORIGIN.get_or_init(std::time::Instant::now);
    let ns = origin.elapsed().as_nanos() as f64;
    rv.set(v8::Number::new(scope, ns).into());
}

// Build the native-backed attribute store's instance template once per isolate. Reserves internal field 0 for
// the owner nid (packed) and field 1 for its realm's context_id (attrsView stamps both), so the
// interceptors work in the RIGHT realm's state and on the RIGHT node generation — the template is
// isolate-shared but its instances are per realm.
fn ensure_templates(scope: &mut v8::PinScope<'_, '_>) {
    if dom(scope).attrs_view_template.is_none() {
        let tmpl = v8::ObjectTemplate::new(scope);
        tmpl.set_internal_field_count(2);
        tmpl.set_named_property_handler(
            v8::NamedPropertyHandlerConfiguration::new()
                .getter(attrs_get)
                .setter(attrs_set)
                .query(attrs_query)
                .deleter(attrs_delete)
                .enumerator(attrs_enumerate)
                .descriptor(attrs_descriptor),
        );
        // (…an attribute named like an array index — `<div 2=a>` — is a key V8 hands the INDEXED handler)
        tmpl.set_indexed_property_handler(
            v8::IndexedPropertyHandlerConfiguration::new()
                .getter(|scope: &mut v8::PinScope<'_, '_>, index: u32, args: v8::PropertyCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>| attr_get(scope, &index.to_string(), &args, rv))
                .setter(|scope: &mut v8::PinScope<'_, '_>, index: u32, value: v8::Local<'_, v8::Value>, args: v8::PropertyCallbackArguments<'_>, _rv: v8::ReturnValue<'_, ()>| attr_set(scope, &index.to_string(), value, &args))
                .query(|scope: &mut v8::PinScope<'_, '_>, index: u32, args: v8::PropertyCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Integer>| attr_query(scope, &index.to_string(), &args, rv))
                .deleter(|scope: &mut v8::PinScope<'_, '_>, index: u32, args: v8::PropertyCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Boolean>| attr_delete(scope, &index.to_string(), &args, rv))
                .descriptor(|scope: &mut v8::PinScope<'_, '_>, index: u32, args: v8::PropertyCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>| attr_descriptor(scope, &index.to_string(), &args, rv)),
        );
        let global = v8::Global::new(scope, tmpl);
        dom(scope).attrs_view_template = Some(global);
    }
}

// ── native-backed attribute store (store flip): a full named-interceptor view over a node's attributes ──
// The Element constructor installs one of these as its attribute store (`attrsOf`) in place of a JS object, so every
// `attrs.foo` / `attrs[k]=v` / `k in attrs` / `delete` / `for..in` / `Object.keys` /
// `hasOwnProperty` runs against the arena in C++. Keys are matched EXACTLY (the JS side already
// lowercases HTML attribute names before storing), and enumeration returns them in insertion
// (Vec) order — the serialization / NamedNodeMap order contract.

fn attrs_view(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) {
    let Some(id) = nid_arg(scope, &args, 0) else {
        return;
    };
    let cid = realm_id(scope);
    let Some(template) = dom(scope).attrs_view_template.clone() else {
        return;
    };
    let template = v8::Local::new(scope, &template);
    if let Some(obj) = template.new_instance(scope) {
        let id_value: v8::Local<v8::Value> = v8::Number::new(scope, id.to_f64()).into();
        obj.set_internal_field(0, id_value.into());
        let cid_value: v8::Local<v8::Value> = v8::Integer::new(scope, cid).into();
        obj.set_internal_field(1, cid_value.into());
        rv.set(obj.into());
    }
}

// A string property key, or None for a Symbol (which falls through to normal lookup so the
// attrs-view's prototype methods — hasOwnProperty etc. — still resolve).
fn name_string(scope: &mut v8::PinScope<'_, '_>, key: v8::Local<'_, v8::Name>) -> Option<String> {
    let key: v8::Local<v8::Value> = key.into();
    if !key.is_string() {
        return None;
    }
    Some(key.to_rust_string_lossy(scope))
}

fn attrs_get(
    scope: &mut v8::PinScope<'_, '_>,
    key: v8::Local<'_, v8::Name>,
    args: v8::PropertyCallbackArguments<'_>,
    rv: v8::ReturnValue<'_, v8::Value>,
) -> v8::Intercepted {
    match name_string(scope, key) {
        Some(name) => attr_get(scope, &name, &args, rv),
        None => v8::Intercepted::kNo,
    }
}
fn attr_get(
    scope: &mut v8::PinScope<'_, '_>,
    name: &str,
    args: &v8::PropertyCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) -> v8::Intercepted {
    let Some(id) = holder_node_id(scope, args) else {
        return v8::Intercepted::kNo;
    };
    match dom(scope).arena.get(id).and_then(|n| n.attr_text(name)) {
        Some(text) => {
            let js = text.value(scope);
            rv.set(js);
            v8::Intercepted::kYes
        }
        None => v8::Intercepted::kNo,
    }
}

fn attrs_set(
    scope: &mut v8::PinScope<'_, '_>,
    key: v8::Local<'_, v8::Name>,
    value: v8::Local<'_, v8::Value>,
    args: v8::PropertyCallbackArguments<'_>,
    _rv: v8::ReturnValue<'_, ()>,
) -> v8::Intercepted {
    match name_string(scope, key) {
        Some(name) => attr_set(scope, &name, value, &args),
        None => v8::Intercepted::kNo,
    }
}
fn attr_set(
    scope: &mut v8::PinScope<'_, '_>,
    name: &str,
    value: v8::Local<'_, v8::Value>,
    args: &v8::PropertyCallbackArguments<'_>,
) -> v8::Intercepted {
    let Some(id) = holder_node_id(scope, args) else {
        return v8::Intercepted::kNo;
    };
    let cid = holder_realm_id(scope, args);
    let (utf8, u16) = read_v8_value(scope, value);
    let (arena, engine) = arena_and_engine(scope, cid);
    let was_checked = arena.is_checked(id);
    before_one_attribute_write(arena, engine, id, name, Some((&utf8, u16.as_deref())));
    if let Some(node) = arena.get_mut_attribute(id, name) {
        node.set_attr_full(name, utf8, u16);
    }
    attribute_steps(scope, cid, id, &[name], was_checked);
    v8::Intercepted::kYes
}

fn attrs_query(
    scope: &mut v8::PinScope<'_, '_>,
    key: v8::Local<'_, v8::Name>,
    args: v8::PropertyCallbackArguments<'_>,
    rv: v8::ReturnValue<'_, v8::Integer>,
) -> v8::Intercepted {
    match name_string(scope, key) {
        Some(name) => attr_query(scope, &name, &args, rv),
        None => v8::Intercepted::kNo,
    }
}
fn attr_query(
    scope: &mut v8::PinScope<'_, '_>,
    name: &str,
    args: &v8::PropertyCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Integer>,
) -> v8::Intercepted {
    let Some(id) = holder_node_id(scope, args) else {
        return v8::Intercepted::kNo;
    };
    let present = dom(scope).arena.get(id).is_some_and(|n| n.get_attr(name).is_some());
    if present {
        // PropertyAttribute::NONE (0) = enumerable + writable + configurable.
        rv.set_uint32(0);
        v8::Intercepted::kYes
    } else {
        v8::Intercepted::kNo
    }
}

fn attrs_delete(
    scope: &mut v8::PinScope<'_, '_>,
    key: v8::Local<'_, v8::Name>,
    args: v8::PropertyCallbackArguments<'_>,
    rv: v8::ReturnValue<'_, v8::Boolean>,
) -> v8::Intercepted {
    match name_string(scope, key) {
        Some(name) => attr_delete(scope, &name, &args, rv),
        None => v8::Intercepted::kNo,
    }
}
fn attr_delete(
    scope: &mut v8::PinScope<'_, '_>,
    name: &str,
    args: &v8::PropertyCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Boolean>,
) -> v8::Intercepted {
    let Some(id) = holder_node_id(scope, args) else {
        return v8::Intercepted::kNo;
    };
    let cid = holder_realm_id(scope, args);
    let (arena, engine) = arena_and_engine(scope, cid);
    let was_checked = arena.is_checked(id);
    before_one_attribute_write(arena, engine, id, name, None);
    if let Some(node) = arena.get_mut_attribute(id, name) {
        node.remove_attr(name);
    }
    attribute_steps(scope, cid, id, &[name], was_checked);
    rv.set_bool(true);
    v8::Intercepted::kYes
}

fn attrs_enumerate(
    scope: &mut v8::PinScope<'_, '_>,
    args: v8::PropertyCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Array>,
) {
    let Some(id) = holder_node_id(scope, &args) else {
        return;
    };
    let names: Vec<String> = dom(scope)
        .arena
        .get(id)
        .map(|n| n.attributes.iter().map(|(k, _)| k.clone()).collect())
        .unwrap_or_default();
    let values: Vec<v8::Local<v8::Value>> = names.iter().filter_map(|name| v8::String::new(scope, name)).map(Into::into).collect();
    rv.set(v8::Array::new_with_elements(scope, &values));
}

fn attrs_descriptor(
    scope: &mut v8::PinScope<'_, '_>,
    key: v8::Local<'_, v8::Name>,
    args: v8::PropertyCallbackArguments<'_>,
    rv: v8::ReturnValue<'_, v8::Value>,
) -> v8::Intercepted {
    match name_string(scope, key) {
        Some(name) => attr_descriptor(scope, &name, &args, rv),
        None => v8::Intercepted::kNo,
    }
}
fn attr_descriptor(
    scope: &mut v8::PinScope<'_, '_>,
    name: &str,
    args: &v8::PropertyCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
) -> v8::Intercepted {
    let Some(id) = holder_node_id(scope, args) else {
        return v8::Intercepted::kNo;
    };
    match dom(scope).arena.get(id).and_then(|n| n.attr_text(name)) {
        Some(text) => {
            // A data descriptor consistent with the enumerator: enumerable + writable + configurable,
            // so Object.keys / hasOwnProperty / Object.assign see a valid own property (V8 invariant). The
            // value round-trips losslessly (the UTF-16 override wins over the lossy UTF-8 when present).
            // (…of no prototype: V8 reads its fields as a [[Get]] would, and nothing a page put on Object.prototype —
            // a `get`, a `set` — may be read as one of them)
            let value = text.value(scope);
            let yes: v8::Local<'_, v8::Value> = v8::Boolean::new(scope, true).into();
            let keys: Vec<v8::Local<'_, v8::Name>> = ["value", "writable", "enumerable", "configurable"]
                .iter()
                .filter_map(|k| v8::String::new(scope, k).map(Into::into))
                .collect();
            let null = v8::null(scope).into();
            let desc = v8::Object::with_prototype_and_properties(scope, null, &keys, &[value, yes, yes, yes]);
            rv.set(desc.into());
            v8::Intercepted::kYes
        }
        None => v8::Intercepted::kNo,
    }
}

// ── NodeId plumbing ─────────────────────────────────────────────────────────

// The NodeId packed into the accessor holder's internal field 0.
fn holder_node_id(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::PropertyCallbackArguments<'_>,
) -> Option<NodeId> {
    let data = args.holder().get_internal_field(scope, 0)?;
    let value = v8::Local::<v8::Value>::try_from(data).ok()?;
    NodeId::from_i64(value.integer_value(scope)?)
}

// The realm whose state a WRITE through the view works in: the one the node's slot is in now — which adoption into
// another realm's tree moves (`RealmArena::adopt`), so a write to an adopted element's attributes reaches the style
// engine and the slot steps of the tree it is in — else the one stamped into the holder's internal field 1 as the view
// was made (0, the main realm, if absent). A read needs no realm's state: the node is the isolate's arena's.
fn holder_realm_id(scope: &mut v8::PinScope<'_, '_>, args: &v8::PropertyCallbackArguments<'_>) -> i32 {
    if let Some(realm) = holder_node_id(scope, args).and_then(|id| dom(scope).arena.get(id).map(|n| n.realm)) {
        return realm;
    }
    args.holder()
        .get_internal_field(scope, 1)
        .and_then(|d| v8::Local::<v8::Value>::try_from(d).ok())
        .and_then(|v| v.int32_value(scope))
        .unwrap_or(0)
}

#[cfg(test)]
mod shed_slots_tests {
    use super::{KEPT_SLOTS, NodeData, NodeId, NodeKind, RealmArena, SHED_AFTER_PAGES};

    // A page of `count` nodes, its document gone after it.
    fn page(arena: &mut RealmArena, count: usize) -> Vec<NodeId> {
        let nodes = (0..count).map(|_| arena.create(NodeData::of_kind(NodeKind::Element, Vec::new()), None)).collect();
        arena.realm_begins(0);
        nodes
    }

    #[test]
    fn a_big_page_s_slots_go_once_no_page_has_use_for_them() {
        let mut arena = RealmArena::default();
        page(&mut arena, KEPT_SLOTS * 4);
        for _ in 0..SHED_AFTER_PAGES * 2 {
            page(&mut arena, 10);
        }
        assert_eq!(arena.slot_count(), KEPT_SLOTS);
        assert!(arena.slots.capacity() < KEPT_SLOTS * 2);
        assert_eq!(arena.free.len(), KEPT_SLOTS);
    }

    #[test]
    fn a_page_as_big_every_few_keeps_them() {
        let mut arena = RealmArena::default();
        for n in 0..SHED_AFTER_PAGES * 4 {
            page(&mut arena, if n % 8 == 0 { KEPT_SLOTS * 4 } else { 10 });
        }
        assert_eq!(arena.slot_count(), KEPT_SLOTS * 4);
    }

    // (…the slots made again after it, by a page as big, are at none of the generations the first page's ids have)
    #[test]
    fn an_id_of_a_slot_given_back_is_never_another_node_s() {
        let mut arena = RealmArena::default();
        let old = page(&mut arena, KEPT_SLOTS * 4);
        for _ in 0..SHED_AFTER_PAGES * 2 {
            page(&mut arena, 10);
        }
        assert!(old.iter().all(|&id| arena.get(id).is_none()));
        for _ in 0..KEPT_SLOTS * 4 {
            arena.create(NodeData::of_kind(NodeKind::Element, Vec::new()), None);
        }
        assert_eq!(arena.slot_count(), KEPT_SLOTS * 4);
        assert!(old.iter().all(|&id| arena.get(id).is_none()));
    }

    #[test]
    fn a_node_of_another_realm_keeps_its_slot() {
        let mut arena = RealmArena::default();
        for _ in 0..KEPT_SLOTS * 4 {
            arena.create(NodeData::of_kind(NodeKind::Element, Vec::new()), None);
        }
        arena.enter(1);
        let mut kept = NodeData::of_kind(NodeKind::Element, Vec::new());
        kept.realm = 1;
        let kept = arena.create(kept, None);
        arena.enter(0);
        for _ in 0..SHED_AFTER_PAGES * 2 {
            page(&mut arena, 10);
        }
        assert!(arena.get(kept).is_some());
        assert_eq!(arena.slot_count(), KEPT_SLOTS * 4 + 1);
    }
}

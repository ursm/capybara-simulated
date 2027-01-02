// The style engine: Servo's stylo over the arena. The arena is stylo's DOM — `StyleNode` is its node and element
// handle, the way `NodeRef` is the query matcher's — and a realm's `StyleEngine` holds what stylo keeps per
// document: the lock its rules are read under, the `Stylist` (the user-agent sheet and the page's sheets, bucketed
// and ready to match), and each element's computed style, which lives beside the node in its `StyleSlot`.

use std::cell::{Cell, OnceCell, RefCell, UnsafeCell};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ptr::NonNull;

use selectors::attr::{AttrSelectorOperation, CaseSensitivity, NamespaceConstraint};
use selectors::bloom::{BloomFilter, BLOOM_HASH_MASK};
use selectors::matching::{ElementSelectorFlags, MatchingContext, VisitedHandlingMode};
use selectors::sink::Push;
use selectors::OpaqueElement;
use style::applicable_declarations::ApplicableDeclarationBlock;
use style::bloom::each_relevant_element_hash;
use style::computed_value_flags::ComputedValueFlags;
use style::custom_properties::{SubstitutionFunctionKind, VariableValue};
use style::custom_properties_map::OwnMap;
use style::context::{
    QuirksMode, RegisteredSpeculativePainter, RegisteredSpeculativePainters, SharedStyleContext, StyleContext,
    CascadeInputs, ThreadLocalStyleContext, TreeCountingCaches, UpdateAnimationsTasks,
};
use style::data::{ElementDataMut, ElementDataRef, ElementDataWrapper};
use style::dom::{AttributeReferences, AttributeTracker, DummyElementContext, LayoutIterator, NodeInfo, OpaqueNode, TDocument, TElement, TNode, TShadowRoot};
use style::global_style_data::GLOBAL_STYLE_DATA;
use style::device::Device;
use style::media_queries::{MediaList, MediaType};
use style::invalidation::element::element_wrapper::ElementSnapshot;
use style::invalidation::element::invalidator::{InvalidationResult, SiblingTraversalMap};
use style::invalidation::element::relative_selector::{DomMutationOperation, RelativeSelectorInvalidator};
use style::invalidation::element::restyle_hints::RestyleHint;
use style::invalidation::stylesheets::StylesheetInvalidationSet;
use style::logical_geometry::WritingMode;
use style::parser::ParserContext;
use style::properties::animated_properties::{AnimationValue, AnimationValueMap};
use style::properties::{
    parse_one_declaration_into, parse_style_attribute, AnimationDeclarations,
    CSSWideKeyword, ComputedValues, CustomDeclaration, CustomDeclarationValue, FirstLineReparenting, Importance, LonghandId,
    OwnedPropertyDeclarationId, PropertyDeclaration, PropertyDeclarationBlock, PropertyDeclarationId,
    PropertyDeclarationIdSet, PropertyId, ShorthandId, SourcePropertyDeclaration, StyleBuilder,
};
use style::rule_cache::RuleCacheConditions;
use style::parser::Parse;
use style::values::specified::position::{PositionTryFallbacksItem, PositionTryFallbacksTryTactic};
use style::values::specified::Display;
use style::values::computed::easing::ComputedTimingFunction;
use style::values::computed::AnimationTimeline;
use style::values::generics::easing::TimingKeyword;
use style::values::specified::easing::TimingFunction as SpecifiedTimingFunction;
use style::style_resolver::{PrimaryStyle, PseudoElementResolution, ResolvedStyle, StyleResolverForElement};
use style::stylesheets::container_rule::{ContainerScrollState, ContainerSizeQuery};
use style::values::computed::Context;
use style::rule_tree::{CascadeLevel, CascadeOrigin, RuleCascadeFlags, RuleTree, StrongRuleNode};
use style::stylesheets::layer_rule::LayerOrder;
use style::selector_map::PrecomputedHashSet;
use style::selector_parser::SnapshotMap;
use style::servo::attr::{AttrIdentifier, AttrValue as SnapshotValue};
use style::stylesheets::keyframes_rule::KeyframesStepValue;
use style::values::specified::animation::{AnimationComposition, AnimationDirection, AnimationFillMode, AnimationPlayState, Scroller as ScrollerKeyword};
use style::values::specified::color::ColorSchemeFlags;
use style::values::specified::source_size_list::SourceSizeList;
use style::values::specified::TransitionBehavior;
use style::stylesheets::OriginSet;
use cssparser::{Parser, ParserInput};
use style_traits::ParsingMode;
use style::queries::values::PrefersColorScheme;
use style::properties_and_values::registry::PropertyRegistration;
use style::properties_and_values::rule::Descriptors as Registration;
use style::selector_parser::{AttrValue, Lang, NonTSPseudoClass, PseudoElement, RestyleDamage, SelectorImpl};
use style::servo_arc::{Arc, ArcBorrow};
use style::shared_lock::{Locked, SharedRwLock, SharedRwLockReadGuard, StylesheetGuards};
use style::stylesheets::scope_rule::ImplicitScopeRoot;
use style::stylesheets::{AllowImportRules, CssRuleType, DocumentStyleSheet, Origin, UrlExtraData};
use style::animation::DocumentAnimationSet;
use stylo_malloc_size_of::{MallocSizeOf, MallocSizeOfOps};
use style::author_styles::AuthorStyles;
use style::stylist::{RuleInclusion, Stylist};
use style::traversal::{recalc_style_at, DomTraversal, PerLevelTraversalData};
use style::traversal_flags::TraversalFlags;
use style::values::{AtomIdent, AtomString, GenericAtomIdent};
use style::{Atom, LocalName};
use stylo_dom::ElementState;
use web_atoms::{local_name, ns, LocalNameStaticSet, Namespace, NamespaceStaticSet};

use crate::animations as waapi;
use crate::css_animations::{CssAnimationStyle, StyledTimeline};
use crate::css_transitions::TransitionChange;
use crate::dom::{NodeId, NodeKind, RealmArena, CHECKMARK, DETAILS_CONTENT, PICKER, PICKER_ICON, STATE_LEAVING_TOP_LAYER};
use crate::scroll_stirs::Restyled;
use crate::scroll_timelines::{AttachmentRange, Follows, Scroller};
use crate::walk::PSEUDOS;


// A realm's style lock: every block the engine parses — a sheet, a `style` attribute, a hint — is wrapped in it and
// read under it, so there is ONE for the realm's life (the arena holds it), whatever becomes of the engine. The
// user-agent sheets parsed under it go with it: ONE pair for every engine of the arena's documents, whose user-agent
// cascade data stylo then builds once and shares (its `UA_CASCADE_DATA_CACHE` knows a sheet by its identity) — not a
// parse and a build per frame's document.
pub(crate) struct StyleLock(pub(crate) SharedRwLock, std::cell::OnceCell<UaSheets>);

// …those: the user-agent sheet, and what it adds in an HTML document and in quirks mode.
#[derive(Clone)]
struct UaSheets {
    sheet: DocumentStyleSheet,
    html: DocumentStyleSheet,
    quirks: DocumentStyleSheet,
}

// A part of the user-agent sheet for some documents alone, and whether the stylist has it.
struct ModeSheet {
    sheet: DocumentStyleSheet,
    on: bool,
}

impl ModeSheet {
    fn new(sheet: DocumentStyleSheet) -> Self {
        ModeSheet { sheet, on: false }
    }
    // The sheet put in or taken out of `stylist`; whether that changed anything.
    fn set(&mut self, on: bool, stylist: &mut Stylist, guard: &style::shared_lock::SharedRwLockReadGuard<'_>) -> bool {
        if on == self.on {
            return false;
        }
        if on {
            stylist.append_stylesheet(self.sheet.clone(), guard);
        } else {
            stylist.remove_stylesheet(self.sheet.clone(), guard);
        }
        self.on = on;
        true
    }
}

impl Default for StyleLock {
    fn default() -> Self {
        StyleLock(SharedRwLock::new(), std::cell::OnceCell::new())
    }
}

impl StyleLock {
    // The one of every SVG image's document (svg_image.rs), which come by the hundred: the user-agent sheet parsed once a
    // thread for all of them.
    pub(crate) fn of_images() -> StyleLock {
        thread_local! {
            static LOCK: StyleLock = StyleLock::default();
        }
        LOCK.with(|lock| StyleLock(lock.0.clone(), std::cell::OnceCell::from(lock.ua_sheets())))
    }
    fn ua_sheets(&self) -> UaSheets {
        self.1
            .get_or_init(|| {
                let parse = |css: &str| {
                    let media = Arc::new(self.0.wrap(MediaList::empty()));
                    let url = crate::cssom_decl::url_data("about:blank");
                    let sheet = crate::sheets::parse_sheet(
                        &self.0, css, url, Origin::UserAgent, media, AllowImportRules::No, None, QuirksMode::NoQuirks,
                    );
                    DocumentStyleSheet(Arc::new(sheet))
                };
                UaSheets { sheet: parse(UA_SHEET), html: parse(UA_HTML_SHEET), quirks: parse(UA_QUIRKS_SHEET) }
            })
            .clone()
    }
}

// What stylo keeps on a node, beside it: an element's id as an atom, its class names and its attributes' names as atoms
// and its `style` attribute and presentational hints as parsed (each on first read after they changed), the computed
// style of the last traversal, and the traversal's flags — a shadow root's and a document's slot hold only the flags
// matching leaves on a parent.
pub(crate) struct StyleSlot {
    id: Option<Atom>,
    // (…the atoms a rule lookup, the bloom filter and the sharing cache ask for each time they meet the element, as
    // Gecko keeps them on its attributes: interning a name is a lookup in the process-wide atom table) — these two and the
    // two below each in an UnsafeCell: the verify pass empties them through a shared reference, between traversals.
    classes: UnsafeCell<OnceCell<Box<[Atom]>>>,
    attr_names: UnsafeCell<OnceCell<Box<[LocalName]>>>,
    style_attr: UnsafeCell<OnceCell<Option<Arc<Locked<PropertyDeclarationBlock>>>>>,
    // The presentational hints its own attributes give it, parsed on first read after any of them changes.
    hints: UnsafeCell<OnceCell<Option<Arc<Locked<PropertyDeclarationBlock>>>>>,
    data: UnsafeCell<Option<ElementDataWrapper>>,
    dirty_descendants: Cell<bool>,
    // The same for an animation-only restyle (`StyleEngine::advance_to`).
    animation_dirty_descendants: Cell<bool>,
    handled_snapshot: Cell<bool>,
    selector_flags: Cell<ElementSelectorFlags>,
    // Its state bits (`element_state`) and the arena `mutations` they were derived at…
    state: Cell<(u64, ElementState)>,
    // …and the bits its computed style was matched with, which a restyle compares the current ones against.
    styled_state: Cell<ElementState>,
    // Whether the engine holds a snapshot of it from before a change (`StyleEngine::snapshots`).
    has_snapshot: Cell<bool>,
    // …and, for an element an `:empty` was matched against, whether it WAS empty then — what a child-list change is
    // held against, so only a change that flips it restyles what read it (`children_changed`).
    styled_empty: Cell<Option<bool>>,
    // …and whether it was a FILTERED option then (`hints::filtered_option_hints`): a state stylo's `ElementState` does
    // not hold, so no state snapshot sees it move.
    styled_filtered: Cell<bool>,
    // …and the margins quirks mode took from it (`hints::quirky_margins`), which a child list changed beside it or in it moves.
    styled_margins: Cell<[bool; 2]>,
    // Whether an `attr()` of its style, or of a pseudo-element's of it, was asked for one of the `NAMED`
    // attributes, whose write restyles it then.
    reads_named: Cell<bool>,
}

// The attributes whose write restyles of the element what the rules that name it do, or a `style` its own block.
const NAMED: [&str; 3] = ["class", "id", "style"];

impl StyleSlot {
    // `node`'s slot, as its attributes stand.
    pub(crate) fn of(node: &crate::dom::NodeData) -> StyleSlot {
        StyleSlot {
            id: node.plain_attr("id").filter(|v| !v.is_empty()).map(Atom::from),
            classes: UnsafeCell::new(OnceCell::new()),
            attr_names: UnsafeCell::new(OnceCell::new()),
            style_attr: UnsafeCell::new(OnceCell::new()),
            hints: UnsafeCell::new(OnceCell::new()),
            data: UnsafeCell::new(None),
            dirty_descendants: Cell::new(false),
            animation_dirty_descendants: Cell::new(false),
            handled_snapshot: Cell::new(false),
            selector_flags: Cell::new(ElementSelectorFlags::empty()),
            state: Cell::new((u64::MAX, ElementState::empty())),
            styled_state: Cell::new(ElementState::empty()),
            styled_empty: Cell::new(None),
            styled_filtered: Cell::new(false),
            styled_margins: Cell::new([false; 2]),
            reads_named: Cell::new(false),
            has_snapshot: Cell::new(false),
        }
    }
}

impl StyleSlot {
    // Forget the style the node was given (the engine that gave it is gone).
    pub(crate) fn forget_style(&self) {
        // SAFETY: called between traversals, with no borrow of the data outstanding.
        unsafe { *self.data.get() = None };
        self.dirty_descendants.set(false);
        self.animation_dirty_descendants.set(false);
        self.has_snapshot.set(false);
        self.handled_snapshot.set(false);
        self.reads_named.set(false);
        self.clear_caches();
    }

    // Forget what was parsed and derived of the node, so the next read makes it again (the verify mode's full pass).
    fn clear_caches(&self) {
        // SAFETY: called between traversals — nothing holds a borrow of any cell's contents.
        unsafe {
            *self.classes.get() = OnceCell::new();
            *self.attr_names.get() = OnceCell::new();
            *self.style_attr.get() = OnceCell::new();
            *self.hints.get() = OnceCell::new();
        }
        self.state.set((u64::MAX, ElementState::empty()));
    }

    // The attribute `name` changed (None: any of them may have); `id` is the element's id now when that could have.
    pub(crate) fn attr_changed(&mut self, name: Option<&str>, id: Option<Atom>) {
        if name.is_none_or(|n| n == "id") {
            self.id = id.filter(|v| !v.is_empty());
        }
        if name.is_none_or(|n| n == "class") {
            *self.classes.get_mut() = OnceCell::new();
        }
        // (…a written value names no attribute anew, but a write is told with no word of whether it added one)
        *self.attr_names.get_mut() = OnceCell::new();
        if name.is_none_or(|n| n == "style") {
            *self.style_attr.get_mut() = OnceCell::new();
        }
        if name.is_none_or(|n| n != "style" && n != "class") {
            *self.hints.get_mut() = OnceCell::new();
        }
    }

    // `node`'s class names (`node` the element this slot is of), as atoms.
    fn classes<'a>(&'a self, node: &'a crate::dom::NodeData) -> &'a [Atom] {
        if let Some(shown) = node.shown().and_then(|shown| shown.classes.as_ref()) {
            return shown;
        }
        // SAFETY: no traversal writes the cell while a read of it is held — it is emptied only between traversals.
        unsafe { &*self.classes.get() }.get_or_init(|| node.plain_attr("class").unwrap_or("").split_ascii_whitespace().map(Atom::from).collect())
    }
    // …and its attributes' local names — not the keys they are stored under, which carry a prefix (`xlink:href`) or a
    // suffix that keeps two of one name apart: an attribute selector is filed in the rule hash and the bloom filter by
    // its local name, whatever its namespace, as Gecko gives it.
    fn attr_names(&self, node: &crate::dom::NodeData) -> &[LocalName] {
        // SAFETY: as `classes`.
        unsafe { &*self.attr_names.get() }.get_or_init(|| node.attributes.iter().map(|(key, _)| LocalName::from(node.attribute_name(key).1)).collect())
    }
}

// A realm document's stylo engine: the lock its rules are read under, the stylist holding the user-agent sheet and
// the page's, the document's base URL and mode (what a `style` attribute is parsed with), and the imports its sheets
// are still waiting for.
pub(crate) struct StyleEngine {
    // (…the faces of the realm it styles, which its font metrics read)
    faces: crate::walk::SharedFaces,
    pub(crate) lock: SharedRwLock,
    pub(crate) stylist: Stylist,
    pub(crate) url: UrlExtraData,
    quirks: QuirksMode,
    // An HTML document (else an XML one, where no type selector or attribute name folds ASCII case).
    html_document: bool,
    screen: Screen,
    // The page's supported colour schemes its device is made with (`follow_color_schemes`).
    schemes: ColorSchemeFlags,
    pub(crate) doc: Option<NodeId>,
    // The properties the animations on each element set as of the last look (`reconcile_animated`) — an element whose
    // animations set none has no entry — and how many entries there were when the freed ones were last let go of.
    animated: rustc_hash::FxHashMap<NodeId, Vec<String>>,
    animated_pruned: usize,
    // The page's sheets as last set (the realm's `SheetStore` holds them; a set that keeps one keeps its parse).
    author: Vec<AuthorSheet>,
    // The identity of each `@font-face` rule they hold, which `document.fonts` connects a face by (`font_faces`).
    face_ids: FaceIds,
    // The image URLs of the located ones and of those the sheets import, by identity (`image_referrer`), worked out when
    // first asked after they change.
    image_referrers: Option<rustc_hash::FxHashMap<usize, (style::servo_arc::Arc<url::Url>, String)>>,
    // The arena's `mutations` when it was last styled; None while it has to be styled again whatever they are.
    styled: Option<u64>,
    // Each element changed since then, as it was before the first change: its attributes (and its state, which a
    // restyle fills in when it finds that moved) — what stylo's invalidation holds against it now to tell which
    // elements' selectors may have started or stopped matching.
    snapshots: SnapshotMap,
    // Everything is styled again next time: the sheets changed, or a change reached a `:has()`…
    restyle_all: bool,
    // …and the rules did, so what an element's animations are made of may have: its `@keyframes` are looked up again.
    rules_changed: bool,
    // The initial values of the registered custom properties are to be computed again: a script registered one, or the
    // device they are computed for (the viewport's units, the colour scheme) is another.
    initial_values_stale: bool,
    // Each shadow root's own sheets (its `<style>` elements and adopted sheets), and whether they changed since
    // their cascade data was built.
    shadow_styles: rustc_hash::FxHashMap<NodeId, ShadowStyles>,
    // The counter styles those sheets and the document's define, as of the last flush.
    counter_styles: crate::counter_styles::CounterStyles,
    // Whether any sheet (a shadow root's included) has a `:has()`, as of the last flush — and whether one is a
    // `:host(:has(…))` or a `:host:has(…)`, or one's argument has an `:empty`, an edge or an `:nth-*()`
    // (`ts_state_to_selector`): what the relative selector invalidation does not take up, so a change it would have to
    // see restyles the whole document — under such a host (`under_host_has`) for the first, anywhere for the last.
    has_relative: bool,
    relative_host: bool,
    relative_structure: bool,
    // …and whether they have one, and a rule for an element-backed pseudo-element: an anchor such a rule's `:has()` is asked
    // of from the box may have been asked first as a candidate for sharing its style, with no search path written
    // (stylo's `StyleSharingCandidate`), so every element is taken for one on a path.
    relative_backed: bool,
    // The arena's `state_epoch` when the element states were last compared — and its pointer marks' run (`PointerMarks`)
    // as it was then: where it began, and how many of its elements were looked at.
    scanned_epoch: u64,
    scanned_marks: (u64, usize),
    // …and whether they are left as they were compared for now: an editing command's questions, between its own changes,
    // which move none a style it asks of reads (editing_draft.rs `ask`) — the flush after it looks.
    pub(crate) states_held: bool,
    // What the user-agent sheet adds in an HTML document and in quirks mode (`StyleLock::ua_sheets`).
    html_sheet: ModeSheet,
    quirks_sheet: ModeSheet,
    // Every presentational-hint block made, by its text: elements with equal hints share one block (the style-sharing
    // cache compares blocks by identity).
    hint_blocks: RefCell<std::collections::HashMap<HintKey, Arc<Locked<PropertyDeclarationBlock>>>>,
    // CSIM_STYLE_VERIFY: every restyle that styled only what the changes reached is held against styling everything,
    // and each element whose values differ is reported here (`take_verify_failures`).
    verify: bool,
    // …and what was restyled alone since the last flush (`restyle_to`), with the writes there had been and its values.
    verify_failures: Vec<String>,
    restyled_to: Vec<(NodeId, u64, Vec<String>)>,
    // The animation clock as of the last flush (ms); and stylo's own model of animations, which runs none here — the
    // engine runs every one itself, as Gecko does — but which a traversal's context holds all the same.
    clock: f64,
    animations: DocumentAnimationSet,
    // The Web Animations model: every animation on the page — a script's, and the CSS animations and transitions style
    // makes — and what the traversal left it to do, as Gecko's does (`update_animations`).
    pub(crate) web_animations: waapi::Animations,
    animation_tasks: RefCell<Vec<AnimationTask>>,
    // The elements a traversal on the way to one element alone held a child to be styled back from (`restyle_to`).
    held_back: RefCell<Vec<NodeId>>,
    // What it answered the document's container queries (container_queries.rs).
    pub(crate) containers: crate::container_queries::Containers,
    // The pseudo-elements whose style has animated values in it, as it was last made (`pseudo_animation_declarations`).
    animated_pseudos: RefCell<rustc_hash::FxHashSet<waapi::Target>>,
    // The `d` each element had whose style was of it, since written, as the document was last styled: what a transition goes from.
    paths_before: rustc_hash::FxHashMap<NodeId, String>,
    // The rule of each element that SVG's animation elements style (smil_style.rs).
    pub(crate) smil_rules: rustc_hash::FxHashMap<NodeId, crate::smil_style::Rule>,
    // The lazy pseudo-elements a rule of the page's names, of those its style can animate (`STYLE_ANIMATED`), as of the last
    // flush; the elements the traversal came to while any could be animated, with the style each had before it; and the
    // style of each that can be (`style_lazy_pseudos`).
    lazy_ruled: Vec<PseudoElement>,
    lazy_visited: RefCell<Vec<(NodeId, Option<Arc<ComputedValues>>)>>,
    lazy_styles: LazyStyles,
    // Whether a rule of the page's names `::first-line`, or did when some element was last styled — and the style of
    // each element's, as the traversal last left it (`style_first_line`).
    first_line_ruled: bool,
    first_lines: rustc_hash::FxHashMap<NodeId, Arc<ComputedValues>>,
    // …and `::first-letter`'s.
    first_letter_ruled: bool,
    first_letters: rustc_hash::FxHashMap<NodeId, Arc<ComputedValues>>,
    // Whether the language of some element may have moved since the last traversal: what case its `text-transform` puts its text
    // in with it (casing.rs), and its first letter.
    lang_written: bool,
    // The elements whose lazy pseudo-elements a layout walk laid out (`RealmArena::walked_lazily`) that the traversal has
    // restyled since (`stamp_walked_lazily`).
    walked_restyled: RefCell<Vec<NodeId>>,
    // …and the list items it has where a rule styles a `::marker`, whose images are owed a fetch (`note_marker_images`).
    markers_restyled: RefCell<Vec<NodeId>>,
    // The selects and options it has styled since that a customizable select's `::picker-icon` and `::checkmark` are of, or
    // were (`style_select_parts`).
    with_parts: RefCell<Vec<NodeId>>,
    // …and how many such elements there were when those no longer rendered were last let go of.
    walked_pruned: Cell<usize>,
    // The elements animated values displayed, which were `display: none`: their pseudo-elements' styles before that are no
    // before-change styles, there having been none to see. (The style engine sees to those its own traversal displays.)
    redisplayed: RefCell<rustc_hash::FxHashSet<NodeId>>,
    // Whether the document was in a frame that is not rendered as its animations were last updated (viewport.rs
    // `unrendered`): none of its elements is rendered in one, whatever its style, and each is again as the frame is.
    in_unrendered_frame: bool,
    // Whether a traversal of animated values alone left styles to `ensure_styled`: those below an element the values
    // displayed, or the ones of the container style queries they may have moved.
    values_unsettled: Cell<bool>,
    // Whether a traversal left the root another font or line height since the keyframes in `rem` and `rlh` were last
    // computed (`compute_effects`).
    root_font_moved: Cell<bool>,
    // A change hook panicked (a bug): what the engine holds may be half-updated, so the next style op throws it and
    // everything it styled away (`poisoned`).
    poisoned: bool,
}

// A sheet of the page's, as `set_sheets` keeps it (and `set_shadow_sheets` a shadow root's): its parse, the parse's
// `version` (sheets.rs `StoredSheet`: two sheets of one text share a parse, and a sheet whose text is set again is
// another parse), and whether it has a location — a fetched one's, which its images are referred by.
struct AuthorSheet {
    sheet: DocumentStyleSheet,
    version: u32,
    located: bool,
    // (…and whether nothing writes to its rules in place: sheets.rs `StoredSheet::fixed`)
    fixed: bool,
}

// An `@font-face` rule of the page's, as `font_faces` lists it: its identity, the face font matching reads of it
// (`font_faces::record`, none where it names no family), and each descriptor it declares, by its name — `src` among
// them — serialized.
pub(crate) struct SheetFace {
    pub(crate) id: u32,
    pub(crate) record: Option<crate::font_faces::FaceRecord>,
    pub(crate) declared: Vec<(&'static str, String)>,
}

// A CSIM_* switch read as a boolean, as the driver reads every one (env.rb `env_flag?`): on for `1`, `true`, `on` or
// `yes`, case and surrounding space ignored, off for anything else or unset.
pub(crate) fn env_flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes"))
}

// What `StyleEngine::font_rules` gathers: the document's `@font-face`s and its `@font-palette-values`.
pub(crate) struct FontRules {
    pub(crate) faces: Vec<SheetFace>,
    pub(crate) palettes: Vec<crate::walk::PaletteRule>,
}

// The `@font-face` and `@font-palette-values` rules `rules` yields, in order, each with the style resource base URL of the
// sheet it is in (CSS Values 4): `base`, that of the sheet they are the rules of — an `@import`ed sheet's rules its own
// location's.
fn sheet_font_rules<'a>(
    mut rules: style::stylesheets::EffectiveRulesIterator<'a, '_, &'a style::stylesheets::CustomMediaMap>,
    at: Option<&'a str>,
    device: &'a Device,
    guard: &'a style::shared_lock::SharedRwLockReadGuard<'_>,
    out: &mut Vec<(&'a style::stylesheets::CssRule, Option<&'a str>)>,
) {
    use style::stylesheets::{CssRule, StylesheetInDocument};
    while let Some(rule) = rules.next() {
        match rule {
            CssRule::FontFace(_) | CssRule::FontPaletteValues(_) => out.push((rule, at)),
            CssRule::Import(import) => {
                let Some(sheet) = import.read_with(guard).stylesheet.as_sheet() else { continue };
                rules.skip_children();
                let contents = sheet.contents(guard);
                sheet_font_rules(contents.effective_rules(device, &*NO_CUSTOM_MEDIA, guard), Some(contents.url_data.as_str()), device, guard, out);
            }
            _ => {}
        }
    }
}

// A `@font-palette-values` rule as text is painted by it.
fn palette_rule(rule: &style::stylesheets::FontPaletteValuesRule, device: &Device) -> crate::walk::PaletteRule {
    use crate::colour_glyph::{Base, Palette};
    use style::color::ColorSpace;
    use style::stylesheets::font_palette_values_rule::{FontPaletteBase, FontPaletteOverrideColor};
    use style::values::computed::{Context, ToComputedValue};
    use style::values::specified::{Color, NonNegativeInteger};
    use style_traits::ToCss;
    // (…an index past any a font can have none it has)
    let place = |index: &NonNegativeInteger| {
        let index = Context::for_media_query_evaluation(device, device.quirks_mode(), |context| index.to_computed_value(context));
        u16::try_from(index.0).ok()
    };
    let base = match &rule.base_palette {
        None => Base::At(0),
        Some(FontPaletteBase::Light) => Base::Light,
        Some(FontPaletteBase::Dark) => Base::Dark,
        Some(FontPaletteBase::Index(index)) => Base::At(place(index).unwrap_or(u16::MAX)),
    };
    // (…read from its text, which is all the rule shows of it)
    let url = crate::cssom_decl::url_data("about:blank");
    let context = crate::cssom_decl::rule_context(&url, CssRuleType::FontPaletteValues, false);
    let color = |color: &FontPaletteOverrideColor| {
        let text = color.to_css_string();
        let mut input = ParserInput::new(&text);
        let mut input = Parser::new(&mut input);
        let index = NonNegativeInteger::parse(&context, &mut input).ok()?;
        let color = Color::parse_and_compute(&context, &mut input, None).ok()?;
        let color = color.as_absolute()?.to_color_space(ColorSpace::Srgb);
        let [r, g, b] = color.raw_components()[..3] else { return None };
        Some((place(&index)?, [r, g, b, color.alpha].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)))
    };
    crate::walk::PaletteRule {
        name: rule.name.to_css_string(),
        families: rule.family_names.iter().map(|family| family.name.to_lowercase()).collect(),
        palette: Palette { base, overrides: rule.override_colors.iter().filter_map(color).collect() },
    }
}

// The image URLs the declarations of `rules` resolve — a style rule's, a nested one's, a keyframe's; a
// `background-image`'s, a `cursor`'s, a `list-style-image`'s, a `content`'s, a `cross-fade()`'s inputs and an
// `image-set()`'s candidates among them — each by its identity, with the location of the sheet it is in: `at`, that of
// the sheet they are the rules of — an `@import`ed sheet's its own; none of a sheet of none (a `<style>`'s), whose
// `@import`s alone are walked.
fn sheet_image_urls(
    mut rules: style::stylesheets::EffectiveRulesIterator<'_, '_, &style::stylesheets::CustomMediaMap>,
    location: Option<&str>,
    device: &Device,
    guard: &style::shared_lock::SharedRwLockReadGuard<'_>,
    out: &mut rustc_hash::FxHashMap<usize, (style::servo_arc::Arc<url::Url>, String)>,
) {
    use style::stylesheets::{CssRule, StylesheetInDocument};
    use style::values::generics::counters::{GenericContent, GenericContentItem};
    use style::values::generics::image::{CrossFadeImage, GenericImage};
    fn image(img: &style::values::specified::Image, at: &str, out: &mut rustc_hash::FxHashMap<usize, (style::servo_arc::Arc<url::Url>, String)>) {
        match img {
            GenericImage::Url(u) => {
                if let Some(url) = u.url() {
                    out.insert(&**url as *const url::Url as usize, (url.clone(), at.to_owned()));
                }
            }
            GenericImage::CrossFade(fade) => {
                for e in fade.elements.iter() {
                    if let CrossFadeImage::Image(i) = &e.image {
                        image(i, at, out);
                    }
                }
            }
            GenericImage::ImageSet(set) => {
                for item in set.items.iter() {
                    image(&item.image, at, out);
                }
            }
            _ => {}
        }
    }
    let block = |block: &style::properties::PropertyDeclarationBlock, at: &str, out: &mut rustc_hash::FxHashMap<usize, (style::servo_arc::Arc<url::Url>, String)>| {
        for decl in block.declarations() {
            match decl {
                PropertyDeclaration::BackgroundImage(v) => v.0.iter().for_each(|i| image(i, at, out)),
                PropertyDeclaration::Cursor(c) => c.images.iter().for_each(|c| image(&c.image, at, out)),
                PropertyDeclaration::ListStyleImage(i) => image(i, at, out),
                PropertyDeclaration::Content(GenericContent::Items(items)) => {
                    for item in items.items.iter() {
                        if let GenericContentItem::Image(i) = item {
                            image(i, at, out);
                        }
                    }
                }
                _ => {}
            }
        }
    };
    while let Some(rule) = rules.next() {
        // (…a sheet of no location's own declarations none: its document's — its `@import`s' theirs)
        let Some(at) = location else {
            if let CssRule::Import(import) = rule {
                let Some(sheet) = import.read_with(guard).stylesheet.as_sheet() else { continue };
                let contents = sheet.contents(guard);
                sheet_image_urls(contents.effective_rules(device, &*NO_CUSTOM_MEDIA, guard), Some(contents.url_data.as_str()), device, guard, out);
            }
            rules.skip_children();
            continue;
        };
        match rule {
            CssRule::Style(rule) => block(rule.read_with(guard).block.read_with(guard), at, out),
            CssRule::NestedDeclarations(rule) => block(rule.read_with(guard).block.read_with(guard), at, out),
            CssRule::Keyframes(rule) => {
                for keyframe in rule.read_with(guard).keyframes.iter() {
                    block(keyframe.read_with(guard).block.read_with(guard), at, out);
                }
            }
            CssRule::Import(import) => {
                let Some(sheet) = import.read_with(guard).stylesheet.as_sheet() else { continue };
                rules.skip_children();
                let contents = sheet.contents(guard);
                sheet_image_urls(contents.effective_rules(device, &*NO_CUSTOM_MEDIA, guard), Some(contents.url_data.as_str()), device, guard, out);
            }
            _ => {}
        }
    }
}

// The identities the page's `@font-face` rules have (`font_faces`): each rule's by the version of the sheet it is in
// and the rule itself — its address, the rule kept so that no other one takes it — numbered by the realm
// (`SheetStore::last_face`). A rule keeps its identity while its sheet's parse is the one it was — a rule inserted
// before it, a descriptor CSSOM rewrote, its `@media` that stopped and started holding — and a copy CSSOM took of the
// sheet hands each its own (`swap_sheet`); a sheet whose text is set again is another one's rules, new faces even where
// the text is the same (CSS Font Loading §2.2: a rule removed is no longer connected, and one added makes a face of its
// own).
#[derive(Default)]
struct FaceIds {
    by_rule: rustc_hash::FxHashMap<(u32, usize), (Arc<Locked<style::stylesheets::FontFaceRule>>, u32)>,
}

// …a rule's address, which its `FaceIds` entry keeps it at.
fn face_address(rule: &Arc<Locked<style::stylesheets::FontFaceRule>>) -> usize {
    &**rule as *const Locked<style::stylesheets::FontFaceRule> as usize
}

// Every `@font-face` rule of `sheet`, in the order a CSSOM walk finds them — inside every grouping rule and `@import`,
// whether it holds or not.
fn all_face_rules(
    sheet: &DocumentStyleSheet,
    device: &Device,
    guard: &style::shared_lock::SharedRwLockReadGuard,
) -> Vec<Arc<Locked<style::stylesheets::FontFaceRule>>> {
    use style::stylesheets::{AllRules, CssRule, StylesheetInDocument};
    let rules = sheet.contents(guard).iter_rules::<AllRules, _>(device, &*NO_CUSTOM_MEDIA, guard);
    rules.filter_map(|rule| if let CssRule::FontFace(face) = rule { Some(face.clone()) } else { None }).collect()
}

// Whether `sheet` names a cascade layer — in a named `@layer` block or statement, or a named `@import … layer()` — in
// any grouping rule or `@import`, whether it holds or not.
fn names_layers(sheet: &DocumentStyleSheet, device: &Device, guard: &style::shared_lock::SharedRwLockReadGuard) -> bool {
    use style::stylesheets::import_rule::ImportLayer;
    use style::stylesheets::{AllRules, CssRule, StylesheetInDocument};
    let mut rules = sheet.contents(guard).iter_rules::<AllRules, _>(device, &*NO_CUSTOM_MEDIA, guard);
    rules.any(|rule| match rule {
        CssRule::LayerBlock(block) => block.name.is_some(),
        CssRule::LayerStatement(_) => true,
        CssRule::Import(import) => matches!(import.read_with(guard).layer, ImportLayer::Named(_)),
        _ => false,
    })
}

// One shadow root's sheets, as the page last gave them, and the cascade data stylo built of them.
struct ShadowStyles {
    sheets: Vec<AuthorSheet>,
    styles: AuthorStyles<DocumentStyleSheet>,
    dirty: bool,
    // Whether a sheet reads the host's DESCENDANTS — its light ones through `:host(:has(…))`, its shadow tree's through
    // `:host:has(…)` (`host_reads_descendants`) — which the relative-selector invalidation maps do not record: such a
    // `:has()` is collected nowhere, so a class written under the host restyled nothing in its tree.
    host_has: bool,
}

impl Default for ShadowStyles {
    fn default() -> Self {
        ShadowStyles { sheets: Vec::new(), styles: AuthorStyles::new(), dirty: false, host_has: false }
    }
}

// The `@custom-media` a shadow root's sheets can see: none, as no browser ships them (`enable_properties`).
static NO_CUSTOM_MEDIA: std::sync::LazyLock<style::stylesheets::CustomMediaMap> = std::sync::LazyLock::new(Default::default);

// Every property stylo can parse, whichever of Servo's layout switches it waits behind — this engine's layout is
// its own, so a switch Servo keeps off for its own layout's sake says nothing about ours — and every feature the
// browsers ship that stylo keeps behind a switch of its own. (What stays off is what no browser ships yet: `alpha()`,
// `progress()`, custom media, elliptical corners.)
pub(crate) fn enable_properties() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        use stylo_static_prefs::set_pref;
        set_pref!("layout.unimplemented", true);
        set_pref!("layout.grid.enabled", true);
        set_pref!("layout.columns.enabled", true);
        set_pref!("layout.variable_fonts.enabled", true);
        set_pref!("layout.container-queries.enabled", true);
        set_pref!("layout.writing-mode.enabled", true);
        set_pref!("layout.css.has-selector.enabled", true);
        set_pref!("layout.css.nth-child-of.enabled", true);
        set_pref!("layout.css.at-scope.enabled", true);
        set_pref!("layout.css.starting-style-at-rules.enabled", true);
        set_pref!("layout.css.style-queries.enabled", true);
        set_pref!("layout.css.scroll-state.enabled", true);
        set_pref!("layout.css.anchor-positioning.enabled", true);
        set_pref!("layout.css.attr.enabled", true);
        set_pref!("layout.css.tree-counting-functions.enabled", true);
        set_pref!("layout.css.progress-function.enabled", true);
        set_pref!("layout.css.scroll-driven-animations.enabled", true);
        set_pref!("layout.css.content.alt-text.enabled", true);
        set_pref!("layout.css.font-palette.enabled", true);
        set_pref!("layout.css.font-tech.enabled", true);
        set_pref!("layout.css.margin-rules.enabled", true);
        set_pref!("layout.css.motion-path-url.enabled", true);
        set_pref!("layout.css.basic-shape-shape.enabled", true);
        set_pref!("layout.css.light-dark.images.enabled", true);
        set_pref!("layout.css.background-clip.border-area.enabled", true);
        // (…`fit-content(<length>)` as a size: Chrome and Firefox have it a track's alone)
        set_pref!("layout.css.fit-content-function.enabled", false);
        set_pref!("layout.css.appearance-base.enabled", true);
        set_pref!("dom.select.customizable_select.enabled", true);
        set_pref!("dom.viewTransitions.cross-document.enabled", true);
    });
}

// What the page is shown on: its viewport, in CSS px, how many of the display's pixels one is (viewport.rs `pixel_ratio`), and whether its pointer is a touchscreen — a session emulating a
// phone, as Playwright's `hasTouch` does (`(pointer: coarse)`, nothing hovers) — or a mouse (fine, and it hovers).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Screen {
    pub(crate) viewport: (f32, f32),
    pub(crate) ratio: f32,
    pub(crate) touch: bool,
}

// …and a page of the supported colour schemes `schemes` (color_scheme.rs), which its `color-scheme: normal` is.
fn device(faces: crate::walk::SharedFaces, quirks: QuirksMode, screen: Screen, schemes: ColorSchemeFlags) -> Device {
    use style::servo::media_features::PointerCapabilities;
    let (width, height) = screen.viewport;
    let pointer = if screen.touch { PointerCapabilities::COARSE } else { PointerCapabilities::FINE | PointerCapabilities::HOVER };
    let mut device = Device::new(
        MediaType::screen(),
        quirks,
        euclid::Size2D::new(width, height),
        euclid::Size2D::new(width, height),
        euclid::Scale::new(screen.ratio),
        Box::new(crate::style_fonts::Metrics { faces }),
        ComputedValues::initial_values_with_font_override(style::properties::style_structs::Font::initial_values()),
        PrefersColorScheme::Light,
        pointer,
        pointer,
    );
    device.set_page_color_schemes(schemes);
    device
}

// `text` as a <filter-value-list>, or `none` — no CSS-wide keyword and no `var()` —, computed, its `em`s of a font of `px`: None
// where it is neither.
pub(crate) fn parse_filter(engine: Option<&StyleEngine>, arena: &RealmArena, text: &str, px: f64) -> Option<Vec<style::values::computed::effects::Filter>> {
    let blank = crate::cssom_decl::url_data("about:blank");
    let parsing = crate::cssom_decl::rule_context(engine.map_or(&blank, |engine| &engine.url), CssRuleType::Style, false);
    let mut input = ParserInput::new(text);
    let parsed = Parser::new(&mut input).parse_entirely(|input| style::properties::longhands::filter::parse(&parsing, input)).ok()?;
    let made;
    let device = match engine {
        Some(engine) => engine.stylist.device(),
        None => {
            made = blank_device(arena);
            &made
        }
    };
    let mut builder = StyleBuilder::for_inheritance(device, None, None, None);
    let size = style::values::generics::NonNegative(style::values::computed::Length::new(px as f32));
    builder.mutate_font().font_size = style::values::computed::FontSize { computed_size: size, used_size: size, ..builder.get_font().font_size };
    let mut conditions = RuleCacheConditions::default();
    let mut counting = TreeCountingCaches::default();
    let context = Context::new(builder, QuirksMode::NoQuirks, &mut conditions, ContainerSizeQuery::none(), RuleCascadeFlags::empty(), &DummyElementContext, &mut counting);
    Some(style::values::computed::ToComputedValue::to_computed_value(&parsed, &context).0.into_vec())
}

// The device of a realm with no style engine.
fn blank_device(arena: &RealmArena) -> Device {
    device(arena.faces.clone(), QuirksMode::NoQuirks, Screen { viewport: (1024.0, 768.0), ratio: 1.0, touch: false }, ColorSchemeFlags::empty())
}

// `text` as a CSS `<color>`, resolved: `currentcolor` — the one it names, or one a `color-mix()` or a relative colour
// names — as `current` is (black where that is none), a system colour as the document's device has it. None where it
// is no colour.
pub(crate) fn parse_color(engine: Option<&StyleEngine>, arena: &RealmArena, text: &str, current: &str) -> Option<style::color::AbsoluteColor> {
    use style::color::AbsoluteColor;
    use style::values::specified::Color as SpecifiedColor;
    let url = crate::cssom_decl::url_data("about:blank");
    let context = crate::cssom_decl::rule_context(&url, CssRuleType::Style, false);
    let made;
    let device = match engine {
        Some(engine) => engine.stylist.device(),
        None => {
            made = blank_device(arena);
            &made
        }
    };
    let compute = |text: &str| {
        let mut input = ParserInput::new(text);
        SpecifiedColor::parse_and_compute(&context, &mut Parser::new(&mut input), Some(device)).ok()
    };
    if let Some(system) = system_color(text) {
        return Some(system);
    }
    let black = AbsoluteColor::BLACK;
    let current = compute(current).map_or(black, |c| c.resolve_to_absolute(&black));
    Some(compute(text)?.resolve_to_absolute(&current))
}
// A CSS system colour named alone, as Chrome's light theme has it — the values a canvas and an `<input type=color>`
// read. (BACKLOG: the engine's own device answers Servo's table, `ButtonFace` #dcdcdc where Chrome says #efefef, which
// is what the cascade computes; the fork's `Device::system_color` should give these, and this table go.)
fn system_color(text: &str) -> Option<style::color::AbsoluteColor> {
    let hex = match text.trim().to_ascii_lowercase().as_str() {
        "canvas" | "field" | "appworkspace" | "threedhighlight" | "window" => 0xffffff,
        "canvastext" | "buttontext" | "fieldtext" | "highlighttext" | "selecteditemtext" | "marktext" | "captiontext" | "inactivecaptiontext"
        | "infotext" | "menutext" | "windowtext" => 0x000000,
        "linktext" => 0x0000ee,
        "visitedtext" => 0x551a8b,
        "activetext" => 0xff0000,
        "buttonface" | "threedface" => 0xefefef,
        "buttonborder" => 0x767676,
        "highlight" | "selecteditem" => 0xb3d7ff,
        "mark" => 0xffff00,
        "graytext" => 0x808080,
        "accentcolor" => 0x0078d4,
        "accentcolortext" => 0xffffff,
        "activeborder" => 0xb4b4b4,
        "activecaption" => 0xcccccc,
        "background" => 0x6363ce,
        "buttonhighlight" => 0xdddddd,
        "buttonshadow" => 0x888888,
        "inactiveborder" | "inactivecaption" => 0xf4f7fc,
        "infobackground" => 0xfbfcc5,
        "menu" | "scrollbar" => 0xf0f0f0,
        "threeddarkshadow" => 0x696969,
        "threedlightshadow" => 0xe3e3e3,
        "threedshadow" => 0xa0a0a0,
        "windowframe" => 0x646464,
        _ => return None,
    };
    Some(style::color::AbsoluteColor::srgb_legacy((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 1.0))
}

// Whether the media query list `media` matches on `screen`.
pub(crate) fn media_matches(engine: Option<&StyleEngine>, arena: &RealmArena, screen: Screen, media: &str) -> bool {
    on_screen(engine, arena, screen, |device, quirks| {
        let list = crate::sheets::media_list(media, &crate::cssom_decl::url_data("about:blank"), quirks);
        list.evaluate(device, quirks, &mut style::stylesheets::CustomMediaEvaluator::none())
    })
}

// The source size a `sizes` attribute gives on `screen`, in CSS px (HTML §4.8.4.3.11 "parse a sizes attribute"): the
// first `<source-size>` whose condition matches, 100vw where none does. An invalid one is passed over, and so is `auto`,
// which is the image's own to answer (`image_source::select`).
pub(crate) fn source_size(engine: Option<&StyleEngine>, arena: &RealmArena, screen: Screen, sizes: &str) -> f64 {
    on_screen(engine, arena, screen, |device, quirks| {
        let url = crate::cssom_decl::url_data("about:blank");
        let context = crate::cssom_decl::rule_context(&url, CssRuleType::Media, false);
        let mut input = ParserInput::new(sizes);
        SourceSizeList::parse(&context, &mut Parser::new(&mut input)).evaluate(device, quirks).to_f64_px()
    })
}

// What `ask` answers of the device of a page shown on `screen`: the document's, where the engine shows it there, else one
// made for it (a sheet list built before the engine was told of a resize).
fn on_screen<R>(engine: Option<&StyleEngine>, arena: &RealmArena, screen: Screen, ask: impl FnOnce(&Device, QuirksMode) -> R) -> R {
    let quirks = engine.map_or(QuirksMode::NoQuirks, |e| e.quirks);
    match engine.filter(|e| e.screen == screen) {
        Some(engine) => ask(engine.device(), quirks),
        None => ask(&device(arena.faces.clone(), quirks, screen, ColorSchemeFlags::empty()), quirks),
    }
}

impl StyleEngine {
    pub(crate) fn device(&self) -> &Device {
        self.stylist.device()
    }
    fn new(arena: &RealmArena, quirks: QuirksMode, html_document: bool, screen: Screen, url: UrlExtraData) -> StyleEngine {
        enable_properties();
        let ua = arena.style_lock.ua_sheets();
        let mut engine = StyleEngine {
            faces: arena.faces.clone(),
            lock: arena.style_lock.0.clone(),
            stylist: Stylist::new(device(arena.faces.clone(), quirks, screen, ColorSchemeFlags::empty()), quirks),
            url,
            quirks,
            html_document: false,
            screen,
            schemes: ColorSchemeFlags::empty(),
            doc: None,
            animated: rustc_hash::FxHashMap::default(),
            animated_pruned: 0,
            author: Vec::new(),
            face_ids: FaceIds::default(),
            image_referrers: None,
            styled: None,
            snapshots: SnapshotMap::new(),
            restyle_all: true,
            rules_changed: true,
            initial_values_stale: false,
            shadow_styles: Default::default(),
            counter_styles: Default::default(),
            has_relative: false,
            relative_host: false,
            relative_structure: false,
            relative_backed: false,
            scanned_epoch: u64::MAX,
            states_held: false,
            scanned_marks: (0, 0),
            html_sheet: ModeSheet::new(ua.html),
            quirks_sheet: ModeSheet::new(ua.quirks),
            hint_blocks: Default::default(),
            verify: env_flag("CSIM_STYLE_VERIFY"),
            verify_failures: Vec::new(),
            restyled_to: Vec::new(),
            poisoned: false,
            clock: 0.0,
            animations: Default::default(),
            web_animations: waapi::Animations::default(),
            animation_tasks: RefCell::new(Vec::new()),
            held_back: RefCell::default(),
            containers: Default::default(),
            animated_pseudos: Default::default(),
            paths_before: Default::default(),
            smil_rules: Default::default(),
            lazy_ruled: Vec::new(),
            first_line_ruled: false,
            first_lines: Default::default(),
            first_letter_ruled: false,
            first_letters: Default::default(),
            lang_written: false,
            lazy_visited: Default::default(),
            lazy_styles: Default::default(),
            walked_restyled: Default::default(),
            markers_restyled: Default::default(),
            with_parts: Default::default(),
            walked_pruned: Default::default(),
            redisplayed: Default::default(),
            in_unrendered_frame: false,
            values_unsettled: Cell::new(false),
            root_font_moved: Cell::new(false),
        };
        engine.stylist.append_stylesheet(ua.sheet, &engine.lock.read());
        for registration in &arena.registered_properties {
            engine.stylist.custom_property_script_registry_mut().register(registration.clone());
        }
        engine.set_html_document(html_document);
        engine.set_quirks(quirks);
        engine
    }

    // The engine of `arena`'s document at `base`, in `quirks` mode, an HTML document or not, shown on `screen`:
    // `current`, told what changed, or a new one. It is never REPLACED — the elements' styles hold its rule tree.
    pub(crate) fn for_document(
        current: Option<StyleEngine>,
        arena: &RealmArena,
        base: &str,
        quirks: bool,
        html_document: bool,
        screen: Screen,
    ) -> StyleEngine {
        let quirks = if quirks { QuirksMode::Quirks } else { QuirksMode::NoQuirks };
        let Some(mut engine) = current else { return StyleEngine::new(arena, quirks, html_document, screen, crate::cssom_decl::url_data(base)) };
        engine.parse_at(base);
        if engine.html_document != html_document {
            engine.set_html_document(html_document);
            engine.styled = None;
            engine.restyle_all = true;
        }
        if engine.quirks != quirks || engine.screen != screen {
            engine.quirks = quirks;
            engine.screen = screen;
            engine.renew_device();
            engine.set_quirks(quirks);
        }
        engine
    }
    // What is parsed from here on parsed at the base URL `base`.
    pub(crate) fn parse_at(&mut self, base: &str) {
        if self.url.0.as_str() != base {
            self.url = crate::cssom_decl::url_data(base);
        }
    }
    pub(crate) fn viewport_size(&self) -> euclid::Size2D<f32, style_traits::CSSPixel> {
        self.stylist.device().viewport_size()
    }
    // The viewport units of the document those of a viewport of `size`, whatever its media queries, answered here for good, go by.
    pub(crate) fn size_viewport_units(&mut self, [width, height]: [f64; 2]) {
        self.stylist.flush(&StylesheetGuards::same(&self.lock.read()));
        self.stylist.device_mut().set_viewport_size(euclid::Size2D::new(width as f32, height as f32));
    }
    // A device made for what the document is shown on now, and the origins whose media queries it answers differently
    // rebuilt (the stylist says which).
    fn renew_device(&mut self) {
        let guard = self.lock.read();
        let device = device(self.faces.clone(), self.quirks, self.screen, self.schemes);
        let changed = self.stylist.set_device(device, &StylesheetGuards::same(&guard));
        drop(guard);
        self.media_moved(changed);
    }
    // …for a page whose supported colour schemes are others now, what every `color-scheme: normal` is with them.
    fn follow_color_schemes(&mut self, arena: &RealmArena, doc: NodeId) {
        if arena.color_scheme_metas.is_empty() && self.schemes.is_empty() {
            return;
        }
        let schemes = arena.color_schemes(doc, &self.url);
        if schemes != self.schemes {
            self.schemes = schemes;
            self.renew_device();
            self.restyle_all = true;
        }
    }

    // `url` resolved against the document's base URL, as the engine resolves a presentational hint's.
    pub(crate) fn resolve_url(&self, url: &str) -> Option<String> {
        self.url.0.join(url).ok().map(|u| u.as_str().to_owned())
    }

    // What the user-agent sheet adds in quirks mode goes in or out with the mode…
    fn set_quirks(&mut self, quirks: QuirksMode) {
        self.stylist.set_quirks_mode(quirks);
        self.rules_changed |= self.quirks_sheet.set(quirks == QuirksMode::Quirks, &mut self.stylist, &self.lock.read());
    }
    // …and in an HTML document with that.
    fn set_html_document(&mut self, html_document: bool) {
        self.html_document = html_document;
        self.rules_changed |= self.html_sheet.set(html_document, &mut self.stylist, &self.lock.read());
    }

    // The realm's nodes were freed for a new page: nothing the engine held of them means anything now — but the animations
    // a script of the realm's window may hold, where that is kept for the page (`Animations::succeeded`).
    pub(crate) fn reset(&mut self, window_kept: bool) {
        self.doc = None;
        let animations = std::mem::take(&mut self.web_animations);
        if window_kept {
            self.web_animations = animations.succeeded();
        }
        self.animation_tasks.borrow_mut().clear();
        self.containers = Default::default();
        self.animated_pseudos.borrow_mut().clear();
        self.paths_before.clear();
        self.smil_rules.clear();
        self.lazy_visited.borrow_mut().clear();
        self.lazy_styles.clear();
        self.walked_restyled.borrow_mut().clear();
        self.markers_restyled.borrow_mut().clear();
        self.with_parts.borrow_mut().clear();
        self.redisplayed.borrow_mut().clear();
        self.in_unrendered_frame = false;
        self.snapshots.clear();
        self.shadow_styles.clear();
        self.counter_styles = Default::default();
        self.hint_blocks.borrow_mut().clear();
        self.styled = None;
        self.restyle_all = true;
        self.rules_changed = true;
        self.scanned_epoch = u64::MAX;
        if !self.stylist.custom_property_script_registry().get_all().is_empty() {
            *self.stylist.custom_property_script_registry_mut() = Default::default();
            self.initial_values_stale = true;
        }
    }

    // The block of `hints` for the hint level, or None when none of them is a declaration of its property. Equal hints are one
    // block, which the style-sharing cache needs (it compares blocks by identity).
    fn hint_block(&self, hints: &[crate::hints::Hint], svg: bool) -> Option<Arc<Locked<PropertyDeclarationBlock>>> {
        if hints.is_empty() {
            return None;
        }
        // Keyed on everything its parse read: the declarations, the SVG mode, and the base URL a `url()` resolved
        // against and the mode (both of which can change in place, `for_document`).
        let key = (hints.to_vec(), svg, self.url.0.as_str().to_owned(), self.quirks == QuirksMode::Quirks);
        if let Some(block) = self.hint_blocks.borrow().get(&key) {
            return Some(block.clone());
        }
        let block = self.declared_hints(hints, svg);
        if block.len() == 0 {
            return None;
        }
        let block = Arc::new(self.lock.wrap(block));
        let mut blocks = self.hint_blocks.borrow_mut();
        if blocks.len() >= HINT_BLOCK_LIMIT {
            blocks.clear();
        }
        blocks.insert(key, block.clone());
        Some(block)
    }
    // …the declarations `hints` are, each parsed as the value of its property alone, as the user agent writes it (its internal
    // keywords allowed; an SVG attribute's length may be a bare number): no attribute writes two, or an `!important` one.
    pub(crate) fn declared_hints(&self, hints: &[crate::hints::Hint], svg: bool) -> PropertyDeclarationBlock {
        let mode = if svg { ParsingMode::ALLOW_UNITLESS_LENGTH } else { ParsingMode::DEFAULT };
        let mut block = PropertyDeclarationBlock::new();
        let mut parsed = SourcePropertyDeclaration::default();
        for (prop, value) in hints {
            if *prop == "d" {
                block.push(PropertyDeclaration::D(crate::svg_geometry::own_data()), style::properties::Importance::Normal);
                continue;
            }
            let Ok(id) = PropertyId::parse_enabled_for_all_content(prop) else { continue };
            if parse_one_declaration_into(&mut parsed, id, value, Origin::UserAgent, &self.url, None, mode, self.quirks, CssRuleType::Style).is_ok() {
                block.extend(parsed.drain(), style::properties::Importance::Normal);
            }
            parsed.clear();
        }
        block
    }

    // Whether the media query list `media` matches the document's device now (a `<source media>`).
    pub(crate) fn media_matches(&self, media: &str) -> bool {
        let list = crate::sheets::media_list(media, &self.url, self.quirks);
        list.evaluate(self.stylist.device(), self.stylist.quirks_mode(), &mut style::stylesheets::CustomMediaEvaluator::none())
    }

    // The document `doc`'s sheets become `sheets` — the realm's (`SheetStore`), in document order.
    pub(crate) fn set_sheets(&mut self, doc: NodeId, sheets: &[&crate::sheets::StoredSheet]) {
        if self.doc != Some(doc) {
            self.doc = Some(doc);
            self.styled = None;
            self.restyle_all = true;
        }
        let same = |a: &DocumentStyleSheet, b: &DocumentStyleSheet| Arc::ptr_eq(&a.0, &b.0);
        // The same sheets again (a rebuild the rule set did not need) change nothing — but the sheets they are of, a
        // `<style>` given its text again (the same parse, another version), whose faces are new ones (`FaceIds`).
        if sheets.len() == self.author.len() && sheets.iter().zip(&self.author).all(|(s, a)| same(&s.sheet, &a.sheet)) {
            for (s, a) in sheets.iter().zip(&mut self.author) {
                a.version = s.version;
                a.fixed = s.fixed();
            }
            return;
        }
        let guard = self.lock.read();
        let new = sheets.iter().map(|s| AuthorSheet { sheet: s.sheet.clone(), version: s.version, located: s.located, fixed: s.fixed() }).collect();
        let old = std::mem::replace(&mut self.author, new);
        // The sheets that go are removed and the new ones put in where they go among those that stay — a page's `<link>`s
        // arriving one after another, a `<style>` a script puts first in the head — which stylo does without building the
        // rules again where the new ones come after all the others, and notes what their selectors can reach: the
        // elements restyled at the next flush (`invalidate_for_sheets`), as Firefox's sheets added and removed are.
        // (…where a parse is in either list twice, or those that stay are in another order, or a sheet put in before one
        // that stays or taken out names a cascade layer — whose order is where each name first appears, so every rule of
        // that layer can move, which no selector of the sheet's own says (`names_layers`) — all of them are put in
        // again, and everything is styled again)
        let unique = |list: &[AuthorSheet]| list.iter().enumerate().all(|(i, a)| !list[..i].iter().any(|b| same(&a.sheet, &b.sheet)));
        let stays = |a: &AuthorSheet, list: &[AuthorSheet]| list.iter().any(|b| same(&a.sheet, &b.sheet));
        let staying = |of: &[AuthorSheet], in_: &[AuthorSheet]| of.iter().filter(|a| stays(a, in_)).map(|a| a.sheet.clone()).collect::<Vec<_>>();
        let ordered = staying(&old, &self.author).iter().zip(staying(&self.author, &old)).all(|(a, b)| same(a, &b));
        let last_staying = self.author.iter().rposition(|a| stays(a, &old));
        let mut put_before = self.author.iter().enumerate().filter(|&(i, a)| last_staying.is_some_and(|l| i < l) && !stays(a, &old));
        let mut taken_out = old.iter().filter(|a| !stays(a, &self.author));
        let device = self.stylist.device();
        let moves_layers = put_before.any(|(_, a)| names_layers(&a.sheet, device, &guard)) || taken_out.any(|a| names_layers(&a.sheet, device, &guard));
        if unique(&old) && unique(&self.author) && ordered && !moves_layers {
            for a in old.iter().filter(|a| !stays(a, &self.author)) {
                self.stylist.remove_stylesheet(a.sheet.clone(), &guard);
            }
            // (…from the last one back, each put before the one after it that the rules have by then)
            let mut next: Option<&DocumentStyleSheet> = None;
            for a in self.author.iter().rev() {
                if !stays(a, &old) {
                    match next {
                        Some(before) => self.stylist.insert_stylesheet_before(a.sheet.clone(), before.clone(), &guard),
                        None => self.stylist.append_stylesheet(a.sheet.clone(), &guard),
                    }
                }
                next = Some(&a.sheet);
            }
            drop(guard);
            self.rules_moved();
            return;
        }
        for a in old {
            self.stylist.remove_stylesheet(a.sheet, &guard);
        }
        for a in &self.author {
            self.stylist.append_stylesheet(a.sheet.clone(), &guard);
        }
        drop(guard);
        self.sheets_changed();
    }

    // The engine cascades `new` where it cascaded `old` as the sheet of `version` (one CSSOM took a copy of its parse
    // for, sheets.rs `own`; one that is the kept parse of its text now, sheets.rs `import`), in its place — the other
    // sheets sharing that parse keep it — and the faces it held are the new one's, in the same places; whether it is
    // `fixed` (`AuthorSheet`), which is all a swap of a sheet for itself changes.
    pub(crate) fn swap_sheet(&mut self, old: &DocumentStyleSheet, new: &DocumentStyleSheet, version: u32, fixed: bool) {
        let owned = |s: &DocumentStyleSheet, v: u32| v == version && Arc::ptr_eq(&s.0, &old.0);
        if Arc::ptr_eq(&old.0, &new.0) {
            let shadows = self.shadow_styles.values_mut().flat_map(|sh| sh.sheets.iter_mut());
            for a in self.author.iter_mut().chain(shadows).filter(|a| owned(&a.sheet, a.version)) {
                a.fixed = fixed;
            }
            return;
        }
        let guard = self.lock.read();
        {
            let device = self.stylist.device();
            for (was, is) in all_face_rules(old, device, &guard).into_iter().zip(all_face_rules(new, device, &guard)) {
                if let Some((_, id)) = self.face_ids.by_rule.remove(&(version, face_address(&was))) {
                    self.face_ids.by_rule.insert((version, face_address(&is)), (is, id));
                }
            }
        }
        let in_document = self.author.iter().any(|a| owned(&a.sheet, a.version));
        if in_document {
            for a in &self.author {
                self.stylist.remove_stylesheet(a.sheet.clone(), &guard);
            }
            for a in &mut self.author {
                if owned(&a.sheet, a.version) {
                    a.sheet = new.clone();
                    a.fixed = fixed;
                }
                self.stylist.append_stylesheet(a.sheet.clone(), &guard);
            }
        }
        let device = self.stylist.device();
        for shadow in self.shadow_styles.values_mut().filter(|sh| sh.sheets.iter().any(|a| owned(&a.sheet, a.version))) {
            for a in std::mem::take(&mut shadow.sheets) {
                shadow.styles.stylesheets.remove_stylesheet(Some(device), &NO_CUSTOM_MEDIA, a.sheet.clone(), &guard);
                let (sheet, fixed) = if owned(&a.sheet, a.version) { (new.clone(), fixed) } else { (a.sheet, a.fixed) };
                shadow.styles.stylesheets.append_stylesheet(Some(device), &NO_CUSTOM_MEDIA, sheet.clone(), &guard);
                shadow.sheets.push(AuthorSheet { sheet, fixed, ..a });
            }
            shadow.dirty = true;
            self.styled = None;
            self.rules_changed = true;
            self.image_referrers = None;
        }
        drop(guard);
        if in_document {
            self.sheets_changed();
        }
    }

    // Whether `sheet` is one the engine cascades — the document's, or a shadow root's.
    pub(crate) fn uses_sheet(&self, sheet: &DocumentStyleSheet) -> bool {
        self.author.iter().any(|a| Arc::ptr_eq(&a.sheet.0, &sheet.0))
            || self.shadow_styles.values().any(|shadow| shadow.sheets.iter().any(|a| Arc::ptr_eq(&a.sheet.0, &sheet.0)))
    }

    // A sheet's rules moved under the engine — an `@import`ed one arrived, CSSOM edited one — so the rules are built
    // again, and everything is styled again.
    pub(crate) fn sheets_changed(&mut self) {
        self.stylist.force_stylesheet_origins_dirty(OriginSet::all());
        self.restyle_all = true;
        self.rules_moved();
    }

    // A script registered a custom property: what is declared of it computes to other values, everywhere, and so do the
    // keyframes that set it.
    pub(crate) fn register_property(&mut self, registration: PropertyRegistration) {
        self.stylist.custom_property_script_registry_mut().register(registration);
        self.web_animations.registrations_moved();
        self.initial_values_stale = true;
        self.styled = None;
        self.rules_changed = true;
        self.restyle_all = true;
    }
    // What a custom property is registered as, by a script or an `@property` rule: of any syntax, where by neither.
    pub(crate) fn registration_of(&self, name: &Atom) -> &Registration {
        self.stylist.get_custom_property_registration(name)
    }
    // Whether an `@property` rule of the document's sheets registers one.
    fn has_property_rules(&self) -> bool {
        self.stylist.iter_origins().any(|(data, _)| data.custom_property_registrations().iter().next().is_some())
    }

    // Every element's language may have moved — its document's default language did (language.rs) — and `:lang()` is
    // read through no attribute of theirs: everything is styled again.
    pub(crate) fn languages_moved(&mut self) {
        self.restyle_all = true;
        self.lang_written = true;
    }

    // The rules the engine cascades are other ones now: what they reach is styled again — what the sheets added and
    // removed reach (`invalidate_for_sheets`), or everything.
    fn rules_moved(&mut self) {
        self.image_referrers = None;
        for shadow in self.shadow_styles.values_mut() {
            shadow.dirty = true;
        }
        self.styled = None;
        self.rules_changed = true;
    }

    // The `@font-face` rules the document's sheets hold that apply — inside an `@media` / `@supports` that holds and an
    // `@import` that does — in the order of their sheets (a sheet adopted twice once, two of one text, one parse, twice):
    // each its identity (`FaceIds`), the declarations it holds, its sources' URLs resolved, and the first of those URLs —
    // and the referrer its downloads are requested with: the location of the sheet it is in (`sheet_font_rules`). And the
    // `@font-palette-values` rules that apply, in that order.
    pub(crate) fn font_rules(&mut self, store: &crate::sheets::SheetStore) -> FontRules {
        use style::font_face::DescriptorId;
        use style::stylesheets::{CssRule, StylesheetInDocument};
        const DESCRIPTORS: [DescriptorId; 13] = [
            DescriptorId::FontFamily, DescriptorId::FontStyle, DescriptorId::FontWeight, DescriptorId::FontWidth,
            DescriptorId::FontDisplay, DescriptorId::UnicodeRange, DescriptorId::FontFeatureSettings,
            DescriptorId::FontVariationSettings, DescriptorId::FontLanguageOverride, DescriptorId::AscentOverride,
            DescriptorId::DescentOverride, DescriptorId::LineGapOverride, DescriptorId::SizeAdjust,
        ];
        let guard = self.lock.read();
        let device = self.stylist.device();
        let ids = &mut self.face_ids;
        // (…what a sheet no longer in the document held is no face of its now)
        ids.by_rule.retain(|&(version, _), _| self.author.iter().any(|a| a.version == version));
        let mut faces = Vec::new();
        let mut palettes = Vec::new();
        let mut seen = Vec::new();
        for a in &self.author {
            if seen.contains(&a.version) || !a.sheet.is_effective_for_device(device, &NO_CUSTOM_MEDIA, &guard) {
                continue;
            }
            seen.push(a.version);
            let contents = a.sheet.contents(&guard);
            let mut rules = Vec::new();
            // (…referred by its location — a `<style>`'s faces by their document: its base URL is no style resource's)
            let at = a.located.then(|| contents.url_data.as_str());
            sheet_font_rules(contents.effective_rules(device, &*NO_CUSTOM_MEDIA, &guard), at, device, &guard, &mut rules);
            for (rule, at) in rules {
                let rule = match rule {
                    CssRule::FontFace(rule) => rule,
                    CssRule::FontPaletteValues(rule) => {
                        palettes.push(palette_rule(rule, device));
                        continue;
                    }
                    _ => continue,
                };
                let (_, id) = *ids.by_rule.entry((a.version, face_address(rule))).or_insert_with(|| {
                    store.last_face.set(store.last_face.get() + 1);
                    (rule.clone(), store.last_face.get())
                });
                let face = rule.read_with(&guard);
                let d = &face.descriptors;
                let mut declared = Vec::new();
                for id in DESCRIPTORS {
                    let mut value = String::new();
                    if d.get(id, &mut value).is_ok() && !value.is_empty() {
                        declared.push((id.name(), value));
                    }
                }
                if let Some(src) = &d.src {
                    declared.push(("src", font_face_src(src)));
                }
                faces.push(SheetFace { id, record: crate::font_faces::record(d, at), declared });
            }
        }
        FontRules { faces, palettes }
    }

    // The location of the sheet whose declaration the computed image URL `url` came from — what a CSS image is referred
    // by (CSS Values 4 "fetch a style resource": its style resource's location) — where that is a located sheet of the
    // document's (a `<link>`'s, an `<?xml-stylesheet?>`'s, an `@import`ed one's own): the URL a declaration resolves is
    // the one its computed value keeps (stylo `ComputedUrl::Valid` clones the specified `Arc`), so it is found by
    // identity — the document's sheets' and its shadow trees' alike. None for any other — a `<style>`'s own (an `@import`
    // of one's is located), an inline style's, a presentational hint's, one a `var()` substituted (parsed anew) — whose
    // request the document's is.
    // The URLs are gathered when first asked after the sheets or the device change, each pinned so no other takes its
    // address; the request is made under the policy its sheet's response set (url_ops.rs `note_sheet_policy`).
    pub(crate) fn image_referrer(&mut self, url: &style::servo_arc::Arc<url::Url>) -> Option<&str> {
        if self.image_referrers.is_none() {
            use style::stylesheets::StylesheetInDocument;
            let guard = self.lock.read();
            let device = self.stylist.device();
            let mut map = rustc_hash::FxHashMap::default();
            // (…a parse many shadow roots share walked once)
            let mut walked = rustc_hash::FxHashSet::default();
            for a in self.author.iter().chain(self.shadow_styles.values().flat_map(|shadow| &shadow.sheets)) {
                if !walked.insert(&*a.sheet.0 as *const _ as usize) {
                    continue;
                }
                let contents = a.sheet.contents(&guard);
                let at = a.located.then(|| contents.url_data.as_str());
                sheet_image_urls(contents.effective_rules(device, &*NO_CUSTOM_MEDIA, &guard), at, device, &guard, &mut map);
            }
            self.image_referrers = Some(map);
        }
        let key = &**url as *const url::Url as usize;
        self.image_referrers.as_ref().and_then(|m| m.get(&key)).map(|(_, at)| at.as_str())
    }

    // The shadow root `root`'s sheets become `sheets` (the realm's, as `set_sheets` takes them), in its tree order; its
    // host and everything under it is styled again.
    pub(crate) fn set_shadow_sheets(&mut self, arena: &RealmArena, root: NodeId, sheets: &[&crate::sheets::StoredSheet]) {
        let mut shadow = self.shadow_styles.remove(&root).unwrap_or_default();
        let guard = self.lock.read();
        for a in std::mem::take(&mut shadow.sheets) {
            shadow.styles.stylesheets.remove_stylesheet(Some(self.stylist.device()), &NO_CUSTOM_MEDIA, a.sheet, &guard);
        }
        shadow.host_has = sheets.iter().any(|s| s.host_has);
        for s in sheets {
            shadow.styles.stylesheets.append_stylesheet(Some(self.stylist.device()), &NO_CUSTOM_MEDIA, s.sheet.clone(), &guard);
            shadow.sheets.push(AuthorSheet { sheet: s.sheet.clone(), version: s.version, located: s.located, fixed: s.fixed() });
        }
        drop(guard);
        shadow.dirty = true;
        self.shadow_styles.insert(root, shadow);
        self.image_referrers = None;
        self.styled = None;
        self.rules_changed = true;
        if let Some(host) = arena.get(root).and_then(|r| r.host) {
            in_arena(arena, self, || hint_element(StyleNode::new(arena, host), RestyleHint::restyle_subtree()));
        }
    }

    // Style the document as it stands in `arena`, when anything moved since it last was: what the changes since
    // then reached (the snapshots and hints the change hooks below left, and the elements whose state moved), or
    // everything when the sheets changed.
    fn ensure_styled(&mut self, arena: &RealmArena) {
        if self.styled == Some(arena.mutations) {
            return;
        }
        let Some(doc) = self.doc else { return };
        self.follow_color_schemes(arena, doc);
        let _layout = LayoutThreadState::enter();
        if std::mem::take(&mut self.initial_values_stale) {
            self.stylist.rebuild_initial_values_for_custom_properties();
        }
        let registrations_may_move = self.stylist.stylesheets_have_changed();
        let counter_styles_may_move = registrations_may_move || self.shadow_styles.iter().any(|(&root, s)| s.dirty || arena.get(root).is_none());
        let had_property_rules = registrations_may_move && self.has_property_rules();
        // (…the names whose `@position-try` rules moved, in any of them)
        let mut position_tries = PrecomputedHashSet::default();
        let sheets_moved = {
            let guard = self.lock.read();
            // (…the rules built for these very sheets before taken again — their parses are shared across the realm's
            // pages, sheets.rs `parsed` — where no write reaches any of them in place, which a sheet's identity alone
            // would not tell)
            self.stylist.set_author_cascade_data_cache(self.author.iter().all(|a| a.fixed));
            let sheets_moved = self.stylist.flush(&StylesheetGuards::same(&guard));
            position_tries.extend(sheets_moved.cascade_data_difference.changed_position_try_names.iter().cloned());
            self.shadow_styles.retain(|&root, _| arena.get(root).is_some());
            for shadow in self.shadow_styles.values_mut().filter(|s| s.dirty) {
                position_tries.extend(shadow.styles.flush(&mut self.stylist, &guard).cascade_data_difference.changed_position_try_names);
                shadow.dirty = false;
            }
            // (…a `:has()` whose argument is a type or `*` alone is noted in the ADDITIONAL map only, and `used` says so)
            let relative = |data: &style::stylist::CascadeData| {
                data.relative_selector_invalidation_map().len() != 0 || data.relative_invalidation_map_attributes().used
            };
            let all = || self.stylist.iter_origins().map(|(data, _)| data).chain(self.shadow_styles.values().map(|s| &*s.styles.data));
            self.relative_host = self.shadow_styles.values().any(|s| s.host_has);
            self.has_relative = self.relative_host || all().any(relative);
            self.relative_structure = all().any(|data| !data.relative_invalidation_map_attributes().ts_state_to_selector.is_empty());
            let page = self.stylist.iter_origins().filter(|(_, origin)| *origin == Origin::Author).map(|(data, _)| data);
            let data: Vec<&style::stylist::CascadeData> = page.chain(self.shadow_styles.values().map(|s| &*s.styles.data)).collect();
            let ruled = |pseudo: &PseudoElement| {
                let pseudo = std::slice::from_ref(pseudo);
                data.iter().any(|d| d.normal_rules(pseudo).is_some() || d.slotted_rules(pseudo).is_some() || d.part_rules(pseudo).is_some())
            };
            self.relative_backed = self.has_relative && BACKED.iter().any(|(pseudo, _)| ruled(pseudo));
            self.lazy_ruled = STYLE_ANIMATED.into_iter().filter(ruled).collect();
            // (…while an element has a style of a rule now gone, for the traversal to take it back)
            self.first_line_ruled = ruled(&PseudoElement::FirstLine) || !self.first_lines.is_empty();
            self.first_letter_ruled = ruled(&PseudoElement::FirstLetter) || !self.first_letters.is_empty();
            sheets_moved
        };
        if registrations_may_move && (had_property_rules || self.has_property_rules()) {
            self.web_animations.registrations_moved();
        }
        if counter_styles_may_move {
            self.update_counter_styles(arena);
        }
        self.snapshot_moved_states(arena);
        // (…a state a `:host`'s `:has()` reads moved, which no map records either — as an attribute it reads is written,
        // `relative_reads_attributes_unseen`)
        self.restyle_all |= self.relative_host
            && self.snapshots.iter().any(|(node, s)| s.state.is_some() && self.under_host_has(arena, node_of(node.0)));
        if self.has_relative && !self.restyle_all {
            let changed: Vec<NodeId> = self.snapshots.keys().map(|opaque| node_of(opaque.0)).collect();
            for id in changed {
                self.invalidate_relative_for_changes(arena, id);
            }
        }
        if !position_tries.is_empty() && !arena.anchors.is_empty() {
            crate::anchors::rules_moved(arena, &position_tries);
        }
        if !self.restyle_all {
            self.invalidate_for_sheets(arena, doc, &sheets_moved);
        }
        let restyle_all = std::mem::take(&mut self.restyle_all);
        let flags = match std::mem::take(&mut self.rules_changed) {
            true => TraversalFlags::ForCSSRuleChanges,
            false => TraversalFlags::empty(),
        };
        self.traverse(arena, doc, restyle_all, flags);
        self.style_lazy_pseudos(arena, false);
        self.lang_written = false;
        self.stamp_walked_lazily(arena);
        self.note_marker_images(arena);
        self.style_select_parts(arena);
        crate::anchors::restyled(self, arena);
        self.forget_snapshots(arena);
        self.verify_restyled_to(arena);
        if self.verify && !restyle_all {
            self.verify_against_restyling_everything(arena, doc);
        }
        self.styled = Some(arena.mutations);
    }
    // The counter styles the names of `longhand` name for the element `id` in `style`, its own or its generated box's: those of the
    // tree of the rule that declares it (CSS Shadow 1 §3.5), on the element it is inherited from — a `:host` rule's and a
    // `::slotted()` one's the shadow tree's. (Chrome; Firefox has the document's styles alone.)
    pub(crate) fn counter_styles_named(&self, arena: &RealmArena, id: NodeId, style: &ComputedValues, longhand: LonghandId) -> crate::counter_styles::Names<'_> {
        if self.counter_styles.is_empty() {
            return Default::default();
        }
        let tree = |element: NodeId, style: &ComputedValues| {
            let level = self.declaring_level(style, &[longhand])?;
            Some(match level.origin() {
                CascadeOrigin::Author => in_arena(arena, self, || level.get_shadow_root_for_scoped(StyleNode::new(arena, element)).map(|root| root.id)),
                _ => crate::slots::enclosing_shadow_root(arena, element),
            })
        };
        let inherited = || std::iter::successors(crate::geometry::flat_parent(arena, id), |&n| crate::geometry::flat_parent(arena, n)).find_map(|n| tree(n, &*primary_style(arena, n)?));
        self.counter_styles.names(arena, tree(id, style).or_else(inherited).flatten())
    }
    // The cascade level of the declaration that gives `style` one of `longhands`: none where it inherits them all, as an
    // `inherit` of its own says too — a tree-scoped name stays with the tree it was declared in as it is inherited (CSS Shadow 1
    // §3.5). What a `revert` rolls back to is what the rules of the origins below say, a `revert-layer` or a `revert-rule` those
    // below it — of the rules the cascade took: an `@appearance-base` one where the appearance is base, no `@starting-style` one.
    pub(crate) fn declaring_level(&self, style: &ComputedValues, longhands: &[LonghandId]) -> Option<CascadeLevel> {
        self.winning_declaration(style, longhands, |level, _| level)
    }
    // …and what `read` makes of that declaration and its level.
    fn winning_declaration<R>(&self, style: &ComputedValues, longhands: &[LonghandId], read: impl Fn(CascadeLevel, &PropertyDeclaration) -> R) -> Option<R> {
        use style::properties::CSSWideKeyword;
        let guard = self.lock.read();
        let base = style.flags.contains(ComputedValueFlags::IS_IN_APPEARANCE_BASE_SUBTREE);
        let taken = if base { RuleCascadeFlags::APPEARANCE_BASE } else { RuleCascadeFlags::empty() };
        let (mut origin, mut layer) = (None, None);
        for rule in style.rules.as_ref()?.self_and_ancestors() {
            let (level, priority) = (rule.cascade_level(), rule.cascade_priority());
            if origin == Some(level.origin()) || layer == Some(priority) || !taken.contains(priority.flags()) {
                continue;
            }
            let Some(block) = rule.style_source().map(|source| source.read(&guard)) else { continue };
            let declared = |longhand| block.get(PropertyDeclarationId::Longhand(longhand)).filter(|&(_, importance)| importance == level.importance());
            let Some((longhand, says)) = longhands.iter().find_map(|&longhand| Some((longhand, declared(longhand)?.0))) else { continue };
            match says.get_css_wide_keyword() {
                Some(CSSWideKeyword::Inherit) => return None,
                Some(CSSWideKeyword::Unset) if longhand.inherited() => return None,
                Some(CSSWideKeyword::Revert) => origin = Some(level.origin()),
                Some(CSSWideKeyword::RevertLayer) => layer = Some(priority),
                Some(CSSWideKeyword::RevertRule) => {}
                _ => return Some(read(level, says)),
            }
        }
        None
    }
    // Whether element `id` is of the font size a page has where nothing says another: no declaration of it or of an element round
    // it but `medium`, in whatever sheet, attribute or style.
    pub(crate) fn has_default_font_size(&self, arena: &RealmArena, id: NodeId) -> bool {
        use style::values::specified::font::{FontSize, FontSizeKeyword};
        let default = |says: &PropertyDeclaration| match says {
            PropertyDeclaration::FontSize(FontSize::Keyword(info)) => info.kw == FontSizeKeyword::Medium,
            _ => says.get_css_wide_keyword().is_some(),
        };
        std::iter::successors(Some(id), |&n| crate::geometry::flat_parent(arena, n))
            .all(|n| primary_style(arena, n).and_then(|style| self.winning_declaration(&style, &[LonghandId::FontSize], |_, says| default(says))).unwrap_or(true))
    }
    // …as the sheets define them now: where that is another set, every element that has a generated box — a marker, or a
    // `content` that may write a counter — is laid out again, its style the one it was.
    fn update_counter_styles(&mut self, arena: &RealmArena) {
        use style::stylesheets::{CssRule, StylesheetInDocument};
        let guard = self.lock.read();
        let page = self.stylist.iter_extra_data_origins().filter(|(_, origin)| *origin == Origin::Author);
        // (…the last of a name, by its layer)
        let page = page.flat_map(|(data, _)| data.counter_styles.iter()).filter_map(|(name, rules)| Some((name.clone(), rules.last()?.0.read_with(&guard))));
        let device = self.stylist.device();
        let shadows = self.shadow_styles.iter().map(|(&root, shadow)| {
            let sheets = shadow.sheets.iter().filter(|a| a.sheet.is_effective_for_device(device, &NO_CUSTOM_MEDIA, &guard));
            let rules = sheets.flat_map(|a| a.sheet.contents(&guard).effective_rules(device, &*NO_CUSTOM_MEDIA, &guard));
            let named = rules.filter_map(|rule| match rule {
                CssRule::CounterStyle(rule) => Some(rule.read_with(&guard)),
                _ => None,
            });
            (Some(root), named.map(|rule| (rule.name().0.clone(), rule)).collect())
        });
        let trees = std::iter::once((None, page.collect())).chain(shadows);
        let styles = crate::counter_styles::CounterStyles::new(arena, trees);
        drop(guard);
        if styles != self.counter_styles {
            self.counter_styles = styles;
            for id in arena.element_ids().filter(|&id| arena.get(id).is_some_and(|n| n.generated_boxes().next().is_some())) {
                arena.stamp_change(id);
            }
        }
    }
    fn forget_snapshots(&mut self, arena: &RealmArena) {
        for opaque in self.snapshots.keys() {
            if let Some(slot) = arena.style_slot(node_of(opaque.0)) {
                slot.has_snapshot.set(false);
                slot.handled_snapshot.set(false);
            }
        }
        self.snapshots.clear();
    }

    // The style of `id` alone brought up to date, of what was written since the last flush: the elements it inherits from and
    // is matched below are restyled as the changes left them, and what is hinted off that way keeps its hints, for the
    // next flush — so a question about one paragraph of a thousand, each of which an `:nth-child()` has to match again,
    // restyles one. False where the whole document has to be: the sheets or the clock moved, or an animation starts.
    fn restyle_to(&mut self, arena: &RealmArena, id: NodeId) -> bool {
        let Some(doc) = self.doc.filter(|_| !self.relative_host) else { return false };
        let _layout = LayoutThreadState::enter();
        self.snapshot_moved_states(arena);
        self.invalidate_for_snapshots(arena);
        let engine: &StyleEngine = self;
        let reached = in_arena(arena, engine, || {
            let Some(root) = StyleNode::new(arena, doc).first_child_element() else { return false };
            let way: rustc_hash::FxHashSet<NodeId> = std::iter::successors(Some(StyleNode::new(arena, id)), TElement::traversal_parent).map(|el| el.id).collect();
            if !way.contains(&root.id) {
                return false;
            }
            let guard = engine.lock.read();
            let context = engine.context(&guard, TraversalFlags::empty());
            let token = Recalc::pre_traverse(root, &context);
            if token.should_traverse() {
                style::driver::traverse_dom(&Recalc { context, way: Some(way) }, token, None);
                for parent in engine.held_back.take() {
                    let parent = StyleNode::new(arena, parent);
                    unsafe { parent.set_dirty_descendants() };
                    mark_ancestors_dirty(parent);
                }
            }
            true
        });
        reached && self.animation_tasks.borrow().is_empty()
    }
    // What the elements snapshotted since the last flush invalidate — themselves, their descendants, the siblings after them and
    // a `:has()`'s anchors — hinted, and the snapshots let go of: Firefox's `Servo_ProcessInvalidations`.
    fn invalidate_for_snapshots(&mut self, arena: &RealmArena) {
        if self.snapshots.is_empty() {
            return;
        }
        let changed: Vec<NodeId> = self.snapshots.keys().map(|opaque| node_of(opaque.0)).collect();
        for &id in changed.iter().filter(|_| self.has_relative) {
            self.invalidate_relative_for_changes(arena, id);
        }
        self.resolving(arena, |context| {
            for el in changed.into_iter().filter(|&id| arena.get(id).is_some()).map(|id| StyleNode::new(arena, id)) {
                let caches = &mut context.thread_local.selector_caches;
                let result = el.mutate_data().map(|mut data| data.invalidate_style_if_needed(el, context.shared, None, caches));
                let Some(result) = result else { continue };
                if result.has_invalidated_descendants() {
                    unsafe { el.set_dirty_descendants() };
                }
                if result.has_invalidated_self() || result.has_invalidated_descendants() || result.has_invalidated_siblings() {
                    mark_ancestors_dirty(el);
                }
            }
        });
        self.forget_snapshots(arena);
    }
    // …held, in the verify mode, against the whole document's restyle, where that comes before another write, an animation's
    // op, a face told or a move of the clock (`verify_restyled_to`).
    fn note_restyled_to(&mut self, arena: &RealmArena, id: NodeId) {
        self.restyled_to.extend(values_of(arena, id).map(|values| (id, arena.mutations, values)));
    }
    fn verify_restyled_to(&mut self, arena: &RealmArena) {
        for (id, written, alone) in std::mem::take(&mut self.restyled_to) {
            if let Some(whole) = values_of(arena, id).filter(|_| written == arena.mutations) {
                self.verify_values(arena, id, ["restyled alone", "with the whole document"], &alone, &whole);
            }
        }
    }

    // What the sheets added to the document's and removed from it since the last flush reach (`set_sheets`), hinted: the
    // elements their selectors' classes, ids and local names can match — everything where one names none of them, or a
    // rule of theirs reaches every element (`@keyframes`, `@property`, a `@layer` statement…) — as Firefox's `flush_stylesheets`
    // does (StylesheetInvalidationSet); and everything where the `@position-try` rules moved, which the layout reads.
    fn invalidate_for_sheets(&mut self, arena: &RealmArena, doc: NodeId, moved: &StylesheetInvalidationSet) {
        if moved.is_empty() {
            return;
        }
        if !moved.cascade_data_difference.is_empty() {
            self.restyle_all = true;
            return;
        }
        // (…the classes and the id of a changed element are read off its snapshot too, as it was: one that holds a moved
        // state alone is given the attributes as they stand, which did not change)
        for (opaque, snapshot) in self.snapshots.iter_mut().filter(|(_, s)| s.attrs.is_none()) {
            if let Some(node) = arena.get(node_of(opaque.0)) {
                snapshot.attrs = Some(node.shown_attributes().map(|(k, v)| snapshot_attr(node, k, v)).collect());
            }
        }
        in_arena(arena, self, || {
            if let Some(root) = StyleNode::new(arena, doc).first_child_element() {
                moved.process_style(root, Some(&self.snapshots));
            }
        });
    }

    // Every element's computed values, as `getComputedStyle` serializes them, and then everything styled again from
    // the sheets: an element whose values differ was one the changes reached that the restyle before did not reach.
    fn verify_against_restyling_everything(&mut self, arena: &RealmArena, doc: NodeId) {
        let values = || arena.element_ids().filter_map(|id| Some((id, values_of(arena, id)?)));
        let before: Vec<(NodeId, Vec<String>)> = values().collect();
        // Every element of the flat tree was styled — one that was not would have read nothing, and been answered by
        // whatever else could.
        in_arena(arena, self, || {
            let Some(root) = StyleNode::new(arena, doc).first_child_element() else { return };
            let mut stack = vec![root];
            while let Some(el) = stack.pop() {
                let styled = arena.existing_style_slot(el.id).is_some_and(|s| unsafe { &*s.data.get() }.is_some());
                if !styled {
                    self.verify_failures.push(format!("<{}> is in the flat tree but has no style", el.node().local_name));
                    continue;
                }
                let display_none = primary_style(arena, el.id).is_some_and(|s| s.get_box().clone_display().is_none());
                if !display_none {
                    stack.extend(el.traversal_children().filter_map(|c| c.as_element()));
                }
            }
        });
        // …and what the element caches of its own (its class and attribute names, its parsed `style` attribute and hints,
        // its state bits) is made again for the comparison, so a stale cache cannot agree with itself.
        for id in arena.element_ids() {
            if let Some(slot) = arena.existing_style_slot(id) {
                slot.clear_caches();
            }
        }
        // (What the full restyle leaves the animations to do is not done: looking changes nothing — nor what the
        // incremental restyles keep of each element to compare with next time, its state and its emptiness, which a
        // full restyle rewrites everywhere and so would hide every change the next incremental one missed.)
        let tasks = std::mem::take(&mut *self.animation_tasks.borrow_mut());
        let kept: Vec<(NodeId, ElementState, Option<bool>, bool, [bool; 2])> = arena
            .element_ids()
            .filter_map(|id| {
                arena.existing_style_slot(id).map(|s| (id, s.styled_state.get(), s.styled_empty.get(), s.styled_filtered.get(), s.styled_margins.get()))
            })
            .collect();
        self.traverse(arena, doc, true, TraversalFlags::empty());
        for (id, state, empty, filtered, margins) in kept {
            if let Some(slot) = arena.existing_style_slot(id) {
                slot.styled_state.set(state);
                slot.styled_empty.set(empty);
                slot.styled_filtered.set(filtered);
                slot.styled_margins.set(margins);
            }
        }
        *self.animation_tasks.borrow_mut() = tasks;
        let after: rustc_hash::FxHashMap<NodeId, Vec<String>> = values().collect();
        for (id, old) in before {
            if let Some(new) = after.get(&id) {
                self.verify_values(arena, id, ["restyled", "everything restyled"], &old, new);
            }
        }
    }
    // A failure where the values `id` had the `first` time and the second are not the same.
    fn verify_values(&mut self, arena: &RealmArena, id: NodeId, [first, second]: [&str; 2], old: &[String], new: &[String]) {
        if let Some((name, (old, new))) = verified_longhands().zip(old.iter().zip(new)).find(|(_, (old, new))| old != new) {
            let node = arena.get(id).map_or(String::new(), |n| n.local_name.to_string());
            self.verify_failures.push(format!("<{node}> {}: {first} {old:?}, {second} {new:?}", name.name()));
        }
    }

    // What the verify mode found since it was last asked.
    pub(crate) fn take_verify_failures(&mut self) -> Vec<String> {
        std::mem::take(&mut self.verify_failures)
    }

    // Whether a style read the line height the root's restyle computed — an `rlh`, whichever style it is in: a
    // traversal's, an undisplayed element's, a pseudo-element's computed when asked — for its face to be noted
    // (`Faces::root_line_read`). Asked before the faces the engine computed a metric without are told.
    pub(crate) fn note_root_line_read(&self, arena: &RealmArena) {
        if self.stylist.device().used_root_line_height() {
            arena.faces.with(|faces| faces.root_line_read());
        }
    }
    // The root's line height computed again, from the faces as they are told now (`walk::Told`): `rlh` resolves against
    // the one its restyle computed, and a restyle of a root whose font did not change computes none.
    pub(crate) fn root_line_told(&self, arena: &RealmArena) {
        let Some(style) = self.doc.and_then(|doc| crate::scroll_boxes::document_element(arena, doc)).and_then(|root| primary_style(arena, root)) else { return };
        let device = self.stylist.device();
        arena.faces.with(|faces| faces.styling_root());
        let line = device.calc_line_height(style.get_font(), style.writing_mode, None).0;
        arena.faces.with(|faces| faces.styled_root(Some(crate::walk::face_key(style.get_font())), false));
        device.set_root_line_height(style.effective_zoom.unzoom(line.px()));
    }
    // Faces it computed a font metric without were told: the media queries evaluated again, whose `ex` and `lh` resolve by
    // the initial font's face, and everything styled again.
    pub(crate) fn faces_told(&mut self) {
        self.restyled_to.clear();
        let changed = {
            let guard = self.lock.read();
            self.stylist.media_features_change_changed_style(&StylesheetGuards::same(&guard), self.stylist.device())
        };
        self.media_moved(changed);
    }
    // What the media queries answer may have moved — the device's, or the faces their font-relative units resolve by:
    // the document's origins whose answers did (`changed`, as the stylist says) and the shadow roots' whose answers did
    // rebuilt, and everything styled again. (…and where any did, the rules that hold now are others: the image URLs of
    // the located sheets gathered anew)
    fn media_moved(&mut self, changed: OriginSet) {
        let mut moved = !changed.is_empty();
        self.stylist.force_stylesheet_origins_dirty(changed);
        let guard = self.lock.read();
        let (device, quirks) = (self.stylist.device(), self.stylist.quirks_mode());
        for shadow in self.shadow_styles.values_mut() {
            let styles = &mut shadow.styles;
            if styles.stylesheets.iter().any(|sheet| !styles.data.media_feature_affected_matches(sheet, &guard, device, quirks)) {
                styles.stylesheets.force_dirty();
                shadow.dirty = true;
                moved = true;
            }
        }
        drop(guard);
        if moved {
            self.image_referrers = None;
            self.rules_changed = true;
        }
        self.initial_values_stale = true;
        self.styled = None;
        self.restyle_all = true;
    }

    // One traversal over the document: what the hints and snapshots reach, or everything.
    fn traverse(&self, arena: &RealmArena, doc: NodeId, restyle_all: bool, traversal_flags: TraversalFlags) {
        let engine: &StyleEngine = self;
        in_arena(arena, engine, || {
            let guard = engine.lock.read();
            let Some(root) = StyleNode::new(arena, doc).first_child_element() else { return };
            if restyle_all {
                if let Some(mut data) = root.mutate_data() {
                    data.hint.insert(RestyleHint::restyle_subtree());
                }
            }
            let context = engine.context(&guard, traversal_flags);
            let token = Recalc::pre_traverse(root, &context);
            if token.should_traverse() {
                style::driver::traverse_dom(&Recalc { context, way: None }, token, None);
            }
        });
        // (…and the rule tree's nodes no style is of any more let go of, once there are some hundreds: it keeps each, and the
        // declarations it is of, for the next element they match — which is none for a value animated in a frame gone by, or a
        // `style` attribute written over. After the traversal, as a new page's matches many of the last one's again)
        self.stylist.rule_tree().maybe_gc();
    }
    // How many nodes the rule tree holds, those no style is of any more among them: its size, each node's taken for 1.
    pub(crate) fn rule_node_count(&self) -> usize {
        unsafe extern "C" fn one(_node: *const std::ffi::c_void) -> usize {
            1
        }
        self.stylist.rule_tree().size_of(&mut MallocSizeOfOps::new(one, None, None))
    }
    // What a traversal, or a style resolved on its own, reads of the engine.
    fn context<'a>(&'a self, guard: &'a style::shared_lock::SharedRwLockReadGuard<'a>, traversal_flags: TraversalFlags) -> SharedStyleContext<'a> {
        SharedStyleContext {
            traversal_flags,
            stylist: &self.stylist,
            options: GLOBAL_STYLE_DATA.options.clone(),
            guards: StylesheetGuards::same(guard),
            visited_styles_enabled: false,
            animations: self.animations.clone(),
            current_time_for_animations: self.clock / 1000.0,
            snapshot_map: &self.snapshots,
            registered_speculative_painters: &NoPainters,
        }
    }

    // A styled element whose state bits moved since its style was matched is held against its old bits — looked for
    // only when something a state reads was written since the last look (`state_epoch`): where all that was written
    // since is the focus's, the hover's and the press's, among the elements they were written on, their flat-tree
    // ancestors and the labeled controls that followed them (`PointerMarks`) — a click's or a hover's look at
    // a 2000-element page is a look at a dozen — and among every element otherwise.
    fn snapshot_moved_states(&mut self, arena: &RealmArena) {
        if self.scanned_epoch == arena.state_epoch || self.states_held {
            return;
        }
        let marks = &arena.pointer_marks;
        let targeted = self.scanned_epoch != u64::MAX && marks.from <= self.scanned_epoch && marks.to == arena.state_epoch;
        let looked = if marks.from == self.scanned_marks.0 { self.scanned_marks.1.min(marks.ids.len()) } else { 0 };
        let candidates: Vec<NodeId> = if targeted {
            // (…up the flat tree, which `:hover`, `:active` and `:focus-within` match along — and which passes every shadow
            // host whose tree holds the focus, which `:focus` matches)
            let mut chains: Vec<NodeId> = marks.ids[looked..]
                .iter()
                .flat_map(|&id| std::iter::successors(Some(id), |&n| crate::geometry::flat_parent(arena, n)))
                .filter(|&n| arena.is_element(n))
                .collect();
            chains.sort_unstable_by_key(|n| (n.idx, n.generation));
            chains.dedup();
            chains
        } else {
            arena.element_ids().collect()
        };
        self.scanned_epoch = arena.state_epoch;
        self.scanned_marks = (marks.from, marks.ids.len());
        let this: *const StyleEngine = self;
        let has_relative = self.has_relative;
        let snapshots = &mut self.snapshots;
        in_arena(arena, this, || {
            for id in candidates {
                let Some(slot) = arena.existing_style_slot(id) else { continue };
                let el = StyleNode::new(arena, id);
                // (…one nothing styles has a state only a `:has()` that searched it reads, which it is held against for)
                if unsafe { &*slot.data.get() }.is_none() {
                    if has_relative && slot.selector_flags.get().intersects(SEARCHED) {
                        note_moved_state(snapshots, el, slot);
                    }
                    continue;
                }
                // (…a filtered option's hint moved: its own style is all it reaches)
                let filtered = arena.is_filtered(id);
                if filtered != slot.styled_filtered.get() {
                    slot.styled_filtered.set(filtered);
                    mark_ancestors_dirty(el);
                    hint_element(el, RestyleHint::RESTYLE_SELF);
                }
                if !note_moved_state(snapshots, el, slot) {
                    continue;
                }
                mark_ancestors_dirty(el);
                restyle_nth_of_siblings(el);
            }
        });
    }

    // The attributes `names` of `id` are about to change: the element is snapshotted as it stands, and the level the
    // change lands on is hinted — a `style` attribute re-cascades that one block, `class` and `id` are the snapshot's
    // alone, but where an `attr()` of it reads one of them; any other may be a presentational hint of the element; a language, a direction and `exportparts`
    // (which of a shadow tree's parts an outer `::part()` reaches) reach its whole subtree, and a table's
    // `cellpadding`, `bordercolor`, `border` and `rules` its cells.
    pub(crate) fn attributes_will_change(&mut self, arena: &RealmArena, id: NodeId, names: &[&str]) {
        self.guarded(|engine| engine.attributes_will_change_unguarded(arena, id, names));
    }
    fn attributes_will_change_unguarded(&mut self, arena: &RealmArena, id: NodeId, names: &[&str]) {
        // (…a `:has()` reads it styled or not: an element nothing styles — under a `display: none`, or a host's light
        // child no slot takes — still decides the match of one above it)
        let styled = arena.existing_style_slot(id).is_some_and(|slot| unsafe { &*slot.data.get() }.is_some());
        self.restyle_all |= self.relative_reads_attributes_unseen(arena, id, names);
        let Some(node) = arena.get(id) else { return };
        // (…a body's colours of the links: `link_hints`)
        self.restyle_all |= styled && node.is_html_named("body") && names.iter().any(|n| matches!(*n, "link" | "alink"));
        if node.is_html_named("source") {
            if let Some(picture) = arena.parent_of(id) {
                self.restyle_picture_images(arena, picture);
            }
        }
        // (…one nothing styles snapshotted all the same where a `:has()` searched it: what the change makes of the anchors
        // above it is held against the snapshot, `invalidate_relative_for_changes`)
        if !styled {
            if self.has_relative && !self.restyle_all {
                self.snapshot_unstyled(arena, id, names);
            }
            return;
        }
        if names.contains(&"d") {
            if let Some(data) = primary_style(arena, id).and_then(|style| crate::svg_geometry::styled_data(node, &style)) {
                self.paths_before.entry(id).or_insert_with(|| data.to_owned());
            }
            self.web_animations.target_rewritten(id);
        }
        let Some(slot) = arena.existing_style_slot(id) else { return };
        self.lang_written |= names.iter().any(|&name| matches!(name, "lang" | "xml:lang"));
        let this: *const StyleEngine = self;
        let snapshots = &mut self.snapshots;
        in_arena(arena, this, || {
            let el = StyleNode::new(arena, id);
            snapshot_attributes(snapshots, el, node, names);
            let mut hint = RestyleHint::empty();
            for &name in names {
                hint |= match name {
                    "lang" | "dir" | "xml:lang" | "exportparts" | "cellpadding" | "bordercolor" | "border" | "rules" => RestyleHint::restyle_subtree(),
                    _ if slot.reads_named.get() || !NAMED.contains(&name) => RestyleHint::RESTYLE_SELF,
                    "style" => RestyleHint::RESTYLE_STYLE_ATTRIBUTE,
                    _ => RestyleHint::empty(),
                };
                // (…a container query that asked the element for it may be of any descendant, by its `container-name`)
                if self.containers.asks_attribute(name) {
                    hint |= RestyleHint::RESTYLE_IF_AFFECTED_BY_NAMED_STYLE_CONTAINER;
                }
            }
            slot.has_snapshot.set(true);
            slot.handled_snapshot.set(false);
            mark_ancestors_dirty(el);
            hint_element(el, hint);
            restyle_nth_of_siblings(el);
        });
    }

    // `picture`'s images, where it is a `<picture>`: which `<source>` each selects — and so the dimensions its hints map
    // (`hints::picture_hints`) — reads its siblings, whose writes restyle nothing of the img's own.
    fn restyle_picture_images(&self, arena: &RealmArena, picture: NodeId) {
        let Some(p) = arena.get(picture).filter(|p| p.is_html_named("picture")) else { return };
        in_arena(arena, self, || {
            for &c in &p.children {
                let styled = arena.existing_style_slot(c).is_some_and(|s| unsafe { &*s.data.get() }.is_some());
                if styled && arena.get(c).is_some_and(|n| n.is_html_named("img")) {
                    let el = StyleNode::new(arena, c);
                    mark_ancestors_dirty(el);
                    hint_element(el, RestyleHint::RESTYLE_SELF);
                }
            }
        });
    }

    // …and what quirks mode takes the margins of among `parent`'s children, and `parent` itself, where a change of that child list at
    // the index `from`, or of a text in it, moved them (`hints::quirky_margins`): of the children styled already, those
    // next to the change, and a cell's last.
    fn restyle_quirky_margins(&self, arena: &RealmArena, parent: NodeId, from: usize) {
        let Some(p) = arena.get(parent).filter(|p| self.quirky() && p.kind == NodeKind::Element) else { return };
        in_arena(arena, self, || {
            let styled = |id: NodeId| arena.existing_style_slot(id).filter(|s| unsafe { &*s.data.get() }.is_some());
            if styled(parent).is_none() {
                return;
            }
            let is_styled = |c: &&NodeId| styled(**c).is_some();
            let cell = matches!(&*p.local_name, "td" | "th");
            let (before, after) = p.children.split_at(from.min(p.children.len()));
            let after = if cell || &*p.local_name == "body" { after } else { &[] };
            let [before, all] = if cell { [before, &p.children[..]] } else { [&[][..]; 2] };
            let next = after.iter().filter(is_styled).take(2);
            let prior = before.iter().rev().filter(is_styled).take(2);
            let last = all.iter().rfind(is_styled);
            for &c in next.chain(prior).chain(last).chain([&parent]) {
                if styled(c).is_some_and(|s| s.styled_margins.get() != crate::hints::quirky_margins(arena, c)) {
                    let el = StyleNode::new(arena, c);
                    mark_ancestors_dirty(el);
                    hint_element(el, RestyleHint::RESTYLE_SELF);
                }
            }
        });
    }
    // The data of `text`, a child of `parent`, changed, from some to some.
    pub(crate) fn text_changed(&mut self, arena: &RealmArena, parent: NodeId, text: NodeId) {
        if self.quirky() {
            self.guarded(|engine| engine.restyle_quirky_margins(arena, parent, arena.child_index(text)));
        }
    }
    fn quirky(&self) -> bool {
        self.stylist.quirks_mode() == QuirksMode::Quirks
    }

    // Whether an attribute write in `names` to `id` can move a `:has()`'s match where the relative selector invalidation
    // cannot see it (`invalidate_relative_for_changes`): a `lang` / `dir` (`:lang()` and `:dir()` read them through no
    // attribute selector, and reach every descendant), and anything under a host a `:has()` reads the descendants of
    // (`host_reads_descendants`), which no map records — in a tree the engine styles (`styles_tree_of`). Those restyle
    // the whole document.
    fn relative_reads_attributes_unseen(&self, arena: &RealmArena, id: NodeId, names: &[&str]) -> bool {
        self.has_relative
            && (names.iter().any(|&n| matches!(n, "lang" | "xml:lang" | "dir")) || self.under_host_has(arena, id))
            && self.styles_tree_of(arena, id)
    }

    // Whether `id` is under a host whose shadow tree's sheets have a `:has()` reading its descendants
    // (`host_reads_descendants`) — in that shadow tree (`:host:has()`) or its light tree (`:host(:has())`): its
    // shadow-including inclusive ancestors pass the host, or its shadow root. (The host itself is taken too: a child
    // list changed is the parent's.)
    fn under_host_has(&self, arena: &RealmArena, id: NodeId) -> bool {
        let reads = |root: NodeId| self.shadow_styles.get(&root).is_some_and(|s| s.host_has);
        self.relative_host
            && std::iter::successors(Some(id), |&n| arena.shadow_including_parent(n))
                .any(|n| reads(n) || arena.get(n).and_then(|d| d.shadow_root).is_some_and(reads))
    }

    // Whether `node` is in a tree the engine styles — its document's, or a shadow tree in that. A change to a node of
    // none — one a script made and has not inserted yet, one of a document it parsed (a router's next page) — reaches
    // no `:has()` anchor of the document's: what one of those sees of it is its insertion (`nodes_inserted`).
    fn styles_tree_of(&self, arena: &RealmArena, node: NodeId) -> bool {
        self.doc == Some(arena.shadow_including_root(node))
    }

    // `id`, which nothing styles, snapshotted before its attributes `names` change as a styled one is, with no hint: the
    // traversal has nothing of it to restyle, the snapshot is what the anchors a `:has()` searched it from are held
    // against. Only where a `:has()` did search it (its selector flags say so); a state the write moves is
    // `snapshot_moved_states`'s, as any other move of one.
    fn snapshot_unstyled(&mut self, arena: &RealmArena, id: NodeId, names: &[&str]) {
        let Some(node) = arena.get(id) else { return };
        let Some(slot) = arena.style_slot(id) else { return };
        if !slot.selector_flags.get().intersects(SEARCHED) {
            return;
        }
        let this: *const StyleEngine = self;
        let snapshots = &mut self.snapshots;
        in_arena(arena, this, || {
            snapshot_attributes(snapshots, StyleNode::new(arena, id), node, names);
        });
        slot.has_snapshot.set(true);
    }

    // The `:has()` anchors whose match a change of `id` since its snapshot can have flipped, invalidated (Firefox's
    // `Servo_StyleSet_MaybeInvalidateRelativeSelector{ID,Class,Attribute,State}Dependency`): the dependencies of the
    // ids, the classes and the attributes that changed and of the states that moved, held against the snapshot on the way
    // up the search path to each anchor — the relative selector invalidation, where a change a `:has()` can read restyled
    // the whole document.
    fn invalidate_relative_for_changes(&self, arena: &RealmArena, id: NodeId) {
        in_arena(arena, self, || {
            let el = StyleNode::new(arena, id);
            let Some(snapshot) = self.snapshots.get(&el) else { return };
            let moved = snapshot.state.map_or(ElementState::empty(), |was| was ^ el.state());
            // (…the ids and the classes it gained or lost, and the attributes written)
            let mut ids: Vec<Atom> = Vec::new();
            let mut classes: Vec<Atom> = Vec::new();
            if snapshot.has_attrs() {
                let now = TElement::id(&el);
                if snapshot.id_changed() && snapshot.id_attr() != now {
                    ids.extend(snapshot.id_attr().cloned());
                    ids.extend(now.cloned());
                }
                if snapshot.class_changed() {
                    let (mut was, mut is) = (Vec::new(), Vec::new());
                    snapshot.each_class(|c| was.push(c.0.clone()));
                    TElement::each_class(&el, |c| is.push(c.0.clone()));
                    classes.extend(was.iter().filter(|c| !is.contains(c)).cloned());
                    classes.extend(is.iter().filter(|c| !was.contains(c)).cloned());
                }
            }
            let attrs = &snapshot.changed_attrs;
            if moved.is_empty() && ids.is_empty() && classes.is_empty() && attrs.is_empty() {
                return;
            }
            relative_invalidator(el, self.stylist.quirks_mode(), Some(&self.snapshots), SiblingTraversalMap::default()).invalidate_relative_selectors_for_this(
                &self.stylist,
                |element, scope, data, quirks_mode, collector| {
                    let map = data.relative_selector_invalidation_map();
                    for id in &ids {
                        for dependency in map.id_to_selector.get(id, quirks_mode).into_iter().flatten() {
                            collector.add_dependency(dependency, *element, scope);
                        }
                    }
                    for class in &classes {
                        for dependency in map.class_to_selector.get(class, quirks_mode).into_iter().flatten() {
                            collector.add_dependency(dependency, *element, scope);
                        }
                    }
                    for name in attrs {
                        for dependency in map.other_attribute_affecting_selectors.get(name).into_iter().flatten() {
                            collector.add_dependency(dependency, *element, scope);
                        }
                    }
                    if !moved.is_empty() {
                        map.state_affecting_selectors.lookup_with_additional(*element, quirks_mode, None, &[], moved, |dependency| {
                            if dependency.state.intersects(moved) {
                                collector.add_dependency(&dependency.dep, *element, scope);
                            }
                            true
                        });
                    }
                },
            );
        });
    }

    // `id`, an element just inserted, and the `:has()` anchors its arrival can flip (Firefox's
    // `Servo_StyleSet_MaybeInvalidateRelativeSelectorForInsertion`): none unless it landed on a search path — under an
    // element a `:has()` searched the descendants of, after one it searched the siblings of; and where it landed between two
    // siblings, what it parted (`.a:has(+ .b)` with `.a + new + .b`) as well — of several inserted there at once (`among`)
    // the first, for all of them.
    fn invalidate_relative_for_insertion(&self, arena: &RealmArena, id: NodeId, among: &rustc_hash::FxHashSet<NodeId>) {
        in_arena(arena, self, || {
            let el = StyleNode::new(arena, id);
            let prev = selectors::Element::prev_sibling_element(&el);
            let inherited = inherited_search_path(selectors::Element::parent_element(&el), prev);
            if inherited.is_empty() {
                return;
            }
            let parted = prev.filter(|prev| !among.contains(&prev.id));
            let next = parted.and_then(|_| std::iter::successors(Some(el), selectors::Element::next_sibling_element).find(|el| !among.contains(&el.id)));
            if let (Some(prev), Some(next)) = (parted, next) {
                if !prev.relative_selector_search_direction().is_empty() {
                    selectors::Element::apply_selector_flags(&el, ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_SIBLING);
                    let before = selectors::Element::prev_sibling_element(&prev);
                    self.invalidate_relative_side_effect(prev, SiblingTraversalMap::new(prev, before, Some(next)), DomMutationOperation::SideEffectPrevSibling);
                    let after = selectors::Element::next_sibling_element(&next);
                    self.invalidate_relative_side_effect(next, SiblingTraversalMap::new(next, Some(prev), after), DomMutationOperation::SideEffectNextSibling);
                }
            }
            relative_invalidator(el, self.stylist.quirks_mode(), None, SiblingTraversalMap::default()).invalidate_relative_selectors_for_dom_mutation(
                true,
                &self.stylist,
                inherited,
                DomMutationOperation::Insert,
            );
        });
    }

    // `id`, an element about to leave its parent, and the `:has()` anchors its leaving can flip (Firefox's
    // `Servo_StyleSet_MaybeInvalidateRelativeSelectorForRemoval`): none unless a `:has()` searched it; and the two
    // siblings it parted, as an insertion's.
    fn invalidate_relative_for_removal(&self, arena: &RealmArena, id: NodeId) {
        in_arena(arena, self, || {
            let el = StyleNode::new(arena, id);
            let direction = el.relative_selector_search_direction();
            if direction.is_empty() {
                return;
            }
            let (prev, next) = (selectors::Element::prev_sibling_element(&el), selectors::Element::next_sibling_element(&el));
            let inherited = inherited_search_path(selectors::Element::parent_element(&el), prev);
            if inherited.is_empty() {
                return;
            }
            // (…the next sibling takes up the search where it may have been the element that matched)
            if let Some(next) = next {
                selectors::Element::apply_selector_flags(&next, direction);
            }
            if let (Some(prev), Some(next)) = (prev, next) {
                let before = selectors::Element::prev_sibling_element(&prev);
                self.invalidate_relative_side_effect(prev, SiblingTraversalMap::new(prev, before, Some(next)), DomMutationOperation::SideEffectPrevSibling);
                let after = selectors::Element::next_sibling_element(&next);
                self.invalidate_relative_side_effect(next, SiblingTraversalMap::new(next, Some(prev), after), DomMutationOperation::SideEffectNextSibling);
            }
            relative_invalidator(el, self.stylist.quirks_mode(), None, SiblingTraversalMap::default()).invalidate_relative_selectors_for_dom_mutation(
                true,
                &self.stylist,
                inherited,
                DomMutationOperation::Remove,
            );
        });
    }

    // The changes in `id`'s subtree that wait for the next restyle — the attributes written and the states moved since the
    // last — taken up while it still stands where a `:has()` searched it, before it leaves (their snapshots go with it,
    // `node_left`): Firefox invalidates for each as it is made. Only those a `:has()` searched — none at all where no
    // `:has()` searched `id`, and none under an element of the subtree no search reached: a search flags each element
    // it passes, a parent before its children, and the anchors in the subtree leave with it.
    fn invalidate_relative_for_pending(&mut self, arena: &RealmArena, id: NodeId) {
        let this: *const StyleEngine = self;
        let snapshots = &mut self.snapshots;
        let pending = in_arena(arena, this, || {
            if StyleNode::new(arena, id).relative_selector_search_direction().is_empty() {
                return Vec::new();
            }
            let mut pending = Vec::new();
            let mut stack = vec![id];
            while let Some(n) = stack.pop() {
                let Some(node) = arena.get(n) else { continue };
                let Some(slot) = arena.existing_style_slot(n) else { continue };
                if !slot.selector_flags.get().intersects(SEARCHED) {
                    continue;
                }
                stack.extend(node.children.iter().copied());
                if note_moved_state(snapshots, StyleNode::new(arena, n), slot) || slot.has_snapshot.get() {
                    pending.push(n);
                }
            }
            pending
        });
        for n in pending {
            self.invalidate_relative_for_changes(arena, n);
        }
    }

    // …the sibling `el` of one inserted or removed, as the siblings are with it gone (`map`).
    fn invalidate_relative_side_effect<'a>(&'a self, el: StyleNode<'a>, map: SiblingTraversalMap<StyleNode<'a>>, operation: DomMutationOperation) {
        relative_invalidator(el, self.stylist.quirks_mode(), None, map).invalidate_relative_selectors_for_dom_mutation(false, &self.stylist, ElementSelectorFlags::empty(), operation);
    }

    // The elements `nodes` were inserted (those of them still where they landed): the `:has()` anchors that can see them
    // invalidated, or everything restyled where an anchor can see a child list as such (`relative_structure`), or a
    // host's `:has()` them (`under_host_has`).
    pub(crate) fn nodes_inserted(&mut self, arena: &RealmArena, nodes: &[NodeId]) {
        self.guarded(|engine| engine.nodes_inserted_unguarded(arena, nodes));
    }
    fn nodes_inserted_unguarded(&mut self, arena: &RealmArena, nodes: &[NodeId]) {
        if arena.moving {
            for &n in nodes.iter().filter(|&&n| arena.is_element(n)) {
                self.node_moved(arena, n);
            }
        }
        if !self.has_relative || self.restyle_all {
            return;
        }
        self.restyle_all = nodes.iter().any(|&n| (self.relative_structure || self.under_host_has(arena, n)) && self.styles_tree_of(arena, n));
        if self.restyle_all || self.relative_structure {
            return;
        }
        let among = nodes.iter().copied().collect();
        for &n in nodes {
            if arena.is_element(n) && arena.parent_of(n).is_some() {
                self.invalidate_relative_for_insertion(arena, n, &among);
            }
        }
    }

    // `parent`'s children changed (an insertion, a removal, a text node's data): what its children's selectors
    // depend on is in the flags matching left on it — a structural pseudo-class or a sibling combinator somewhere
    // restyles the children, `:empty` the parent itself — and a child that has never been styled is styled when the
    // parent is next visited. A shadow root's are its host's flat-tree children; a document's is the root, which
    // restyles everything.
    pub(crate) fn children_changed(&mut self, arena: &RealmArena, parent: NodeId, from: usize) {
        self.guarded(|engine| engine.children_changed_unguarded(arena, parent, from));
    }
    fn children_changed_unguarded(&mut self, arena: &RealmArena, parent: NodeId, from: usize) {
        let Some(p) = arena.get(parent) else { return };
        self.restyle_picture_images(arena, parent);
        self.restyle_quirky_margins(arena, parent, from);
        if p.kind == NodeKind::Document {
            self.restyle_all |= self.doc == Some(parent);
            return;
        }
        in_arena(arena, self, || {
            let flags = arena.existing_style_slot(parent).or_else(|| p.style.get().map(|b| &**b)).map(|s| s.selector_flags.get());
            // The children a selector that read their place among their siblings matches otherwise now, styled again with
            // their subtrees: every one, where a selector counted them or read the first or the last (`:nth-child()`,
            // `:last-child`…), or the ones from the change on, where one read only their earlier siblings (`+`, `~`) —
            // as Firefox's `RestyleForInsertOrChange` and `RestyleForRemove` restyle the siblings after the change.
            let flags = flags.unwrap_or_else(ElementSelectorFlags::empty);
            let every = flags.intersects(
                ElementSelectorFlags::HAS_SLOW_SELECTOR
                    | ElementSelectorFlags::HAS_SLOW_SELECTOR_NTH
                    | ElementSelectorFlags::HAS_SLOW_SELECTOR_NTH_OF
                    | ElementSelectorFlags::HAS_EDGE_CHILD_SELECTOR,
            );
            let restyled = match (every, flags.contains(ElementSelectorFlags::HAS_SLOW_SELECTOR_LATER_SIBLINGS)) {
                (true, _) => &p.children[..],
                (false, true) => &p.children[from.min(p.children.len())..],
                (false, false) => &[][..],
            };
            let restyle_children = || {
                for &c in restyled.iter().filter(|&&c| arena.is_element(c)) {
                    hint_element(StyleNode::new(arena, c), RestyleHint::restyle_subtree());
                }
            };
            // (…an `:empty` read of it restyles only where the change FLIPPED what it read: a row appended to a list that
            // already had rows changes nothing an `:empty` selector saw — Firefox's `RestyleForEmptyChange` is posted
            // on a flip alone. One never seen empty or not is taken as flipped.)
            let restyle_self = flags.contains(ElementSelectorFlags::HAS_EMPTY_SELECTOR)
                && arena.existing_style_slot(parent).is_none_or(|s| s.styled_empty.get() != Some(arena.is_empty(parent)));
            if p.kind == NodeKind::Element {
                let Some(slot) = arena.existing_style_slot(parent) else { return };
                if unsafe { &*slot.data.get() }.is_none() {
                    return;
                }
                restyle_children();
                let el = StyleNode::new(arena, parent);
                // …an emptiness a DESCENDANT's selector read too (`:empty p`, and a shadow tree's `:host(:empty) p`): its
                // whole subtree, as Firefox's `RestyleForEmptyChange` posts it.
                if restyle_self {
                    hint_element(el, RestyleHint::restyle_subtree());
                }
                mark_ancestors_dirty(el);
                unsafe { el.set_dirty_descendants() };
                // (…a `<details>`'s in the box of its content)
                for content in p.element_backed_boxes().filter(|&b| arena.existing_style_slot(b).is_some()) {
                    unsafe { el.at(content).set_dirty_descendants() };
                }
                // …and when its emptiness can have changed under a sibling combinator (`.e:empty + .t`), the siblings
                // after it, whose matching read it (Firefox's `RestyleForEmptyChange`).
                if restyle_self {
                    restyle_later_siblings(arena, parent);
                }
            } else if let Some(host) = p.host.filter(|&h| arena.existing_style_slot(h).is_some()) {
                // A shadow root: its top-level children are the host's flat-tree children.
                restyle_children();
                let host = StyleNode::new(arena, host);
                mark_ancestors_dirty(host);
                unsafe { host.set_dirty_descendants() };
            }
        });
        // (…what a `:has()` sees of the elements that came or went is `nodes_inserted`'s and `node_left`'s)
        self.restyle_all |=
            self.has_relative && (self.relative_structure || self.under_host_has(arena, parent)) && self.styles_tree_of(arena, parent);
    }

    // `id` leaves where it was — out of the document, out of its slot, or on its way somewhere else — and its subtree's
    // styles go with it (Firefox clears them on unbind): what it is styled as next is decided where it lands. The
    // `:has()` anchors that searched it see it go first, while it still stands where they searched it.
    pub(crate) fn node_left(&mut self, arena: &RealmArena, id: NodeId) {
        self.guarded(|engine| engine.node_left_unguarded(arena, id));
    }
    fn node_left_unguarded(&mut self, arena: &RealmArena, id: NodeId) {
        if self.has_relative && !self.restyle_all && arena.is_element(id) && arena.parent_of(id).is_some() {
            self.invalidate_relative_for_pending(arena, id);
            self.invalidate_relative_for_removal(arena, id);
        }
        // (…but those of one `moveBefore` moves stay with it, for what it is styled as next to transition from: `node_moved`)
        if !arena.moving {
            self.forget_styles(arena, id);
        }
    }
    // Where a move put `id`: styled again with its subtree — or not at all, where its parent is no box of the flat tree's.
    fn node_moved(&mut self, arena: &RealmArena, id: NodeId) {
        let shown = in_arena(arena, self, || {
            let el = StyleNode::new(arena, id);
            let around = TElement::traversal_parent(&el).and_then(|around| primary_style(arena, around.id));
            let shown = around.is_some_and(|style| !style.get_box().clone_display().is_none());
            if shown {
                hint_element(el, RestyleHint::restyle_subtree());
            }
            shown
        });
        if !shown {
            self.forget_styles(arena, id);
        }
    }
    fn forget_styles(&mut self, arena: &RealmArena, id: NodeId) {
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            let Some(node) = arena.get(n) else { continue };
            if let Some(slot) = node.style.get() {
                unsafe { *slot.data.get() = None };
                slot.dirty_descendants.set(false);
                slot.selector_flags.set(ElementSelectorFlags::empty());
                if slot.has_snapshot.replace(false) {
                    self.snapshots.remove(&OpaqueNode(opaque_bits(n)));
                }
            }
            stack.extend(node.children.iter().copied());
            stack.extend(node.shadow_root);
            stack.extend(node.element_backed_boxes());
        }
    }

    // What the dynamic view transition style sheet says of `id`, a box of its tree, changed.
    pub(crate) fn transition_rules_changed(&mut self, arena: &RealmArena, id: NodeId) {
        self.guarded(|engine| in_arena(arena, engine, || hint_element(StyleNode::new(arena, id), RestyleHint::RESTYLE_SELF)));
    }
    // CSS View Transitions 2 "resolve the @view-transition rule": the types the last one of the document gives its
    // cross-document transitions — None where there is none, or it has `navigation: none` — as of the last flush.
    pub(crate) fn view_transition_rule(&self) -> Option<Vec<String>> {
        let rule = self.stylist.last_view_transition_rule()?;
        let auto = rule.descriptors.navigation.as_ref().is_some_and(|n| *n == style::stylesheets::view_transition_rule::NavigationType::Auto);
        auto.then(|| rule.descriptors.types.iter().flat_map(|types| types.iter()).map(|ty| ty.0.to_string()).collect())
    }
    // The declarations `css` of that sheet's.
    fn dynamic_rules(&self, css: &str) -> Arc<Locked<PropertyDeclarationBlock>> {
        Arc::new(self.lock.wrap(parse_style_attribute(css, &self.url, None, self.quirks, CssRuleType::Style)))
    }

    // `id` gained or lost a custom state (`:state()`), which no snapshot records: it and everything a combinator can
    // reach from it — its parent's children — are styled again.
    pub(crate) fn custom_states_changed(&mut self, arena: &RealmArena, id: NodeId) {
        self.guarded(|engine| engine.custom_states_changed_unguarded(arena, id));
    }
    fn custom_states_changed_unguarded(&mut self, arena: &RealmArena, id: NodeId) {
        in_arena(arena, self, || {
            let el = StyleNode::new(arena, id);
            match TElement::traversal_parent(&el) {
                Some(p) => hint_element(p, RestyleHint::restyle_subtree()),
                None => hint_element(el, RestyleHint::restyle_subtree()),
            }
        });
        self.restyle_all |= self.has_relative && self.styles_tree_of(arena, id);
    }

    // `host` has a shadow root now: its light children leave the flat tree (a slot may take them back, and style them
    // then), and what it renders is its shadow tree.
    pub(crate) fn shadow_attached(&mut self, arena: &RealmArena, host: NodeId) {
        self.guarded(|engine| engine.shadow_attached_unguarded(arena, host));
    }
    fn shadow_attached_unguarded(&mut self, arena: &RealmArena, host: NodeId) {
        let Some(node) = arena.get(host) else { return };
        for &c in &node.children {
            self.node_left(arena, c);
        }
        in_arena(arena, self, || {
            if arena.existing_style_slot(host).is_some() {
                let h = StyleNode::new(arena, host);
                hint_element(h, RestyleHint::restyle_subtree());
                unsafe { h.set_dirty_descendants() };
            }
        });
        self.restyle_all |= self.has_relative && self.styles_tree_of(arena, host);
    }

    // `slot`'s assigned nodes changed (the ones that came or went have left where they were, `node_left`): its
    // flat-tree children are new.
    pub(crate) fn slot_assignment_changed(&mut self, arena: &RealmArena, slot: NodeId) {
        self.guarded(|engine| engine.slot_assignment_changed_unguarded(arena, slot));
    }
    fn slot_assignment_changed_unguarded(&mut self, arena: &RealmArena, slot: NodeId) {
        in_arena(arena, self, || {
            if arena.existing_style_slot(slot).is_some() {
                let s = StyleNode::new(arena, slot);
                hint_element(s, RestyleHint::restyle_subtree());
                unsafe { s.set_dirty_descendants() };
            }
        });
        self.restyle_all |= self.has_relative && self.styles_tree_of(arena, slot);
    }

    // The style of the box `id`'s box sits in: its flat-tree parent's, looking through any that is `display:
    // contents` and generates no box of its own.
    fn box_parent_style(&self, arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
        in_arena(arena, self, || {
            let mut cur = TElement::traversal_parent(&StyleNode::new(arena, id));
            while let Some(p) = cur {
                let style = primary_style(arena, p.id)?;
                if !style.get_box().clone_display().is_contents() {
                    return Some(style);
                }
                cur = TElement::traversal_parent(&p);
            }
            None
        })
    }

    // Whether `id` has a box: neither it nor an ancestor is `display: none`, nor is it `contents`.
    fn generates_box(&self, arena: &RealmArena, id: NodeId) -> bool {
        primary_style(arena, id).is_some_and(|style| !style.get_box().clone_display().is_contents()) && self.displayed(arena, id)
    }
    // …and whether neither it nor anything it is in is `display: none`.
    fn displayed(&self, arena: &RealmArena, id: NodeId) -> bool {
        in_arena(arena, self, || {
            let mut chain = std::iter::successors(Some(StyleNode::new(arena, id)), TElement::traversal_parent);
            chain.all(|el| primary_style(arena, el.id).is_some_and(|style| !style.get_box().clone_display().is_none()))
        })
    }

    // Run a change hook, catching a panic (a bug) where it would unwind into V8's callback frame and abort the process:
    // the engine is marked `poisoned`, and the next style op drops it.
    fn guarded(&mut self, hook: impl FnOnce(&mut StyleEngine)) {
        if self.poisoned {
            return;
        }
        let this = &mut *self;
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || hook(this))).is_err() {
            self.poisoned = true;
        }
    }

    pub(crate) fn poisoned(&self) -> bool {
        self.poisoned
    }

    pub(crate) fn verifies(&self) -> bool {
        self.verify
    }

    // Whether a style flush at `now_ms` has nothing to do: the document styled as it stands, its animations at that time.
    pub(crate) fn flushed(&self, arena: &RealmArena, now_ms: f64) -> bool {
        !self.changed_since_styled(arena) && self.animated_to(now_ms) && self.in_unrendered_frame == arena.window_viewport.unrendered()
    }
    // …whether the document changed since it was last styled, whatever its animations' time.
    pub(crate) fn changed_since_styled(&self, arena: &RealmArena) -> bool {
        self.styled != Some(arena.mutations)
    }
    // …the second half: its animations at `now_ms`, whatever was written since — in any realm of the arena, whose writes
    // `mutations` counts all together.
    pub(crate) fn animated_to(&self, now_ms: f64) -> bool {
        now_ms == self.clock && (self.containers.settling || !self.containers.owes_animations.get())
    }

    // A style flush at `now_ms` on the page's clock: the animations move to it and the document is styled as it
    // stands, which starts, updates and cancels them as their styles say. The events every state change owes wait,
    // in the order they happened, for the rendering update to take them.
    pub(crate) fn flush(&mut self, arena: &RealmArena, now_ms: f64) {
        // (Nothing moved — neither the clock nor the document — nothing to do: the read that asks is a hot path.)
        if self.flushed(arena, now_ms) {
            return;
        }
        self.advance_to(arena, now_ms);
        arena.settle_content();
        // (Keyframes a change made stale are computed before the traversal it restyles: their values are what that
        // traversal's before-change and after-change styles hold, so an animation starting starts no transition.)
        self.compute_effects(arena);
        self.ensure_styled(arena);
        self.style_by_smil(arena);
        // (…the styles of a document being settled are no change its animations see: container_queries.rs)
        self.containers.owes_animations.set(self.containers.settling);
        if self.containers.settling {
            return;
        }
        self.update_animations(arena);
        self.compute_effects(arena);
        // (…which moved the root's font, and a container condition is in `rem`, or displayed an element whose descendants
        // are styled now — and may be animated so themselves: `traverse_animated`)
        for _ in 0..VALUES_ROUNDS {
            if self.styled.is_some() {
                break;
            }
            self.ensure_styled(arena);
            self.style_by_smil(arena);
            self.update_animations(arena);
            self.compute_effects(arena);
        }
        // (…but not for a frame's sake, whose viewport this lays out as the rendering update comes to its animations)
        if !arena.event_loop.animates_another(arena.cur) {
            self.web_animations.complete_transitions();
        }
        self.note_shown_by_animation(arena);
        // (…and what this made of its boxes that skip their contents)
        arena.settle_content();
    }

    // What SVG's animation elements style, styled so — and again what is of a style that this moved: an element's in another.
    fn style_by_smil(&mut self, arena: &RealmArena) {
        for _ in 0..VALUES_ROUNDS {
            if !self.restyle_by_smil(arena) {
                break;
            }
            self.ensure_styled(arena);
        }
    }

    // The containers `moved` are another size, or in another scroll state, than their contents were styled with: those are
    // styled again.
    pub(crate) fn containers_moved(&mut self, arena: &RealmArena, moved: &[NodeId]) {
        if moved.is_empty() {
            return;
        }
        in_arena(arena, self, || {
            for &id in moved {
                hint_element(StyleNode::new(arena, id), RestyleHint::restyle_subtree());
            }
        });
        self.styled = None;
        self.containers.unsettle();
    }

    // What `commitStyles()` writes for animation `id`: the values of the model's effect stack up to it, for the properties its
    // effect animates — each keyframe in units of the font, or of a variable, that stack gives the element and not of what an
    // animation above makes of it (§5.3.2: the font a value goes by "is determined by the effect value for font-size", which here
    // is that stack's; Chrome, where Firefox goes by the element's own but for a finished animation).
    pub(crate) fn committed_values(&self, arena: &RealmArena, id: waapi::AnimationId) -> Vec<AnimationValue> {
        let model = &self.web_animations;
        let stack = model.stack_up_to(id, &|a, b| tree_order(arena, a, b));
        let Some((_, effect)) = stack.last() else { return Vec::new() };
        let mut recomputed = rustc_hash::FxHashMap::default();
        let mut values = model.committed_values(id, &stack, &recomputed);
        let relative = |e: &waapi::Effect| e.computed_from.as_ref().is_some_and(|from| from.font_relative);
        // (…a value of one of a property the font goes by, its `line-height`, moving the next)
        for _ in stack.iter().filter(|(_, e)| relative(e)) {
            let Some(style) = effect.target.as_ref().and_then(|target| self.style_animated_by(arena, target, &values)) else { break };
            let of = stack.iter().filter(|(_, e)| relative(e));
            recomputed = of.filter_map(|&(at, e)| Some((at, self.compute_keyframes(arena, e, style.clone())?.0))).collect();
            let was = std::mem::replace(&mut values, model.committed_values(id, &stack, &recomputed));
            if was == values {
                break;
            }
        }
        let animated = effect.computed.iter().flat_map(|computed| &computed.properties);
        animated.filter_map(|(property, ..)| values.get(property).cloned()).collect()
    }

    // What `getAnimations()` reports: the relevant animations targeting `of` itself — an element, not its pseudo-elements, or
    // the one of them named — with `subtree`, those targeting an element's pseudo-elements and its descendants too, in its own tree — a shadow tree's are its
    // shadow root's, not its host's document's ("the relevant animations for a subtree") — in composite order.
    pub(crate) fn relevant_animations(&self, arena: &RealmArena, of: &waapi::Target, subtree: bool) -> Vec<waapi::AnimationId> {
        let order = |a, b| tree_order(arena, a, b);
        let within = |root: NodeId, node: NodeId| {
            let mut cur = Some(node);
            while let Some(c) = cur {
                if c == root {
                    return true;
                }
                cur = arena.get(c).and_then(|n| n.parent);
            }
            false
        };
        // (…none of a pseudo-element gone with the view transition whose tree it was in: Chrome and Firefox)
        let gone = |t: &waapi::Target| t.pseudo.as_ref().is_some_and(|pseudo| in_view_transition(pseudo) && backing_box(arena, t.node, pseudo).is_none());
        if subtree && of.pseudo.is_none() {
            self.web_animations.relevant_animations(|t| within(of.node, t.node) && !gone(t), &order)
        } else {
            self.web_animations.relevant_animations(|t| t == of && !gone(t), &order)
        }
    }

    // `ids` sorted in composite order.
    pub(crate) fn in_composite_order(&self, arena: &RealmArena, mut ids: Vec<waapi::AnimationId>) -> Vec<waapi::AnimationId> {
        let model = &self.web_animations;
        ids.retain(|id| model.animations.contains_key(id));
        ids.sort_by(|&x, &y| model.composite_order(x, y, &|a, b| tree_order(arena, a, b)));
        ids
    }

    // The properties the animations on `element` itself set, as their keyframes declare them (a shorthand expanded)
    // and under the names of the shorthands those are part of — what `reconcile_animated` keeps of an animated element,
    // whose longhand can be the engine's shorthand: `white-space`, `vertical-align`.
    pub(crate) fn animated_properties(&self, element: NodeId) -> Vec<String> {
        let guard = self.lock.read();
        let mut out: Vec<String> = Vec::new();
        for effect in self.effects_on(element) {
            for keyframe in &effect.keyframes {
                for declaration in keyframe.block.read_with(&guard).declarations() {
                    for name in names_of(declaration.id()) {
                        if !out.iter().any(|n| *n == name) {
                            out.push(name.into_owned());
                        }
                    }
                }
            }
        }
        out
    }
    // Whether an animation sets a transform, as of the last look (`reconcile_animated`).
    pub(crate) fn animates_transform(&self) -> bool {
        self.animated.values().flatten().any(|name| matches!(name.as_str(), "transform" | "translate" | "rotate" | "scale") || name.starts_with("offset-"))
    }
    // What the animations on each element of `ids` set, looked at again — after an animation made, sought, paused, let go,
    // its effect, keyframes or target changed, a CSS animation or transition — and whether one of them newly animates a
    // custom property, `display` or `visibility`: what reaches what is keyed on the whole rule set (a `var()` a
    // descendant reads; the rendered text). (…the entries of elements freed since let go of as they double, not at every
    // look: a page animating its elements one by one would pay for all of them each time)
    // …and, of `ids`, those whose animations set — or set until now — something a layout reads: an element whose
    // animations only paint (a button's colour transition) moves no box (`paint_only_property`).
    pub(crate) fn reconcile_animated(&mut self, arena: &RealmArena, ids: &[NodeId]) -> (bool, Vec<NodeId>) {
        let rekeys = |p: &String| p.starts_with("--") || p == "display" || p == "visibility";
        let mut moved = false;
        let mut laid_out = Vec::new();
        for &id in ids {
            let now = self.animated_properties(id);
            let was = self.animated.get(&id);
            moved |= now.iter().any(|p| rekeys(p) && !was.is_some_and(|w| w.contains(p)));
            // (…by their longhands: a shorthand is among the names only for a longhand of it that is)
            let longhand = |p: &&String| PropertyId::parse_enabled_for_all_content(p).map_or(true, |id| id.as_shorthand().is_err());
            if now.iter().chain(was.into_iter().flatten()).filter(longhand).any(|p| !paint_only_property(p)) {
                laid_out.push(id);
            }
            if now.is_empty() {
                self.animated.remove(&id);
            } else {
                self.animated.insert(id, now);
            }
        }
        if self.animated.len() > 2 * self.animated_pruned.max(8) {
            self.animated.retain(|&id, _| arena.get(id).is_some());
            self.animated_pruned = self.animated.len();
        }
        (moved, laid_out)
    }

    // Whether an animation on `element` itself that sets one of `properties` is relevant (current, or in effect), and
    // whether one is in effect.
    pub(crate) fn animation_activity(&self, element: NodeId, properties: &[String]) -> (bool, bool) {
        let model = &self.web_animations;
        let guard = self.lock.read();
        let (mut relevant, mut in_effect) = (false, false);
        for effect in self.effects_on(element) {
            let sets = effect.keyframes.iter().any(|k| {
                k.block
                    .read_with(&guard)
                    .declarations()
                    .iter()
                    .any(|d| names_of(d.id()).any(|name| properties.iter().any(|p| *p == name)))
            });
            let Some(animation) = effect.animation.filter(|_| sets) else { continue };
            relevant |= model.relevant(animation);
            in_effect |= model.computed_timing_of(effect).is_some_and(|t| t.progress.is_some());
        }
        (relevant, in_effect)
    }

    // The effects played by an animation that target `element` itself.
    fn effects_on(&self, element: NodeId) -> impl Iterator<Item = &waapi::Effect> {
        self.web_animations.effects_targeting(&waapi::Target { node: element, pseudo: None }).filter(|e| e.animation.is_some())
    }

    // An effect's keyframes as `getKeyframes()` reports them: each one's offset, easing and composite (None: the
    // effect's), and its declarations serialized — a CSS animation's as the rule has them, but one of a `var()`, an `attr()`
    // or an `env()` by what it comes to on the target (Chrome 159 and Firefox 162, 2026-12-28: Chrome's the computed value of
    // every one, Firefox's of none, only the references replaced), but a custom property's (Firefox's, Chrome leaving it out).
    pub(crate) fn keyframes_text(&self, arena: &RealmArena, effect: waapi::EffectId) -> Vec<KeyframeText> {
        let Some(effect) = self.web_animations.effects.get(&effect) else { return Vec::new() };
        let style = effect.target.as_ref().and_then(|target| self.effect_target_style(arena, target));
        let writing_mode = style.as_ref().map_or_else(WritingMode::empty, |style| style.writing_mode);
        let guard = self.lock.read();
        let animation = effect.animation.and_then(|id| self.web_animations.animations.get(&id));
        // (…a keyframe of a timeline range nowhere from when the subject of the timeline is not rendered on)
        let subject = animation.and_then(|a| self.web_animations.subject_of(a));
        let gone = subject.is_some_and(|subject| !is_rendered(arena, &self.lazy_styles, subject));
        let place = |offset: waapi::Offset, was: bool| match (offset, animation) {
            (waapi::Offset::At(offset), _) => Some(offset),
            (_, Some(a)) if was || !gone => self.web_animations.offset_of(a, offset, was),
            _ => None,
        };
        let mut frames: Vec<KeyframeText> = effect
            .keyframes
            .iter()
            .enumerate()
            .map(|(index, k)| {
                // (…a script's keyframe as it wrote it, each value serialized as a declaration's is)
                if let Some(w) = &k.written {
                    let easing = w.easing.clone().unwrap_or_else(|| "linear".to_owned());
                    let value = |name: &str, value: &str| crate::cssom_decl::serialized(name, value).unwrap_or_else(|| value.to_owned());
                    let declared = w.declared.iter().map(|(name, written)| (name.clone(), value(name, written))).collect();
                    return KeyframeText { offset: w.offset, computed: place(k.offset, false), easing, composite: w.composite.clone(), declarations: declared };
                }
                let easing = k.easing.as_ref().map_or_else(|| "linear".to_owned(), style_traits::ToCss::to_css_string);
                let composite = k.composite.map(|c| {
                    match c {
                        waapi::CompositeOperation::Replace => "replace",
                        waapi::CompositeOperation::Add => "add",
                        waapi::CompositeOperation::Accumulate => "accumulate",
                    }
                    .to_owned()
                });
                let mut declarations: Vec<(String, String)> = Vec::new();
                for declaration in keyframe_declarations(k.block.read_with(&guard), writing_mode) {
                    let name = declaration.id().name().to_string();
                    declarations.retain(|(declared, _)| *declared != name);
                    let referring = matches!(declaration, PropertyDeclaration::WithVariables(_));
                    let value = effect.computed.as_ref().filter(|_| referring && style.is_some()).and_then(|computed| computed.value_of(index, declaration.id()));
                    declarations.push((name, declaration_text(value.map(AnimationValue::uncompute).as_ref().unwrap_or(&declaration))));
                }
                KeyframeText { offset: Some(k.offset), computed: place(k.offset, false), easing, composite, declarations }
            })
            .collect();
        if let (Some(easing), Some(target)) = (&effect.implicit_easing, &effect.target) {
            let base = style.as_ref().map(|style| self.base_style(arena, target, style));
            self.fill_keyframes(arena, effect, base.as_deref(), writing_mode, &style_traits::ToCss::to_css_string(easing), |offset| place(offset, true), &mut frames);
        }
        frames
    }
    // …a CSS animation's having at 0 or before it, and at 1 or after it, every property it animates: the target's own computed
    // value — `base` its style; none of one with no style, the keyframe there all the same (Chrome) — in the keyframe there of
    // the animation's easing that composites as the effect does, or one made for it (css-animations-2 §4.2). (…of the keyframes
    // of a timeline range, those `place` has a place for, now or once)
    #[allow(clippy::too_many_arguments)]
    fn fill_keyframes(
        &self,
        arena: &RealmArena,
        effect: &waapi::Effect,
        base: Option<&ComputedValues>,
        writing_mode: WritingMode,
        easing: &str,
        place: impl Fn(waapi::Offset) -> Option<f64>,
        frames: &mut Vec<KeyframeText>,
    ) {
        let guard = self.lock.read();
        // (…each with how far its keyframes reach)
        let mut animated: Vec<(OwnedPropertyDeclarationId, [f64; 2])> = Vec::new();
        for keyframe in &effect.keyframes {
            let Some(offset) = place(keyframe.offset) else { continue };
            for declaration in keyframe_declarations(keyframe.block.read_with(&guard), writing_mode) {
                let id = declaration.id().to_owned();
                match animated.iter_mut().find(|(animated, _)| *animated == id) {
                    Some((_, [from, to])) => (*from, *to) = (from.min(offset), to.max(offset)),
                    None => animated.push((id, [offset; 2])),
                }
            }
        }
        for end in [0.0, 1.0] {
            let missing: Vec<&OwnedPropertyDeclarationId> =
                animated.iter().filter(|(_, [from, to])| if end == 0.0 { *from > 0.0 } else { *to < 1.0 }).map(|(id, _)| id).collect();
            if missing.is_empty() {
                continue;
            }
            let node = effect.target.as_ref().map(|target| target.node);
            let value = |id: &&OwnedPropertyDeclarationId| Some(declaration_text(&animation_value(arena, node?, id.as_borrowed(), base?)?.uncompute()));
            let missing: Vec<(String, String)> = missing.iter().filter_map(|id| Some((id.as_borrowed().name().to_string(), value(id)?))).collect();
            let here = Some(waapi::Offset::At(end));
            let takes = |f: &&mut KeyframeText| f.offset == here && f.easing == easing && f.composite.as_deref().is_none_or(|c| c == "replace");
            if let Some(frame) = frames.iter_mut().find(takes) {
                frame.declarations.extend(missing);
                continue;
            }
            // (…those of timeline ranges after all others)
            let after = |f: &KeyframeText| !matches!(f.offset, Some(waapi::Offset::At(at)) if at <= end);
            let at = frames.iter().position(after).unwrap_or(frames.len());
            let made = KeyframeText { offset: here, computed: Some(end), easing: easing.to_owned(), composite: Some("replace".to_owned()), declarations: missing };
            frames.insert(at, made);
        }
    }

    // Web Animations' "remove replaced animations" for the document (§5.5.2), its composite order the tree's.
    pub(crate) fn remove_replaced_animations(&mut self, arena: &RealmArena) {
        if self.web_animations.remove_replaced(&|a, b| tree_order(arena, a, b)) {
            self.styled = None;
        }
    }

    // A Web Animations op (`element.animate`, `play()`, a seek…): whatever it did, the next read styles again.
    pub(crate) fn web_animations_op<R>(&mut self, op: impl FnOnce(&mut waapi::Animations) -> R) -> R {
        self.styled = None;
        self.restyled_to.clear();
        op(&mut self.web_animations)
    }

    // The document timeline at `now`, before anything reads or moves an animation.
    pub(crate) fn timeline_to(&mut self, arena: &RealmArena, now: f64) {
        if self.web_animations.timeline_time != Some(now) {
            self.find_skipped_animations(arena);
            self.web_animations_op(|model| model.set_timeline_time(now));
        }
    }
    // The CSS animations and transitions of what the page skips now (`Animations::skipped`).
    pub(crate) fn find_skipped_animations(&mut self, arena: &RealmArena) {
        if !arena.content_visibility.may_skip() {
            self.web_animations.set_skipped(Default::default());
            return;
        }
        let model = &self.web_animations;
        let skipped = |id: &waapi::AnimationId| {
            let owner = model.animations.get(id).and_then(|a| a.css.as_ref()?.owner.as_ref());
            owner.is_some_and(|owner| owner.pseudo.is_some() && crate::rendered::skips(arena, owner.node) || crate::content_visibility::in_skipped_contents(arena, owner.node))
        };
        let skipped = model.css_by_owner.iter().filter(skipped).collect();
        self.web_animations.set_skipped(skipped);
    }

    // A script read the style of `id`: with it, on a page that may skip it, those of the CSS animations of what it is in.
    pub(crate) fn read_animations_around(&mut self, arena: &RealmArena, id: NodeId) {
        let model = &mut self.web_animations;
        if model.css_by_owner.is_empty() || !arena.content_visibility.may_skip() {
            return;
        }
        for at in crate::geometry::flat_ancestry(arena, id) {
            let read: Vec<_> = model.css_by_owner.of_node(at).collect();
            read.into_iter().for_each(|id| model.read(id));
        }
    }

    // A shorthand's value in `style`, as CSSOM's `getPropertyValue` gives it: its longhands' resolved values serialized
    // as the shorthand — None where they do not make one. …except `text-decoration`'s colour, which Chrome and Firefox
    // both leave out while it is `currentcolor` (`<del>`'s is `line-through`), however it resolves: the initial the shortest
    // serialization omits. (`text-emphasis` keeps its resolved one in both: `none rgb(0, 0, 0)`.)
    fn shorthand_value(&self, style: &ComputedValues, shorthand: ShorthandId) -> Option<String> {
        self.serialize_shorthand(shorthand, |longhand| {
            Some(if longhand == LonghandId::TextDecorationColor && style.get_text().text_decoration_color.is_currentcolor() {
                "currentcolor".to_owned()
            } else {
                declared_or_remembered(style, longhand, style.computed_value_to_string(PropertyDeclarationId::Longhand(longhand)))
            })
        })
    }
    // …and a shorthand serialized from its longhands' values as `value_of` gives each: None where one has none, or
    // they do not make one.
    pub(crate) fn serialize_shorthand(&self, shorthand: ShorthandId, mut value_of: impl FnMut(LonghandId) -> Option<String>) -> Option<String> {
        let mut block = PropertyDeclarationBlock::new();
        let mut parsed = SourcePropertyDeclaration::default();
        for longhand in shorthand.longhands() {
            let value = value_of(longhand)?;
            parse_one_declaration_into(
                &mut parsed,
                PropertyId::NonCustom(longhand.into()),
                &value,
                Origin::Author,
                &self.url,
                None,
                ParsingMode::DEFAULT,
                self.quirks,
                CssRuleType::Style,
            )
            .ok()?;
            block.extend(parsed.drain(), style::properties::Importance::Normal);
        }
        let mut out = String::new();
        block.shorthand_to_css(shorthand, &mut out).ok()?;
        (!out.is_empty()).then_some(out)
    }

    // An easing as the page wrote it (validated and made canonical by the JS side), computed; linear where it does not
    // parse.
    pub(crate) fn easing(&self, text: &str) -> ComputedTimingFunction {
        let context = ParserContext::new(
            Origin::Author,
            &self.url,
            Some(CssRuleType::Style),
            ParsingMode::DEFAULT,
            self.quirks,
            Default::default(),
            None,
            None,
            Default::default(),
        );
        let mut input = ParserInput::new(text);
        let parsed = SpecifiedTimingFunction::parse(&context, &mut Parser::new(&mut input));
        parsed.map_or(ComputedTimingFunction::Keyword(TimingKeyword::Linear), |f| f.to_computed_value_without_context())
    }

    // A keyframe's declarations, as `element.animate` gives them (property, value): each parsed as an author
    // declaration, a shorthand into its longhands, and one that does not parse left out (the JS side validated the
    // keyframes' shape, not their values). Whatever order the page wrote them in, a longhand wins over a shorthand
    // that sets it, a physical property over a logical one, and a shorthand of fewer longhands over one of more
    // (web-animations §5.3.3 "computing property values"; css-logical §4): they are taken in that order, the last
    // one taken winning.
    pub(crate) fn keyframe_block(&self, declarations: &[(String, String)]) -> Arc<Locked<PropertyDeclarationBlock>> {
        let mut ordered: Vec<(PropertyId, &str)> = declarations
            .iter()
            .filter_map(|(name, value)| Some((PropertyId::parse_enabled_for_all_content(name).ok()?, value.as_str())))
            .collect();
        ordered.sort_by_key(|(id, _)| match id.as_shorthand() {
            Ok(shorthand) => (0, !shorthand.longhands().any(|l| l.is_logical()), usize::MAX - shorthand.longhands().count()),
            Err(longhand) => (1, longhand.as_longhand().is_some_and(|l| !l.is_logical()), 0),
        });
        let mut block = PropertyDeclarationBlock::new();
        let mut parsed = SourcePropertyDeclaration::default();
        for (id, value) in ordered {
            let ok = parse_one_declaration_into(
                &mut parsed,
                id,
                value,
                Origin::Author,
                &self.url,
                None,
                ParsingMode::DEFAULT,
                self.quirks,
                CssRuleType::Keyframe,
            );
            if ok.is_ok() {
                block.extend(parsed.drain(), style::properties::Importance::Normal);
            }
        }
        Arc::new(self.lock.wrap(block))
    }

    // The style of an element of the flat tree the traversal did not style — one under a `display: none`, whose descendants no
    // traversal styles — resolved on its own, its unstyled ancestors with it, and kept nowhere (Gecko's
    // `ResolveStyleLazily`): what `getComputedStyle` reports of it, and what a script reading a hidden element's
    // style (jQuery's `.css()` on a closed dialog) asks for.
    pub(crate) fn undisplayed_style(&self, arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
        if !arena.is_element(id) || !arena.is_connected(id) || !in_flat_tree(arena, id) {
            return None;
        }
        self.resolving(arena, |context| {
            let styles = style::traversal::resolve_style(context, StyleNode::new(arena, id), RuleInclusion::All, None, None);
            Some(styles.primary().clone())
        })
    }
    // …and the one `id` has as a clone of it in a `<use>`'s shadow tree, inheriting from `parent`: the rules that match it
    // in a tree whose one child is the clone of `root` — an ancestor or a sibling of `root` itself is none of it — cascaded
    // with that style (svg_geometry.rs `instance_style`).
    pub(crate) fn inheriting_style(&self, arena: &RealmArena, id: NodeId, parent: &ComputedValues, root: NodeId) -> Option<Arc<ComputedValues>> {
        if !arena.is_element(id) {
            return None;
        }
        self.resolving(arena, |context| {
            let element = StyleNode::new(arena, id);
            struct Restore(Option<NodeId>);
            impl Drop for Restore {
                fn drop(&mut self) {
                    INSTANCE_ROOT.set(self.0);
                }
            }
            let _restore = Restore(INSTANCE_ROOT.replace(Some(root)));
            // (…the filter only rules out: the ancestors of `root` in it match nothing)
            context.thread_local.bloom_filter.clear();
            if let Some(around) = TElement::traversal_parent(&element) {
                context.thread_local.bloom_filter.rebuild(around);
                context.thread_local.bloom_filter.push(around);
            }
            let mut resolver = StyleResolverForElement::new(element, context, RuleInclusion::All, PseudoElementResolution::IfApplicable);
            Some(resolver.resolve_primary_style(Some(parent), Some(parent)).style.0)
        })
    }
    // `resolve` run in a context of this engine's styles, as a traversal of the document has.
    fn resolving<'a, R>(&self, arena: &'a RealmArena, resolve: impl FnOnce(&mut StyleContext<StyleNode<'a>>) -> R) -> R {
        in_arena(arena, self, || {
            let guard = self.lock.read();
            let shared = self.context(&guard, TraversalFlags::empty());
            let mut thread_local = ThreadLocalStyleContext::new();
            resolve(&mut StyleContext { shared: &shared, thread_local: &mut thread_local })
        })
    }

    // Whether `target` is rendered by its style WITHOUT the animations and transitions origins: what its CSS animations
    // are terminated by (css-animations-2 §2.1: "display … none … would compute to none ignoring the Transitions and
    // Animations origins" — an animation whose keyframe makes it `display: none` terminates none of them; WPT
    // display-none-to-display-block-dont-cancel). Both are asked: one its animated style renders terminates none.
    fn rendered_unanimated(&self, arena: &RealmArena, target: &waapi::Target) -> bool {
        if arena.window_viewport.unrendered() {
            return false;
        }
        if is_rendered(arena, &self.lazy_styles, target) {
            return true;
        }
        let shown = |target: &waapi::Target| {
            target_style(arena, &self.lazy_styles, target).is_some_and(|style| !self.base_style(arena, target, &style).get_box().clone_display().is_none())
        };
        let element = waapi::Target { node: target.node, pseudo: None };
        shown(&element) && (target.pseudo.is_none() || shown(target))
    }

    // The style `id` has without its animations and transitions — its base style (web-animations §5.4.1), which a
    // neutral keyframe and a composite other than `replace` stand on.
    pub(crate) fn base_style(&self, arena: &RealmArena, target: &waapi::Target, style: &Arc<ComputedValues>) -> Arc<ComputedValues> {
        let rules = style.rules();
        let base_rules = self.stylist.rule_tree().remove_animation_rules(rules);
        if base_rules == *rules { style.clone() } else { self.style_of_rules(arena, target, style, base_rules) }
    }
    // …the one it has with `values` in place of what its animations show.
    fn style_animated_by(&self, arena: &RealmArena, target: &waapi::Target, values: &AnimationValueMap) -> Option<Arc<ComputedValues>> {
        let style = self.effect_target_style(arena, target)?;
        let tree = self.stylist.rule_tree();
        let base = tree.remove_animation_rules(style.rules());
        let block = Arc::new(self.lock.wrap(PropertyDeclarationBlock::from_animation_value_map(values)));
        let guard = self.lock.read();
        let level = CascadeLevel::new(CascadeOrigin::Animations);
        let rules = tree.update_rule_at_level(level, LayerOrder::root(), Some(block.borrow_arc()), &base, &StylesheetGuards::same(&guard), &mut false);
        Some(self.style_of_rules(arena, target, &style, rules.unwrap_or(base)))
    }
    // …the one `rules` give it, as it has `style`.
    fn style_of_rules(&self, arena: &RealmArena, target: &waapi::Target, style: &ComputedValues, rules: StrongRuleNode) -> Arc<ComputedValues> {
        self.resolving(arena, |context| {
            let inputs = CascadeInputs {
                rules: Some(rules),
                visited_rules: None,
                flags: style.flags.for_cascade_inputs(),
                included_cascade_flags: RuleCascadeFlags::empty(),
            };
            let mut resolver = StyleResolverForElement::new(
                StyleNode::new(arena, target.node),
                context,
                RuleInclusion::All,
                PseudoElementResolution::IfApplicable,
            );
            match (&target.pseudo, primary_style(arena, target.node)) {
                (Some(pseudo), Some(originating)) => {
                    let originating = PrimaryStyle { style: ResolvedStyle(originating), reused_via_rule_node: false };
                    resolver.cascade_style_and_visited_for_pseudo_with_default_parents(inputs, pseudo, &originating).0
                },
                _ => resolver.cascade_style_and_visited_with_default_parents(inputs).0,
            }
        })
    }

    // Whether an effect's keyframes, computed from its target's style as it was, would compute the same from the style
    // it has now: nothing they refer to beyond it, the very style it inherits from, and the same base rules and values
    // they can refer to in it — its font (`em`), color (`currentColor`), custom properties (`var()`) and writing mode
    // (logical properties).
    fn keyframe_inputs_hold(&self, arena: &RealmArena, effect: &waapi::Effect) -> bool {
        let (Some(inputs), Some(target)) = (&effect.computed_from, &effect.target) else { return false };
        let Some(style) = self.effect_target_style(arena, target).filter(|_| !inputs.contextual) else { return false };
        let same_parent = same_style(&inputs.parent, &self.target_parent_style(arena, target));
        let (was, now) = (&*inputs.style, &*style);
        let rule_tree = self.stylist.rule_tree();
        same_parent
            && rule_tree.remove_animation_rules(was.rules()) == rule_tree.remove_animation_rules(now.rules())
            && was.writing_mode == now.writing_mode
            && was.custom_properties() == now.custom_properties()
            && was.get_font() == now.get_font()
            && was.get_inherited_text() == now.get_inherited_text()
    }

    // …and whether what they refer to moved with no restyle of the target: its parent's values (one of a property that does
    // not inherit restyles no child), or a custom property or the font of its own that an animation sets.
    fn keyframe_inputs_moved(&self, arena: &RealmArena, effect: &waapi::Effect) -> bool {
        let (Some(inputs), Some(target)) = (&effect.computed_from, &effect.target) else { return false };
        let parent_moved = || !same_style(&inputs.parent, &self.target_parent_style(arena, target));
        let variables_moved = || {
            let Some(now) = self.effect_target_style(arena, target) else { return false };
            let value = |style: &ComputedValues, name| style.custom_properties().get(self.registration_of(name), name).cloned();
            !Arc::ptr_eq(&inputs.style, &now) && inputs.variables.iter().any(|name| value(&inputs.style, name) != value(&now, name))
        };
        let font_moved = || self.effect_target_style(arena, target).is_some_and(|now| now.get_font() != inputs.style.get_font());
        inputs.contextual && parent_moved() || !inputs.variables.is_empty() && variables_moved() || inputs.font_relative && font_moved()
    }

    // A keyframe's declaration of a registered custom property with its `var()`s replaced, for its value to be one of the
    // syntax, which can be interpolated: None for any other declaration. One that cannot be, or that `refers_back` to the
    // property it sets, is as good as `unset`.
    fn substituted(
        &self,
        declaration: &PropertyDeclaration,
        context: &Context,
        attributes: &mut AttributeTracker,
        mut refers_back: impl FnMut(&Atom, &VariableValue) -> bool,
    ) -> Option<PropertyDeclaration> {
        let PropertyDeclaration::Custom(custom) = declaration else { return None };
        let CustomDeclarationValue::Unparsed(value) = &custom.value else { return None };
        if !value.has_references() || self.registration_of(&custom.name).is_universal() {
            return None;
        }
        let functions = context.builder.substitution_functions();
        let result = match refers_back(&custom.name, value) {
            true => Err(()),
            false => style::custom_properties::substitute(value, functions, &self.stylist, context, attributes),
        };
        let value = result.ok().and_then(|result| {
            let mut input = ParserInput::new(&result.css);
            let parsed = style::custom_properties::SpecifiedValue::parse(&mut Parser::new(&mut input), None, &value.url_data);
            parsed.ok().map(|parsed| CustomDeclarationValue::Unparsed(Arc::new(parsed)))
        });
        Some(PropertyDeclaration::Custom(CustomDeclaration {
            name: custom.name.clone(),
            value: value.unwrap_or(CustomDeclarationValue::CSSWideKeyword(CSSWideKeyword::Unset)),
        }))
    }
    // What the custom properties of `target` are made of by the animations that show in it.
    fn animated_variables<'a>(
        &'a self,
        arena: &RealmArena,
        target: &waapi::Target,
        guard: &'a SharedRwLockReadGuard,
    ) -> rustc_hash::FxHashMap<&'a Atom, AnimatedVariable<'a>> {
        let mut variables: rustc_hash::FxHashMap<&Atom, AnimatedVariable> = Default::default();
        for effect in self.web_animations.effects_shown(target, &|a, b| tree_order(arena, a, b)) {
            let mut of_effect: rustc_hash::FxHashMap<&Atom, (AnimatedVariable, bool, bool)> = Default::default();
            for keyframe in &effect.keyframes {
                let replaces = keyframe.composite.unwrap_or(effect.composite) == waapi::CompositeOperation::Replace;
                for declaration in keyframe.block.read_with(guard).declarations() {
                    let PropertyDeclaration::Custom(custom) = declaration else { continue };
                    let (variable, from, to) = of_effect.entry(&custom.name).or_default();
                    if let CustomDeclarationValue::Unparsed(value) = &custom.value {
                        variable.values.push(value);
                    }
                    *from |= replaces && keyframe.offset == waapi::Offset::At(0.0);
                    *to |= replaces && keyframe.offset == waapi::Offset::At(1.0);
                }
            }
            for (name, (variable, from, to)) in of_effect {
                let below = variables.entry(name).or_default();
                if !below.replaced {
                    below.values.extend(variable.values);
                    below.replaced = from && to;
                }
            }
        }
        variables
    }
    // Whether `value`, a keyframe's of the custom property `name`, comes back to it through the `var()`s of what the
    // properties it refers to are made of: the animations that show in the element, and under them what the rules of `base`,
    // its style without them, declare. A fallback counts where `style` has no value it stands in for (Chrome and Firefox).
    fn refers_back(
        &self,
        name: &Atom,
        value: &VariableValue,
        animated: &rustc_hash::FxHashMap<&Atom, AnimatedVariable>,
        style: &ComputedValues,
        base: &ComputedValues,
        guard: &SharedRwLockReadGuard,
    ) -> bool {
        let missing = |name: &Atom| {
            let registration = self.registration_of(name);
            registration.is_universal() && style.custom_properties().get(registration, name).is_none()
        };
        let mut reached = Vec::new();
        let mut seen: rustc_hash::FxHashSet<Atom> = Default::default();
        let mut reach = |value: &VariableValue, reached: &mut Vec<Atom>| {
            each_variable(&value.references, &missing, &mut |name| {
                if seen.insert(name.clone()) {
                    reached.push(name.clone());
                }
            });
        };
        reach(value, &mut reached);
        while let Some(variable) = reached.pop() {
            if variable == *name {
                return true;
            }
            let animated = animated.get(&variable);
            animated.into_iter().flat_map(|a| &a.values).for_each(|value| reach(value, &mut reached));
            if !animated.is_some_and(|a| a.replaced) {
                if let Some(CustomDeclarationValue::Unparsed(value)) = declared_variable(base, &variable, guard) {
                    reach(value, &mut reached);
                }
            }
        }
        false
    }

    // What a hundredth of the viewport and of the query containers of element `el`, styled so, is.
    pub(crate) fn area_units(&self, arena: &RealmArena, el: NodeId, style: &ComputedValues) -> crate::cssom_decl::AreaUnits {
        use style::values::computed::ToComputedValue;
        use style::values::specified::length::{LengthUnit::*, NoCalcLength};
        in_arena(arena, self, || {
            let builder = StyleBuilder::for_derived_style(self.stylist.device(), Some(&self.stylist), style, None);
            let mut conditions = RuleCacheConditions::default();
            let mut counting = TreeCountingCaches::default();
            let sizes = ContainerSizeQuery::for_element(StyleNode::new(arena, el), None, false);
            let context = Context::new(builder, self.quirks, &mut conditions, sizes, RuleCascadeFlags::empty(), &DummyElementContext, &mut counting);
            let px = |unit| f64::from(NoCalcLength::new(unit, 100.0).to_computed_value(&context).px()) / 100.0;
            crate::cssom_decl::AreaUnits { viewport: [Vw, Vh, Vi, Vb].map(px), container: [Cqw, Cqh, Cqi, Cqb].map(px) }
        })
    }

    // An effect's keyframes as values of its target (web-animations §5.3.3 "computing property values"): computed
    // in the target's base style, with its parent's to inherit from — a pseudo-element's parent being its originating
    // element — but for what its animations give it that a value goes by: its font, for its `em`s (§5.3.2's example;
    // Chrome, where Firefox has the font it has without them), and its custom properties, for its `var()`s. And what they
    // were computed from; None for no target.
    fn compute_keyframes(
        &self,
        arena: &RealmArena,
        effect: &waapi::Effect,
        style: Arc<ComputedValues>,
    ) -> Option<(waapi::ComputedKeyframes, waapi::KeyframeInputs)> {
        let target = effect.target.as_ref()?;
        let base = self.base_style(arena, target, &style);
        let parent = self.target_parent_style(arena, target);
        let (computed, refers) = self.with_value_context(arena, target, &base, &style, |context| {
            let guard = self.lock.read();
            let mut computed = waapi::ComputedKeyframes::default();
            let mut refers = KeyframeReferences::default();
            let animated = std::cell::OnceCell::new();
            let element = StyleNode::new(arena, target.node);
            for (index, keyframe) in effect.keyframes.iter().enumerate() {
                let block = keyframe.block.read_with(&guard);
                block.declarations().iter().for_each(|declaration| refers.add_those_of(declaration, block));
                for value in refers.attributed.drain(..) {
                    take_attributes(&value, &element, &mut context.builder.substitution_functions.attributes);
                }
                // (Each value is of the physical property the target's writing mode maps it to: one keyframe that sets a
                // property twice — logical and physical — sets it to the value declared last.)
                let mut values: Vec<AnimationValue> = Vec::new();
                for declaration in block.normal_declaration_iter() {
                    let mut attributes = AttributeTracker::new(&element);
                    let substituted = self.substituted(declaration, context, &mut attributes, |name, value| {
                        let animated = animated.get_or_init(|| self.animated_variables(arena, target, &guard));
                        let back = self.refers_back(name, value, animated, &style, &base, &guard);
                        // (…until another effect of the target's goes, which moves no value of it)
                        refers.beyond |= back;
                        back
                    });
                    let declaration = substituted.as_ref().unwrap_or(declaration);
                    let initial = self.stylist.device().default_computed_values();
                    let value = AnimationValue::from_declaration(declaration, context, &base, initial, &mut attributes);
                    let Some(value) = value else { continue };
                    values.retain(|v| v.id() != value.id());
                    values.push(value);
                }
                for value in values {
                    let id = value.id().to_owned();
                    let frame = waapi::ComputedFrame {
                        keyframe: index,
                        offset: keyframe.offset,
                        easing: keyframe.easing.clone(),
                        composite: keyframe.composite.unwrap_or(effect.composite),
                        value,
                    };
                    match computed.properties.iter_mut().find(|(p, ..)| *p == id) {
                        Some((_, frames, _)) => frames.push(frame),
                        None => computed.properties.push((id, vec![frame], None)),
                    }
                }
            }
            for (id, _, base_value) in &mut computed.properties {
                *base_value = animation_value(arena, target.node, id.as_borrowed(), &base);
            }
            (computed, refers)
        });
        let KeyframeReferences { beyond, font, variables, .. } = refers;
        Some((computed, waapi::KeyframeInputs { style, parent: parent.clone(), contextual: beyond, font_relative: font || !variables.is_empty(), variables }))
    }

    // `ask` of what a value of `target`'s is computed in: its `base` style and its parent's, with the font and the custom properties
    // of the `style` it has.
    pub(crate) fn with_value_context<R>(
        &self,
        arena: &RealmArena,
        target: &waapi::Target,
        base: &ComputedValues,
        style: &ComputedValues,
        ask: impl FnOnce(&mut Context<'_>) -> R,
    ) -> R {
        let parent = self.target_parent_style(arena, target);
        // (…the style of the container a `cqw` is of read out of the arena)
        in_arena(arena, self, || {
            let mut builder = StyleBuilder::for_derived_style(self.stylist.device(), Some(&self.stylist), base, parent.as_deref());
            builder.substitution_functions.custom_properties = style.custom_properties().clone();
            if style.get_font() != base.get_font() {
                *builder.mutate_font() = style.get_font().clone();
            }
            // (…a `rem` of the root's own is of its own font, as a `font-size` in one is of the initial one)
            builder.is_root_element = target.pseudo.is_none() && selectors::Element::is_root(&StyleNode::new(arena, target.node));
            let mut conditions = RuleCacheConditions::default();
            let mut counting = TreeCountingCaches::default();
            let mut context = Context::new_for_animation(
                builder,
                self.quirks,
                &mut conditions,
                ContainerSizeQuery::for_element(StyleNode::new(arena, target.node), parent.as_deref(), target.pseudo.is_some()),
                &DummyElementContext,
                &mut counting,
            );
            ask(&mut context)
        })
    }
    // The values `block` declares for `id`, over `base`.
    pub(crate) fn animation_values(&self, arena: &RealmArena, id: NodeId, block: &PropertyDeclarationBlock, base: &ComputedValues, context: &mut Context<'_>) -> Vec<AnimationValue> {
        let element = StyleNode::new(arena, id);
        let initial = self.stylist.device().default_computed_values();
        let value = |d| AnimationValue::from_declaration(d, context, base, initial, &mut AttributeTracker::new(&element));
        block.normal_declaration_iter().filter_map(value).collect()
    }

    // The style an effect's target has: what the traversal gave it — or, for a lazy pseudo-element nothing had animated yet,
    // the one it has now.
    pub(crate) fn effect_target_style(&self, arena: &RealmArena, target: &waapi::Target) -> Option<Arc<ComputedValues>> {
        target_style(arena, &self.lazy_styles, target).or_else(|| {
            let originating = primary_style(arena, target.node)?;
            let pseudo = target.pseudo.as_ref().filter(|pseudo| generates_lazily(arena, target.node, pseudo, &originating))?;
            self.lazy_pseudo_style(arena, target.node, pseudo, &originating, true)
        })
    }

    // The style an effect's target inherits from: its parent's in the flat tree — a pseudo-element's, its originating
    // element's, or that of the one it is in in a view transition's tree.
    pub(crate) fn target_parent_style(&self, arena: &RealmArena, target: &waapi::Target) -> Option<Arc<ComputedValues>> {
        match &target.pseudo {
            Some(pseudo) => {
                let around = crate::view_transitions::pseudo_around(pseudo);
                target_style(arena, &self.lazy_styles, &waapi::Target { node: target.node, pseudo: around })
            },
            None => in_arena(arena, self, || {
                StyleNode::new(arena, target.node).inheritance_parent().and_then(|p| primary_style(arena, p.id))
            }),
        }
    }

    // Every effect whose keyframes are not computed for its target yet (new, changed, or its target restyled) is
    // computed now its target is styled, and its target's animated values composed again.
    // (…and every one whose animations changed otherwise, as an op or a style made them.)
    fn compute_effects(&mut self, arena: &RealmArena) {
        // (…whose values may move what others are computed from: the root's font, which the keyframes in `rem` are, a custom
        // property, the parent of a keyframe's `inherit` — one effect after another at most, but where two come back to each
        // other)
        for _ in 0..=self.web_animations.effects.len() + 1 {
            if !self.compute_stale_effects(arena) {
                break;
            }
        }
    }

    // …True where it moved the values of any element.
    fn compute_stale_effects(&mut self, arena: &RealmArena) -> bool {
        if self.root_font_moved.take() {
            self.web_animations.context_moved();
        }
        let stale: Vec<waapi::EffectId> = self
            .web_animations
            .effects
            .iter()
            .filter(|(_, e)| e.target.is_some() && (e.computed.is_none() || !e.given && (e.restyled || self.keyframe_inputs_moved(arena, e))))
            .map(|(&id, _)| id)
            .collect();
        let mut restyle = self.web_animations.take_targets_to_restyle();
        for id in stale {
            let effect = &self.web_animations.effects[&id];
            // (A restyle that left what they were computed from — every `color` change of an animated element that
            // does not reach its keyframes — leaves them, and what the target shows with them.)
            if effect.computed.is_some() && self.keyframe_inputs_hold(arena, effect) {
                self.web_animations.effects.get_mut(&id).unwrap().restyled = false;
                continue;
            }
            let style = effect.target.as_ref().and_then(|target| self.effect_target_style(arena, target));
            let computed = style.and_then(|style| self.compute_keyframes(arena, effect, style));
            let effect = self.web_animations.effects.get_mut(&id).unwrap();
            // (…the same values again, where what they were computed from is styled anew alike — a pseudo-element's own
            // element is each time the pseudo-element is — move nothing)
            let moved = computed.as_ref().is_some_and(|(computed, _)| effect.computed.as_ref() != Some(computed));
            if moved {
                restyle.extend(effect.target.as_ref().map(|t| t.node));
            }
            (effect.computed, effect.computed_from) = computed.unzip();
            effect.restyled = false;
        }
        // (…each element once, however many effects it has moved)
        restyle.sort_unstable_by_key(|n| (n.idx, n.generation));
        restyle.dedup();
        let Some(doc) = self.doc.filter(|_| !restyle.is_empty()) else { return false };
        self.traverse_animated(arena, doc, &restyle);
        true
    }

    // The elements of `restyle` take the values their animations have now, and what inherits them does: an animation-only
    // traversal. It tells no further than the root's children that the root's font moved, so what is in `rem` or `rlh` below a
    // font of its own, or in a shadow tree, is told here, and takes its values in another — and what a container condition in
    // those units holds, which no animation-only traversal matches, is left to `ensure_styled`, as the descendants of an
    // element the values displayed are, which it styles none of.
    pub(crate) fn traverse_animated(&mut self, arena: &RealmArena, doc: NodeId, restyle: &[NodeId]) {
        let _layout = LayoutThreadState::enter();
        let moved_before = self.root_font_moved.take();
        in_arena(arena, self, || {
            // (…an element-backed pseudo-element's in the box it is, an element of its own)
            let backed = |node: NodeId| arena.get(node).into_iter().flat_map(|n| n.element_backed_boxes()).chain(arena.transition_nodes(node));
            let targets = restyle.iter().flat_map(|&node| std::iter::once(node).chain(backed(node)));
            for node in targets.filter(|&node| arena.existing_style_slot(node).is_some()) {
                let animated = RestyleHint::RESTYLE_SMIL | RestyleHint::RESTYLE_CSS_ANIMATIONS | RestyleHint::RESTYLE_CSS_TRANSITIONS;
                hint_animated_values(StyleNode::new(arena, node), animated);
            }
        });
        self.traverse(arena, doc, false, TraversalFlags::AnimationOnly);
        if self.root_font_moved.get() {
            in_arena(arena, self, || {
                for id in arena.element_ids() {
                    if uses(arena, id, ComputedValueFlags::USES_FONT_RELATIVE_UNITS) || self.lazy_styles.contains_key(&id) {
                        hint_animated_values(StyleNode::new(arena, id), RestyleHint::RECASCADE_SELF);
                    }
                }
            });
            self.traverse(arena, doc, false, TraversalFlags::AnimationOnly);
            let conditional = |&id: &NodeId| uses(arena, id, ComputedValueFlags::USES_FONT_RELATIVE_UNITS_ON_CONTAINER_QUERIES);
            let conditional: Vec<NodeId> = arena.element_ids().filter(conditional).collect();
            if !conditional.is_empty() {
                in_arena(arena, self, || {
                    for &id in &conditional {
                        hint_element(StyleNode::new(arena, id), RestyleHint::RESTYLE_SELF);
                    }
                });
                self.styled = None;
            }
        }
        self.root_font_moved.set(moved_before || self.root_font_moved.get());
        if self.values_unsettled.take() {
            self.styled = None;
        }
        self.style_lazy_pseudos(arena, true);
        self.stamp_walked_lazily(arena);
        self.note_marker_images(arena);
        self.style_select_parts(arena);
        crate::anchors::restyled(self, arena);
    }

    // `task` left to do once the styles it comes of are settled (container_queries.rs).
    fn owe_animation_task(&self, task: AnimationTask) {
        self.animation_tasks.borrow_mut().push(self.containers.interim_task(task));
    }

    // What the traversal left the animations to do (`StyleNode::update_animations`, Gecko's `UpdateAnimations` tasks):
    // the CSS animations of each element (or pseudo-element) whose new style may change them are built from it, its
    // transitions started, reversed or canceled from its before-change style to its after-change one, and the
    // keyframes of each one restyled are computed again. A CSS animation or transition whose owner is no longer
    // rendered — `display: none` on an ancestor, which leaves the owner's style as it was, or gone from the document —
    // goes as though its style had listed none.
    fn update_animations(&mut self, arena: &RealmArena) {
        self.redisplayed.borrow_mut().clear();
        let tasks = std::mem::take(&mut *self.animation_tasks.borrow_mut());
        let paths = std::mem::take(&mut self.paths_before);
        for task in crate::container_queries::joined(tasks) {
            let target = task.target();
            if task.tasks.contains(UpdateAnimationsTasks::CSS_ANIMATIONS) {
                let styles = self.css_animation_styles(arena, &target);
                self.web_animations.update_css_animations(&target, styles, &self.lock.read());
            }
            if task.tasks.contains(UpdateAnimationsTasks::CSS_TRANSITIONS) {
                let running = self.web_animations.transitioning_properties(&target);
                let (listed, changes) = match (&task.before_change_style, &task.after_change_style) {
                    (Some(before), Some(after)) if is_rendered(arena, &self.lazy_styles, &target) => {
                        let path = paths.get(&target.node).map(|data| crate::svg_geometry::written_path(data));
                        transition_changes(arena, target.node, before, after, path, &running)
                    },
                    _ => Default::default(),
                };
                self.web_animations.update_css_transitions(&target, &listed, changes, &self.lock);
                // (…shown for a transition of its `display` to `none`, which stylo's `show_until_hidden` saw coming, where none
                // started: styled again)
                let hidden = |style: &Arc<ComputedValues>| style.get_box().clone_display().is_none();
                if target.pseudo.is_none()
                    && task.after_change_style.as_ref().is_some_and(hidden)
                    && !primary_style(arena, target.node).is_none_or(|style| hidden(&style))
                    && !self.web_animations.transitioning_properties(&target).contains(&OwnedPropertyDeclarationId::Longhand(LonghandId::Display))
                {
                    self.web_animations.recompose(target.node);
                }
            }
            if task.tasks.contains(UpdateAnimationsTasks::EFFECT_PROPERTIES) {
                self.web_animations.target_restyled(task.node);
            }
        }
        let was_unrendered = std::mem::replace(&mut self.in_unrendered_frame, arena.window_viewport.unrendered());
        if was_unrendered && !self.in_unrendered_frame {
            self.start_css_animations(arena);
        }
        self.cancel_unstyled(arena);
        crate::scroll_timelines::rename(self, arena);
        crate::scroll_timelines::note(&self.web_animations, arena);
        self.web_animations.forget_completed_transitions(|owner| is_rendered(arena, &self.lazy_styles, owner));
    }
    // The CSS animations every style of the document lists started: its frame is rendered again, which restyles nothing.
    fn start_css_animations(&mut self, arena: &RealmArena) {
        let targets: Vec<waapi::Target> = arena
            .element_ids()
            .flat_map(|node| {
                let lazy = self.lazy_styles.get(&node).into_iter().flatten().map(|(pseudo, _)| pseudo);
                let pseudos = PSEUDOS.iter().chain(lazy).map(move |pseudo| waapi::Target { node, pseudo: Some(pseudo.clone()) });
                std::iter::once(waapi::Target { node, pseudo: None }).chain(pseudos)
            })
            .filter(|target| target_style(arena, &self.lazy_styles, target).is_some_and(|style| style.get_ui().specifies_animations()))
            .collect();
        for target in targets {
            let styles = self.css_animation_styles(arena, &target);
            self.web_animations.update_css_animations(&target, styles, &self.lock.read());
        }
    }
    // …those of an owner no longer rendered gone, and the CSS animations of one whose style names none, by the styles as
    // they stand: a rendering update's first, before its animations' events are sent, where an owner gone from the document
    // since its last — whose style it no longer has — cancels a transition a script finished in the task that removed it
    // (Chrome 159, Firefox 162 `tcancel`; `css_transitions::transition_state`), not ended at that update's events first.
    pub(crate) fn cancel_unstyled(&mut self, arena: &RealmArena) {
        let model = &self.web_animations;
        // (…a style given anew, an element's moved in the document, compared with none before it: what an animation of it no
        // rule names there goes by, which no task of the traversal's tells)
        let unlisted = |owner: &waapi::Target| target_style(arena, &self.lazy_styles, owner).is_some_and(|style| !style.get_ui().specifies_animations());
        let unstyled: Vec<waapi::AnimationId> = model
            .css_by_owner
            .iter()
            .filter(|id| {
                let Some((css, owner)) = model.animations[id].css.as_ref().and_then(|css| Some((css, css.owner.as_ref()?))) else { return false };
                !self.rendered_unanimated(arena, owner) || css.animation().is_some() && unlisted(owner)
            })
            .collect();
        self.cancel_css(arena, unstyled);
    }
    // The subtree of `root` was taken out of its tree: the CSS animations and transitions its elements own end there, whether
    // or not it is put back before a style is next asked for — which starts them anew. (…Chrome and Firefox: css-transitions-1
    // §3 has an element "no longer in the document" cancel them, and css-animations-1 one that is not rendered) The driver's
    // own: they end as of `now`, so that a transition whose end passed as the page was busy is over, and says so.
    pub(crate) fn removed(&mut self, arena: &RealmArena, root: NodeId, now: f64) {
        let model = &mut self.web_animations;
        if model.css_by_owner.is_empty() && model.completed_transitions.is_empty() {
            return;
        }
        let left = arena.shadow_including_elements(root, |_| true);
        for node in &left {
            model.completed_transitions.remove(node);
        }
        if left.iter().any(|&node| model.css_by_owner.has_node(node)) {
            model.set_timeline_time(now);
            let ended = left.iter().flat_map(|&node| model.css_by_owner.of_node(node)).collect();
            self.cancel_css(arena, ended);
        }
    }
    // `ids`, whose owners are rendered no more, ended — target by target, their promises rejected in that order (Chrome and
    // Firefox).
    fn cancel_css(&mut self, arena: &RealmArena, mut ids: Vec<waapi::AnimationId>) {
        let model = &self.web_animations;
        let owner = |id: &waapi::AnimationId| model.animations[id].css.as_ref().and_then(|css| css.owner.as_ref());
        ids.sort_by(|x, y| {
            let place = |id| owner(id).map(|owner| (tree_path(arena, owner.node), model.pseudo_rank(&owner.pseudo)));
            place(x).cmp(&place(y)).then_with(|| model.composite_order(*x, *y, &|a, b| tree_order(arena, a, b)))
        });
        self.web_animations.finish_ended_transitions(&ids);
        for id in ids {
            self.web_animations.unrendered(id);
        }
    }

    // What `target`'s style says of its CSS animations (css-animations-1 §3): one for each `animation-name` a
    // `@keyframes` rule in its scope names, in `animation-name` order, the other `animation-*` lists repeating to its
    // length. Each keyframe eases to the next by the `animation-timing-function` it declares, else the animation's,
    // and composites by the `animation-composition` it declares, else the effect's — the animation's; the effect
    // itself is linear. None where the target is not rendered.
    fn css_animation_styles(&self, arena: &RealmArena, target: &waapi::Target) -> Vec<CssAnimationStyle> {
        let Some(style) = target_style(arena, &self.lazy_styles, target).filter(|_| is_rendered(arena, &self.lazy_styles, target)) else {
            return Vec::new();
        };
        let ui = style.get_ui();
        let guard = self.lock.read();
        let guards = StylesheetGuards::same(&guard);
        in_arena(arena, self, || {
            let element = StyleNode::new(arena, target.node);
            ui.animation_name_iter()
                .enumerate()
                .filter_map(|(i, name)| {
                    let name = name.as_atom()?;
                    let rule = self.stylist.lookup_keyframes(name, element, style.rules(), &guards);
                    let easing = ui.animation_timing_function_mod(i);
                    let composite = composite_of(ui.animation_composition_mod(i));
                    // (…or the one a view transition's group starts from, which is in no sheet)
                    let dynamic = if rule.is_none() { Some(arena.in_view_transition(target.node)?.group_keyframe(name)?) } else { None };
                    let dynamic = dynamic.map(|css| waapi::Keyframe {
                        offset: waapi::Offset::At(0.0),
                        easing: Some(easing.clone()),
                        composite: None,
                        block: self.dynamic_rules(&css),
                        written: None,
                    });
                    let keyframes = rule
                        .iter()
                        // (…those of timeline ranges after the others, as they are written: css-animations-2 §4.2)
                        .flat_map(|rule| rule.steps.iter().chain(&rule.steps_with_range_name))
                        .filter_map(|step| {
                            let KeyframesStepValue::Declarations { block } = &step.value else { return None };
                            let declared_easing = step.get_animation_timing_function(&guard);
                            let declared_composite = step.get_animation_composition(&guard);
                            Some(waapi::Keyframe {
                                offset: step_offset(&step.start_offset),
                                easing: Some(declared_easing.map_or(easing.clone(), |e| e.to_computed_value_without_context())),
                                composite: declared_composite.map(composite_of),
                                block: block.clone(),
                                written: None,
                            })
                        })
                        .chain(dynamic)
                        .collect();
                    let keyframes = self.grouped_keyframes(keyframes, style.writing_mode, &guard);
                    let timing = waapi::EffectTiming {
                        delay: to_milliseconds(ui.animation_delay_mod(i).seconds()),
                        duration: to_milliseconds(ui.animation_duration_mod(i).seconds()),
                        auto_duration: ui.animation_duration_mod(i).is_auto(),
                        iterations: ui.animation_iteration_count_mod(i).0 as f64,
                        direction: match ui.animation_direction_mod(i) {
                            AnimationDirection::Normal => waapi::PlaybackDirection::Normal,
                            AnimationDirection::Reverse => waapi::PlaybackDirection::Reverse,
                            AnimationDirection::Alternate => waapi::PlaybackDirection::Alternate,
                            AnimationDirection::AlternateReverse => waapi::PlaybackDirection::AlternateReverse,
                        },
                        fill: match ui.animation_fill_mode_mod(i) {
                            AnimationFillMode::None => waapi::FillMode::None,
                            AnimationFillMode::Forwards => waapi::FillMode::Forwards,
                            AnimationFillMode::Backwards => waapi::FillMode::Backwards,
                            AnimationFillMode::Both => waapi::FillMode::Both,
                        },
                        ..waapi::EffectTiming::default()
                    };
                    Some(CssAnimationStyle {
                        name: name.to_string(),
                        timing,
                        keyframes,
                        implicit_easing: easing,
                        composite,
                        paused: ui.animation_play_state_mod(i) == AnimationPlayState::Paused,
                        timeline: styled_timeline(&ui.animation_timeline_mod(i), target),
                        range: AttachmentRange { start: ui.animation_range_start_mod(i).0.clone(), end: ui.animation_range_end_mod(i).0.clone() },
                    })
                })
                .collect()
        })
    }

    // The blocks `frames` of a `@keyframes` rule, by offset, as the keyframes they make (css-animations-2 §4.2): those of one
    // offset, easing and composite are one, the later block's value of a property the one it has, and none of a property any
    // later keyframe of the offset has — so that the values up to it lead to the one from it on. It comes where the last of
    // its blocks does, and one that declares `animation-composition: replace` is apart from one that declares none, whose
    // draft has it come with its first block and goes by the computed composite alone (Chrome 159 and Firefox 162,
    // 2026-12-28). One block alone keeps what a later one sets (the draft, and Chrome; Firefox takes it out).
    fn grouped_keyframes(&self, frames: Vec<waapi::Keyframe>, writing_mode: WritingMode, guard: &SharedRwLockReadGuard) -> Vec<waapi::Keyframe> {
        if (1..frames.len()).all(|i| frames[..i].iter().all(|before| before.offset != frames[i].offset)) {
            return frames;
        }
        // (…from the last on, each with the declarations it takes from the blocks before it once there is one)
        let mut grouped: Vec<(waapi::Keyframe, Option<Vec<PropertyDeclaration>>)> = Vec::with_capacity(frames.len());
        let declarations = |frame: &waapi::Keyframe| {
            let mut declared: Vec<PropertyDeclaration> = Vec::new();
            for declaration in keyframe_declarations(frame.block.read_with(guard), writing_mode) {
                declared.retain(|d| d.id() != declaration.id());
                declared.push(declaration);
            }
            declared
        };
        for frame in frames.into_iter().rev() {
            // (…those of one timeline range's offset, which nothing sorted, wherever they are)
            let here = |(other, _): &(waapi::Keyframe, Option<Vec<PropertyDeclaration>>)| other.offset == frame.offset;
            let Some(group) = grouped.iter().position(|group| here(group) && group.0.easing == frame.easing && group.0.composite == frame.composite) else {
                grouped.push((frame, None));
                continue;
            };
            for (later, declared) in grouped.iter_mut().filter(|group| here(group)) {
                declared.get_or_insert_with(|| declarations(later));
            }
            let set = |d: &PropertyDeclaration| grouped.iter().filter(|group| here(group)).any(|(_, declared)| declared.iter().flatten().any(|other| other.id() == d.id()));
            let taken: Vec<PropertyDeclaration> = declarations(&frame).into_iter().filter(|d| !set(d)).collect();
            grouped[group].1.get_or_insert_default().extend(taken);
        }
        let made = |(frame, declared): (waapi::Keyframe, Option<Vec<PropertyDeclaration>>)| {
            let Some(declared) = declared else { return frame };
            let mut block = PropertyDeclarationBlock::new();
            for declaration in declared {
                block.push(declaration, Importance::Normal);
            }
            waapi::Keyframe { block: Arc::new(self.lock.wrap(block)), ..frame }
        };
        grouped.into_iter().rev().map(made).collect()
    }

    // The document's pending animation events (web-animations §4.2 "update animations and send events", steps 4-5),
    // taken for the rendering update to dispatch — what each CSS animation and transition owes for where its phase
    // moved, and the Web Animations' playback events — in the order they are dispatched: by scheduled event time, those
    // due together by class and the animations' composite order (`animation_ops::event_order`). The CSS events come to
    // it in the order their own composite order puts them — transitions before animations, then by owning element in
    // tree order and pseudo-element, then a transition's style change and property and an animation's place in
    // `animation-name` — which places an animation the engine no longer has (a completed transition nothing holds).
    pub(crate) fn take_animation_events(&mut self, arena: &RealmArena) -> Vec<AnimationEvent> {
        let mut css = self.web_animations.take_css_events();
        // (…none of a picker or a `<details>`'s content, whose animations and transitions no page hears of: Chrome, Firefox)
        css.retain(|e| !e.place.owner.pseudo.as_ref().is_some_and(is_unheard));
        // (…the CSS animations and transitions a cancel event was generated for, each with the owning element it was of:
        // sorted as owned by it still, before those of it not cancelled — css-animations-2 §2.2, "for the purpose of
        // sorting events", which a released one would otherwise sort after as an animation of no class)
        // (…a transition that was over owes no cancel event of its own, its Animation's alone)
        let playback = self.web_animations.take_playback_events();
        let of_css = css.iter().filter(|e| e.kind.ends_with("cancel")).map(|e| (e.animation, &e.place));
        let cancelled: rustc_hash::FxHashMap<waapi::AnimationId, crate::css::CssPlace> =
            of_css.chain(playback.iter().filter_map(|e| Some((e.animation, e.cancelled.as_ref()?)))).map(|(id, place)| (id, place.clone())).collect();
        // (…each element's tree path found once)
        let paths = std::cell::RefCell::new(rustc_hash::FxHashMap::<NodeId, std::rc::Rc<Vec<i64>>>::default());
        let path = |id: NodeId| paths.borrow_mut().entry(id).or_insert_with(|| tree_path(arena, id).into()).clone();
        if css.len() > 1 {
            // (Stable: one animation's events keep the order it queued them in.)
            let key = |e: &crate::css::CssEvent| to_microseconds(e.scheduled / 1000.0);
            css.sort_by_cached_key(|e| {
                let p = &e.place;
                let live = !cancelled.contains_key(&e.animation);
                (!p.transition, path(p.owner.node), self.web_animations.pseudo_rank(&p.owner.pseudo), live, p.order, p.name.clone())
            });
            css.sort_by(|a, b| key(a).total_cmp(&key(b)));
        }
        // (…and those of the same owners that are over already with nothing to hold them, which the engine no longer has: one
        // that replaced a cancelled one goes after it)
        let owners: rustc_hash::FxHashSet<&waapi::Target> = cancelled.values().map(|place| &place.owner).collect();
        let released: rustc_hash::FxHashMap<waapi::AnimationId, crate::css::CssPlace> = css
            .iter()
            .filter(|e| owners.contains(&e.place.owner) && !self.web_animations.animations.contains_key(&e.animation))
            .map(|e| (e.animation, e.place.clone()))
            .collect();
        let mut events: Vec<AnimationEvent> = css
            .into_iter()
            .map(|e| AnimationEvent {
                kind: e.kind,
                node: Some(e.place.owner.node),
                pseudo: e.place.owner.pseudo.as_ref().and_then(pseudo_name),
                name: e.place.name,
                time: Some(to_microseconds(e.elapsed)),
                timeline_time: None,
                animation: e.animation,
                scheduled: e.scheduled,
                class: if e.place.transition { 0 } else { 1 },
            })
            .chain(playback.into_iter().map(|e| AnimationEvent {
                kind: e.kind,
                node: None,
                pseudo: None,
                name: if e.percent { "percent" } else { "ms" }.to_owned(),
                time: e.current_time,
                timeline_time: e.timeline_time,
                animation: e.animation,
                scheduled: e.scheduled,
                class: e.class,
            }))
            .collect();
        if events.len() > 1 {
            let mut ids: Vec<waapi::AnimationId> = events.iter().map(|e| e.animation).collect();
            ids.sort_unstable();
            ids.dedup();
            let model = &self.web_animations;
            // (…a cancelled one in the place its owner and its generation or position, as they were immediately before it
            // was cancelled, give it among the others of its class — css-transitions-2 §6.1, css-animations-2 §2.2 — not
            // as an animation of no class after them all: Firefox's `cancelRaf:cancel retarget:cancel retarget:run …
            // hideRaf:cancel plain:run plain:start`, where csim sent every cancel after the started ones' events — and ahead
            // of one at the same place, the animation that replaced it at its position (WPT css-animations
            // event-dispatch.tentative). One whose owner left the document after them, as Firefox sorts it.)
            // (…its key: the owner's tree path, its pseudo-element, its generation or position, and a transition's property
            // name — what composite order sorts them by, several transitions of one element and generation by their names'
            // code points, cancelled or not: Firefox's `color opacity width`)
            let key_of = |id: waapi::AnimationId| {
                let gone = cancelled.get(&id).map(|place| (place, 0)).or_else(|| Some((released.get(&id)?, 1)));
                let (place, live) = match gone {
                    Some((place, live)) => (std::borrow::Cow::Borrowed(place), live),
                    None => (std::borrow::Cow::Owned(model.animations.get(&id)?.css.as_ref()?.place()?), 2),
                };
                if live < 2 && !arena.is_connected(place.owner.node) {
                    return None;
                }
                let name = if place.transition { place.name.clone() } else { String::new() };
                Some((!place.transition, path(place.owner.node), model.pseudo_rank(&place.owner.pseudo), place.order, name, live))
            };
            let mut placed: Vec<_> = Vec::new();
            let mut unplaced = Vec::new();
            for id in ids {
                match key_of(id) {
                    Some(key) => placed.push((key, id)),
                    None => unplaced.push(id),
                }
            }
            placed.sort();
            let ordered = placed.into_iter().map(|(_, id)| id).chain(self.in_composite_order(arena, unplaced));
            let rank: rustc_hash::FxHashMap<waapi::AnimationId, usize> = ordered.enumerate().map(|(i, id)| (id, i)).collect();
            let last: rustc_hash::FxHashMap<waapi::AnimationId, &str> =
                events.iter().filter(|e| e.node.is_some()).map(|e| (e.animation, e.kind)).collect();
            let ended = |id| last.get(&id).is_some_and(|kind| kind.ends_with("end"));
            let step = |e: &AnimationEvent| crate::animation_ops::event_step(e.kind, e.node.is_none(), || ended(e.animation));
            let keys: Vec<_> = events.iter().map(|e| (e.scheduled, e.animation, e.class, step(e))).collect();
            let mut slots: Vec<Option<AnimationEvent>> = events.into_iter().map(Some).collect();
            events = crate::animation_ops::event_order(&keys, &rank).into_iter().filter_map(|i| slots[i].take()).collect();
        }
        events
    }

    // Move the clock to `now_ms`: every element with an animation the time moves takes its values at it — as a frame
    // or an op moved them in the model (its timeline follows the page's clock).
    //
    // They move in an animation-only restyle, as Gecko's do: it cascades what they change to the descendants and
    // starts nothing, so a value a descendant inherits from an animation is already in its before-change style when
    // the next traversal compares — and a descendant transitioning the same property does not start a transition of
    // its own every frame.
    fn advance_to(&mut self, arena: &RealmArena, now_ms: f64) {
        if now_ms != self.clock {
            self.restyled_to.clear();
        }
        self.clock = now_ms;
        if self.web_animations.timeline_time != Some(now_ms) {
            self.find_skipped_animations(arena);
        }
        self.web_animations.set_timeline_time(now_ms);
        let restyle = self.web_animations.take_targets_to_restyle();
        let Some(doc) = self.doc.filter(|_| !restyle.is_empty()) else { return };
        self.traverse_animated(arena, doc, &restyle);
    }

    // `id`'s pseudo-element `pseudo`: its style as `getComputedStyle(el, "::before")` reads it — whether or not it generates
    // a box, as Firefox computes it (`lazily_compute_pseudo_element_style`) where the traversal did not — and its animations
    // and transitions applied where it does.
    fn pseudo_style(&self, arena: &RealmArena, id: NodeId, pseudo: PseudoElement, originating: &ComputedValues) -> Option<Arc<ComputedValues>> {
        let target = waapi::Target { node: id, pseudo: Some(pseudo) };
        match target_style(arena, &self.lazy_styles, &target) {
            // (…an element that is `display: none` has the styles its pseudo-elements were last given)
            Some(style) if originating.get_box().clone_display().is_none() => Some(self.base_style(arena, &target, &style)),
            Some(style) => Some(style),
            None => self.lazy_pseudo_style(arena, id, target.pseudo.as_ref()?, originating, false),
        }
    }
    // The style of a pseudo-element the traversal does not style — what `animated` says whether to add its animations' and
    // transitions' values to.
    fn lazy_pseudo_style(&self, arena: &RealmArena, id: NodeId, pseudo: &PseudoElement, originating: &ComputedValues, animated: bool) -> Option<Arc<ComputedValues>> {
        let origins: &[_] = if animated { LAZY_ORIGINS } else { &[] };
        self.lazy_pseudo_style_with(arena, id, pseudo, originating, origins)
    }
    fn lazy_pseudo_style_with(
        &self,
        arena: &RealmArena,
        id: NodeId,
        pseudo: &PseudoElement,
        originating: &ComputedValues,
        origins: &[(waapi::AnimationOrigin, CascadeOrigin)],
    ) -> Option<Arc<ComputedValues>> {
        // (…one of a view transition's tree, asked about with none under way, inherits from the one it would be in: Chrome and
        // the WPT, where Firefox has the originating element's)
        let around = crate::view_transitions::pseudo_around(pseudo).and_then(|around| self.lazy_pseudo_style_with(arena, id, &around, originating, origins));
        // (…and a highlight from its parent's)
        let around = around.or_else(|| {
            let under = originating.get_inherited_text().color;
            let from = pseudo.inherits_as_a_highlight().then(|| self.highlight_around(arena, id, pseudo, under, &mut Default::default()))?;
            Some(self.highlighted(originating, from.as_deref(), under))
        });
        let originating = around.as_deref().unwrap_or(originating);
        in_arena(arena, self, || {
            let element = StyleNode::new(arena, id);
            let style = self.selected_pseudo_style(element, pseudo, originating, false)?;
            let style = crate::anchors::unplaced(self, &style).unwrap_or(style);
            // (…which it computes as laid out in the originating element's own box)
            if !boxless(originating) && origins.iter().all(|&(origin, _)| element.composed_animations(Some(pseudo.clone()), origin).is_none()) {
                return Some(style);
            }
            Some(self.lazy_pseudo_style_of(arena, id, pseudo, originating, &style, origins, RuleCascadeFlags::empty()))
        })
    }
    // …by the rules that select it — None for one none does, of a `probe`.
    fn selected_pseudo_style(&self, element: StyleNode<'_>, pseudo: &PseudoElement, originating: &ComputedValues, probe: bool) -> Option<Arc<ComputedValues>> {
        let guard = self.lock.read();
        // (…one of a view transition's tree by its name, and a `::highlight()`: the rest their rules are kept by)
        let selects = |selected: &PseudoElement| selected.selects(pseudo);
        let named = pseudo.pt_name_and_classes().is_some() || matches!(pseudo, PseudoElement::Highlight(_));
        // (…and no rule is of the `::picker(select)` of an element that has none, a list box one: Chrome, whose
        // `<select multiple size=1>` is a drop-down with one all the same, where HTML has it a list box)
        let pickerless = *pseudo == PseudoElement::Picker && !element.arena().is_drop_down(element.id);
        let matching: Option<&dyn Fn(&PseudoElement) -> bool> = match (named, pickerless) {
            (_, true) => Some(&|_| false),
            (true, _) => Some(&selects),
            _ => None,
        };
        self.stylist.lazily_compute_pseudo_element_style(&StylesheetGuards::same(&guard), element, pseudo, RuleInclusion::All, originating, probe, matching)
    }
    // The style of the highlight pseudo-element `pseudo` of `id` over text of the colour `under`, which is what `currentcolor` is
    // where no colour of its own is given (css-pseudo-4 §3.4): its own rules' over its parent element's (§3.3) — None where neither
    // has any. Of its properties those that apply to it alone are its own. What it finds of each element is `kept`.
    pub(crate) fn highlight_style(&self, arena: &RealmArena, id: NodeId, pseudo: &PseudoElement, under: style::color::AbsoluteColor, kept: &mut HighlightStyles) -> Option<Arc<ComputedValues>> {
        // (…from the outermost element none is kept of inwards)
        let mut around = Vec::new();
        let mut at = Some(id);
        let mut style = None;
        while let Some(el) = at {
            if let Some(known) = kept.get(&el) {
                style = known.clone();
                break;
            }
            around.push(el);
            at = crate::geometry::flat_parent(arena, el).filter(|&parent| arena.is_element(parent));
        }
        for el in around.into_iter().rev() {
            let own = primary_style(arena, el).or_else(|| self.undisplayed_style(arena, el)).and_then(|own| {
                let from = self.highlighted(&own, style.as_deref(), under);
                in_arena(arena, self, || self.selected_pseudo_style(StyleNode::new(arena, el), pseudo, &from, true))
            });
            style = own.or(style);
            kept.insert(el, style.clone());
        }
        style
    }
    // …of its parent element.
    fn highlight_around(&self, arena: &RealmArena, id: NodeId, pseudo: &PseudoElement, under: style::color::AbsoluteColor, kept: &mut HighlightStyles) -> Option<Arc<ComputedValues>> {
        let parent = crate::geometry::flat_parent(arena, id).filter(|&parent| arena.is_element(parent))?;
        self.highlight_style(arena, parent, pseudo, under, kept)
    }
    // …and a box of `style` with the properties of a highlight as `highlight` has them, or, of none, as they are initially, in
    // the colour `under`.
    pub(crate) fn highlighted(&self, style: &ComputedValues, highlight: Option<&ComputedValues>, under: style::color::AbsoluteColor) -> Arc<ComputedValues> {
        let device = self.stylist.device();
        let from = highlight.unwrap_or_else(|| device.default_computed_values());
        let mut b = StyleBuilder::for_derived_style(device, None, style, None);
        b.mutate_background().copy_background_color_from(from.get_background());
        let (text, own) = (b.mutate_text(), from.get_text());
        text.copy_text_decoration_line_from(own);
        text.copy_text_decoration_style_from(own);
        text.copy_text_decoration_color_from(own);
        text.copy_text_decoration_thickness_from(own);
        let (text, own) = (b.mutate_inherited_text(), from.get_inherited_text());
        text.copy_text_shadow_from(own);
        text.copy_text_decoration_skip_ink_from(own);
        text.copy_text_underline_offset_from(own);
        text.copy_text_underline_position_from(own);
        text.color = if highlight.is_some() { own.color } else { under };
        b.build()
    }
    // The style of the box the pseudo-elements of `id` are laid out in, whose `display` may blockify theirs, where that is
    // not the box of `id`, a `display: contents` element: the nearest one around it — one no traversal styles as well,
    // below a `display: none`.
    fn box_style_around(&self, arena: &RealmArena, id: NodeId, style: &ComputedValues) -> Option<Arc<ComputedValues>> {
        if !boxless(style) {
            return None;
        }
        let parent = |&n: &NodeId| crate::geometry::flat_parent(arena, n);
        std::iter::successors(parent(&id), parent)
            .filter_map(|n| primary_style(arena, n).or_else(|| self.undisplayed_style(arena, n)))
            .find(|style| !boxless(style))
    }
    // …the style it has by the rules of `style`, those of `origins` as they are now, and the ones of `included` — a
    // `@starting-style`'s — which no other style takes.
    fn lazy_pseudo_style_of(
        &self,
        arena: &RealmArena,
        id: NodeId,
        pseudo: &PseudoElement,
        originating: &ComputedValues,
        style: &ComputedValues,
        origins: &[(waapi::AnimationOrigin, CascadeOrigin)],
        included: RuleCascadeFlags,
    ) -> Arc<ComputedValues> {
        in_arena(arena, self, || {
            let guard = self.lock.read();
            let guards = StylesheetGuards::same(&guard);
            let element = StyleNode::new(arena, id);
            let mut rules = style.rules().clone();
            for &(origin, level) in origins {
                let block = element.composed_animations(Some(pseudo.clone()), origin);
                let tree = self.stylist.rule_tree();
                rules = tree
                    .update_rule_at_level(CascadeLevel::new(level), LayerOrder::root(), block.as_ref().map(|b| b.borrow_arc()), &rules, &guards, &mut false)
                    .unwrap_or(rules);
            }
            let inputs = CascadeInputs {
                rules: Some(rules),
                visited_rules: None,
                flags: style.flags.for_cascade_inputs(),
                included_cascade_flags: included,
            };
            let around = self.box_style_around(arena, id, originating);
            self.stylist.cascade_style_and_visited(
                Some(element),
                Some(pseudo),
                &inputs,
                &guards,
                Some(originating),
                Some(around.as_deref().unwrap_or(originating)),
                FirstLineReparenting::No,
                &Default::default(),
                None,
                &mut RuleCacheConditions::default(),
                &mut TreeCountingCaches::default(),
            )
        })
    }

    // Style the lazy pseudo-elements that can be animated (`LAZY_ANIMATED`) of the elements the traversal just came to: one a
    // rule of the page's names, which may animate it, or an effect targets. The traversal styles the eager ones, and leaves
    // what their CSS animations and transitions are to do (`StyleNode::update_animations`); this leaves the lazy ones' — but
    // for a traversal of animated values alone (`values`).
    fn style_lazy_pseudos(&mut self, arena: &RealmArena, values: bool) {
        let visited = std::mem::take(&mut *self.lazy_visited.borrow_mut());
        // (…one whose element is no longer rendered is gone, and begins again where it is)
        self.lazy_styles.retain(|&node, _| primary_style(arena, node).is_some());
        self.first_lines.retain(|&node, _| primary_style(arena, node).is_some());
        self.first_letters.retain(|&node, _| primary_style(arena, node).is_some());
        let same = |node: NodeId, was: &Option<Arc<ComputedValues>>| {
            was.as_ref().zip(primary_style(arena, node)).is_some_and(|(was, is)| inherits_same(was, &is))
        };
        // (…the root's font and line height among what reaches one, whichever its element's are: `rem`, `rlh`)
        let root = self.doc.and_then(|doc| crate::scroll_boxes::document_element(arena, doc));
        let held = values && visited.iter().find(|(node, _)| Some(*node) == root).is_none_or(|(root, was)| same(*root, was));
        let ruled = LAZY_ANIMATED.map(|pseudo| self.lazy_ruled.contains(&pseudo));
        for (node, was) in visited {
            let Some(originating) = primary_style(arena, node) else { continue };
            if self.first_line_ruled {
                self.style_first_line(arena, node, &originating);
            }
            if self.first_letter_ruled {
                self.style_first_letter(arena, node, &originating);
            }
            let mut styles = self.lazy_styles.remove(&node).unwrap_or_default();
            let animated = self.web_animations.concerns(node);
            let had_style = was.is_some();
            let held = held && same(node, &was);
            for (pseudo, ruled) in LAZY_ANIMATED.into_iter().zip(ruled) {
                let generated = generates_lazily(arena, node, &pseudo, &originating);
                // (…nor does one of an element that had none itself, taken from the document and put back since)
                let at = styles.iter().position(|(of, _)| *of == pseudo);
                let old = at.map(|at| styles.swap_remove(at).1).filter(|_| had_style);
                let first = old.is_none();
                // (…what most elements have: none, before or now)
                if first && !animated && !(ruled && generated) {
                    continue;
                }
                let target = waapi::Target { node, pseudo: Some(pseudo.clone()) };
                let targeted = self.web_animations.effects_targeting(&target).next().is_some();
                // (…the one it has where no animated value reaches it: none of its own, now or before, and none its element hands
                // it, inherited or by a declared `inherit`)
                let reached = |old: &ComputedValues| {
                    !held || targeted || old.flags.contains(ComputedValueFlags::INHERITS_RESET_STYLE) || old.rules().has_animation_or_transition_rules()
                };
                if let Some(old) = old.as_ref().filter(|old| generated && !reached(old)) {
                    styles.push((pseudo, old.clone()));
                    continue;
                }
                let new = ((targeted || ruled) && generated)
                    .then(|| match &old {
                        // (…its animated values alone: the rules a change of the document gives it are for the traversal of
                        // all its styles to find, which its transitions start from)
                        Some(old) if values => Some(self.lazy_pseudo_style_of(arena, node, &pseudo, &originating, old, LAZY_ORIGINS, RuleCascadeFlags::empty())),
                        _ => self.lazy_pseudo_style(arena, node, &pseudo, &originating, true),
                    })
                    .flatten();
                // (…a list item's marker is laid out in it beside its content, `Generated::marker_text` — one given a rule's
                // style for the first time, the first rule a page has for one, was laid out with none: its item is stamped
                // whatever the rule says)
                if pseudo == PseudoElement::Marker && old.is_none() && new.is_some() {
                    arena.note_restyled(node);
                } else if pseudo == PseudoElement::Marker && (old.is_some() || new.is_some()) {
                    let was = old.clone().or_else(|| self.lazy_pseudo_style(arena, node, &pseudo, &originating, false));
                    let is = new.clone().or_else(|| self.lazy_pseudo_style(arena, node, &pseudo, &originating, false));
                    if was.zip(is).is_some_and(|(was, is)| layout_relevant_change(&was, &is)) {
                        arena.note_restyled(node);
                    }
                }
                if !values {
                    self.lazy_animation_task(arena, &target, targeted, had_style, old, new.as_ref(), &originating);
                }
                if let Some(new) = new {
                    if first {
                        self.containers.pseudo_styled(target);
                    }
                    styles.push((pseudo, new));
                }
            }
            if !styles.is_empty() {
                self.lazy_styles.insert(node, styles);
            }
        }
    }
    // …and the `::first-line` of one, of the style `originating`, whose line the walk lays out by it (walk.rs `FirstLine`).
    fn style_first_line(&mut self, arena: &RealmArena, node: NodeId, originating: &ComputedValues) {
        let new = self.first_style(arena, node, &PseudoElement::FirstLine, originating);
        let old = match &new {
            Some(new) => self.first_lines.insert(node, new.clone()),
            None => self.first_lines.remove(&node),
        };
        if match (&old, &new) {
            (Some(old), Some(new)) => layout_relevant_change(old, new) || self.relays_language(new),
            (None, None) => false,
            _ => true,
        } {
            arena.note_restyled(node);
        }
    }
    // Whether the text of `style` may be in another case now, or break elsewhere, for its language.
    fn relays_language(&self, style: &ComputedValues) -> bool {
        use style::values::specified::text::LineBreak;
        let text = style.get_inherited_text();
        self.lang_written && (crate::casing::changes_case(text.text_transform) || matches!(text.line_break, LineBreak::Loose | LineBreak::Normal))
    }
    // …and its `::first-letter`, whose box the walk makes in that line (walk.rs `place_letter`) — of the style it had then, so
    // walked again whatever of it changed, or of what language the text is, which says what letter it is.
    fn style_first_letter(&mut self, arena: &RealmArena, node: NodeId, originating: &ComputedValues) {
        let new = self.first_style(arena, node, &PseudoElement::FirstLetter, originating);
        let old = self.first_letters.get(&node);
        if match (old, &new) {
            (Some(old), Some(new)) => same_values(old, new) && !self.lang_written,
            (old, new) => old.is_none() && new.is_none(),
        } {
            return;
        }
        match new {
            Some(new) => self.first_letters.insert(node, new),
            None => self.first_letters.remove(&node),
        };
        arena.note_restyled(node);
    }
    // The style the page's rules give `node`'s `pseudo`: None where none names it, as on most elements.
    fn first_style(&self, arena: &RealmArena, node: NodeId, pseudo: &PseudoElement, originating: &ComputedValues) -> Option<Arc<ComputedValues>> {
        in_arena(arena, self, || {
            let guard = self.lock.read();
            let (guards, element) = (StylesheetGuards::same(&guard), StyleNode::new(arena, node));
            self.stylist.lazily_compute_pseudo_element_style(&guards, element, pseudo, RuleInclusion::All, originating, true, None)
        })
    }
    // The style of an element or a pseudo-element (`target_style`).
    pub(crate) fn style_of(&self, arena: &RealmArena, target: &waapi::Target) -> Option<Arc<ComputedValues>> {
        target_style(arena, &self.lazy_styles, target)
    }
    // The shadow root of the tree a name declared at cascade level `level` for element `id` is of (CSS Shadow 1 §4.2), None for
    // the document's.
    pub(crate) fn scope_root(&self, arena: &RealmArena, id: NodeId, level: CascadeLevel) -> Option<NodeId> {
        in_arena(arena, self, || level.get_shadow_root_for_scoped(StyleNode::new(arena, id)).map(|root| root.id))
    }
    // `style`, element `id`'s or a pseudo-element's of it, with `item` of its `position-try-fallbacks`, declared at `level`,
    // applied to it, its containing block being of writing mode `block` (CSS Anchor Positioning 1 §6.5.2); None for one that
    // names no `@position-try` rule.
    pub(crate) fn position_option(&self, arena: &RealmArena, id: NodeId, style: &ComputedValues, level: CascadeLevel, block: WritingMode, item: &PositionTryFallbacksItem) -> Option<Arc<ComputedValues>> {
        let guard = self.lock.read();
        let _state = LayoutThreadState::enter();
        in_arena(arena, self, || self.stylist.resolve_position_try(style, &StylesheetGuards::same(&guard), level, StyleNode::new(arena, id), block, item))
    }
    // The images the `::marker`s of the list items the traversal restyled show, noted as an element's are.
    fn note_marker_images(&self, arena: &RealmArena) {
        for item in self.markers_restyled.take() {
            if let Some(style) = self.marker_style(arena, item) {
                crate::rendered::note_css_images(arena, item, &style, true);
            }
        }
    }
    // The elements the traversal restyled that a layout walk read a lazy pseudo-element's style of: stamped where that is
    // another now, for the layout — which its rules, its container or what it inherits can make it with the element's own
    // left as it was (`Recalc::process_preorder` stamps for that one).
    fn stamp_walked_lazily(&self, arena: &RealmArena) {
        let restyled = std::mem::take(&mut *self.walked_restyled.borrow_mut());
        let mut walked = arena.walked_lazily.borrow_mut();
        // (…one taken from the document is walked again where it comes back, and its node may wait long to be freed)
        if walked.len() > 2 * self.walked_pruned.get().max(64) {
            walked.retain(|&node, _| primary_style(arena, node).is_some());
            self.walked_pruned.set(walked.len());
        }
        for node in restyled {
            let moved = walked.get(&node).zip(primary_style(arena, node)).is_some_and(|(styles, originating)| {
                styles.iter().any(|(pseudo, was)| {
                    self.pseudo_style(arena, node, pseudo.clone(), &originating).is_none_or(|is| layout_relevant_change(was, &is))
                })
            });
            // (…and let go of, for the walk to say what it lays out now: a control that shows its value has no placeholder)
            if moved {
                walked.remove(&node);
                arena.note_restyled(node);
            }
        }
    }
    // An element restyled as `style` has it: a select, which may take another appearance (`RealmArena::note_select`), or an
    // option, where either has, or had, a part of a customizable one's.
    fn note_select_part(&self, el: StyleNode, style: &ComputedValues) {
        let (node, arena) = (el.node(), el.arena());
        let select = node.local_name == local_name!("select");
        if !(select || node.local_name == local_name!("option")) || !node.is_html() {
            if node.is_picker() {
                arena.note_picker(el.id, style);
            }
            return;
        }
        if select {
            arena.note_select(el.id, style);
        }
        let which = if select { PICKER_ICON } else { CHECKMARK };
        let base = style.flags.contains(ComputedValueFlags::IS_IN_APPEARANCE_BASE_SUBTREE);
        if base || arena.part_styles.borrow().contains_key(&(el.id, which)) {
            self.with_parts.borrow_mut().push(el.id);
        }
    }
    // The styles of the `::picker-icon` of each customizable select the traversal came to, and of the `::checkmark` of each
    // option rendered in one's base appearance (`RealmArena::part_styles`): what lays out another way stamped so.
    fn style_select_parts(&self, arena: &RealmArena) {
        for id in std::mem::take(&mut *self.with_parts.borrow_mut()) {
            let Some(node) = arena.get(id) else { continue };
            let style = primary_style(arena, id).filter(|s| s.flags.contains(ComputedValueFlags::IS_IN_APPEARANCE_BASE_SUBTREE) && !s.get_box().clone_display().is_none());
            let (which, pseudo, has) = match node.local_name == local_name!("select") {
                true => (PICKER_ICON, PseudoElement::PickerIcon, arena.picker_of(id).is_some()),
                false => (CHECKMARK, PseudoElement::Checkmark, arena.option_select(id).is_some()),
            };
            let new = style.filter(|_| has).and_then(|style| self.pseudo_style(arena, id, pseudo, &style));
            let mut parts = arena.part_styles.borrow_mut();
            let old = match &new {
                Some(new) => parts.insert((id, which), new.clone()),
                None => parts.remove(&(id, which)),
            };
            if match (&old, &new) {
                (Some(old), Some(new)) => layout_relevant_change(old, new),
                (None, None) => false,
                _ => true,
            } {
                arena.note_restyled(id);
            }
        }
    }
    // The style of `id`'s lazy pseudo-element `pseudo` for a layout walk, which lays it out in it.
    fn walked_pseudo_style(&self, arena: &RealmArena, id: NodeId, pseudo: PseudoElement) -> Option<Arc<ComputedValues>> {
        let style = self.pseudo_style(arena, id, pseudo.clone(), &*primary_style(arena, id)?)?;
        let mut walked = arena.walked_lazily.borrow_mut();
        let styles = walked.entry(id).or_default();
        styles.retain(|(of, _)| *of != pseudo);
        styles.push((pseudo, style.clone()));
        Some(style)
    }
    // …what its CSS animations and transitions are to do for its style becoming `new` from `old`.
    fn lazy_animation_task(
        &self,
        arena: &RealmArena,
        target: &waapi::Target,
        targeted: bool,
        had_style: bool,
        old: Option<Arc<ComputedValues>>,
        new: Option<&Arc<ComputedValues>>,
        originating: &ComputedValues,
    ) {
        let animates = |style: &Arc<ComputedValues>| style.get_ui().specifies_animations();
        let transitions = |style: &Arc<ComputedValues>| style.get_ui().specifies_transitions();
        // (…one that had no style starts from its starting style, where it has one: css-transitions-2 §3.3)
        let before = old.or_else(|| {
            let new = new.filter(|new| transitions(new) && RuleTree::has_starting_style(new.rules()))?;
            let pseudo = target.pseudo.as_ref()?;
            let starting = self.lazy_pseudo_style_of(arena, target.node, pseudo, originating, new, &[], RuleCascadeFlags::STARTING_STYLE);
            (!starting.get_box().clone_display().is_none()).then_some(starting)
        });
        let mut tasks = UpdateAnimationsTasks::empty();
        if new.is_some_and(animates) || self.web_animations.has_css_animations(target) {
            tasks |= UpdateAnimationsTasks::CSS_ANIMATIONS;
        }
        // (…one whose element had no style ends none, as that element does)
        if before.is_some() && new.is_some_and(transitions) || had_style && self.web_animations.has_css_transitions(target) {
            tasks |= UpdateAnimationsTasks::CSS_TRANSITIONS;
        }
        if targeted {
            tasks |= UpdateAnimationsTasks::EFFECT_PROPERTIES;
        }
        if tasks.is_empty() {
            return;
        }
        // (…the after-change style has no transition's values: css-transitions-1 §3)
        let after = target.pseudo.as_ref().filter(|_| tasks.contains(UpdateAnimationsTasks::CSS_TRANSITIONS) && new.is_some()).and_then(|pseudo| {
            self.lazy_pseudo_style_with(arena, target.node, pseudo, originating, &[(waapi::AnimationOrigin::Animations, CascadeOrigin::Animations)])
        });
        self.owe_animation_task(AnimationTask {
            node: target.node,
            pseudo: target.pseudo.clone(),
            before_change_style: before,
            after_change_style: after,
            tasks,
        });
    }

    // `id`'s `::placeholder` as the walk lays its text out (walk.rs `control_text`), the style its originating element has
    // now.
    pub(crate) fn placeholder_style(&self, arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
        self.walked_pseudo_style(arena, id, PseudoElement::Placeholder)
    }
    // …and a list item's `::marker`.
    pub(crate) fn marker_style(&self, arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
        self.pseudo_style(arena, id, PseudoElement::Marker, &*primary_style(arena, id)?)
    }
    // Whether a page's rule styles a `::marker` — where none does, a marker's `content` is `normal`, and what it writes
    // is its item's `list-style-type`'s (`counters::marker_of`).
    pub(crate) fn marker_ruled(&self) -> bool {
        self.lazy_ruled.contains(&PseudoElement::Marker)
    }
    // Whether some element's `::first-line` or `::first-letter` has a style, and `id`'s, where it has one.
    pub(crate) fn styles_firsts(&self) -> bool {
        !self.first_lines.is_empty() || !self.first_letters.is_empty()
    }
    // Whether a `::first-line` or a `::first-letter` whose text may be in the subtree of `id` — that of a block in it, or one it is
    // in — has it in another case than its block's, or out of its lines: what the rendered text goes by.
    pub(crate) fn sets_firsts_apart(&mut self, arena: &RealmArena, id: NodeId, now_ms: f64) -> bool {
        if self.only_written(now_ms) && !(self.first_line_ruled || self.first_letter_ruled) {
            return false;
        }
        self.flush(arena, now_ms);
        if !self.styles_firsts() {
            return false;
        }
        let case = |style: &ComputedValues| style.get_inherited_text().text_transform;
        let apart = |&block: &NodeId| {
            let firsts = [self.first_lines.get(&block), self.first_letters.get(&block)];
            firsts.into_iter().flatten().any(|first| first.get_box().clone_float().is_floating() || primary_style(arena, block).is_some_and(|own| case(&own) != case(first)))
        };
        let mut within = vec![id];
        std::iter::successors(Some(id), |&at| crate::geometry::flat_parent(arena, at)).any(|at| apart(&at))
            || std::iter::from_fn(|| {
                let at = within.pop()?;
                within.extend(arena.get(at).map_or(&[][..], |node| crate::geometry::flat_children(arena, node)));
                Some(at)
            })
            .any(|at| apart(&at))
    }
    pub(crate) fn first_letter_style(&self, id: NodeId) -> Option<&Arc<ComputedValues>> {
        self.first_letters.get(&id)
    }
    pub(crate) fn first_line_style(&self, id: NodeId) -> Option<&Arc<ComputedValues>> {
        self.first_lines.get(&id)
    }
    // What a `::first-line` has on the lines the box `node`, of style `own`, is in or is the block of, and the inline boxes `node`
    // is in there, itself first.
    pub(crate) fn first_line_around(&self, arena: &RealmArena, node: NodeId, own: &ComputedValues) -> Option<(Vec<NodeId>, Arc<ComputedValues>)> {
        if self.first_lines.is_empty() {
            return None;
        }
        let mut within = Vec::new();
        let mut block = node;
        if in_line(arena, node, own) {
            loop {
                within.push(block);
                block = crate::geometry::flat_parent(arena, block)?;
                if !in_line(arena, block, &*cascaded_style(arena, block)?) {
                    break;
                }
            }
        }
        let holder = std::iter::successors(Some(block), |&at| crate::geometry::flat_parent(arena, at));
        let (at, pseudo) = holder.filter_map(|at| Some((at, self.first_line_style(at)?))).next()?;
        // (…of a block that one is the first box of, what its rules say, inheriting from the block of the line)
        if at == block {
            return Some((within, pseudo.clone()));
        }
        let around = cascaded_style(arena, block)?;
        Some((within, self.inheriting(arena, crate::geometry::originating_element(arena, block), pseudo, &around, &around)))
    }
    // …and what that makes of the box: each inline box it is in inherits from what it makes of the one around it, and the block of
    // the lines from what it is itself.
    pub(crate) fn on_first_line(&self, arena: &RealmArena, node: NodeId, own: &ComputedValues) -> Option<Arc<ComputedValues>> {
        let (within, first) = self.first_line_around(arena, node, own)?;
        let own = |at: NodeId| Some((crate::geometry::originating_element(arena, at), cascaded_style(arena, at)?));
        within.iter().rev().try_fold(first, |around, &at| own(at).map(|(element, own)| self.inheriting(arena, element, &own, &around, &around)))
    }
    // …and the style a box of `style` — `element`'s, or one of its pseudo-elements' — has where what it is in has the style
    // `parent`, on a first line or in a box placed by an anchor, laid out in a box of `layout_parent`: what it declares, and
    // what it inherits from that.
    pub(crate) fn inheriting(&self, arena: &RealmArena, element: NodeId, style: &ComputedValues, parent: &ComputedValues, layout_parent: &ComputedValues) -> Arc<ComputedValues> {
        in_arena(arena, self, || {
            let guard = self.lock.read();
            let inputs = CascadeInputs {
                rules: Some(style.rules().clone()),
                visited_rules: None,
                flags: style.flags.for_cascade_inputs(),
                included_cascade_flags: RuleCascadeFlags::empty(),
            };
            self.stylist.cascade_style_and_visited(
                Some(StyleNode::new(arena, element)),
                style.pseudo().as_ref(),
                &inputs,
                &StylesheetGuards::same(&guard),
                Some(parent),
                Some(layout_parent),
                FirstLineReparenting::No,
                &PositionTryFallbacksTryTactic::default(),
                None,
                &mut RuleCacheConditions::default(),
                &mut TreeCountingCaches::default(),
            )
        })
    }
    // The style of an anonymous box in one of the style `around`: what it inherits.
    pub(crate) fn anonymous_style(&self, arena: &RealmArena, around: &ComputedValues) -> Arc<ComputedValues> {
        in_arena(arena, self, || {
            let guard = self.lock.read();
            self.stylist.style_for_anonymous::<StyleNode>(&StylesheetGuards::same(&guard), &PseudoElement::ServoAnonymousBox, around)
        })
    }
    // …and a file `<input>`'s `::file-selector-button`.
    pub(crate) fn file_button_style(&self, arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
        self.walked_pseudo_style(arena, id, PseudoElement::FileSelectorButton)
    }
    // …and a number field's spinner, Chrome's `::-webkit-inner-spin-button` (walk.rs `spinner_room`).
    pub(crate) fn spinner_style(&self, arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
        self.walked_pseudo_style(arena, id, PseudoElement::InnerSpinButton)
    }
    // …and a range's thumb, Chrome's `::-webkit-slider-thumb`, as the pointer asks how wide it is (widgets.rs `thumb_length`).
    pub(crate) fn thumb_style(&self, arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
        self.pseudo_style(arena, id, PseudoElement::WebkitSliderThumb, &*primary_style(arena, id)?)
    }
    // …and a top layer element's `::backdrop` (hit_test.rs).
    pub(crate) fn backdrop_style(&self, arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
        let style = self.pseudo_style(arena, id, PseudoElement::Backdrop, &*primary_style(arena, id)?)?;
        Some(crate::anchors::computed_values(self, style))
    }

    // Whether `id` is SHOWN, as the engine styled it: 0 where no box is — it has no style (an ancestor is `display:
    // none`, which styles none of its descendants, or no slot takes it into the flat tree), its own `display` is
    // `none`, or it is SVG content never drawn where it is (`never_drawn`); 1 where it is displayed and visible, 2 where it is displayed but its `visibility` hides it. Content an
    // ancestor's `content-visibility` SKIPS is shown — laid out, and measured as Chrome measures it — and is
    // what `rendered`'s skips leave out (rendered.rs `Skipped`). One question for what the JS cascade answered by
    // matching the hide rules of every ancestor (`isVisibleNodeImpl`).
    pub(crate) fn shown(&mut self, arena: &RealmArena, id: NodeId, now_ms: f64) -> u8 {
        self.flush(arena, now_ms);
        let Some(style) = primary_style(arena, id) else { return 0 };
        if style.get_box().clone_display().is_none() || crate::svg_geometry::never_drawn(arena, id) {
            return 0;
        }
        if style.get_inherited_box().visibility == style::computed_values::visibility::T::Visible { 1 } else { 2 }
    }


    // The computed value of the longhand `name` on `id`, as `getComputedStyle` serializes a computed value; None for
    // a shorthand, an unknown property, or an element not in the document.
    pub(crate) fn value(
        &mut self,
        arena: &RealmArena,
        id: NodeId,
        name: &str,
        pseudo: Option<&str>,
        now_ms: f64,
    ) -> Option<String> {
        let property = PropertyId::parse_enabled_for_all_content(name).ok()?;
        self.property_value(arena, id, &property, pseudo, now_ms)
    }
    // …of a property already parsed.
    pub(crate) fn property_value(&mut self, arena: &RealmArena, id: NodeId, property: &PropertyId, pseudo: Option<&str>, now_ms: f64) -> Option<String> {
        let style = self.computed_style(arena, id, pseudo, now_ms)?;
        match property.as_shorthand() {
            Ok(shorthand) => self.shorthand_value(&style, shorthand),
            Err(longhand) => Some(self.longhand_value(arena, id, &style, longhand)),
        }
    }
    // The style `getComputedStyle` reads of `id` — or of its `pseudo`-element — brought up to date: one not rendered
    // has the style it would have (`undisplayed_style`); None for an element not in the document.
    pub(crate) fn computed_style(&mut self, arena: &RealmArena, id: NodeId, pseudo: Option<&str>, now_ms: f64) -> Option<Arc<ComputedValues>> {
        if !self.stands(arena, id, now_ms) && !self.brought_to(arena, id, now_ms) {
            self.flush(arena, now_ms);
        }
        let primary = primary_style(arena, id).or_else(|| self.undisplayed_style(arena, id))?;
        let style = match pseudo {
            None => primary,
            Some(pseudo) => {
                let style = self.pseudo_style(arena, id, pseudo_named(pseudo), &primary)?;
                match crate::resolved::box_of(arena, id, Some(pseudo)) {
                    Some(of) => arena.anchors.resolved_style(of, style),
                    None => style,
                }
            }
        };
        Some(crate::anchors::computed_values(self, style))
    }
    // Whether nothing but writes to the tree is to be styled since the last flush: the sheets and the clock have not moved.
    fn only_written(&self, now_ms: f64) -> bool {
        self.styled.is_some() && !self.restyle_all && !self.rules_changed && self.animated_to(now_ms)
    }
    // Whether, while the states are held, `id`'s style alone was brought up to date (`restyle_to`) — in the verify mode for
    // any question.
    fn brought_to(&mut self, arena: &RealmArena, id: NodeId, now_ms: f64) -> bool {
        let whole = |engine: &Self| !engine.only_written(now_ms) || arena.sheets.asks_containers || engine.web_animations.refers_beyond_targets();
        if !(self.states_held || self.verify) || whole(self) || !self.restyle_to(arena, id) {
            return false;
        }
        if self.verify {
            self.note_restyled_to(arena, id);
        }
        true
    }
    // Whether, while the states are held (`states_held`), what was written since the last flush leaves `id`'s style as it is
    // — or, one put in since, to be resolved on its own: nothing is to restyle it or an element above it, so an editing
    // command's question between two of its changes costs no visit of the page.
    fn stands(&self, arena: &RealmArena, id: NodeId, now_ms: f64) -> bool {
        if !self.states_held || !self.only_written(now_ms) || !self.snapshots.is_empty() {
            return false;
        }
        in_arena(arena, self, || {
            let mut styled = false;
            let mut chain = std::iter::successors(Some(StyleNode::new(arena, id)), TElement::traversal_parent);
            let unmoved = chain.all(|el| {
                let data = el.borrow_data();
                styled |= data.is_some();
                data.map_or(!styled, |data| data.hint.is_empty())
            });
            styled && unmoved
        })
    }
    // …and a longhand's computed value in it, serialized.
    pub(crate) fn longhand_value(&self, arena: &RealmArena, id: NodeId, style: &ComputedValues, longhand: PropertyDeclarationId) -> String {
        let value = style.computed_value_to_string(longhand);
        match longhand {
            PropertyDeclarationId::Longhand(LonghandId::D) => {
                arena.get(id).map_or(value, |n| style_traits::ToCss::to_css_string(&crate::svg_geometry::computed_path(n, style)))
            }
            // CSSOM's resolved value of an automatic minimum size: the keyword on a flex or grid item, whose layout
            // gives it meaning, and on a box with an `aspect-ratio`; zero on any other, and where there is no box.
            PropertyDeclarationId::Longhand(
                LonghandId::MinWidth | LonghandId::MinHeight | LonghandId::MinInlineSize | LonghandId::MinBlockSize,
            ) if value == "auto" => {
                let pseudo = style.pseudo();
                let host = || primary_style(arena, id).filter(|_| pseudo.is_some()).filter(|s| !s.get_box().clone_display().is_contents());
                let item = is_flex_or_grid_item(style, host().or_else(|| self.box_parent_style(arena, id)));
                let boxed = match pseudo {
                    None => self.generates_box(arena, id),
                    Some(PseudoElement::Before) => crate::walk::generates(arena, id, 0) && self.displayed(arena, id),
                    Some(PseudoElement::After) => crate::walk::generates(arena, id, 1) && self.displayed(arena, id),
                    Some(_) => false,
                };
                if (item || has_aspect_ratio(style)) && boxed {
                    value
                } else {
                    "0px".to_owned()
                }
            }
            // …a `line-height` other than `normal` — a length stylo computes zoomed, a number it resolves against the
            // zoomed font size — in the element's own coordinate space (CSS Viewport 1 §5): Chrome's and Firefox's
            // `line-height: 15px`, and `1.5` of a 10px font, under `zoom: 2` are `15px`.
            PropertyDeclarationId::Longhand(LonghandId::LineHeight) => {
                use style::values::generics::font::LineHeight;
                let zoomed = match &style.get_font().line_height {
                    LineHeight::Length(length) => length.0.px(),
                    LineHeight::Number(number) => number.0 * style.get_font().clone_font_size().computed_size().px(),
                    LineHeight::Normal => return value,
                };
                style_traits::ToCss::to_css_string(&style::values::computed::CSSPixelLength::new(style.effective_zoom.unzoom(zoomed)))
            }
            PropertyDeclarationId::Longhand(longhand) if is_contain_intrinsic(longhand) => declared_or_remembered(style, longhand, value),
            // …and a legacy alignment (walk.rs `legacy_align`) by the side it is: HTML §15.3 has `text-align: center` there,
            // Chrome its own `-webkit-center`, Firefox its own `-moz-center`.
            PropertyDeclarationId::Longhand(LonghandId::TextAlign) => value.strip_prefix("-moz-").map_or(value.clone(), str::to_owned),
            _ => value,
        }
    }
}

// The computed `value` of a `contain-intrinsic-*` longhand: with the `auto` a box of `content-visibility: auto` has whatever it
// declares, as it remembers its size (content_visibility.rs; both engines). Of any other longhand, as it is.
pub(crate) fn declared_or_remembered(style: &ComputedValues, longhand: LonghandId, value: String) -> String {
    if is_contain_intrinsic(longhand) && crate::content_visibility::is_auto(style) && !value.starts_with("auto") {
        format!("auto {value}")
    } else {
        value
    }
}
fn is_contain_intrinsic(longhand: LonghandId) -> bool {
    matches!(
        longhand,
        LonghandId::ContainIntrinsicWidth | LonghandId::ContainIntrinsicHeight | LonghandId::ContainIntrinsicInlineSize | LonghandId::ContainIntrinsicBlockSize
    )
}

// `id`'s state as stylo's bits: every state pseudo-class the arena answers, so that two elements whose bits are equal
// match the same of them (the style-sharing cache shares on that) and a rule of a rare one is collected at all (the
// rule map files `:link`, `:focus`, `:target`, … under the bit and asks for it).
fn element_state(arena: &RealmArena, id: NodeId, link: bool) -> ElementState {
    let mut s = ElementState::empty();
    let mut set = |flag: ElementState, on: bool| {
        if on {
            s.insert(flag);
        }
    };
    set(ElementState::UNVISITED, link);
    set(ElementState::FOCUS, arena.is_focused(id));
    set(ElementState::FOCUSRING, arena.is_focus_visible(id));
    set(ElementState::FOCUS_WITHIN, arena.has_focus_within(id));
    set(ElementState::HOVER, arena.is_hovered(id));
    set(ElementState::ACTIVE, arena.is_active(id));
    set(ElementState::ACTIVE_VIEW_TRANSITION, arena.in_view_transition(id).is_some());
    let read_write = arena.is_read_write(id);
    set(ElementState::READWRITE, read_write);
    set(ElementState::READONLY, !read_write);
    set(ElementState::URLTARGET, arena.is_target(id));
    set(ElementState::DEFINED, arena.is_defined(id));
    set(ElementState::FULLSCREEN, arena.is_fullscreen(id));
    set(ElementState::MODAL, arena.is_modal(id));
    set(ElementState::POPOVER_OPEN, arena.is_popover_open(id));
    set(ElementState::SERVO_LEAVING_TOP_LAYER, arena.has_state(id, STATE_LEAVING_TOP_LAYER));
    let rtl = arena.is_rtl(id);
    set(ElementState::RTL, rtl);
    set(ElementState::LTR, !rtl);
    if arena.has_states_of_its_own(id) {
        s.insert(control_state(arena, id));
    }
    s
}
// …those only an element that has states of its own can have.
fn control_state(arena: &RealmArena, id: NodeId) -> ElementState {
    let mut s = ElementState::empty();
    let mut set = |flag: ElementState, on: bool| {
        if on {
            s.insert(flag);
        }
    };
    set(ElementState::CHECKED, arena.is_checked(id) || arena.is_selected(id));
    set(ElementState::INDETERMINATE, arena.is_indeterminate(id));
    set(ElementState::DISABLED, arena.is_actually_disabled(id));
    set(ElementState::ENABLED, arena.is_enabled(id));
    set(ElementState::DEFAULT, arena.is_default(id));
    set(ElementState::OPEN, arena.is_open(id));
    set(ElementState::PLACEHOLDER_SHOWN, arena.is_placeholder_shown(id));
    if let Some(media) = arena.media_classes(id) {
        set(ElementState::PAUSED, media.paused);
        set(ElementState::SEEKING, media.seeking);
        set(ElementState::BUFFERING, media.buffering);
        set(ElementState::MUTED, media.muted);
    }
    set(ElementState::SERVO_LIST_BOX, arena.is_list_box(id));
    set(ElementState::SERVO_NONZERO_BORDER, arena.has_nonzero_border(id));
    match arena.is_valid_pseudo(id) {
        Some(true) => set(ElementState::VALID, true),
        Some(false) => set(ElementState::INVALID, true),
        None => {}
    }
    match arena.is_user_valid_pseudo(id) {
        Some(true) => set(ElementState::USER_VALID, true),
        Some(false) => set(ElementState::USER_INVALID, true),
        None => {}
    }
    match arena.is_in_range(id) {
        Some(true) => set(ElementState::INRANGE, true),
        Some(false) => set(ElementState::OUTOFRANGE, true),
        None => {}
    }
    match arena.requiredness(id) {
        Some(true) => set(ElementState::REQUIRED, true),
        Some(false) => set(ElementState::OPTIONAL_, true),
        None => {}
    }
    s
}

// An element's `exportparts` mappings, as (inner name, outer name): `inner: outer`, or a bare `name` for both.
fn export_parts(node: &crate::dom::NodeData) -> impl Iterator<Item = (AtomIdent, AtomIdent)> + '_ {
    node.plain_attr("exportparts").unwrap_or("").split(',').filter_map(|entry| {
        let mut halves = entry.splitn(2, ':').map(str::trim);
        let inner = halves.next().filter(|s| !s.is_empty())?;
        let outer = halves.next().unwrap_or(inner);
        (!outer.is_empty()).then(|| (AtomIdent::from(inner), AtomIdent::from(outer)))
    })
}

// An animation event the page is owed: its type and the animation it is about — a CSS animation's or transition's, with
// the element (and pseudo-element) it concerns, the animation's name or the transition's property and its
// `elapsedTime` in seconds; or a playback event, with the times its `AnimationPlaybackEvent` carries.
pub(crate) struct AnimationEvent {
    pub(crate) kind: &'static str,
    // (…the element a CSS event is fired at, its owner — none for a playback event, which goes to its animation)
    pub(crate) node: Option<NodeId>,
    pub(crate) pseudo: Option<String>,
    // (…a CSS event's animation's or property's, the unit of a playback event's times)
    pub(crate) name: String,
    // (…a CSS event's `elapsedTime`, a playback event's `currentTime` and `timelineTime`)
    pub(crate) time: Option<f64>,
    pub(crate) timeline_time: Option<f64>,
    pub(crate) animation: waapi::AnimationId,
    // (…its scheduled event time at the document's time, ms, and its animation's class: `take_animation_events`'s order)
    scheduled: f64,
    class: u8,
}

// Where `id` stands in shadow-including tree order, as the child indexes down to it (a shadow root comes before its
// host's children).
pub(crate) fn tree_path(arena: &RealmArena, id: NodeId) -> Vec<i64> {
    let mut path = Vec::new();
    let mut cur = id;
    while let Some(node) = arena.get(cur) {
        let (parent, index) = match (node.parent, node.host) {
            (Some(parent), _) => {
                let index = arena.get(parent).and_then(|p| p.children.iter().position(|&c| c == cur));
                (parent, index.map_or(-1, |i| i as i64))
            },
            (None, Some(host)) => (host, -1),
            (None, None) => break,
        };
        path.push(index);
        cur = parent;
    }
    path.reverse();
    path
}

// A time in seconds as an event reports it: to the microsecond a page's clock is kept in, which drops the tail the
// arithmetic of it leaves.
fn to_microseconds(seconds: f64) -> f64 {
    (seconds * 1e6).round() / 1e6
}

// A time of a style (seconds, single precision) in the model's milliseconds — to the microsecond, without the tail.
fn to_milliseconds(seconds: f32) -> f64 {
    (seconds as f64 * 1e6).round() / 1e3
}

// What the traversal left the engine to do for an element (or one of its pseudo-elements) once it is over
// (`StyleNode::update_animations`): which of its animations to update, and the styles a transition goes between.
pub(crate) struct AnimationTask {
    node: NodeId,
    pseudo: Option<PseudoElement>,
    pub(crate) before_change_style: Option<Arc<ComputedValues>>,
    pub(crate) after_change_style: Option<Arc<ComputedValues>>,
    pub(crate) tasks: UpdateAnimationsTasks,
}
impl AnimationTask {
    pub(crate) fn target(&self) -> waapi::Target {
        waapi::Target { node: self.node, pseudo: self.pseudo.clone() }
    }
}

// The value of `property` in the style `style` of the element `node`, as an animation goes from it.
pub(crate) fn animation_value(arena: &RealmArena, node: NodeId, property: PropertyDeclarationId, style: &ComputedValues) -> Option<AnimationValue> {
    match property {
        PropertyDeclarationId::Longhand(LonghandId::D) => Some(AnimationValue::D(crate::svg_geometry::computed_path(arena.get(node)?, style))),
        _ => AnimationValue::from_computed_values(property, style),
    }
}

// The properties the after-change style's `transition-property` lists (physical, the last item naming each deciding
// its duration, delay, timing function and behavior), and what the style change did to each (css-transitions-1 §3):
// its values before and after — asked only where the change can have moved it or the element transitions it already
// (`transitioning`), for `transition: all` names every property there is. (`path`: what the `d` of `node` was in the one
// before, where its attribute said it and was written since.)
fn transition_changes(
    arena: &RealmArena,
    node: NodeId,
    before: &ComputedValues,
    after: &ComputedValues,
    path: Option<style::values::specified::svg::DProperty>,
    transitioning: &[OwnedPropertyDeclarationId],
) -> (PropertyDeclarationIdSet, Vec<TransitionChange>) {
    let ui = after.get_ui();
    let mut items: Vec<_> = after.transition_properties().collect();
    items.reverse();
    let mut listed = PropertyDeclarationIdSet::default();
    let mut changes: Vec<TransitionChange> = Vec::new();
    for item in items {
        let property = item.property.as_borrowed().to_physical(after.writing_mode);
        if !listed.insert(property) {
            continue;
        }
        let path = path.as_ref().filter(|_| property == PropertyDeclarationId::Longhand(LonghandId::D));
        if path.is_none() && AnimationValue::same_in(property, before, after) && !transitioning.iter().any(|p| p.as_borrowed() == property) {
            continue;
        }
        let from = path.map_or_else(|| animation_value(arena, node, property, before), |path| Some(AnimationValue::D(path.clone())));
        let (Some(from), Some(to)) = (from, animation_value(arena, node, property, after)) else {
            continue;
        };
        let i = item.index;
        let allow_discrete = ui.transition_behavior_mod(i) == TransitionBehavior::AllowDiscrete;
        changes.push(TransitionChange {
            property: property.to_owned(),
            before: from,
            after: to,
            // (A custom property's values say whether they interpolate: a registered one's do, per its syntax.)
            animatable: property.is_animatable()
                && (allow_discrete
                    || matches!(property, PropertyDeclarationId::Custom(_))
                    || !property.is_discrete_animatable()),
            allow_discrete,
            duration: to_milliseconds(ui.transition_duration_mod(i).seconds()),
            delay: to_milliseconds(ui.transition_delay_mod(i).seconds()),
            easing: ui.transition_timing_function_mod(i),
        });
    }
    (listed, changes)
}

// What the declarations of an effect's keyframes compute from but its element's own font, colour and rules: anything beyond
// its style — its parent (`inherit`, `unset`, `revert`), the root's font or line (`rem`, `rlh`), the viewport or a container
// (their units), an attribute, an environment variable, an anchor or its place among its siblings — and the custom
// properties of it their `var()`s name, and whether they are of its font (`em`, `lh`). `attributed`: the values with an
// `attr()` in them.
#[derive(Default)]
struct KeyframeReferences {
    beyond: bool,
    font: bool,
    variables: Vec<Atom>,
    attributed: Vec<VariableValue>,
}
impl KeyframeReferences {
    fn add_those_of(&mut self, declaration: &PropertyDeclaration, block: &PropertyDeclarationBlock) {
        let mut text = String::new();
        if declaration.to_css(&mut text).is_err() {
            self.beyond = true;
            return;
        }
        // (…a longhand of a shorthand with a `var()` in it has no text of its own)
        if let (true, PropertyDeclarationId::Longhand(longhand)) = (text.is_empty(), declaration.id()) {
            let written = longhand.shorthands().any(|shorthand| block.shorthand_to_css(shorthand, &mut text).is_ok() && !text.is_empty());
            debug_assert!(written, "a declaration of no text");
        }
        // (…a font's size or weight may be of its parent's: `2em`, `larger`, `bolder`)
        self.beyond |= matches!(declaration.id(), PropertyDeclarationId::Longhand(LonghandId::FontSize | LonghandId::FontWeight));
        let mut input = ParserInput::new(&text);
        if self.scan(&mut Parser::new(&mut input), false) {
            let mut input = ParserInput::new(&text);
            self.attributed.extend(VariableValue::parse(&mut Parser::new(&mut input), None, &crate::cssom_decl::url_data("about:blank")).ok());
        }
    }
    // …Whether there is an `attr()` in it (`named`: of a `var()`'s arguments, the first of them its variable's name).
    fn scan(&mut self, input: &mut Parser, mut named: bool) -> bool {
        use cssparser::Token;
        let mut attributed = false;
        while let Ok(token) = input.next_including_whitespace_and_comments() {
            let mut of_var = false;
            match token {
                Token::Ident(ident) if std::mem::take(&mut named) => {
                    let variable = Atom::from(ident.strip_prefix("--").unwrap_or(ident));
                    if !self.variables.contains(&variable) {
                        self.variables.push(variable);
                    }
                },
                Token::Ident(ident) => {
                    self.beyond |= ["inherit", "unset", "revert", "revert-layer"].iter().any(|k| ident.eq_ignore_ascii_case(k));
                },
                Token::Dimension { unit, .. } => {
                    let unit = unit.to_ascii_lowercase();
                    self.font |= ["em", "ex", "ch", "cap", "ic", "lh"].contains(&unit.as_str());
                    self.beyond |= ["rem", "rex", "rch", "rcap", "ric", "rlh"].contains(&unit.as_str())
                        || unit.starts_with("cq")
                        || ["vw", "vh", "vi", "vb", "vmin", "vmax"].iter().any(|v| unit.ends_with(v));
                },
                Token::Function(name) => {
                    let name = name.to_ascii_lowercase();
                    of_var = name == "var";
                    attributed |= name == "attr";
                    self.beyond |= ["attr", "env", "anchor", "anchor-size", "sibling-index", "sibling-count"].contains(&name.as_str());
                },
                _ => {},
            }
            let nested = matches!(
                token,
                Token::Function(_) | Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock
            );
            if nested {
                let _ = input.parse_nested_block(|block| {
                    attributed |= self.scan(block, of_var);
                    Ok::<_, cssparser::ParseError<()>>(())
                });
            }
        }
        attributed
    }
}

pub(crate) fn same_style(a: &Option<Arc<ComputedValues>>, b: &Option<Arc<ComputedValues>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => a.is_none() && b.is_none(),
    }
}

// What a custom property is made of by the animations that show in an element (`StyleEngine::animated_variables`): the
// values of their keyframes, and whether those replace whatever is under them.
#[derive(Default)]
struct AnimatedVariable<'a> {
    values: Vec<&'a VariableValue>,
    replaced: bool,
}

// Each custom property a value's `var()`s name, those in the fallback of one that is `missing` too.
fn each_variable(references: &style::custom_properties::References, missing: &dyn Fn(&Atom) -> bool, visit: &mut dyn FnMut(&Atom)) {
    for reference in &references.refs {
        let variable = reference.substitution_kind == SubstitutionFunctionKind::Var;
        if variable {
            visit(&reference.name);
        }
        if let Some(fallback) = reference.fallback.as_ref().filter(|_| !variable || missing(&reference.name)) {
            each_variable(&fallback.references, missing, visit);
        }
    }
}

// The attributes of `element` that a value's `attr()`s name, as the cascade has those of a style's values: what one of a type
// is substituted from.
fn take_attributes(value: &VariableValue, element: &StyleNode, attributes: &mut OwnMap) {
    let mut tracker = AttributeTracker::new(element);
    let mut left = vec![&value.references];
    while let Some(references) = left.pop() {
        for reference in &references.refs {
            if reference.substitution_kind == SubstitutionFunctionKind::Attr {
                let (name, data) = (&reference.name, &reference.attribute_data);
                let value = style::custom_properties::get_attr_value_for_cycle_resolution(name, data, &value.url_data, &mut tracker);
                attributes.insert(name.clone(), value.ok());
            }
            left.extend(reference.fallback.as_ref().map(|fallback| &fallback.references));
        }
    }
}

// What the rules of `style` declare the custom property `name` as.
fn declared_variable<'a>(style: &'a ComputedValues, name: &Atom, guard: &'a SharedRwLockReadGuard) -> Option<&'a CustomDeclarationValue> {
    let id = PropertyDeclarationId::Custom(name);
    style.rules.as_ref()?.self_and_ancestors().find_map(|rule| {
        let (declaration, importance) = rule.style_source()?.read(guard).get(id)?;
        match declaration {
            PropertyDeclaration::Custom(custom) if importance.important() == rule.cascade_level().is_important() => Some(&custom.value),
            _ => None,
        }
    })
}

// The names a declaration answers to: its property's, and those of the shorthands it is part of.
fn names_of(id: PropertyDeclarationId<'_>) -> impl Iterator<Item = std::borrow::Cow<'_, str>> {
    let shorthands = match id {
        PropertyDeclarationId::Longhand(l) => Some(l.shorthands().map(|s| s.name().into())),
        PropertyDeclarationId::Custom(_) => None,
    };
    std::iter::once(id.name()).chain(shorthands.into_iter().flatten())
}

// Whether node `a` comes before node `b` in shadow-including tree order.
fn tree_order(arena: &RealmArena, a: NodeId, b: NodeId) -> std::cmp::Ordering {
    tree_path(arena, a).cmp(&tree_path(arena, b))
}

// The styles the lazy pseudo-elements that can be animated were last given (`StyleEngine::style_lazy_pseudos`), by element.
pub(crate) type LazyStyles = rustc_hash::FxHashMap<NodeId, Vec<(PseudoElement, Arc<ComputedValues>)>>;

fn lazy_style<'a>(lazy: &'a LazyStyles, node: NodeId, pseudo: &PseudoElement) -> Option<&'a Arc<ComputedValues>> {
    lazy.get(&node)?.iter().find(|(of, _)| of == pseudo).map(|(_, style)| style)
}

// Whether `a` and `b`, two styles of one element, hand its pseudo-elements the same: what inherits of each.
fn inherits_same(a: &ComputedValues, b: &ComputedValues) -> bool {
    macro_rules! same {
        ($($get:ident)+) => { true $( && (std::ptr::eq(a.$get(), b.$get()) || a.$get() == b.$get()) )+ };
    }
    a.writing_mode == b.writing_mode
        && a.effective_zoom == b.effective_zoom
        && same!(get_font get_inherited_box get_inherited_svg get_inherited_table get_inherited_text get_inherited_ui get_list)
        && a.custom_properties() == b.custom_properties()
}

// The origins their animations' and transitions' values are in.
const LAZY_ORIGINS: &[(waapi::AnimationOrigin, CascadeOrigin)] =
    &[(waapi::AnimationOrigin::Transitions, CascadeOrigin::Transitions), (waapi::AnimationOrigin::Animations, CascadeOrigin::Animations)];

// The lazy pseudo-elements — which the traversal gives no style — animations may run on: every tree-abiding one a style may
// animate, and `::placeholder`, whose style may not (CSS Pseudo-Elements 4 §4.3: it takes `::first-line`'s properties) but
// a script can. An effect of any other (`::first-letter`, `::selection`, `::highlight()`) shows nothing, as in Chrome.
const STYLE_ANIMATED: [PseudoElement; 3] = [PseudoElement::Marker, PseudoElement::Backdrop, PseudoElement::FileSelectorButton];
const LAZY_ANIMATED: [PseudoElement; 4] =
    [PseudoElement::Marker, PseudoElement::Backdrop, PseudoElement::FileSelectorButton, PseudoElement::Placeholder];

// Whether `id`, of style `originating`, has a box of its lazy pseudo-element `pseudo`: what there is to animate.
fn generates_lazily(arena: &RealmArena, id: NodeId, pseudo: &PseudoElement, originating: &ComputedValues) -> bool {
    let display = originating.get_box().clone_display();
    let html = |name: &str| arena.get(id).is_some_and(|n| n.is_html_named(name));
    !display.is_none()
        && match pseudo {
            PseudoElement::Marker => display.is_list_item(),
            PseudoElement::Backdrop => arena.is_layered(id),
            PseudoElement::FileSelectorButton => html("input") && arena.get(id).is_some_and(|n| n.input_type() == "file"),
            PseudoElement::Placeholder => html("input") || html("textarea"),
            _ => false,
        }
}

// The styles of one highlight's pseudo-elements, by the element each is of (`highlight_style`).
pub(crate) type HighlightStyles = rustc_hash::FxHashMap<NodeId, Option<Arc<ComputedValues>>>;

// The pseudo-element `name` — lowercase, without its colons — names: where no rule here can style one (`column`,
// `-webkit-…`), one no rule matches, which inherits what it can.
pub(crate) fn pseudo_named(name: &str) -> PseudoElement {
    match name {
        "before" => PseudoElement::Before,
        "after" => PseudoElement::After,
        "marker" => PseudoElement::Marker,
        "placeholder" => PseudoElement::Placeholder,
        "selection" => PseudoElement::Selection,
        "first-letter" => PseudoElement::FirstLetter,
        "first-line" => PseudoElement::FirstLine,
        "backdrop" => PseudoElement::Backdrop,
        "file-selector-button" => PseudoElement::FileSelectorButton,
        "details-content" => PseudoElement::DetailsContent,
        "checkmark" => PseudoElement::Checkmark,
        "picker-icon" => PseudoElement::PickerIcon,
        "picker(select)" => PseudoElement::Picker,
        "target-text" => PseudoElement::TargetText,
        "search-text" => PseudoElement::SearchText,
        "spelling-error" => PseudoElement::SpellingError,
        "grammar-error" => PseudoElement::GrammarError,
        "cue" => PseudoElement::Cue(None),
        _ => crate::highlights::pseudo_named(name).or_else(|| crate::view_transitions::pseudo_named(name)).unwrap_or_else(|| PseudoElement::UnknownWebkit(Atom::from(name))),
    }
}

// A keyframe as `getKeyframes()` reports it: its offset as it was given, its computed one, its easing, its composite (None:
// the effect's) and its declarations.
pub(crate) struct KeyframeText {
    pub(crate) offset: Option<waapi::Offset>,
    // (…None for one of a timeline range its timeline has not)
    pub(crate) computed: Option<f64>,
    pub(crate) easing: String,
    pub(crate) composite: Option<String>,
    pub(crate) declarations: Vec<(String, String)>,
}
// Where a `@keyframes` rule's selector has a keyframe.
fn step_offset(selector: &style::stylesheets::keyframes_rule::KeyframeSelector) -> waapi::Offset {
    let percentage = selector.percentage.0;
    if selector.range_name.is_none() { waapi::Offset::At(f64::from(percentage)) } else { waapi::Offset::Named(selector.range_name, crate::keyframes::share_of(percentage)) }
}
// The declarations of a keyframe rule's that animate (css-animations-1 §3): no important one, nor one of a property that is not
// animatable — its `animation-timing-function` and `animation-composition` too, which are its easing and composite — a logical
// one's of the property it is in `writing_mode` (Chrome and Firefox).
fn keyframe_declarations(block: &PropertyDeclarationBlock, writing_mode: WritingMode) -> impl Iterator<Item = PropertyDeclaration> + '_ {
    block.normal_declaration_iter().filter(|d| d.is_animatable()).map(move |d| d.to_physical(writing_mode))
}
fn declaration_text(declaration: &PropertyDeclaration) -> String {
    let mut value = String::new();
    let _ = declaration.to_css(&mut value);
    value
}

// The timeline an `animation-timeline` value is of a CSS animation of `target`.
fn styled_timeline(value: &AnimationTimeline, target: &waapi::Target) -> StyledTimeline {
    match value {
        AnimationTimeline::Auto => StyledTimeline::Auto,
        AnimationTimeline::Timeline(name) if name.value.is_none() => StyledTimeline::None,
        AnimationTimeline::Timeline(name) => StyledTimeline::Named(name.clone()),
        AnimationTimeline::Scroll(scroll) => {
            let scroller = match scroll.scroller {
                ScrollerKeyword::Nearest => Scroller::Nearest(target.clone()),
                ScrollerKeyword::Root => Scroller::Root,
                ScrollerKeyword::SelfElement => Scroller::Itself(Some(target.clone())),
            };
            StyledTimeline::Follows(Follows::Scroll { scroller, axis: scroll.axis })
        },
        AnimationTimeline::View(view) => StyledTimeline::Follows(Follows::View { subject: target.clone(), axis: view.axis, inset: view.inset.clone() }),
    }
}
// The box of `target`: an element's its own, a pseudo-element's the one it generates.
pub(crate) fn target_box(arena: &RealmArena, target: &waapi::Target) -> Option<NodeId> {
    match &target.pseudo {
        None => Some(target.node),
        Some(PseudoElement::Before) => arena.get(target.node)?.pseudo_box(crate::dom::BEFORE),
        Some(PseudoElement::After) => arena.get(target.node)?.pseudo_box(crate::dom::AFTER),
        Some(PseudoElement::Marker) => arena.get(target.node)?.pseudo_box(crate::dom::MARKER),
        Some(pseudo) if is_backed(pseudo) => backing_box(arena, target.node, pseudo),
        Some(_) => None,
    }
}
// The style an effect's target has: its element's, or the pseudo-element's the traversal made for it — or, of a lazy one,
// `style_lazy_pseudos`.
fn target_style(arena: &RealmArena, lazy: &LazyStyles, target: &waapi::Target) -> Option<Arc<ComputedValues>> {
    match &target.pseudo {
        None => primary_style(arena, target.node),
        Some(pseudo) if pseudo.is_eager() => eager_pseudo(arena, target.node, pseudo),
        Some(pseudo) if is_backed(pseudo) => primary_style(arena, backing_box(arena, target.node, pseudo)?),
        Some(pseudo) => lazy_style(lazy, target.node, pseudo).cloned(),
    }
}

// The pseudo-elements that are elements of their own here, each with the box it is: a customizable select's picker, a
// `<details>`'s content — and those of a view transition's tree, which knows its boxes (view_transitions.rs).
const BACKED: [(PseudoElement, usize); 2] = [(PseudoElement::Picker, PICKER), (PseudoElement::DetailsContent, DETAILS_CONTENT)];
fn is_backed(pseudo: &PseudoElement) -> bool {
    is_unheard(pseudo) || in_view_transition(pseudo)
}
pub(crate) fn in_view_transition(pseudo: &PseudoElement) -> bool {
    *pseudo == PseudoElement::ViewTransition || pseudo.pt_name_and_classes().is_some()
}
// …those whose CSS animations and transitions no page sees or hears of (Chrome and Firefox).
pub(crate) fn is_unheard(pseudo: &PseudoElement) -> bool {
    BACKED.iter().any(|(backed, _)| backed == pseudo)
}
// …the box `pseudo` of `id` is, where it has one.
fn backing_box(arena: &RealmArena, id: NodeId, pseudo: &PseudoElement) -> Option<NodeId> {
    match BACKED.iter().find(|(backed, _)| backed == pseudo) {
        Some(&(_, which)) => arena.get(id)?.pseudo_box(which),
        None => arena.transition_box(id, pseudo),
    }
}
// …and the pseudo-element the box `id` is: as a selector matches it, or — `targeted` — as an effect names it.
fn backed_pseudo(arena: &RealmArena, id: NodeId, targeted: bool) -> Option<PseudoElement> {
    let (_, which) = arena.get(id)?.generated_of?;
    match BACKED.iter().find(|&&(_, backed)| backed == usize::from(which)) {
        Some((pseudo, _)) => Some(pseudo.clone()),
        None => arena.transition_pseudo(id, targeted).cloned(),
    }
}

// The style an element's data holds for its pseudo-element `pseudo` — one the traversal styles with it, an EAGER one
// (`::before`, `::after`, `::first-line`, `::first-letter`): none of a lazy one (`::marker`, `::placeholder`, …), which
// the data has no slot for.
fn eager_style(data: &style::data::ElementData, pseudo: &PseudoElement) -> Option<Arc<ComputedValues>> {
    if !pseudo.is_eager() {
        return None;
    }
    data.styles.pseudos.get(pseudo).cloned()
}

// Whether an effect's target is rendered: in no frame that is not, and neither it nor — a pseudo-element's — its
// originating element `display: none` (whose pseudo-elements generate no box, whatever styles they were last given), nor it
// a `::before` or `::after` with no `content`, whose style is kept where its `display` or its `content` is inherited. Asked
// without taking the style, as a sweep over every completed transition asks it on every flush.
fn is_rendered(arena: &RealmArena, lazy: &LazyStyles, target: &waapi::Target) -> bool {
    if arena.window_viewport.unrendered() {
        return false;
    }
    let Some(slot) = arena.style_slot(target.node) else { return false };
    // SAFETY: no traversal runs while a style is read.
    let Some(data) = unsafe { &*slot.data.get() }.as_ref() else { return false };
    let data = data.borrow();
    data.styles.get_primary().is_some_and(|style| !style.get_box().clone_display().is_none())
        && target.pseudo.as_ref().is_none_or(|pseudo| {
            if is_backed(pseudo) {
                return target_style(arena, lazy, target).is_some_and(|style| !style.get_box().clone_display().is_none());
            }
            let style = if pseudo.is_eager() { data.styles.pseudos.get(pseudo) } else { lazy_style(lazy, target.node, pseudo) };
            style.is_some_and(|style| pseudo.should_exist(style))
        })
}

// An `animation-composition` as the model composites.
fn composite_of(composition: AnimationComposition) -> waapi::CompositeOperation {
    match composition {
        AnimationComposition::Replace => waapi::CompositeOperation::Replace,
        AnimationComposition::Add => waapi::CompositeOperation::Add,
        AnimationComposition::Accumulate => waapi::CompositeOperation::Accumulate,
    }
}

// A pseudo-element's name in an event, and as `KeyframeEffect.pseudoElement` names it (`::before`), for the ones a style's
// animations can run on — one of a view transition's tree by its name as it is, no identifier's escapes in it (Chrome and
// Firefox).
pub(crate) fn pseudo_name(pseudo: &PseudoElement) -> Option<String> {
    use PseudoElement::*;
    let animated = matches!(pseudo, Before | After | Marker | Backdrop | FileSelectorButton | DetailsContent) || in_view_transition(pseudo);
    animated.then(|| match pseudo.pt_name_and_classes() {
        Some(style::servo::selector_parser::PtNameAndClassSelector { name: Some(name), .. }) => {
            let function = cssparser::ToCss::to_css_string(pseudo);
            format!("{}({name})", function.split('(').next().unwrap_or_default())
        },
        _ => cssparser::ToCss::to_css_string(pseudo),
    })
}

// The node an `OpaqueNode` stands for (`opaque_bits`).
fn node_of(bits: usize) -> NodeId {
    let bits = bits - 1;
    NodeId { idx: bits as u32, generation: (bits >> 32) as u32 }
}

// The siblings after `id` are styled again, subtrees and all, when its parent (a shadow root included) says a sibling
// combinator's matching read what comes before them (`HAS_SLOW_SELECTOR_LATER_SIBLINGS`).
fn restyle_later_siblings(arena: &RealmArena, id: NodeId) {
    let Some(parent) = arena.get(id).and_then(|n| n.parent) else { return };
    let later = arena.get(parent).and_then(|p| p.style.get()).is_some_and(|s| {
        s.selector_flags.get().contains(ElementSelectorFlags::HAS_SLOW_SELECTOR_LATER_SIBLINGS)
    });
    let Some(siblings) = arena.get(parent).map(|p| &p.children).filter(|_| later) else { return };
    let Some(at) = siblings.iter().position(|&c| c == id) else { return };
    for &sibling in &siblings[at + 1..] {
        if arena.is_element(sibling) && arena.existing_style_slot(sibling).is_some() {
            hint_element(StyleNode::new(arena, sibling), RestyleHint::restyle_subtree());
        }
    }
}

// `:nth-child(… of S)` counts siblings that match S, which a change to one of them moves for every other: its parent's
// children are styled again when matching said a selector like that looked at them (Firefox's
// `RestyleSiblingsForNthOf`).
fn restyle_nth_of_siblings(el: StyleNode) {
    let Some(parent) = selectors::Element::parent_element(&el) else { return };
    if parent.slot().selector_flags.get().contains(ElementSelectorFlags::HAS_SLOW_SELECTOR_NTH_OF) {
        hint_element(parent, RestyleHint::RESTYLE_DESCENDANTS);
    }
}

// The selector flags of an element a `:has()` searched, either way.
const SEARCHED: ElementSelectorFlags = ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_ANCESTOR_SIBLING;

// The longhands the verify mode compares, and the values of `id`'s style for them, as `getComputedStyle` serializes them.
fn verified_longhands() -> impl Iterator<Item = LonghandId> {
    ShorthandId::All.longhands().chain([LonghandId::Direction, LonghandId::UnicodeBidi])
}
fn values_of(arena: &RealmArena, id: NodeId) -> Option<Vec<String>> {
    let style = primary_style(arena, id)?;
    Some(verified_longhands().map(|l| style.computed_value_to_string(PropertyDeclarationId::Longhand(l))).collect())
}

// A relative selector invalidation from `el` — of the changes `snapshots` hold, or of a DOM mutation, as `map` has the
// siblings around it — whose anchors are told as `relative_invalidated` says.
fn relative_invalidator<'a, 'b>(
    el: StyleNode<'a>,
    quirks_mode: QuirksMode,
    snapshots: Option<&'b SnapshotMap>,
    map: SiblingTraversalMap<StyleNode<'a>>,
) -> RelativeSelectorInvalidator<'a, 'b, StyleNode<'a>> {
    RelativeSelectorInvalidator {
        element: el,
        quirks_mode,
        snapshot_table: snapshots,
        invalidated: relative_invalidated,
        sibling_traversal_map: map,
        _marker: std::marker::PhantomData
    }
}

// The search directions an element inserted under `parent` after `prev` takes up (Firefox's
// `inherit_relative_selector_search_direction`): a `:has()` searching the parent's descendants searches it, and one
// searching the previous sibling's later siblings — or their descendants — searches it too.
fn inherited_search_path(parent: Option<StyleNode>, prev: Option<StyleNode>) -> ElementSelectorFlags {
    let mut inherited = ElementSelectorFlags::empty();
    if let Some(parent) = parent {
        inherited |= parent.relative_selector_search_direction() & ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_ANCESTOR;
    }
    if let Some(prev) = prev {
        inherited |= prev.relative_selector_search_direction() & ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_ANCESTOR_SIBLING;
    }
    inherited
}

// A `:has()` anchor `el` was invalidated as `result` says (Firefox's `process_relative_selector_invalidation_result`):
// the traversal is told the way down to what it reaches, and an anchor an `:nth-child(… of S)` or a sibling combinator
// reads from its siblings restyles them too.
fn relative_invalidated(el: StyleNode, result: &InvalidationResult) {
    if result.has_invalidated_siblings() {
        if let Some(parent) = TElement::traversal_parent(&el) {
            unsafe { parent.set_dirty_descendants() };
            mark_ancestors_dirty(parent);
        }
        return;
    }
    if result.has_invalidated_descendants() {
        unsafe { el.set_dirty_descendants() };
    }
    if result.has_invalidated_descendants() || result.has_invalidated_self() {
        mark_ancestors_dirty(el);
    }
    if result.has_invalidated_self() && !result.has_invalidated_descendants() {
        let slow = ElementSelectorFlags::HAS_SLOW_SELECTOR | ElementSelectorFlags::HAS_SLOW_SELECTOR_LATER_SIBLINGS;
        if let Some(parent) = selectors::Element::parent_element(&el).filter(|p| p.slot().selector_flags.get().intersects(slow)) {
            hint_element(parent, RestyleHint::RESTYLE_DESCENDANTS);
        }
    }
}

// `el` is styled again as `hint` says, and the traversal is told the way down to it.
fn hint_element(el: StyleNode, hint: RestyleHint) {
    if hint.is_empty() {
        return;
    }
    if let Some(mut data) = el.mutate_data() {
        data.hint.insert(hint);
    }
    mark_ancestors_dirty(el);
}

// `el`'s values (and its pseudo-elements') are to move in the next animation-only restyle, as `hint` says.
fn hint_animated_values(el: StyleNode, hint: RestyleHint) {
    match el.mutate_data() {
        Some(mut data) if data.has_styles() => data.hint.insert(hint),
        _ => return,
    }
    let mut cur = TElement::traversal_parent(&el);
    while let Some(p) = cur {
        if p.has_animation_only_dirty_descendants() {
            break;
        }
        unsafe { p.set_animation_only_dirty_descendants() };
        cur = TElement::traversal_parent(&p);
    }
}

// Whether `id`'s style, or an eager pseudo-element's of it, has `flag` — a container query's, of a pseudo-element it
// generates none of too.
fn uses(arena: &RealmArena, id: NodeId, flag: ComputedValueFlags) -> bool {
    let Some(slot) = arena.existing_style_slot(id) else { return false };
    // SAFETY: no traversal runs while a style is read.
    let Some(data) = unsafe { &*slot.data.get() }.as_ref() else { return false };
    let data = data.borrow();
    let pseudos = data.styles.pseudos.as_array().iter().flatten();
    data.styles.get_primary().into_iter().chain(pseudos).any(|style| style.flags.contains(flag))
        || data.styles.pseudos.container_query_flags().contains(flag)
}

// Every flat-tree ancestor of `el` has a dirty descendant, up to the first that already knew.
fn mark_ancestors_dirty(el: StyleNode) {
    let mut cur = TElement::traversal_parent(&el);
    while let Some(p) = cur {
        if p.has_dirty_descendants() {
            break;
        }
        unsafe { p.set_dirty_descendants() };
        cur = TElement::traversal_parent(&p);
    }
}

// `el` (`node`) snapshotted as it stands before its attributes `names` are written — unless it was since it was last
// styled — and the names noted as written, by the local name a selector names them by (`[xlink|href]` is `href`'s),
// once each.
fn snapshot_attributes(snapshots: &mut SnapshotMap, el: StyleNode, node: &crate::dom::NodeData, names: &[&str]) {
    let snapshot = snapshots.entry(TNode::opaque(&el)).or_default();
    if snapshot.attrs.is_none() {
        snapshot.attrs = Some(node.shown_attributes().map(|(k, v)| snapshot_attr(node, k, v)).collect());
    }
    for &name in names {
        let local = LocalName::from(name.rsplit(':').next().unwrap_or(name));
        if !snapshot.changed_attrs.contains(&local) {
            snapshot.changed_attrs.push(local);
        }
        snapshot.id_changed |= name == "id";
        snapshot.class_changed |= name == "class";
        snapshot.other_attributes_changed |= name != "id" && name != "class";
    }
}

// `el`'s state, snapshotted where it moved since `slot` last saw it — and the state it is now the one seen from here: the
// restyle that follows may not reach the element itself (a `:checked ~ .panel` restyles its sibling alone), and a state
// left at its old value reads as unmoved when it flips BACK. Whether it moved.
fn note_moved_state(snapshots: &mut SnapshotMap, el: StyleNode, slot: &StyleSlot) -> bool {
    let before = slot.styled_state.get();
    if el.state() == before {
        return false;
    }
    snapshots.entry(TNode::opaque(&el)).or_default().state.get_or_insert(before);
    slot.styled_state.set(el.state());
    slot.has_snapshot.set(true);
    true
}

// One attribute of `node` as a snapshot holds it: its name and namespace, and its value — the id an atom, and the class
// list and the part names their tokens, as the matcher asks for them.
fn snapshot_attr(node: &crate::dom::NodeData, key: &str, value: &str) -> (AttrIdentifier, SnapshotValue) {
    let (ns, local) = match node.attr_ns.iter().find(|(k, _, _)| k == key) {
        Some((_, ns, local)) => (web_atoms::Namespace::from(ns.as_str()), local.as_str()),
        None => (web_atoms::Namespace::default(), key),
    };
    let ident = AttrIdentifier {
        local_name: LocalName::from(local),
        name: LocalName::from(key),
        namespace: GenericAtomIdent(ns),
        prefix: None,
    };
    let value = match local {
        "id" => SnapshotValue::Atom(Atom::from(value)),
        "class" | "part" => SnapshotValue::TokenList(
            std::sync::OnceLock::from(value.to_owned()),
            value.split_ascii_whitespace().map(Atom::from).collect(),
        ),
        _ => SnapshotValue::String(value.to_owned()),
    };
    (ident, value)
}

// The styles the last traversal gave `id`, and the computed one among them.
pub(crate) fn element_styles(arena: &RealmArena, id: NodeId) -> Option<ElementDataRef<'_>> {
    let slot = arena.style_slot(id)?;
    // SAFETY: no traversal runs while a style is read.
    Some(unsafe { &*slot.data.get() }.as_ref()?.borrow())
}
// …the computed one, a box's that is placed by an anchor as the last layout resolved it (anchors.rs).
pub(crate) fn primary_style(arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
    let style = element_styles(arena, id)?.styles.get_primary().cloned()?;
    Some(if arena.anchors.is_empty() { style } else { arena.anchors.resolved_style(id, style) })
}
// …and the style the cascade gave box `id`, an element's or a generated one's, before that.
pub(crate) fn cascaded_style(arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
    match arena.get(id)?.generated_of {
        Some((_, which)) if usize::from(which) == crate::dom::FIRST_LETTER => letter_style(arena, id),
        Some((_, which)) if usize::from(which) == crate::dom::IMAGE => image_style(arena, id),
        Some((origin, which)) if !crate::dom::is_element_backed(usize::from(which)) => cascaded_generated_style(arena, origin, usize::from(which)),
        _ => element_styles(arena, id)?.styles.get_primary().cloned(),
    }
}
// Whether the box `id`, of style `s`, is an inline one, or none: its text is on the lines of a box it is in.
pub(crate) fn in_line(arena: &RealmArena, id: NodeId, s: &ComputedValues) -> bool {
    use crate::walk::WalkDisplay;
    use style::values::specified::box_::{DisplayInside, DisplayOutside};
    arena.get(id).is_some_and(|n| {
        let display = s.get_box().walk_display(n.rendering_tag());
        // (…a ruby's bases and annotations on the lines the ruby is on)
        let on_lines = || display.inside() == DisplayInside::Flow || crate::walk::is_ruby_internal(s.get_box().clone_display().inside());
        display.outside() == DisplayOutside::Inline && on_lines() || display.inside() == DisplayInside::Contents
    })
}
// The style of the `::first-letter` box `id`, as the walk made it.
pub(crate) fn letter_style(arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
    arena.first_letters.borrow().get(&id).map(|letter| letter.style.clone())
}
// …and that of the box of an image in a generated box.
pub(crate) fn image_style(arena: &RealmArena, id: NodeId) -> Option<Arc<ComputedValues>> {
    arena.content_images.borrow().get(&id).map(|image| image.style.clone())
}
// Whether an element of `style` generates no box but its contents do: `display: contents`.
pub(crate) fn boxless(style: &ComputedValues) -> bool {
    style.get_box().clone_display().is_contents()
}
// Whether a (non-replaced) box of display `d` can take size containment: not one with no principal box, a non-atomic inline (a
// `ruby` container among them), a table, or an internal table or ruby box — a hidden `<span>`, `<tr>`, `<td>` or `<rt>`
// skips nothing, as Firefox shows.
pub(crate) fn takes_size_containment(d: &Display) -> bool {
    use style::values::specified::box_::{DisplayInside, DisplayOutside};
    !d.is_none()
        && !d.is_contents()
        && !matches!(d.outside(), DisplayOutside::InternalTable | DisplayOutside::InternalRuby)
        && !matches!(d.inside(), DisplayInside::Table)
        && !(matches!(d.outside(), DisplayOutside::Inline) && matches!(d.inside(), DisplayInside::Flow | DisplayInside::Ruby))
}

// …and the style it gave `id`'s EAGER pseudo-element `pseudo` (`::before`, `::after`, …), where it made one.
pub(crate) fn eager_pseudo(arena: &RealmArena, id: NodeId, pseudo: &PseudoElement) -> Option<Arc<ComputedValues>> {
    eager_style(&*element_styles(arena, id)?, pseudo)
}

// The style of `id`'s generated box `which` that no node has one of its own for (`dom::BEFORE`, `dom::AFTER`,
// `dom::CHECKMARK`, `dom::PICKER_ICON`), where there is one: a marker's is the layout walk's (`counters::marker_style`).
pub(crate) fn generated_style(arena: &RealmArena, id: NodeId, which: usize) -> Option<Arc<ComputedValues>> {
    let style = cascaded_generated_style(arena, id, which)?;
    let placed = (!arena.anchors.is_empty()).then(|| arena.get(id)?.pseudo_box(which)).flatten();
    Some(match placed {
        Some(of) => arena.anchors.resolved_style(of, style),
        None => style,
    })
}
fn cascaded_generated_style(arena: &RealmArena, id: NodeId, which: usize) -> Option<Arc<ComputedValues>> {
    match PSEUDOS.get(which) {
        Some(pseudo) => eager_pseudo(arena, id, pseudo),
        None => arena.part_styles.borrow().get(&(id, which)).cloned(),
    }
}

// Is a box of `style`, under a parent of `parent`, a flex or grid item: its parent a flex or grid container, and
// itself a box, in flow?
fn has_aspect_ratio(style: &ComputedValues) -> bool {
    use style::values::generics::position::PreferredRatio;
    let ratio = &style.get_position().aspect_ratio;
    !(ratio.auto && matches!(ratio.ratio, PreferredRatio::None))
}
fn is_flex_or_grid_item(style: &ComputedValues, parent: Option<Arc<ComputedValues>>) -> bool {
    use style::computed_values::position::T as Position;
    let own = style.get_box();
    parent.is_some_and(|p| p.get_box().clone_display().is_item_container())
        && !own.clone_display().is_none()
        && !own.clone_display().is_contents()
        && !matches!(own.clone_position(), Position::Absolute | Position::Fixed)
}

// An element-backed pseudo-element's box in a flex or grid container blockified, as an item of it is (CSS Display 3 §2.7;
// Chrome): the engine leaves the `display` of a pseudo-element as it is, but of the ones it knows for items.
fn blockify_backed(engine: &StyleEngine, el: StyleNode, styles: &mut style::data::ElementStyles) {
    let Some(style) = styles.primary.as_ref().filter(|_| el.node().is_element_backed()) else { return };
    let display = style.get_box().clone_display();
    let block = display.equivalent_block_display(false);
    if display == block {
        return;
    }
    let boxed = |around: &StyleNode| primary_style(el.arena(), around.id).is_some_and(|s| !s.get_box().clone_display().is_contents());
    let container = std::iter::successors(el.inheritance_parent(), |around| around.inheritance_parent()).find(boxed);
    if container.and_then(|c| primary_style(el.arena(), c.id)).is_some_and(|s| s.get_box().clone_display().is_item_container()) {
        let mut item = style::properties::StyleBuilder::for_derived_style(engine.device(), None, style, None);
        item.rules = style.rules.clone();
        item.mutate_box().set_adjusted_display(block, true);
        styles.primary = Some(item.build());
    }
}

// Stylo's thread state is LAYOUT while it styles, and back when it stops — a panic included.
struct LayoutThreadState;
impl LayoutThreadState {
    fn enter() -> LayoutThreadState {
        style::thread_state::enter(style::thread_state::ThreadState::LAYOUT);
        LayoutThreadState
    }
}
impl Drop for LayoutThreadState {
    fn drop(&mut self) {
        style::thread_state::exit(style::thread_state::ThreadState::LAYOUT);
    }
}

struct NoPainters;
impl RegisteredSpeculativePainters for NoPainters {
    fn get(&self, _name: &Atom) -> Option<&dyn RegisteredSpeculativePainter> {
        None
    }
}

// Whether `new` differs from `old` in anything a layout, a hit test or a rendered-ness read can see: anything but the
// values that only paint — the background and the outline whole, and the colours, shadows and caret / scrollbar / cursor
// looks of the rest. Every one of the style engine's 22 style structs is listed below, and the value flags are not: no
// layout code reads them. A restyle that moved none of it leaves every box where it was (`Recalc::process_preorder`).
// A struct the engine adds would go unlisted — so unseen — here: `ComputedValues`' size, the structs' Arcs among it, is
// held to what it is with these 22 (`COMPUTED_VALUES_SIZE`), and a stylo that changes it fails the build until this list
// is checked against its `ComputedValuesInner`.
const COMPUTED_VALUES_SIZE: usize = 248;
const _: () = assert!(std::mem::size_of::<ComputedValues>() == COMPUTED_VALUES_SIZE, "stylo's ComputedValues changed: check `layout_relevant_change` lists every style struct");
pub(crate) fn layout_relevant_change(old: &ComputedValues, new: &ComputedValues) -> bool {
    let (o, n) = (old.get_effects(), new.get_effects());
    laid_out_change(old, new)
        || old.get_box() != new.get_box()
        || old.get_position().z_index != new.get_position().z_index
        || o.opacity != n.opacity
        || o.filter != n.filter
}
// …one a pointer that stays is not told of: an animation's of a transform, a `z-index`, an `opacity` or a `filter`, which moves no box from
// where it was laid out (Chrome 159 and Firefox 162, 2026-12-29).
fn unfelt_change(old: &ComputedValues, new: &ComputedValues) -> bool {
    (old.rules().has_animation_or_transition_rules() || new.rules().has_animation_or_transition_rules()) && !laid_out_change(old, new)
}
// Whether they differ in more of it than their transforms, their `z-index`, their `opacity` and their `filter`.
pub(crate) fn laid_out_change(old: &ComputedValues, new: &ComputedValues) -> bool {
    // (…a struct equal to `new`'s once its paint-only fields are `new`'s)
    macro_rules! same_but {
        ($get:ident) => {{
            let (o, n) = (old.$get(), new.$get());
            std::ptr::eq(o, n) || o == n
        }};
        ($get:ident $(, $field:ident)+) => {{
            let (o, n) = (old.$get(), new.$get());
            std::ptr::eq(o, n) || o == n || {
                let mut o = o.clone();
                $( o.$field = n.$field.clone(); )+
                o == *n
            }
        }};
    }
    // (…and the background and the outline, which no layout reads at all, by nothing)
    !(old.writing_mode == new.writing_mode
        && old.effective_zoom == new.effective_zoom
        && same_but!(get_box, transform, translate, rotate, scale, offset_path, offset_distance, offset_rotate, offset_anchor, offset_position)
        && same_but!(get_column)
        && same_but!(get_counters)
        && same_but!(get_font)
        && same_but!(get_inherited_box)
        && same_but!(get_inherited_svg)
        && same_but!(get_inherited_table)
        && same_but!(get_list)
        && same_but!(get_margin)
        && same_but!(get_padding)
        && same_but!(get_page)
        && same_but!(get_position, z_index)
        && same_but!(get_svg)
        && same_but!(get_table)
        && same_but!(get_ui)
        && same_but!(get_border, border_top_color, border_right_color, border_bottom_color, border_left_color)
        && same_but!(get_effects, box_shadow, opacity, filter)
        // (…but the `color` a shape's gradient may be of)
        && (!matches!(new.get_box().shape_outside, style::values::generics::basic_shape::ShapeOutside::Image(_)) || old.get_inherited_text().color == new.get_inherited_text().color)
        && same_but!(get_inherited_text, color, text_shadow, text_emphasis_color, _webkit_text_fill_color, _webkit_text_stroke_color)
        && same_but!(get_inherited_ui, accent_color, caret_color, cursor, scrollbar_color)
        && same_but!(get_text, text_decoration_color, text_decoration_style))
}

// …and whether they are alike in those values too, and of the same rules: one style as good as the other wherever it is read.
fn same_values(a: &ComputedValues, b: &ComputedValues) -> bool {
    macro_rules! same {
        ($($get:ident)+) => { true $( && (std::ptr::eq(a.$get(), b.$get()) || a.$get() == b.$get()) )+ };
    }
    a.rules() == b.rules()
        && a.custom_properties() == b.custom_properties()
        && !layout_relevant_change(a, b)
        && same!(get_background get_border get_effects get_inherited_text get_inherited_ui get_outline get_text)
}

// …and the longhands of those values, by the names an animation sets them under (`animated_properties`): an animation
// of them alone moves no box (`reconcile_animated`).
fn paint_only_property(name: &str) -> bool {
    name.starts_with("background")
        || name.starts_with("outline")
        || matches!(
            name,
            "color"
                | "border-top-color"
                | "border-right-color"
                | "border-bottom-color"
                | "border-left-color"
                | "border-block-start-color"
                | "border-block-end-color"
                | "border-inline-start-color"
                | "border-inline-end-color"
                | "box-shadow"
                | "text-shadow"
                | "text-emphasis-color"
                | "-webkit-text-fill-color"
                | "-webkit-text-stroke-color"
                | "accent-color"
                | "caret-color"
                | "cursor"
                | "scrollbar-color"
                | "text-decoration-color"
                | "text-decoration-style"
        )
}

struct Recalc<'a> {
    context: SharedStyleContext<'a>,
    // The elements it goes into, where that is the way to one element alone (`restyle_to`).
    way: Option<rustc_hash::FxHashSet<NodeId>>,
}

impl<'dom> DomTraversal<StyleNode<'dom>> for Recalc<'_> {
    fn process_preorder<F: FnMut(StyleNode<'dom>)>(
        &self,
        traversal_data: &PerLevelTraversalData,
        context: &mut StyleContext<StyleNode<'dom>>,
        node: StyleNode<'dom>,
        mut note_child: F,
    ) {
        // (…one never styled is, on the way or off it: a write to it invalidates nothing beside it — `attributes_will_change` —
        // which it has to once what is beside it is styled)
        let styled = |child: StyleNode| child.is_element() && child.borrow_data().is_some_and(|data| data.has_styles());
        let note_child = |child: StyleNode<'dom>| match &self.way {
            Some(way) if !way.contains(&child.id) && styled(child) => {
                let mut held = child.engine().held_back.borrow_mut();
                if held.last() != Some(&node.id) {
                    held.push(node.id);
                }
            }
            _ => note_child(child),
        };
        if let Some(el) = node.as_element() {
            let mut data = unsafe { el.ensure_data() };
            // (…an element whose values the restyle REPLACED — its own, or its `::before` / `::after` box's — in more than
            // what only paints is a change a layout walk reads, stamped as a DOM write is, and one the JS side's memos hear
            // of: `note_restyled`. A `:hover` that only recolours lays nothing out again: `layout_relevant_change`)
            let styles_of = |data: &style::data::ElementData| {
                [data.styles.get_primary(), data.styles.pseudos.get(&PSEUDOS[0]), data.styles.pseudos.get(&PSEUDOS[1])]
                    .map(|v| v.cloned())
            };
            let before = styles_of(&data);
            // (…the container style queries animated values may have moved, which a traversal of those alone matches no rule
            // for: the next one's to ask, down to the descendants of a named container)
            let queries = RestyleHint::RESTYLE_IF_AFFECTED_BY_STYLE_QUERIES | RestyleHint::RESTYLE_IF_AFFECTED_BY_NAMED_STYLE_CONTAINER;
            let asked = context.shared.traversal_flags.for_animation_only() && el.arena().sheets.asks_containers;
            let queried = if asked { data.hint & queries } else { RestyleHint::empty() };
            // (…the root's, whose line height the engine computes for `rlh` whether any style reads it or not:
            // `Faces::for_line_height`)
            let root = traversal_data.current_dom_depth == 0 && selectors::Element::is_root(&el);
            if root {
                el.arena().faces.with(|faces| faces.styling_root());
            }
            recalc_style_at(self, traversal_data, context, el, &mut data, note_child);
            if root {
                let primary = data.styles.get_primary();
                let read = primary.into_iter().chain(data.styles.pseudos.as_array().iter().flatten()).any(|s| {
                    s.flags.intersects(ComputedValueFlags::DEPENDS_ON_SELF_FONT_METRICS | ComputedValueFlags::DEPENDS_ON_INHERITED_FONT_METRICS)
                });
                let own = primary.map(|s| crate::walk::face_key(s.get_font()));
                el.arena().faces.with(|faces| faces.styled_root(own, read));
            }
            let engine = el.engine();
            crate::anchors::resolve_unplaced(engine, &mut data.styles);
            blockify_backed(engine, el, &mut data.styles);
            let after = styles_of(&data);
            if !queried.is_empty() {
                data.hint.insert(queried);
                mark_ancestors_dirty(el);
                engine.values_unsettled.set(true);
            }
            if let (true, Some(was), Some(is)) = (root, &before[0], &after[0]) {
                if was.get_font() != is.get_font() {
                    engine.root_font_moved.set(true);
                }
            }
            engine.containers.styled(el.arena(), el.id, before[0].as_deref(), after[0].as_deref());
            let had_styled = (el.arena().anchors.has_styled(), el.arena().snap_styled.get());
            el.arena().anchors.note_styled(el.id, after.iter().flatten());
            el.arena().timeline_names.note_styled(el.id, engine.stylist.device().default_computed_values().get_ui(), after.iter().flatten());
            if !had_styled.1 && after[0].as_deref().is_some_and(|style| crate::scroll_snap::snaps(style, root)) {
                el.arena().snap_styled.set(true);
            }
            if (el.arena().anchors.has_styled(), el.arena().snap_styled.get()) != had_styled {
                el.arena().note_observers();
                el.arena().owe_observations(crate::observations::POST_LAYOUT);
            }
            el.arena().content_visibility.styled(el.id, after[0].as_deref());
            for (pseudo, (o, n)) in PSEUDOS.iter().zip(before.iter().zip(&after).skip(1)) {
                if o.is_none() && n.is_some() {
                    engine.containers.pseudo_styled(waapi::Target { node: el.id, pseudo: Some(pseudo.clone()) });
                }
            }
            if !engine.lazy_ruled.is_empty() || engine.first_line_ruled || engine.first_letter_ruled || !engine.lazy_styles.is_empty() || engine.web_animations.animates(el.id) {
                engine.lazy_visited.borrow_mut().push((el.id, before[0].clone()));
            }
            let hidden = |style: &Option<Arc<ComputedValues>>| style.as_ref().is_some_and(|s| s.get_box().clone_display().is_none());
            if context.shared.traversal_flags.for_animation_only() && hidden(&before[0]) && !hidden(&after[0]) {
                engine.redisplayed.borrow_mut().insert(el.id);
                unsafe { el.set_dirty_descendants() };
                mark_ancestors_dirty(el);
                engine.values_unsettled.set(true);
                // (…its pseudo-elements' animations start, whatever styles those had while it was hidden: stylo looks for a
                // change of theirs alone)
                for (pseudo, style) in PSEUDOS.iter().zip(&after[1..]) {
                    if style.as_ref().is_some_and(|s| s.get_ui().specifies_animations()) {
                        let pseudo = Some(pseudo.clone());
                        let (before_change_style, after_change_style) = (None, None);
                        let task = AnimationTask { node: el.id, pseudo, before_change_style, after_change_style, tasks: UpdateAnimationsTasks::CSS_ANIMATIONS };
                        engine.owe_animation_task(task);
                    }
                }
            }
            let replaced = |o: &Option<Arc<ComputedValues>>, n: &Option<Arc<ComputedValues>>| match (o, n) {
                (Some(o), Some(n)) => !Arc::ptr_eq(o, n),
                (None, None) => false,
                _ => true,
            };
            if let Some(style) = &after[0] {
                engine.note_select_part(el, style);
            }
            if data.is_restyle() && el.arena().walked_lazily.borrow().contains_key(&el.id) {
                engine.walked_restyled.borrow_mut().push(el.id);
            }
            if before.iter().zip(&after).any(|(o, n)| replaced(o, n)) {
                if let Some(style) = &after[0] {
                    el.node().shows_image.set(crate::content_images::replaces(el.node(), style));
                }
                // (…and a change that suppresses a scroll anchoring adjustment, the element's or a pseudo-element's of it,
                // where some box holds an offset to adjust)
                if !el.arena().scrolled_nodes.is_empty() {
                    for (which, (o, n)) in before.iter().zip(&after).enumerate() {
                        if let (Some(was), Some(is)) = (o, n) {
                            if !Arc::ptr_eq(was, is) {
                                el.arena().scroll_anchors.restyled(el.id, which.checked_sub(1), was, is);
                            }
                        }
                    }
                }
                // (…one of other rules and the same values may differ on a first line or in a first letter, where it inherits others: `inheriting`)
                let elsewhere = |o: &ComputedValues, n: &ComputedValues| (engine.first_line_ruled || engine.first_letter_ruled) && o.rules() != n.rules();
                let laid_out = before.iter().zip(&after).any(|(o, n)| match (o, n) {
                    (Some(o), Some(n)) => !Arc::ptr_eq(o, n) && (layout_relevant_change(o, n) || elsewhere(o, n) || engine.relays_language(n)),
                    (None, None) => false,
                    _ => true,
                });
                if laid_out {
                    let unfelt = before.iter().zip(&after).all(|(o, n)| match (o, n) {
                        (Some(o), Some(n)) => Arc::ptr_eq(o, n) || unfelt_change(o, n),
                        (o, n) => o.is_none() && n.is_none(),
                    });
                    el.arena().mark_restyled(el.id, |arena| {
                        for (which, (o, n)) in before.iter().zip(&after).enumerate().filter(|(_, (o, n))| replaced(o, n)) {
                            let restyled = match (o, n) {
                                (Some(o), Some(n)) if !elsewhere(o, n) && !engine.relays_language(n) => Restyled::of(o, n),
                                _ => Restyled::Moved,
                            };
                            match restyled {
                                Restyled::Turned => {
                                    let turned = which.checked_sub(1).map_or(Some(el.id), |which| el.node().pseudo_box(which));
                                    if arena.settles_scrollers() {
                                        arena.turned.moved.borrow_mut().extend(turned);
                                    }
                                    turned.into_iter().for_each(|id| arena.content_visibility.turned(id));
                                }
                                Restyled::Still => {}
                                Restyled::Moved => arena.stir_restyled(el.id, o.as_deref(), n.as_deref()),
                            }
                        }
                    });
                    if !unfelt {
                        el.arena().note_felt();
                    }
                }
                // (…and the images its values use are owed a fetch at the rendering update)
                // (…a `display: none` element's pseudo-elements generate no box either, though their values are computed)
                if let Some(style) = data.styles.get_primary().filter(|s| !s.get_box().clone_display().is_none()) {
                    crate::rendered::note_css_images(el.arena(), el.id, style, false);
                    for pseudo in &PSEUDOS {
                        if let Some(style) = data.styles.pseudos.get(pseudo) {
                            crate::rendered::note_css_images(el.arena(), el.id, style, true);
                        }
                    }
                    if engine.marker_ruled() && style.get_box().clone_display().is_list_item() {
                        engine.markers_restyled.borrow_mut().push(el.id);
                    }
                }
            }
            if self.context.traversal_flags.for_animation_only() {
                unsafe { el.unset_animation_only_dirty_descendants() };
            } else {
                let slot = el.slot();
                slot.styled_state.set(el.state());
                slot.styled_filtered.set(el.arena().is_filtered(el.id));
                if el.engine().quirky() {
                    slot.styled_margins.set(crate::hints::quirky_margins(el.arena(), el.id));
                }
                if slot.selector_flags.get().contains(ElementSelectorFlags::HAS_EMPTY_SELECTOR) {
                    slot.styled_empty.set(Some(el.arena().is_empty(el.id)));
                }
                unsafe { el.unset_dirty_descendants() };
            }
        }
    }

    fn needs_postorder_traversal() -> bool {
        false
    }

    fn process_postorder(&self, _context: &mut StyleContext<StyleNode<'dom>>, _node: StyleNode<'dom>) {
        unreachable!("no postorder traversal")
    }

    fn shared_context(&self) -> &SharedStyleContext<'_> {
        &self.context
    }
}

// The arena stylo is reading and the engine reading it, for the length of one `in_arena` call. Stylo's element handle
// has to be one pointer wide (its style-sharing cache stores handles type-erased at that size), so a handle is the
// node's id alone and the arena it indexes is this; the engine is what a `style` attribute is parsed with.
thread_local! {
    static CONTEXT: Cell<(*const RealmArena, *const StyleEngine)> = const { Cell::new((std::ptr::null(), std::ptr::null())) };
    // The element a `<use>` references while the clones of its instance are matched (`inheriting_style`): the top of its tree,
    // of no parent and no sibling a selector sees.
    static INSTANCE_ROOT: Cell<Option<NodeId>> = const { Cell::new(None) };
}

// Run `f` with `arena` and `engine` as the ones every `StyleNode` reads. The engine is a pointer, as the change hooks
// write its snapshots while a handle may read it. (On a stack of its own: the matcher searches a `:has()`'s subtree, and the
// invalidation follows a selector down the tree, a call a level.)
fn in_arena<R>(arena: &RealmArena, engine: *const StyleEngine, f: impl FnOnce() -> R) -> R {
    struct Restore((*const RealmArena, *const StyleEngine));
    impl Drop for Restore {
        fn drop(&mut self) {
            CONTEXT.with(|c| c.set(self.0));
        }
    }
    let _restore = Restore(CONTEXT.with(|c| c.replace((arena as *const RealmArena, engine))));
    crate::deep_stack::on_deep_stack(f)
}

// Stylo's handle on an arena node — for a node, an element, a document and a shadow root alike, as the crate lets
// one type be all four. Only ever made for a live node, inside the `in_arena` call of the arena the lifetime borrows.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub(crate) struct StyleNode<'a> {
    id: NodeId,
    arena: std::marker::PhantomData<&'a RealmArena>,
}

// (…`#[inline]`, which each codegen unit of the crate compiles for itself: stylo's loops over elements, spread over several,
// read through these at every step, and compiled in one unit alone they came to 10% of the instructions of a restyle of many
// siblings)
impl<'a> StyleNode<'a> {
    #[inline]
    fn new(_arena: &'a RealmArena, id: NodeId) -> Self {
        StyleNode { id, arena: std::marker::PhantomData }
    }
    #[inline]
    fn at(&self, id: NodeId) -> Self {
        StyleNode { id, arena: std::marker::PhantomData }
    }
    #[inline]
    fn arena(&self) -> &'a RealmArena {
        // SAFETY: a handle exists only inside `in_arena` for the arena its lifetime borrows, which set the pointer.
        unsafe { &*CONTEXT.with(Cell::get).0 }
    }
    #[inline]
    fn tops_instance(&self) -> bool {
        INSTANCE_ROOT.get() == Some(self.id)
    }
    #[inline]
    fn engine(&self) -> &'a StyleEngine {
        // SAFETY: as `arena`.
        unsafe { &*CONTEXT.with(Cell::get).1 }
    }
    #[inline]
    fn node(&self) -> &'a crate::dom::NodeData {
        self.arena().get(self.id).expect("StyleNode points at a live node")
    }
    #[inline]
    fn slot(&self) -> &'a StyleSlot {
        let node = self.node();
        debug_assert!(node.kind == crate::dom::NodeKind::Element, "a styled node is an element");
        node.style_slot()
    }
    #[inline]
    fn classes(&self) -> &'a [Atom] {
        let node = self.node();
        node.style_slot().classes(node)
    }
    #[inline]
    fn data_cell(&self) -> &'a UnsafeCell<Option<ElementDataWrapper>> {
        &self.slot().data
    }
    fn first_child_element(&self) -> Option<Self> {
        self.arena().first_element_child(self.id).map(|c| self.at(c))
    }
    fn is_html(&self) -> bool {
        self.node().is_html()
    }
    // What an effect names as its target to animate this element, or its `pseudo`: an element-backed pseudo-element, by the
    // element it is of.
    fn animated_as(&self, pseudo: Option<PseudoElement>) -> waapi::Target {
        // (…asked several times of every element styled, few of which are generated)
        if let (None, Some((node, _))) = (&pseudo, self.node().generated_of) {
            if let Some(backed) = backed_pseudo(self.arena(), self.id, true) {
                return waapi::Target { node, pseudo: Some(backed) };
            }
        }
        waapi::Target { node: self.id, pseudo }
    }
    // What the model's animations of this element (or its `pseudo`) show now, as a rule; None where none animates it.
    fn composed_animations(
        &self,
        pseudo: Option<PseudoElement>,
        origin: waapi::AnimationOrigin,
    ) -> Option<Arc<Locked<PropertyDeclarationBlock>>> {
        let model = &self.engine().web_animations;
        let target = self.animated_as(pseudo);
        if !model.animates(target.node) {
            return None;
        }
        let mut values = Default::default();
        let arena = self.arena();
        model.compose(&target, origin, &mut values, &|a, b| tree_order(arena, a, b));
        if values.is_empty() {
            return None;
        }
        Some(Arc::new(self.engine().lock.wrap(PropertyDeclarationBlock::from_animation_value_map(&values))))
    }
}

impl PartialEq for StyleNode<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Eq for StyleNode<'_> {}

impl Hash for StyleNode<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state)
    }
}

impl fmt::Debug for StyleNode<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{}#{}>", self.node().local_name, self.id.idx)
    }
}

impl NodeInfo for StyleNode<'_> {
    fn is_element(&self) -> bool {
        self.node().kind == NodeKind::Element
    }
    fn is_text_node(&self) -> bool {
        self.node().kind == NodeKind::Text
    }
}

impl<'a> TDocument for StyleNode<'a> {
    type ConcreteNode = StyleNode<'a>;
    fn as_node(&self) -> Self::ConcreteNode {
        *self
    }
    fn is_html_document(&self) -> bool {
        self.engine().html_document
    }
    fn quirks_mode(&self) -> QuirksMode {
        self.engine().quirks
    }
    fn shared_lock(&self) -> &SharedRwLock {
        &self.engine().lock
    }
}

impl<'a> TShadowRoot for StyleNode<'a> {
    type ConcreteNode = StyleNode<'a>;
    fn as_node(&self) -> Self::ConcreteNode {
        *self
    }
    fn host(&self) -> StyleNode<'a> {
        self.at(self.node().host.expect("a shadow root has a host"))
    }
    fn style_data<'b>(&self) -> Option<&'b style::stylist::CascadeData>
    where
        Self: 'b,
    {
        self.engine().shadow_styles.get(&self.id).map(|s| &*s.styles.data)
    }
}

impl<'a> TNode for StyleNode<'a> {
    type ConcreteElement = StyleNode<'a>;
    type ConcreteDocument = StyleNode<'a>;
    type ConcreteShadowRoot = StyleNode<'a>;

    fn parent_node(&self) -> Option<Self> {
        self.arena().parent_of(self.id).map(|p| self.at(p))
    }
    fn first_child(&self) -> Option<Self> {
        self.node().children.iter().find(|&&c| self.arena().get(c).is_some()).map(|&c| self.at(c))
    }
    fn last_child(&self) -> Option<Self> {
        self.node().children.iter().rev().find(|&&c| self.arena().get(c).is_some()).map(|&c| self.at(c))
    }
    fn prev_sibling(&self) -> Option<Self> {
        let parent = self.arena().get(self.arena().parent_of(self.id)?)?;
        let i = self.node().index_in(parent)?;
        parent.children[..i]
            .iter()
            .rev()
            .find(|&&c| self.arena().get(c).is_some())
            .map(|&c| self.at(c))
    }
    fn next_sibling(&self) -> Option<Self> {
        let parent = self.arena().get(self.arena().parent_of(self.id)?)?;
        let i = self.node().index_in(parent)?;
        parent.children.get(i + 1..)?.iter().find(|&&c| self.arena().get(c).is_some()).map(|&c| self.at(c))
    }
    fn owner_doc(&self) -> Self::ConcreteDocument {
        let mut cur = *self;
        while let Some(p) = cur.parent_node() {
            cur = p;
        }
        cur
    }
    fn is_in_document(&self) -> bool {
        self.owner_doc().node().kind == NodeKind::Document
    }
    // The FLAT-tree parent: a slotted node's slot, a shadow tree's top-level node's host — and none for a host's
    // child no slot takes, which is in no flat tree.
    #[inline(always)]
    fn traversal_parent(&self) -> Option<Self::ConcreteElement> {
        let p = self.parent_node()?;
        let pn = p.node();
        if pn.shadow_root.is_some() || self.node().assigned_slot.is_some() {
            return self.node().assigned_slot.filter(|&s| self.arena().get(s).is_some()).map(|s| self.at(s));
        }
        if p.is_element() {
            return Some(p);
        }
        pn.host.map(|h| self.at(h))
    }
    fn opaque(&self) -> OpaqueNode {
        OpaqueNode(opaque_bits(self.id))
    }
    fn debug_id(self) -> usize {
        self.id.idx as usize
    }
    fn as_element(&self) -> Option<Self::ConcreteElement> {
        self.is_element().then_some(*self)
    }
    fn as_document(&self) -> Option<Self::ConcreteDocument> {
        (self.node().kind == NodeKind::Document).then_some(*self)
    }
    fn as_shadow_root(&self) -> Option<Self::ConcreteShadowRoot> {
        (self.node().kind == NodeKind::Fragment && self.node().host.is_some()).then_some(*self)
    }
}

// A node's identity as a pointer-sized word stylo can key on: its slot and generation, never zero.
fn opaque_bits(id: NodeId) -> usize {
    ((id.generation as usize) << 32 | id.idx as usize) + 1
}

// An element's flat-tree children: a host's shadow root's children, a slot's assigned nodes (its own children are
// its fallback, shown only when nothing is assigned), anything else's own children — the live ones.
pub(crate) struct Children<'a> {
    node: StyleNode<'a>,
    list: &'a [NodeId],
}

impl<'a> Iterator for Children<'a> {
    type Item = StyleNode<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        while let Some((&c, rest)) = self.list.split_first() {
            self.list = rest;
            if self.node.arena().get(c).is_some() {
                return Some(self.node.at(c));
            }
        }
        None
    }
}

impl<'a> selectors::Element for StyleNode<'a> {
    type Impl = SelectorImpl;

    fn opaque(&self) -> OpaqueElement {
        OpaqueElement::from_non_null_ptr(NonNull::new(opaque_bits(self.id) as *mut ()).unwrap())
    }
    #[inline]
    fn parent_element(&self) -> Option<Self> {
        self.arena().parent_of(self.id).filter(|&p| self.arena().is_element(p) && !self.tops_instance()).map(|p| self.at(p))
    }
    fn parent_node_is_shadow_root(&self) -> bool {
        self.parent_node().is_some_and(|p| p.as_shadow_root().is_some())
    }
    fn containing_shadow_host(&self) -> Option<Self> {
        let mut cur = self.parent_node();
        while let Some(p) = cur {
            if let Some(h) = p.node().host {
                return Some(self.at(h));
            }
            cur = p.parent_node();
        }
        None
    }
    fn is_pseudo_element(&self) -> bool {
        self.node().is_element_backed()
    }
    fn pseudo_element_originating_element(&self) -> Option<Self> {
        self.node().generated_of.map(|(origin, _)| self.at(origin))
    }
    fn prev_sibling_element(&self) -> Option<Self> {
        self.arena().prev_element_sibling(self.id).filter(|_| !self.tops_instance()).map(|s| self.at(s))
    }
    fn next_sibling_element(&self) -> Option<Self> {
        self.arena().next_element_sibling(self.id).filter(|_| !self.tops_instance()).map(|s| self.at(s))
    }
    fn first_element_child(&self) -> Option<Self> {
        self.arena().first_element_child(self.id).map(|c| self.at(c))
    }
    // A host's children where it is featureless — in its own shadow tree, whose contents they are (`:host:has()`).
    fn first_shadow_tree_element_child(&self) -> Option<Self> {
        let root = self.node().shadow_root?;
        self.arena().first_element_child(root).map(|c| self.at(c))
    }
    // …and what its `:has()` matches there are cached under: its shadow root, which is no element.
    fn shadow_root_opaque(&self) -> Option<OpaqueElement> {
        let root = self.node().shadow_root?;
        Some(OpaqueElement::from_non_null_ptr(NonNull::new(opaque_bits(root) as *mut ()).unwrap()))
    }
    fn is_html_element_in_html_document(&self) -> bool {
        self.is_html() && self.engine().html_document
    }
    fn has_local_name(&self, name: &web_atoms::LocalName) -> bool {
        self.node().local_name == *name
    }
    fn has_namespace(&self, ns: &Namespace) -> bool {
        self.node().ns == *ns
    }
    fn is_same_type(&self, other: &Self) -> bool {
        self.node().local_name == other.node().local_name && self.node().ns == other.node().ns
    }
    fn attr_matches(
        &self,
        ns: &NamespaceConstraint<&GenericAtomIdent<NamespaceStaticSet>>,
        local_name: &GenericAtomIdent<LocalNameStaticSet>,
        operation: &AttrSelectorOperation<&AtomString>,
    ) -> bool {
        let node = self.node();
        let value = match ns {
            NamespaceConstraint::Specific(url) if !url.0.is_empty() => node.ns_attr(&url.0, &local_name.0),
            NamespaceConstraint::Specific(_) => node.plain_attr(&local_name.0),
            // (…`[*|name]`: any attribute of that local name, in any namespace or none, whose value matches)
            NamespaceConstraint::Any => {
                return node.attributes.iter().any(|(key, v)| node.attribute_name(key).1 == &*local_name.0 && operation.eval_str(v));
            }
        };
        value.is_some_and(|v| operation.eval_str(v))
    }
    fn match_non_ts_pseudo_class(&self, pc: &NonTSPseudoClass, _context: &mut MatchingContext<SelectorImpl>) -> bool {
        let (arena, id) = (self.arena(), self.id);
        match pc {
            NonTSPseudoClass::Active => arena.is_active(id),
            NonTSPseudoClass::ActiveViewTransition => arena.in_view_transition(id).is_some(),
            NonTSPseudoClass::ActiveViewTransitionType(types) => {
                arena.in_view_transition(id).is_some_and(|t| t.types.iter().any(|own| types.iter().any(|ty| **ty == **own)))
            }
            NonTSPseudoClass::AnyLink | NonTSPseudoClass::Link => self.is_link(),
            NonTSPseudoClass::Visited => false,
            NonTSPseudoClass::Autofill => false,
            NonTSPseudoClass::Checked => arena.is_checked(id) || arena.is_selected(id),
            NonTSPseudoClass::Default => arena.is_default(id),
            NonTSPseudoClass::Defined => arena.is_defined(id),
            // (…a direction other than `ltr` / `rtl` is valid and matches nothing: its state is empty)
            NonTSPseudoClass::Dir(dir) => !dir.element_state().is_empty() && self.state().intersects(dir.element_state()),
            NonTSPseudoClass::Disabled => arena.is_actually_disabled(id),
            NonTSPseudoClass::Enabled => arena.is_enabled(id),
            NonTSPseudoClass::Focus => arena.is_focused(id),
            NonTSPseudoClass::FocusVisible => arena.is_focus_visible(id),
            NonTSPseudoClass::FocusWithin => arena.has_focus_within(id),
            NonTSPseudoClass::Fullscreen => arena.is_fullscreen(id),
            NonTSPseudoClass::Hover => arena.is_hovered(id),
            NonTSPseudoClass::Indeterminate => arena.is_indeterminate(id),
            NonTSPseudoClass::Invalid => arena.is_valid_pseudo(id) == Some(false),
            NonTSPseudoClass::Valid => arena.is_valid_pseudo(id) == Some(true),
            NonTSPseudoClass::Modal => arena.is_modal(id),
            NonTSPseudoClass::Open => arena.is_open(id),
            NonTSPseudoClass::Optional => arena.requiredness(id) == Some(false),
            NonTSPseudoClass::Required => arena.requiredness(id) == Some(true),
            NonTSPseudoClass::InRange => arena.is_in_range(id) == Some(true),
            NonTSPseudoClass::OutOfRange => arena.is_in_range(id) == Some(false),
            NonTSPseudoClass::Paused => arena.media_classes(id).is_some_and(|m| m.paused),
            NonTSPseudoClass::PlaceholderShown => arena.is_placeholder_shown(id),
            NonTSPseudoClass::Playing => arena.media_classes(id).is_some_and(|m| !m.paused),
            NonTSPseudoClass::Seeking => arena.media_classes(id).is_some_and(|m| m.seeking),
            NonTSPseudoClass::Buffering => arena.media_classes(id).is_some_and(|m| m.buffering),
            NonTSPseudoClass::Muted => arena.media_classes(id).is_some_and(|m| m.muted),
            NonTSPseudoClass::PopoverOpen => arena.is_popover_open(id),
            NonTSPseudoClass::ServoLeavingTopLayer => arena.has_state(id, STATE_LEAVING_TOP_LAYER),
            NonTSPseudoClass::ServoListBox => arena.is_list_box(id),
            NonTSPseudoClass::ReadOnly => !arena.is_read_write(id),
            NonTSPseudoClass::ReadWrite => arena.is_read_write(id),
            NonTSPseudoClass::Target => arena.is_target(id),
            NonTSPseudoClass::UserInvalid => arena.is_user_valid_pseudo(id) == Some(false),
            NonTSPseudoClass::UserValid => arena.is_user_valid_pseudo(id) == Some(true),
            NonTSPseudoClass::Lang(lang) => arena.matches_lang(id, &lang.to_ascii_lowercase()),
            NonTSPseudoClass::CustomState(state) => arena.has_custom_state(id, &state.0),
            // (…nothing here goes into picture-in-picture, stalls as it downloads or keeps its volume from the page)
            NonTSPseudoClass::PictureInPicture
            | NonTSPseudoClass::Stalled
            | NonTSPseudoClass::VolumeLocked
            | NonTSPseudoClass::Past
            | NonTSPseudoClass::Future
            | NonTSPseudoClass::MozMeterOptimum
            | NonTSPseudoClass::MozMeterSubOptimum
            | NonTSPseudoClass::MozMeterSubSubOptimum
            => false,
            NonTSPseudoClass::ServoNonZeroBorder => arena.has_nonzero_border(id),
        }
    }
    fn match_pseudo_element(&self, pe: &PseudoElement, _context: &mut MatchingContext<SelectorImpl>) -> bool {
        backed_pseudo(self.arena(), self.id, false).is_some_and(|pseudo| pe.selects(&pseudo))
    }
    fn apply_selector_flags(&self, flags: ElementSelectorFlags) {
        let own = flags.for_self();
        if !own.is_empty() {
            let slot = self.slot();
            // (…a `:has()` searching an element nothing styles is where its state starts being watched:
            // `snapshot_moved_states` holds it against this one)
            if own.intersects(SEARCHED) && !slot.selector_flags.get().intersects(SEARCHED) && unsafe { &*slot.data.get() }.is_none() {
                slot.styled_state.set(self.state());
            }
            slot.selector_flags.set(slot.selector_flags.get() | own);
        }
        // …on the parent NODE: a shadow tree's top-level children's go to the shadow root (`children_changed`).
        let parent = flags.for_parent();
        if !parent.is_empty() {
            let arena = self.arena();
            if let Some(slot) = arena.parent_of(self.id).and_then(|p| arena.node_style_slot(p)) {
                slot.selector_flags.set(slot.selector_flags.get() | parent);
            }
        }
    }
    fn is_link(&self) -> bool {
        self.node().is_hyperlink()
    }
    fn is_html_slot_element(&self) -> bool {
        self.is_html() && self.node().local_name == local_name!("slot")
    }
    fn assigned_slot(&self) -> Option<Self> {
        self.node().assigned_slot.map(|s| self.at(s)).filter(selectors::Element::is_html_slot_element)
    }
    fn has_id(&self, id: &AtomIdent, case: CaseSensitivity) -> bool {
        self.slot().id.as_ref().is_some_and(|own| case.eq(own.as_bytes(), id.as_bytes()))
    }
    fn has_class(&self, name: &AtomIdent, case: CaseSensitivity) -> bool {
        let mut classes = self.classes().iter();
        match case {
            CaseSensitivity::CaseSensitive => classes.map(AtomIdent::cast).any(|c| c == name),
            CaseSensitivity::AsciiCaseInsensitive => classes.any(|c| c.eq_ignore_ascii_case(&name.0)),
        }
    }
    fn has_custom_state(&self, name: &AtomIdent) -> bool {
        self.arena().has_custom_state(self.id, name)
    }
    // `exportparts` read the other way: the inner part an outer name `name` stands for here.
    fn imported_part(&self, name: &AtomIdent) -> Option<AtomIdent> {
        export_parts(self.node()).find(|(_, outer)| **outer == **name).map(|(inner, _)| inner)
    }
    fn is_part(&self, name: &AtomIdent) -> bool {
        self.node().plain_attr("part").unwrap_or("").split_ascii_whitespace().any(|p| p == &**name)
    }
    fn is_empty(&self) -> bool {
        self.arena().is_empty(self.id)
    }
    fn is_root(&self) -> bool {
        self.arena().parent_of(self.id).is_some_and(|p| self.arena().is_document(p))
    }
    fn add_element_unique_hashes(&self, filter: &mut BloomFilter) -> bool {
        each_relevant_element_hash(*self, |hash| filter.insert_hash(hash & BLOOM_HASH_MASK));
        true
    }
}

// Whether the HTML element `n` hosts a shadow tree of the browser's own that has no slot for its children, which are in no
// flat tree so: Chrome and Firefox alike (…a `<progress>`'s and a `<meter>`'s are to Chrome alone).
fn hosts_own_tree(n: &crate::dom::NodeData) -> bool {
    n.is_html() && matches!(&*n.local_name, "input" | "textarea" | "video" | "audio")
}
// Whether the element `id`, a connected one, is in the flat tree: none a host's child no slot takes, nor one of
// `hosts_own_tree`'s, nor a slot's own beside what it is assigned, nor what any of them contains.
fn in_flat_tree(arena: &RealmArena, id: NodeId) -> bool {
    let mut at = id;
    loop {
        let parent = arena.get(at).and_then(|n| n.parent).and_then(|p| arena.get(p));
        if parent.is_some_and(|p| hosts_own_tree(p) || p.is_html_named("slot") && !p.assigned.is_empty()) {
            return false;
        }
        match crate::geometry::flat_parent(arena, at) {
            Some(p) => at = p,
            None => return parent.is_none_or(|p| p.kind == NodeKind::Document),
        }
    }
}
impl<'a> TElement for StyleNode<'a> {
    type ConcreteNode = StyleNode<'a>;
    type TraversalChildrenIterator = Children<'a>;

    fn as_node(&self) -> Self::ConcreteNode {
        *self
    }
    // An `@scope` with no prelude in a shadow root's sheet is scoped to the host — the owner `<style>`'s parent when
    // that is the shadow root itself, which is where a component's sheet sits.
    fn implicit_scope_for_sheet_in_shadow_root(
        opaque_host: OpaqueElement,
        _sheet_index: usize,
    ) -> Option<ImplicitScopeRoot> {
        Some(ImplicitScopeRoot::ShadowHost(opaque_host))
    }
    // An element inherits from its flat-tree parent (a shadow tree's top-level element from its host, a slotted one
    // from its slot) — not from its DOM parent element, which a shadow tree's top-level element does not have.
    // (Inlined, and both `traversal_parent`s with it: the style sharing cache asks it of every candidate it holds a restyled element
    // against, 31 an element — a call each was 12 % of a 3000-element recolour.)
    #[inline(always)]
    fn inheritance_parent(&self) -> Option<Self> {
        TElement::traversal_parent(self)
    }
    #[inline(always)]
    fn traversal_parent(&self) -> Option<Self> {
        TNode::traversal_parent(self)
    }
    fn traversal_children(&self) -> LayoutIterator<Self::TraversalChildrenIterator> {
        let node = self.node();
        let arena = self.arena();
        let list: &'a [NodeId] = match node.shadow_root.and_then(|r| arena.get(r)) {
            Some(root) => &root.children,
            None if !node.assigned.is_empty() => &node.assigned,
            None if hosts_own_tree(node) => &[],
            None => &node.children,
        };
        LayoutIterator(Children { node: *self, list })
    }
    // (…what is in a select's picker slotted there by nothing `::slotted()` sees)
    fn slotted_nodes(&self) -> &[StyleNode<'a>] {
        let assigned: &'a [NodeId] = if selectors::Element::is_html_slot_element(self) { &self.node().assigned } else { &[] };
        // SAFETY: `StyleNode` is `repr(transparent)` over its `NodeId` (the rest is a zero-sized marker).
        unsafe { std::slice::from_raw_parts(assigned.as_ptr().cast::<StyleNode<'a>>(), assigned.len()) }
    }
    // A customizable select's picker, which has the style of its `::picker(select)`, and a `<details>`'s content.
    fn implemented_pseudo_element(&self) -> Option<PseudoElement> {
        backed_pseudo(self.arena(), self.id, false)
    }
    fn each_anonymous_content_child<F: FnMut(Self)>(&self, f: F) {
        self.node().element_backed_boxes().map(|b| self.at(b)).for_each(f);
    }
    fn is_html_element(&self) -> bool {
        self.is_html()
    }
    fn is_mathml_element(&self) -> bool {
        self.node().ns == ns!(mathml)
    }
    fn is_svg_element(&self) -> bool {
        self.node().ns == ns!(svg)
    }
    fn style_attribute(&self) -> Option<ArcBorrow<'_, Locked<PropertyDeclarationBlock>>> {
        // SAFETY: the cell is only emptied between traversals (`clear_caches`, `attr_changed` through `&mut`).
        let parsed = unsafe { &*self.slot().style_attr.get() }.get_or_init(|| {
            let node = self.node();
            let css = node.style_declarations()?;
            let engine = self.engine();
            // (…the block a CSSOM write made, while the attribute holds the text it wrote: its serialization rounds what
            // the write said — cssom_decl.rs)
            let written = node.written_style.as_ref().and_then(|w| w.declared_by(css, &engine.url, engine.quirks == QuirksMode::Quirks));
            let block = match written {
                Some(block) => block.clone(),
                None => {
                    let moved = engine.doc.and_then(|doc| self.arena().style_base(doc, css)).map(crate::cssom_decl::url_data);
                    parse_style_attribute(css, moved.as_ref().unwrap_or(&engine.url), None, engine.quirks, CssRuleType::Style)
                }
            };
            Some(Arc::new(engine.lock.wrap(block)))
        });
        parsed.as_ref().map(|a| a.borrow_arc())
    }
    fn synthesize_view_transition_dynamic_rules<V: selectors::sink::Push<ApplicableDeclarationBlock>>(&self, rules: &mut V) {
        if let Some(css) = self.arena().transition_rules(self.id) {
            let block = self.engine().dynamic_rules(css);
            rules.push(ApplicableDeclarationBlock::from_declarations(block, CascadeLevel::new(CascadeOrigin::UA), LayerOrder::root()));
        }
    }
    fn state(&self) -> ElementState {
        let arena = self.arena();
        let slot = self.slot();
        let (at, bits) = slot.state.get();
        if at == arena.mutations {
            return bits;
        }
        let bits = element_state(arena, self.id, selectors::Element::is_link(self));
        slot.state.set((arena.mutations, bits));
        bits
    }
    fn has_part_attr(&self) -> bool {
        self.node().plain_attr("part").is_some()
    }
    fn exports_any_part(&self) -> bool {
        self.node().plain_attr("exportparts").is_some()
    }
    fn id(&self) -> Option<&Atom> {
        self.slot().id.as_ref()
    }
    fn each_class<F>(&self, mut callback: F)
    where
        F: FnMut(&AtomIdent),
    {
        for c in self.classes() {
            callback(AtomIdent::cast(c));
        }
    }
    fn each_custom_state<F>(&self, _callback: F)
    where
        F: FnMut(&AtomIdent),
    {
    }
    fn each_part<F>(&self, mut callback: F)
    where
        F: FnMut(&AtomIdent),
    {
        for part in self.node().plain_attr("part").unwrap_or("").split_ascii_whitespace() {
            callback(&AtomIdent::from(part));
        }
    }
    fn each_exported_part<F>(&self, name: &AtomIdent, mut callback: F)
    where
        F: FnMut(&AtomIdent),
    {
        for (inner, outer) in export_parts(self.node()) {
            if inner == *name {
                callback(&outer);
            }
        }
    }
    fn each_attr_name<F>(&self, mut callback: F)
    where
        F: FnMut(&LocalName),
    {
        for name in self.slot().attr_names(self.node()) {
            callback(name);
        }
    }
    fn has_dirty_descendants(&self) -> bool {
        self.slot().dirty_descendants.get()
    }
    fn has_snapshot(&self) -> bool {
        self.slot().has_snapshot.get()
    }
    fn handled_snapshot(&self) -> bool {
        self.slot().handled_snapshot.get()
    }
    unsafe fn set_handled_snapshot(&self) {
        self.slot().handled_snapshot.set(true);
    }
    unsafe fn set_dirty_descendants(&self) {
        self.slot().dirty_descendants.set(true);
    }
    unsafe fn unset_dirty_descendants(&self) {
        self.slot().dirty_descendants.set(false);
    }
    fn has_animation_only_dirty_descendants(&self) -> bool {
        self.slot().animation_dirty_descendants.get()
    }
    unsafe fn set_animation_only_dirty_descendants(&self) {
        self.slot().animation_dirty_descendants.set(true);
    }
    unsafe fn unset_animation_only_dirty_descendants(&self) {
        self.slot().animation_dirty_descendants.set(false);
    }
    fn store_children_to_process(&self, _n: isize) {
        unreachable!("sequential traversal only")
    }
    fn did_process_child(&self) -> isize {
        unreachable!("sequential traversal only")
    }
    unsafe fn ensure_data(&self) -> ElementDataMut<'_> {
        let cell = unsafe { &mut *self.data_cell().get() };
        cell.get_or_insert_with(Default::default).borrow_mut()
    }
    unsafe fn clear_data(&self) {
        unsafe { *self.data_cell().get() = None };
    }
    #[inline]
    fn has_data(&self) -> bool {
        self.arena().style_slot(self.id).is_some_and(|slot| unsafe { &*slot.data.get() }.is_some())
    }
    #[inline]
    fn borrow_data(&self) -> Option<ElementDataRef<'_>> {
        let slot = self.arena().style_slot(self.id)?;
        unsafe { &*slot.data.get() }.as_ref().map(|d| d.borrow())
    }
    #[inline]
    fn mutate_data(&self) -> Option<ElementDataMut<'_>> {
        let slot = self.arena().style_slot(self.id)?;
        unsafe { &*slot.data.get() }.as_ref().map(|d| d.borrow_mut())
    }
    fn skip_item_display_fixup(&self) -> bool {
        false
    }
    fn display_contents_is_none(&self) -> bool {
        crate::walk::contents_is_none(self.arena(), self.id)
    }
    fn may_have_animations(&self) -> bool {
        true
    }
    // (…the model's: an element one animates shares no style with its siblings.)
    fn has_animations(&self, _context: &SharedStyleContext) -> bool {
        self.engine().web_animations.animates(self.animated_as(None).node)
    }
    // The CSS animations and transitions run in the model (`update_animations`), as Gecko's do.
    fn runs_css_animations(&self) -> bool {
        true
    }
    // (Run after the traversal: `StyleEngine::update_animations`.)
    fn update_animations(
        &self,
        pseudo: Option<PseudoElement>,
        before_change_style: Option<Arc<ComputedValues>>,
        after_change_style: Option<Arc<ComputedValues>>,
        tasks: UpdateAnimationsTasks,
    ) {
        let redisplayed = pseudo.is_some() && self.engine().redisplayed.borrow().contains(&self.id);
        let before_change_style = before_change_style.filter(|_| !redisplayed);
        let waapi::Target { node, pseudo } = self.animated_as(pseudo);
        let task = AnimationTask { node, pseudo, before_change_style, after_change_style, tasks };
        self.engine().owe_animation_task(task);
    }
    fn has_css_animations(&self, _context: &SharedStyleContext, pseudo: Option<PseudoElement>) -> bool {
        self.engine().web_animations.has_css_animations(&self.animated_as(pseudo))
    }
    fn has_css_transitions(&self, _context: &SharedStyleContext, pseudo: Option<PseudoElement>) -> bool {
        self.engine().web_animations.has_css_transitions(&self.animated_as(pseudo))
    }
    fn smil_override(&self) -> Option<ArcBorrow<'_, Locked<PropertyDeclarationBlock>>> {
        self.engine().smil_rules.get(&self.id).map(|rule| rule.blocks.here().borrow_arc())
    }
    // Its animations' values, composited in composite order (web-animations §5.4.2): its CSS transitions in the
    // transitions origin, every other in the animations origin.
    fn animation_rule(&self, _context: &SharedStyleContext) -> Option<Arc<Locked<PropertyDeclarationBlock>>> {
        self.composed_animations(None, waapi::AnimationOrigin::Animations)
    }
    fn transition_rule(&self, _context: &SharedStyleContext) -> Option<Arc<Locked<PropertyDeclarationBlock>>> {
        self.composed_animations(None, waapi::AnimationOrigin::Transitions)
    }
    fn pseudo_animation_declarations(&self, _context: &SharedStyleContext, pseudo: &PseudoElement) -> AnimationDeclarations {
        let mut declarations = AnimationDeclarations {
            animations: self.composed_animations(Some(pseudo.clone()), waapi::AnimationOrigin::Animations),
            transitions: self.composed_animations(Some(pseudo.clone()), waapi::AnimationOrigin::Transitions),
        };
        // (…the last ones over, an empty rule in their place: stylo leaves a pseudo-element's style as it was where it is
        // given no rule at all, and that style holds them)
        let target = waapi::Target { node: self.id, pseudo: Some(pseudo.clone()) };
        let mut animated = self.engine().animated_pseudos.borrow_mut();
        if !declarations.is_empty() {
            animated.insert(target);
        } else if !animated.is_empty() && animated.remove(&target) {
            declarations.animations = Some(Arc::new(self.engine().lock.wrap(PropertyDeclarationBlock::new())));
        }
        declarations
    }
    fn get_attr(&self, attr: &LocalName, ns: &style::Namespace) -> Option<String> {
        if NAMED.contains(&&*attr.0) {
            self.slot().reads_named.set(true);
        }
        if ns.0.is_empty() { crate::counters::sheet_attr(self.arena(), self.id, &attr.0) } else { self.node().ns_attr(&ns.0, &attr.0) }.map(str::to_owned)
    }
    fn note_queried_attributes(&self, attributes: &AttributeReferences) {
        if let Some(attributes) = attributes {
            self.engine().containers.note_attributes(attributes.keys());
        }
    }
    fn shadow_root(&self) -> Option<StyleNode<'a>> {
        self.node().shadow_root.filter(|&r| self.arena().get(r).is_some()).map(|r| self.at(r))
    }
    // (…asked of every element matched: a page with no shadow tree is not walked)
    fn containing_shadow(&self) -> Option<StyleNode<'a>> {
        let mut cur = if self.arena().has_shadow_hosts { self.parent_node() } else { None };
        while let Some(p) = cur {
            if p.as_shadow_root().is_some() {
                return Some(p);
            }
            cur = p.parent_node();
        }
        None
    }
    fn lang_attr(&self) -> Option<AttrValue> {
        None
    }
    fn match_element_lang(&self, _override_lang: Option<Option<AttrValue>>, value: &Lang) -> bool {
        self.arena().matches_lang(self.id, &value.to_ascii_lowercase())
    }
    fn is_html_media_element(&self) -> bool {
        crate::media::is_media(self.node())
    }
    fn is_html_document_body_element(&self) -> bool {
        self.is_html()
            && self.node().local_name == local_name!("body")
            && self
                .parent_node()
                .is_some_and(|p| p.is_element() && p.node().local_name == local_name!("html") && p.parent_node().is_some_and(|d| d.as_document().is_some()))
    }
    fn synthesize_presentational_hints_for_legacy_attributes<V>(&self, _visited: VisitedHandlingMode, hints: &mut V)
    where
        V: Push<ApplicableDeclarationBlock>,
    {
        let engine = self.engine();
        let mut push = |block: Arc<Locked<PropertyDeclarationBlock>>| {
            hints.push(ApplicableDeclarationBlock::from_declarations(
                block,
                CascadeLevel::new(CascadeOrigin::PresHints),
                LayerOrder::root(),
            ));
        };
        let svg = self.node().ns == ns!(svg);
        // SAFETY: as `style_attribute`'s.
        let own = unsafe { &*self.slot().hints.get() }.get_or_init(|| {
            let mut list = Vec::new();
            crate::hints::own_hints(self.arena(), self.node(), &self.arena().container_margins, &mut list);
            engine.hint_block(&list, svg)
        });
        if let Some(block) = own {
            push(block.clone());
        }
        let mut list = Vec::new();
        crate::hints::cell_hints(self.arena(), self.id, &mut list);
        crate::hints::link_hints(self.arena(), self.id, &mut list);
        crate::hints::picture_hints(self.arena(), self.id, &|media| engine.media_matches(media), &mut list);
        crate::hints::filtered_option_hints(self.arena(), self.id, &mut list);
        if engine.quirky() {
            crate::hints::quirky_margin_hints(self.arena(), self.id, &mut list);
        }
        if let Some(block) = engine.hint_block(&list, false) {
            push(block);
        }
    }
    fn local_name(&self) -> &web_atoms::LocalName {
        &self.node().local_name
    }
    fn namespace(&self) -> &Namespace {
        &self.node().ns
    }
    fn query_container_size(&self, display: &style::values::specified::Display) -> euclid::default::Size2D<Option<app_units::Au>> {
        self.engine().containers.size_of(self.arena(), self.id, display)
    }
    fn query_container_scroll_state(&self) -> ContainerScrollState {
        crate::scroll_state::shown(self.arena(), self.id)
    }
    fn has_selector_flags(&self, flags: ElementSelectorFlags) -> bool {
        self.slot().selector_flags.get().contains(flags)
    }
    // The ways a `:has()` search passed the element — one that passed it as a descendant answered as a sibling's too.
    // The relative selector invalidation's walk from a changed element up its ancestors to the earlier siblings of each
    // (`:has(~ div .x)`) ends altogether at the first earlier sibling no sibling search passed, in the stylo this links,
    // where servo/stylo goes on to the next ancestor: `.x` in the second child of the `div` reached nothing past its
    // first child, which a search of the `div`'s subtree passed as a descendant alone. Each element the walk passes is
    // asked only whether it anchors a `:has()`, which its flags answer.
    fn relative_selector_search_direction(&self) -> ElementSelectorFlags {
        let flags = self.slot().selector_flags.get();
        if self.engine().relative_backed || flags.intersects(ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_ANCESTOR) {
            ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_ANCESTOR_SIBLING
        } else if flags.contains(ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_SIBLING) {
            ElementSelectorFlags::RELATIVE_SELECTOR_SEARCH_DIRECTION_SIBLING
        } else {
            ElementSelectorFlags::empty()
        }
    }
    fn compute_layout_damage(_old: &ComputedValues, _new: &ComputedValues) -> RestyleDamage {
        RestyleDamage::empty()
    }
}

// What a hint block is cached under (`hint_block`).
type HintKey = (Vec<crate::hints::Hint>, bool, String, bool);

// How many distinct hint blocks the engine keeps before it starts over (a page has a handful).
const HINT_BLOCK_LIMIT: usize = 4096;

// How often a flush styles what its animations' values left to style again (`flush`): once for each level of elements that
// an animated `display` shows within one another, which no page nests this deep; what is left is the next flush's.
const VALUES_ROUNDS: usize = 8;

// The user-agent style sheet, and what it adds in an HTML document and in quirks mode.
const UA_SHEET: &str = include_str!("ua.css");
const UA_HTML_SHEET: &str = include_str!("ua-html.css");
const UA_QUIRKS_SHEET: &str = include_str!("ua-quirks.css");

#[cfg(test)]
mod tests {
    use super::*;
    use cssparser::SourceLocation;
    use style::error_reporting::{ContextualParseError, ParseErrorReporter};
    use style::stylesheets::Stylesheet;

    struct Errors(RefCell<Vec<String>>);
    impl ParseErrorReporter for Errors {
        fn report_error(&self, _url: &UrlExtraData, location: SourceLocation, error: ContextualParseError) {
            self.0.borrow_mut().push(format!("{}:{}: {error}", location.line + 1, location.column));
        }
    }

    // Every declaration and selector of the user-agent sheet is one stylo accepts: a rule it cannot parse is dropped
    // without a sound, and the default it carried with it.
    #[test]
    fn the_user_agent_sheets_parse_whole() {
        for sheet in [UA_SHEET, UA_HTML_SHEET, UA_QUIRKS_SHEET] {
            assert_parses_whole(sheet);
        }
    }

    fn assert_parses_whole(sheet: &str) {
        enable_properties();
        let lock = SharedRwLock::new();
        let errors = Errors(RefCell::new(Vec::new()));
        Stylesheet::from_str(
            sheet,
            UrlExtraData::from(url::Url::parse("about:blank").unwrap()),
            Origin::UserAgent,
            Arc::new(lock.wrap(MediaList::empty())),
            lock.clone(),
            None,
            Some(&errors),
            QuirksMode::NoQuirks,
            AllowImportRules::Yes,
        );
        assert_eq!(errors.0.into_inner(), Vec::<String>::new());
    }

    // Every declaration a presentational hint writes is one stylo accepts, for every mapping `hints.rs` has.
    #[test]
    fn every_hint_parses() {
        use crate::dom::{NodeData, NodeKind};
        enable_properties();
        let cases: &[(&str, &[(&str, &str)])] = &[
            ("body", &[("marginheight", "5"), ("leftmargin", "7"), ("text", "red"), ("bgcolor", "#abc"), ("background", "a b.png")]),
            ("div", &[("align", "middle")]),
            ("caption", &[("align", "bottom")]),
            ("br", &[("clear", "all")]),
            ("font", &[("color", "chucknorris"), ("face", "Georgia, serif"), ("size", "+2")]),
            ("table", &[("cellspacing", "3"), ("border", "x"), ("bordercolor", "blue"), ("align", "center"), ("width", "50%"), ("height", "20")]),
            ("td", &[("align", "justify"), ("valign", "center"), ("nowrap", ""), ("width", "10.50"), ("height", "3")]),
            ("img", &[("width", "10"), ("height", "20"), ("hspace", "2"), ("vspace", "3"), ("border", "4"), ("align", "absmiddle")]),
            ("img", &[("align", "middle")]),
            ("input", &[("type", "IMAGE"), ("width", "1"), ("height", "2"), ("align", "left"), ("border", "-1")]),
            ("textarea", &[("wrap", "OFF")]),
            ("canvas", &[("width", "300"), ("height", "150")]),
            ("iframe", &[("frameborder", "0"), ("width", "100%")]),
            ("hr", &[("align", "right"), ("size", "7"), ("color", "green"), ("width", "40")]),
            ("hr", &[("size", "1")]),
            ("hr", &[("size", "9")]),
            ("li", &[("value", "4")]),
            ("ol", &[("start", "-3")]),
            ("ol", &[("reversed", ""), ("start", "20")]),
            ("ol", &[("reversed", "")]),
            ("col", &[("valign", "top"), ("width", "0")]),
        ];
        // …and an attribute that is not one declaration of its property sets nothing at all.
        let arena_for_injection = RealmArena::default();
        let injected = StyleEngine::new(&arena_for_injection, QuirksMode::NoQuirks, true, Screen { viewport: (800.0, 600.0), ratio: 1.0, touch: false }, UrlExtraData::from(url::Url::parse("about:blank").unwrap()));
        let hints = vec![("font-family", "x; display: none".to_owned()), ("color", "red; display: none".to_owned())];
        assert!(injected.hint_block(&hints, false).is_none());
        let arena = RealmArena::default();
        let engine = StyleEngine::new(&arena, QuirksMode::NoQuirks, true, Screen { viewport: (800.0, 600.0), ratio: 1.0, touch: false }, UrlExtraData::from(url::Url::parse("about:blank").unwrap()));
        for (tag, attrs) in cases {
            let mut node = NodeData::of_kind(NodeKind::Element, Vec::new());
            node.local_name = web_atoms::LocalName::from(*tag);
            node.ns = ns!(html);
            node.attributes = attrs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            let mut hints = Vec::new();
            crate::hints::own_hints(&arena, &node, &Default::default(), &mut hints);
            assert!(!hints.is_empty(), "<{tag}> gave no hint");
            let block = engine.hint_block(&hints, false).expect("a hint block");
            let guard = engine.lock.read();
            let parsed = block.read_with(&guard).len();
            let declared: usize = hints
                .iter()
                .map(|(p, _)| match PropertyId::parse_enabled_for_all_content(p).unwrap().as_shorthand() {
                    Ok(s) => s.longhands().count(),
                    Err(_) => 1,
                })
                .sum();
            assert_eq!(parsed, declared, "<{tag}>: {hints:?}");
        }
    }
}

// A `@font-face` rule's `src` as a CSSOM serialization writes it, each `url()` the URL it RESOLVED to — the base it was
// written against is its sheet's, which an `@import`ed one's reader has no other way to know — or, one that resolves to
// none, as written.
fn font_face_src(src: &style::font_face::SourceList) -> String {
    use style::font_face::Source;
    use style_traits::ToCss;
    src.0.iter().map(|source| match source {
        Source::Url(u) => {
            let mut text = match u.url.url() {
                Some(url) => {
                    let mut out = String::new();
                    let _ = cssparser::serialize_string(url.as_str(), &mut out);
                    format!("url({out})")
                }
                None => u.url.to_css_string(),
            };
            if let Some(hint) = &u.format_hint {
                text.push_str(&format!(" format({})", hint.to_css_string()));
            }
            if !u.tech_flags.is_empty() {
                text.push_str(&format!(" tech({})", u.tech_flags.to_css_string()));
            }
            text
        }
        Source::Local(name) => format!("local({})", name.to_css_string()),
    }).collect::<Vec<_>>().join(", ")
}

// The HTML element states the selector engine's state pseudo-classes read (`:checked`, `:disabled`, `:focus`,
// `:hover`, …): each one derived from the arena — an element's attributes, its tree, and the `state` bits for what no
// attribute carries (`NodeData::state`, written by the JS side at the one place each state changes).
//
// The ancestor walks here are SHADOW-INCLUDING — a shadow root's parent is its host — as the JS DOM's `_parent` chain
// is, which every one of these rules is written against.

use web_atoms::local_name;
use crate::dom::{
    NodeData, NodeId, NodeKind, RealmArena, STATE_CHECKED, STATE_CHECKED_DIRTY, STATE_CUSTOM, STATE_FILTERED,
    STATE_FOCUSED, STATE_FORM_ASSOCIATED, STATE_FULLSCREEN, STATE_INDETERMINATE, STATE_IS_VALUE, STATE_MODAL, STATE_POPOVER_OPEN, STATE_TOP_LAYER, STATE_VIEW_TRANSITION,
    STATE_SELECTED,
};
use crate::reflect_keywords::{BUTTON_TYPE, TABLES};

// The names no custom element may take: the hyphenated SVG and MathML ones.
const RESERVED_CUSTOM_ELEMENT_NAMES: [&str; 8] = [
    "annotation-xml", "color-profile", "font-face", "font-face-src", "font-face-uri", "font-face-format",
    "font-face-name", "missing-glyph",
];

// HTML "valid floating-point number" (dom-nodes.js `isValidFloatingPoint`): `-`?, digits with an optional fraction or
// a fraction alone, then an optional exponent — and finite.
pub(crate) fn is_valid_floating_point(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = usize::from(b.first() == Some(&b'-'));
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > start
    };
    let int = digits(&mut i);
    if i < b.len() && b[i] == b'.' {
        i += 1;
        if !digits(&mut i) {
            return false;
        }
    } else if !int {
        return false;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if !digits(&mut i) {
            return false;
        }
    }
    i == b.len() && s.parse::<f64>().is_ok_and(f64::is_finite)
}

// A valid custom element name (HTML): a valid element local name — a leading ASCII letter, then any code point but NULL,
// ASCII whitespace, `/` and `>` — that starts with an ASCII lower alpha, has no ASCII upper alpha and a hyphen, and is
// none of the eight reserved SVG / MathML hyphenated names (`__dom.validCustomElementName`).
pub(crate) fn is_valid_custom_element_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.contains('-')
        && !name.contains(|c: char| c.is_ascii_uppercase() || matches!(c, '\0' | '\t' | '\n' | '\x0C' | '\r' | ' ' | '/' | '>'))
        && !RESERVED_CUSTOM_ELEMENT_NAMES.contains(&name)
}

// What a form's named getter answers (`form_named_item`): one element, several (a RadioNodeList), or none.
pub(crate) enum FormNamedItem {
    One(NodeId),
    Several,
    None,
}

// The radio groups holding a checked radio (name, form owner) and each form's default button, of one tree.
#[derive(Default)]
pub(crate) struct FormFacts {
    checked_groups: std::collections::HashSet<(Vec<u16>, Option<NodeId>)>,
    required_groups: std::collections::HashSet<(Vec<u16>, Option<NodeId>)>,
    defaults: rustc_hash::FxHashMap<NodeId, NodeId>,
}
// Those facts per tree root, as of the arena's `mutations` count — and, from a second walk that reads them (a radio's
// validity is its group's), the forms and fieldsets holding an invalid candidate for constraint validation.
#[derive(Default)]
pub(crate) struct FormFactsMemo {
    mutations: u64,
    per_root: rustc_hash::FxHashMap<NodeId, FormFacts>,
    // …and each form's named elements of a name asked (`form_named`): a form's every property read asks its named
    // getter, a builtin's name too once some control is named so.
    named: std::collections::HashMap<(NodeId, Vec<u16>), Vec<NodeId>>,
    invalid_containers: rustc_hash::FxHashMap<NodeId, std::rc::Rc<rustc_hash::FxHashSet<NodeId>>>,
}
impl FormFactsMemo {
    pub(crate) fn clear(&mut self) {
        self.per_root.clear();
        self.named.clear();
        self.invalid_containers.clear();
    }
}

// A `dir` attribute's state: an enumerated attribute, its keyword matched ASCII-case-insensitively with no trimming, so
// `dir=" rtl "` is none and sets no direction.
enum Dir {
    Ltr,
    Rtl,
    Auto,
}
fn dir_keyword(raw: &str) -> Option<Dir> {
    [("ltr", Dir::Ltr), ("rtl", Dir::Rtl), ("auto", Dir::Auto)].into_iter().find(|(k, _)| raw.eq_ignore_ascii_case(k)).map(|(_, d)| d)
}
impl NodeData {
    // Whether it is read-only (HTML's `readonly`): the attribute set where it applies — a `<textarea>`'s, an `<input>`'s
    // of a type it applies to (input_types.rs `READONLY`).
    pub(crate) fn is_read_only(&self) -> bool {
        self.plain_attr("readonly").is_some()
            && (self.is_html_named("textarea") || (self.is_html_named("input") && self.input_has(crate::input_types::READONLY)))
    }
    // An `<input>`'s type state: its `type` attribute, ASCII-lowercased, when that names one; else Text.
    pub(crate) fn input_type(&self) -> &'static str {
        crate::input_types::state(self.plain_attr("type"))
    }
    // Whether `fact` (input_types.rs `READONLY` …) applies to it as an `<input>` of its type state.
    pub(crate) fn input_has(&self, fact: u32) -> bool {
        crate::input_types::facts(self.input_type()) & fact != 0
    }
}

impl RealmArena {
    // A submit button: an `<input type=submit|image>`, or a `<button>` whose type
    // is `submit` (`button_type`).
    pub(crate) fn is_submit_button(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        if n.is_html_named("input") {
            return matches!(n.input_type(), "submit" | "image");
        }
        n.is_html_named("button") && self.button_type(id) == Some("submit")
    }
    // A `<button>`'s type, as its `type` IDL attribute answers it: the state its `type` names — `submit`, `reset` or
    // `button`, ASCII case-insensitively (reflect_keywords.rs `BUTTON_TYPE`) — else, in the Auto state (a missing or
    // invalid one), `submit` for a submit button — one no `command` / `commandfor` makes a command button, whose parent
    // is no `select` (a customizable select's button: HTML, over Chrome's `submit`) — and `button` for any other. None for
    // no node.
    pub(crate) fn button_type(&self, id: NodeId) -> Option<&'static str> {
        let n = self.get(id)?;
        if let Some(state) = TABLES[BUTTON_TYPE].state(n.plain_attr("type")) {
            return Some(state);
        }
        let command = n.plain_attr("command").is_some() || n.plain_attr("commandfor").is_some();
        let in_select = n.parent.and_then(|p| self.get(p)).is_some_and(|p| p.is_html_named("select"));
        Some(if command || in_select { "button" } else { "submit" })
    }
    // The parent, or — for a shadow root — its host.
    pub(crate) fn shadow_including_parent(&self, id: NodeId) -> Option<NodeId> {
        let node = self.get(id)?;
        node.parent.or(node.host).filter(|&p| self.get(p).is_some())
    }
    // Whether `ancestor` is `id` or a shadow-including ancestor of it.
    pub(crate) fn shadow_including_inclusive_ancestor(&self, ancestor: NodeId, id: NodeId) -> bool {
        std::iter::successors(Some(id), |&c| self.shadow_including_parent(c)).any(|c| c == ancestor)
    }
    // Is `id` in a document (shadow-including)?
    pub(crate) fn is_connected(&self, id: NodeId) -> bool {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if self.is_document(c) {
                return true;
            }
            cur = self.shadow_including_parent(c);
        }
        false
    }
    pub(crate) fn has_state(&self, id: NodeId, bit: u32) -> bool {
        self.get(id).is_some_and(|n| n.state & bit != 0)
    }

    // `:focus`: the focused element — and every shadow host whose shadow tree holds it (HTML "focused area" for
    // the purposes of `:focus`), compared host by host up from it.
    pub(crate) fn is_focused(&self, id: NodeId) -> bool {
        if self.focus_hidden {
            return false;
        }
        if self.has_state(id, STATE_FOCUSED) {
            return true;
        }
        let Some(focus) = self.focus.filter(|_| self.has_shadow_hosts) else { return false };
        let mut cur = Some(focus);
        while let Some(c) = cur {
            let node = self.get(c);
            if let Some(host) = node.and_then(|n| n.host) {
                if host == id {
                    return true;
                }
            }
            cur = self.shadow_including_parent(c);
        }
        false
    }
    // `:focus-visible`: the focused element itself, with a focus ring (`focus_ring`) — not a shadow host its shadow tree's
    // focus makes `:focus` (the ring is drawn round the element that has the focus: WPT css/selectors focus-visible-020,
    // Chrome).
    pub(crate) fn is_focus_visible(&self, id: NodeId) -> bool {
        if self.focus_hidden || !self.has_state(id, STATE_FOCUSED) {
            return false;
        }
        match self.focus_ring {
            crate::dom::RING_SHOWN => true,
            crate::dom::RING_POINTER => self.is_text_entry(id),
            _ => false,
        }
    }
    // A TEXT ENTRY: a textarea, a textual `<input>`, an editable element — whose focus ring a browser shows however the
    // focus came to it.
    pub(crate) fn is_text_entry(&self, id: NodeId) -> bool {
        self.get(id).filter(|n| n.kind == NodeKind::Element).is_some_and(|n| {
            n.is_html_named("textarea") || (n.is_html_named("input") && n.input_has(crate::input_types::TEXTUAL)) || self.is_editable(id)
        })
    }
    // `:focus-within`: the focused element or one of its FLAT-TREE ancestors (Selectors 4: "an element … whose descendant in
    // the flat tree (including non-element nodes, such as text nodes) matches the conditions for matching :focus" — a slot
    // and what holds it in its shadow tree, its assigned control focused: Chrome), up to the first top layer element, as
    // `:hover` and `:active` (`matches_user_action`).
    pub(crate) fn has_focus_within(&self, id: NodeId) -> bool {
        !self.focus_hidden && self.focus.is_some_and(|f| self.matches_user_action(0, f, id))
    }
    // Whether `id` is `on` or one of the flat-tree ancestors a user action pseudo-class matching on `on` matches on too —
    // Selectors 4 §9: "they also match on the element's flat tree ancestors, up to and including the first top layer
    // element or the root element, whichever is encountered first" (a modal dialog, a showing popover: WPT
    // css/selectors focus-within-toplayer-001) — by the `which` of the three it is, whose elements are found once a tree
    // (`RealmArena::user_action_chains`): every element of a page is asked of each.
    fn matches_user_action(&self, which: usize, on: NodeId, id: NodeId) -> bool {
        let (at, chain) = &mut self.user_action_chains.borrow_mut()[which];
        if *at != (self.mutations, Some(on)) {
            *at = (self.mutations, Some(on));
            // (…no such element any more at once, though it is shown there until its `overlay` has transitioned)
            let top = |n: NodeId| self.has_state(n, STATE_TOP_LAYER | STATE_VIEW_TRANSITION);
            let above = |&n: &NodeId| if top(n) { None } else { crate::geometry::flat_parent(self, n) };
            chain.clear();
            chain.extend(std::iter::successors(Some(on), above));
        }
        chain.contains(&id)
    }
    // Whether the element is of a kind that has states of its own beside the ones any element may have — the user action
    // ones, `:defined`, `:target`, `:dir()`, `:read-only` / `:read-write`, a popover's, `:modal`: a control's and its
    // options' and groups', a form's, a disclosure's, a media element's playback, a table's border (style.rs `element_state`).
    pub(crate) fn has_states_of_its_own(&self, id: NodeId) -> bool {
        self.get(id).filter(|n| n.is_html()).is_some_and(|n| {
            n.state & STATE_FORM_ASSOCIATED != 0
                || matches!(
                    &*n.local_name,
                    "audio" | "button" | "details" | "dialog" | "fieldset" | "form" | "input" | "optgroup" | "option" | "progress" | "select" | "table" | "textarea" | "video"
                )
        })
    }
    // `:hover`: the hovered element and its FLAT-TREE ancestors (HTML §4.16.3, "Per the definition in Selectors, :hover also
    // matches flat tree ancestors of elements that are designated" — a slot and what holds it in its shadow tree, its
    // assigned content hovered: Chrome, Firefox), and the labeled control of a label among them.
    pub(crate) fn is_hovered(&self, id: NodeId) -> bool {
        self.hover.is_some_and(|h| self.matches_user_action(1, h, id) || self.hover_controls.contains(&id))
    }
    // `:active` (HTML §4.16.3): the element the pointer pressed — any button, a disabled button too ("being activated if
    // it is in a formal activation state"; Chrome, Firefox) — and its flat-tree ancestors, as `:hover`'s; and the labeled
    // control of a label that matches, which "does not count as being activated", so nothing above it matches through it.
    pub(crate) fn is_active(&self, id: NodeId) -> bool {
        self.active.is_some_and(|a| self.matches_user_action(2, a, id) || self.active_controls.contains(&id))
    }
    // The labeled controls of the labels `id` is or is among the flat-tree ancestors of (HTML §4.10.4): those that match
    // as it does.
    pub(crate) fn label_controls(&self, id: NodeId) -> Vec<NodeId> {
        std::iter::successors(Some(id), |&n| crate::geometry::flat_parent(self, n))
            .filter(|&n| self.get(n).is_some_and(|d| d.is_html_named("label")))
            .filter_map(|label| self.labeled_control(label))
            .collect()
    }

    // An input's checkedness: its own once dirty (a click, a script's `.checked`), the `checked` attribute until then.
    pub(crate) fn checkedness(&self, n: &NodeData) -> bool {
        if n.state & STATE_CHECKED_DIRTY != 0 { n.state & STATE_CHECKED != 0 } else { n.plain_attr("checked").is_some() }
    }
    // `:checked`: an option's selectedness, or a checkbox's / radio button's checkedness — its own once dirty (a
    // click, a script's `.checked`), the `checked` attribute until then.
    pub(crate) fn is_checked(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        if n.is_html_named("option") {
            return n.state & STATE_SELECTED != 0;
        }
        if n.is_html_named("input") && matches!(n.input_type(), "checkbox" | "radio") {
            return self.checkedness(n);
        }
        false
    }
    // An option's selectedness (its `:checked`).
    pub(crate) fn is_selected(&self, id: NodeId) -> bool {
        self.get(id).is_some_and(|n| n.is_html_named("option") && n.state & STATE_SELECTED != 0)
    }
    // `:indeterminate`: a checkbox whose `indeterminate` is set, a radio button whose group has nothing checked, and a
    // `<progress>` with no value.
    pub(crate) fn is_indeterminate(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        if n.is_html_named("progress") {
            return n.plain_attr("value").is_none();
        }
        if !n.is_html_named("input") {
            return false;
        }
        match n.input_type() {
            "checkbox" => n.state & STATE_INDETERMINATE != 0,
            "radio" => !self.radio_group_has_checked(id),
            _ => false,
        }
    }
    // `id`'s radio button group (HTML §4.10.5.1.15), itself included, in tree order: the radios of its tree with its
    // name — not empty, compared exactly — and its form owner. A nameless radio is its own group.
    pub(crate) fn radio_group(&self, id: NodeId) -> Vec<NodeId> {
        let Some(me) = self.get(id).filter(|n| radio_name(n).is_some()) else { return vec![id] };
        let owner = self.form_owner(id);
        let mut group = Vec::new();
        self.find_in_tree(self.root_of(id), |c, n| {
            let radio = n.is_html_named("input") && n.input_type() == "radio";
            if radio && n.same_attr("name", me, "name") && self.form_owner(c) == owner {
                group.push(c);
            }
            false
        });
        group
    }
    // The insertion steps of the elements among `nodes` and their shadow-including descendants: the radio buttons',
    // those of SVG's animation elements (smil.rs) and, in a document that has loaded, of the `<svg>`s that begin a timeline
    // (svg_timelines.rs) — found on one walk.
    pub(crate) fn element_insertion_steps(&mut self, nodes: &[NodeId]) {
        let loaded = self.loaded_at.is_some();
        let (mut radios, mut svgs, mut animations) = (Vec::new(), Vec::new(), Vec::new());
        for &root in nodes {
            let mut stack = vec![root];
            while let Some(c) = stack.pop() {
                let Some(n) = self.get(c) else { continue };
                if n.is_html_named("input") && n.input_type() == "radio" && self.is_checked(c) {
                    radios.push(c);
                }
                if crate::svg_geometry::is_svg(n) {
                    if crate::smil::is_animation_element(n) {
                        animations.push(c);
                    } else if loaded && &*n.local_name == "svg" && crate::svg_geometry::outer_svg(self, c).is_none() {
                        svgs.push(c);
                    }
                }
                stack.extend(n.children.iter().rev());
                stack.extend(n.shadow_root);
            }
        }
        self.radio_insertion_steps(&radios);
        self.begin_svg_timelines(&svgs);
        for id in animations {
            self.insert_animation(id);
        }
    }
    // The radio buttons' insertion steps (HTML §4.10.5.1.15: a checked one that "becomes connected" or whose "form
    // owner changes" unchecks the rest of its group), of the checked `radios` inserted: each unchecks the checked
    // others of its group, the last in tree order winning — each is visited in reverse tree order, and one an earlier
    // visit unchecked is passed by. One neither connected nor with a form owner has no group to uncheck. (Each
    // unchecking a state write: `set_state` moves what it moves.)
    fn radio_insertion_steps(&mut self, radios: &[NodeId]) {
        for &r in radios {
            self.note_radio(r);
        }
        // (…one neither connected nor with a form owner neither became connected nor changed owners: nothing to uncheck)
        for &r in radios.iter().rev() {
            if self.is_connected(r) || self.form_owner(r).is_some() {
                self.uncheck_group_mates(r);
            }
        }
    }
    // …and a radio button's steps as its `checked` (to a checkedness not dirty), `name`, `type` or `form` is written, or its
    // checkedness is (`setState`) — the same §4.10.5.1.15 phenomena: its checkedness set to true, its name or its form
    // owner changed — in whatever tree it is: its group is its tree's.
    pub(crate) fn radio_steps(&mut self, id: NodeId) {
        self.note_radio(id);
        self.uncheck_group_mates(id);
    }
    // Where `id` is a checked radio button, the checked others of its group unchecked.
    fn uncheck_group_mates(&mut self, id: NodeId) {
        let radio = self.get(id).is_some_and(|n| n.is_html_named("input") && n.input_type() == "radio");
        if !radio || !self.is_checked(id) {
            return;
        }
        for other in self.checked_group_mates(id) {
            let Some(state) = self.get(other).map(|n| n.state) else { continue };
            self.set_state(other, (state | STATE_CHECKED_DIRTY) & !STATE_CHECKED);
        }
    }
    // `id`, where it is a checked radio button with a name, among the checked radios (`checked_radios`), under its name
    // and its form owner — called where one can become checked or change either: inserted, its state or an attribute it
    // reads written. (One a form's `id` written, or a form inserted, gave another owner is under its old one until then.)
    pub(crate) fn note_radio(&mut self, id: NodeId) {
        let Some(n) = self.get(id).filter(|n| n.is_html_named("input") && n.input_type() == "radio") else { return };
        let Some(name) = radio_name(n) else { return };
        if !self.is_checked(id) {
            return;
        }
        let owner = self.form_owner(id);
        let ids = self.checked_radios.entry((name, owner)).or_default();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    // The other checked radio buttons of `id`'s group — its name, form owner and tree — from the checked radios, those that
    // no longer are one under that name and owner dropped.
    fn checked_group_mates(&mut self, id: NodeId) -> Vec<NodeId> {
        let Some(name) = self.get(id).and_then(radio_name) else { return Vec::new() };
        let key = (name, self.form_owner(id));
        let Some(mut ids) = self.checked_radios.remove(&key) else { return Vec::new() };
        ids.retain(|&o| {
            self.get(o).is_some_and(|n| n.is_html_named("input") && n.input_type() == "radio" && radio_name(n).as_ref() == Some(&key.0))
                && self.is_checked(o)
                && self.form_owner(o) == key.1
        });
        let root = self.root_of(id);
        let mates = ids.iter().copied().filter(|&o| o != id && self.root_of(o) == root).collect();
        if !ids.is_empty() {
            self.checked_radios.insert(key, ids);
        }
        mates
    }
    // Does `id`'s radio button group — its name, form owner and tree — hold a checked radio? A nameless radio is its own
    // group.
    fn radio_group_has_checked(&self, id: NodeId) -> bool {
        if self.is_checked(id) {
            return true;
        }
        let Some(name) = self.get(id).and_then(radio_name) else { return false };
        let owner = self.form_owner(id);
        self.with_form_facts(self.root_of(id), |f| f.checked_groups.contains(&(name, owner)))
    }
    // What those two ask of `root`'s tree, from ONE walk of it, kept until the arena next changes: a pseudo-class asked of
    // every radio or submit button in turn walked the whole tree per element.
    fn with_form_facts<R>(&self, root: NodeId, answer: impl FnOnce(&FormFacts) -> R) -> R {
        {
            let memo = self.form_facts.borrow();
            if memo.mutations == self.mutations {
                if let Some(facts) = memo.per_root.get(&root) {
                    return answer(facts);
                }
            }
        }
        let mut facts = FormFacts::default();
        self.find_in_tree(root, |c, n| {
            if n.is_html_named("input") && n.input_type() == "radio" {
                if let Some(name) = radio_name(n) {
                    let group = (name, self.form_owner(c));
                    if n.plain_attr("required").is_some() {
                        facts.required_groups.insert(group.clone());
                    }
                    if self.is_checked(c) {
                        facts.checked_groups.insert(group);
                    }
                }
            }

            if self.is_submit_button(c) && !self.in_select(c) {
                if let Some(form) = self.form_owner(c) {
                    facts.defaults.entry(form).or_insert(c);
                }
            }
            false
        });
        let result = answer(&facts);
        let mut memo = self.form_facts.borrow_mut();
        if memo.mutations != self.mutations {
            memo.clear();
            memo.mutations = self.mutations;
        }
        memo.per_root.insert(root, facts);
        result
    }

    // The root of `id`'s tree: a document, a fragment or shadow root, or a detached subtree's top.
    pub(crate) fn root_of(&self, id: NodeId) -> NodeId {
        let mut cur = id;
        while let Some(p) = self.parent_of(cur) {
            cur = p;
        }
        cur
    }
    // The document's title element (HTML §3.1.3): where its root is an SVG `svg`, that root's first SVG `title` child;
    // else its first HTML `title` in tree order.
    pub(crate) fn title_element(&self, doc: NodeId) -> Option<NodeId> {
        let root = self.first_element_child(doc)?;
        let r = self.get(root)?;
        if r.ns == web_atoms::ns!(svg) && &*r.local_name == "svg" {
            return r.children.iter().copied().find(|&c| self.get(c).is_some_and(|n| n.ns == web_atoms::ns!(svg) && &*n.local_name == "title"));
        }
        if self.title_elements == 0 {
            return None;
        }
        self.find_in_tree(root, |_, n| n.is_html_named("title"))
    }
    // …and `document.title`: its child text, ASCII whitespace stripped and collapsed — '' with none.
    pub(crate) fn document_title(&self, doc: NodeId) -> Vec<u16> {
        let Some(title) = self.title_element(doc) else { return Vec::new() };
        let text = self.child_text(title);
        let ws = |u: &u16| matches!(*u, 0x09 | 0x0A | 0x0C | 0x0D | 0x20);
        let mut out = Vec::with_capacity(text.len());
        for run in text.split(ws).filter(|r| !r.is_empty()) {
            if !out.is_empty() {
                out.push(0x20);
            }
            out.extend_from_slice(run);
        }
        out
    }
    // The data of `id`'s child Text nodes (CDATA sections among them), in tree order: a `<title>`'s, a `<script>`'s, a
    // textarea's raw value.
    pub(crate) fn child_text(&self, id: NodeId) -> Vec<u16> {
        self.get(id).map_or_else(Vec::new, |n| {
            n.children.iter().filter_map(|&c| self.get(c)).filter(|t| t.kind == NodeKind::Text).flat_map(|t| t.data.iter().copied()).collect()
        })
    }
    // DOM `Text.wholeText`: the data of the run of contiguous Text nodes `id` is in, in tree order.
    pub(crate) fn whole_text(&self, id: NodeId) -> Vec<u16> {
        let Some(n) = self.get(id) else { return Vec::new() };
        let Some(siblings) = n.parent.and_then(|p| self.get(p)).map(|p| &p.children) else { return n.data.to_vec() };
        let is_text = |c: &NodeId| self.get(*c).is_some_and(|t| t.kind == NodeKind::Text);
        let Some(at) = siblings.iter().position(|&c| c == id) else { return n.data.to_vec() };
        let start = siblings[..at].iter().rposition(|c| !is_text(c)).map_or(0, |p| p + 1);
        siblings[start..].iter().take_while(|c| is_text(c)).filter_map(|&c| self.get(c)).flat_map(|t| t.data.iter().copied()).collect()
    }
    // The document's first `<base>` with an `href`, in tree order: the one its base URL is made from (HTML §2.4.1).
    pub(crate) fn base_element(&self, doc: NodeId) -> Option<NodeId> {
        if self.base_elements == 0 {
            return None;
        }
        self.find_in_tree(doc, |_, n| n.is_html_named("base") && n.plain_attr("href").is_some())
    }
    // The first element of `root`'s tree (itself included, shadow trees not) that `pred` takes, in tree order.
    pub(crate) fn find_in_tree(&self, root: NodeId, mut pred: impl FnMut(NodeId, &NodeData) -> bool) -> Option<NodeId> {
        let mut stack = vec![root];
        while let Some(c) = stack.pop() {
            let Some(n) = self.get(c) else { continue };
            if n.kind == NodeKind::Element && pred(c, n) {
                return Some(c);
            }
            stack.extend(n.children.iter().rev().copied());
        }
        None
    }
    // A control's form owner (form-helpers.js `formForControl`), or an `<img>`'s, which has no `form` attribute: the form
    // its `form` attribute names in its tree when it is connected (none for an empty or unmatched one, or a non-form), else
    // the form the parser gave it — whatever forms a script put it in since, until that one leaves it
    // (`parser_form_owners_removed`) — else its nearest ancestor form.
    pub(crate) fn form_owner(&self, id: NodeId) -> Option<NodeId> {
        let n = self.get(id)?;
        if let Some(form_id) = n.plain_attr("form").filter(|_| self.is_connected(id) && !n.is_html_named("img")) {
            if form_id.is_empty() {
                return None;
            }
            let hit = self.element_by_id(self.root_of(id), &n.plain_attr_units("form")?)?;
            return self.get(hit).is_some_and(|f| f.is_html_named("form")).then_some(hit);
        }
        if let Some(form) = self.parser_form_owner(id) {
            return Some(form);
        }
        let mut cur = self.parent_of(id);
        while let Some(c) = cur {
            let p = self.get(c)?;
            if p.kind != NodeKind::Element {
                break;
            }
            if p.is_html_named("form") {
                return Some(c);
            }
            cur = self.parent_of(c);
        }
        None
    }
    // What an element's `form` IDL attribute answers: its form owner — but a label's its labeled control's, where that
    // is a form-associated element (no meter nor progress bar is), and a legend's its parent's, where that is a
    // fieldset.
    pub(crate) fn form_attribute(&self, id: NodeId) -> Option<NodeId> {
        let n = self.get(id)?;
        if n.is_html_named("label") {
            let control = self.labeled_control(id)?;
            return self.get(control).filter(|c| is_form_associated(c)).and_then(|_| self.form_owner(control));
        }
        if n.is_html_named("legend") {
            let parent = self.parent_of(id)?;
            return self.get(parent).filter(|p| p.is_html_named("fieldset")).and_then(|_| self.form_owner(parent));
        }
        self.form_owner(id)
    }
    // The `<datalist>` an input's `list` IDL attribute answers: the element of its tree its `list` attribute names,
    // where that is one and the attribute applies to its type (none for a password field, a checkbox, a button…).
    pub(crate) fn list_attribute(&self, input: NodeId) -> Option<NodeId> {
        let n = self.get(input).filter(|n| n.input_has(crate::input_types::LIST))?;
        let list = self.element_by_id(self.root_of(input), &n.plain_attr_units("list")?)?;
        self.get(list).filter(|l| l.is_html_named("datalist")).map(|_| list)
    }
    // The tree a form's controls are in: its root's when it is connected; else, where no `form` attribute names it, its own
    // subtree, or the nearest one round it that holds the controls the parser gave it too.
    fn form_tree(&self, form: NodeId) -> NodeId {
        if self.is_connected(form) {
            return self.root_of(form);
        }
        self.parser_form_controls(form).fold(form, |tree, control| {
            std::iter::successors(Some(tree), |&n| self.parent_of(n)).find(|&n| self.shadow_including_ancestor(n, control)).unwrap_or(tree)
        })
    }
    // A form's default button: the first submit button in tree order whose form owner is the form, not a
    // `<select>`'s — what implicit submission submits with, and the submit button `:default` matches.
    pub(crate) fn default_button_of(&self, form: NodeId) -> Option<NodeId> {
        self.with_form_facts(self.form_tree(form), |f| f.defaults.get(&form).copied())
    }
    // A form's listed elements (HTML "listed"), in tree order: its tree's input / button / fieldset / object / output /
    // select / textarea and form-associated custom elements whose form owner it is — but an image button — what its
    // `elements` holds.
    pub(crate) fn form_listed(&self, form: NodeId) -> Vec<NodeId> {
        let root = self.form_tree(form);
        let mut listed = Vec::new();
        self.find_in_tree(root, |c, n| {
            let image = n.is_html_named("input") && n.input_type() == "image";
            if c != root && is_listed(n) && !image && self.form_owner(c) == Some(form) {
                listed.push(c);
            }
            false
        });
        listed
    }
    // Whether `el` is one of a form's named elements (HTML §4.10.3 "supported property names"): a listed element but an
    // image button, or an HTML img, whose form owner it is.
    pub(crate) fn is_form_named_candidate(&self, form: NodeId, el: NodeId) -> bool {
        let Some(n) = self.get(el).filter(|n| n.kind == NodeKind::Element) else { return false };
        let image = n.is_html_named("input") && n.input_type() == "image";
        (n.is_html_named("img") || is_listed(n) && !image) && self.form_owner(el) == Some(form)
    }
    // …and those of them whose id or name is `name` (exactly, as UTF-16), in tree order — kept until the arena next
    // changes.
    pub(crate) fn form_named(&self, form: NodeId, name: &[u16]) -> Vec<NodeId> {
        let key = (form, name.to_vec());
        {
            let memo = self.form_facts.borrow();
            if memo.mutations == self.mutations {
                if let Some(named) = memo.named.get(&key) {
                    return named.clone();
                }
            }
        }
        let named = self.find_form_named(form, name);
        let mut memo = self.form_facts.borrow_mut();
        if memo.mutations != self.mutations {
            memo.clear();
            memo.mutations = self.mutations;
        }
        memo.named.insert(key, named.clone());
        named
    }
    fn find_form_named(&self, form: NodeId, name: &[u16]) -> Vec<NodeId> {
        let root = self.form_tree(form);
        let is = |n: &NodeData, attr: &str| match n.get_attr_u16(attr) {
            Some(units) => units == name,
            None => n.plain_attr(attr).is_some_and(|v| v.encode_utf16().eq(name.iter().copied())),
        };
        let mut named = Vec::new();
        self.find_in_tree(root, |c, n| {
            if c != root && (is(n, "name") || is(n, "id")) && self.is_form_named_candidate(form, c) {
                named.push(c);
            }
            false
        });
        named
    }
    // HTML §4.10.3 a form's named getter for `name`: its named elements of the name — one, which its past names map
    // keeps under the name from then on, its entry made anew; several, a RadioNodeList the bindings make — or, with none,
    // the element its past names map has under the name: while it has not changed form owner (`past_name_holds`), the
    // entry of one that has dropped.
    pub(crate) fn form_named_item(&mut self, form: NodeId, name: &[u16]) -> FormNamedItem {
        let named = self.form_named(form, name);
        match named[..] {
            [one] => {
                let past = self.form_past_names.entry(form).or_default();
                past.retain(|(n, _)| n != name);
                past.push((name.to_vec(), one));
                FormNamedItem::One(one)
            }
            [] => {
                let Some(past) = self.form_past_names.get(&form) else { return FormNamedItem::None };
                let Some(&(_, el)) = past.iter().find(|(n, _)| n == name) else { return FormNamedItem::None };
                if self.past_name_holds(form, el) {
                    return FormNamedItem::One(el);
                }
                if let Some(past) = self.form_past_names.get_mut(&form) {
                    past.retain(|(n, _)| n != name);
                }
                FormNamedItem::None
            }
            _ => FormNamedItem::Several,
        }
    }
    // Whether a past names map entry's element still answers for its name: until it changes form owner — an image
    // button it has become too — an img (which has none) while it is one of the form's named elements.
    fn past_name_holds(&self, form: NodeId, el: NodeId) -> bool {
        match self.get(el) {
            Some(n) if n.is_html_named("img") => self.is_form_named_candidate(form, el),
            Some(_) => self.form_owner(el) == Some(form),
            None => false,
        }
    }
    // …and a fieldset's (its `elements`): its listed descendants in tree order, image buttons and nested fieldsets
    // included.
    pub(crate) fn fieldset_listed(&self, fieldset: NodeId) -> Vec<NodeId> {
        let mut listed = Vec::new();
        self.find_in_tree(fieldset, |c, n| {
            if c != fieldset && is_listed(n) {
                listed.push(c);
            }
            false
        });
        listed
    }
    fn in_select(&self, id: NodeId) -> bool {
        let mut cur = self.shadow_including_parent(id);
        while let Some(c) = cur {
            if self.get(c).is_some_and(|p| p.is_html_named("select")) {
                return true;
            }
            cur = self.shadow_including_parent(c);
        }
        false
    }
    pub(crate) fn is_filtered(&self, id: NodeId) -> bool {
        self.has_state(id, STATE_FILTERED)
    }
    // A `<select>` shown as a LIST BOX rather than a drop-down box (HTML rendering §15.5.15): `multiple`, or a display
    // size above 1 — its `size` PARSED as a non-negative integer, so ` 1 ` and junk are drop-downs. What the UA sheet's
    // `:-servo-list-box` asks, the walk's, the selectedness algorithm's and valueMissing's placeholder label option.
    pub(crate) fn is_list_box(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id).filter(|n| n.is_html_named("select")) else { return false };
        n.get_attr("multiple").is_some() || self.select_display_size(id) > 1
    }
    // …and one shown as the drop-down box.
    pub(crate) fn is_drop_down(&self, id: NodeId) -> bool {
        self.get(id).is_some_and(|n| n.is_html_named("select")) && !self.is_list_box(id)
    }
    // …a `<select>`'s DISPLAY SIZE: its `size` where that parses above 0, else 4 for a `multiple`
    // one and 1 for a drop-down.
    pub(crate) fn select_display_size(&self, id: NodeId) -> u64 {
        let Some(n) = self.get(id) else { return 1 };
        match n.get_attr("size").and_then(crate::validity::parse_positive) {
            Some(size) => size,
            None if n.get_attr("multiple").is_some() => 4,
            None => 1,
        }
    }
    // A `<table>` whose `border` maps to a non-zero width, whose cells the UA sheet frames (`:-servo-nonzero-border`).
    pub(crate) fn has_nonzero_border(&self, id: NodeId) -> bool {
        self.get(id).is_some_and(|n| n.is_html_named("table") && crate::hints::table_border(n).is_some_and(|px| px != "0px"))
    }
    // `:popover-open`: a showing popover, in a document.
    pub(crate) fn is_popover_open(&self, id: NodeId) -> bool {
        self.has_state(id, STATE_POPOVER_OPEN) && self.is_connected(id)
    }
    // `:fullscreen`: an element whose fullscreen flag is set — an iframe's as an element of its document is made so, too —
    // and no shadow host of one, as Chrome and Firefox have it, where the Fullscreen API adds "element is a shadow host
    // and the result of retargeting its node document's fullscreen element against element is element".
    pub(crate) fn is_fullscreen(&self, id: NodeId) -> bool {
        self.has_state(id, STATE_FULLSCREEN) && self.is_connected(id)
    }
    // `:modal`: an element made fullscreen, or a dialog whose is modal flag is set, in a document — which closing it or
    // taking it out of the document clears, and removing its `open` attribute does not (HTML: that runs the dialog
    // cleanup steps alone, and "the Document will still be blocked by a modal dialog"; Chrome).
    pub(crate) fn is_modal(&self, id: NodeId) -> bool {
        self.has_state(id, STATE_MODAL | STATE_FULLSCREEN) && self.is_connected(id)
    }
    // Is `id` in its document's TOP LAYER (CSS Position 4 §3.3) — a modal dialog, a showing popover, an element made
    // fullscreen: rendered as the root's sibling, so none of its ancestors is its containing block, clips it, transforms
    // it or stacks it, whatever it sits in. Its state bits alone: what `:modal` and `:popover-open` match besides — being
    // connected — they hold too, as an element's removing steps close it or hide it.
    pub(crate) fn in_top_layer(&self, id: NodeId) -> bool {
        self.is_layered(id) || self.has_state(id, STATE_VIEW_TRANSITION)
    }
    // …its place there, the bottom one 0 — None for one not in it. (A view transition's tree over them all: CSS View
    // Transitions 1 §3.2.1.)
    pub(crate) fn top_layer_place(&self, id: NodeId) -> Option<usize> {
        if self.view_transition.is_some() && self.has_state(id, STATE_VIEW_TRANSITION) {
            return Some(self.top_layer.len());
        }
        self.top_layer.iter().position(|&e| e == id)
    }
    // …and the topmost modal dialog or fullscreen element of its top layers, which blocks its document (`is_inert`).
    pub(crate) fn topmost_modal(&self) -> Option<NodeId> {
        self.top_layer.iter().rev().copied().find(|&m| self.has_state(m, STATE_MODAL | STATE_FULLSCREEN))
    }
    // `:placeholder-shown`: a `<textarea>`, or an `<input>` of a type the `placeholder` applies to, with one and an
    // empty value — the SANITIZED value, as it is shown.
    pub(crate) fn is_placeholder_shown(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        if n.plain_attr("placeholder").is_none() {
            return false;
        }
        if n.is_html_named("textarea") {
            return match &n.value {
                Some(v) => v.is_empty(),
                // A clean textarea's value is its direct Text children's data.
                None => n.children.iter().all(|&c| self.get(c).is_none_or(|t| t.kind != NodeKind::Text || t.data.is_empty())),
            };
        }
        if !n.is_html_named("input") {
            return false;
        }
        let raw = match &n.value {
            Some(v) => String::from_utf16_lossy(v),
            None => n.plain_attr("value").unwrap_or("").to_string(),
        };
        let ascii_ws = |c: char| matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ');
        // Empty once value sanitization has run (dom-nodes.js `sanitizeInputValue`).
        match n.input_type() {
            "text" | "search" | "tel" | "password" => raw.chars().all(|c| c == '\r' || c == '\n'),
            "url" => raw.chars().all(ascii_ws),
            "email" if n.plain_attr("multiple").is_some() => !raw.contains(',') && raw.chars().all(ascii_ws),
            "email" => raw.chars().all(ascii_ws),
            "number" => !is_valid_floating_point(&raw),
            _ => false,
        }
    }
    // `:required` / `:optional`: an `<input>` the `required` attribute applies to (not a button, hidden, range or color
    // one, whose `required` is ignored), a `<select>` or a `<textarea>` — `Some(required)` — or neither (`None`).
    pub(crate) fn requiredness(&self, id: NodeId) -> Option<bool> {
        let n = self.get(id)?;
        let requirable = if n.is_html_named("input") {
            n.input_has(crate::input_types::REQUIRED)
        } else {
            n.is_html_named("select") || n.is_html_named("textarea")
        };
        requirable.then(|| n.plain_attr("required").is_some())
    }
    // `:defined`: any element but a custom element — one with a valid custom element name or an `is` value (fixed at
    // creation, not the attribute) — that is not custom yet (undefined), or never will be (its upgrade failed).
    pub(crate) fn is_defined(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        if !n.is_html() || n.state & STATE_CUSTOM != 0 {
            return true;
        }
        !(is_valid_custom_element_name(&n.local_name) || n.state & STATE_IS_VALUE != 0)
    }
    // Does `id`'s radio group — some member `required` — have nothing checked (valueMissing for every member)?
    pub(crate) fn radio_group_misses_required(&self, id: NodeId) -> bool {
        let Some(name) = self.get(id).and_then(radio_name) else { return false };
        let group = (name, self.form_owner(id));
        let required = self.get(id).is_some_and(|n| n.plain_attr("required").is_some());
        self.with_form_facts(self.root_of(id), |f| {
            (required || f.required_groups.contains(&group)) && !f.checked_groups.contains(&group)
        })
    }
    // Does this form / fieldset hold an invalid candidate — a form by the controls it OWNS (a `form=` one outside it
    // included), a fieldset by its descendants?
    pub(crate) fn contains_invalid(&self, id: NodeId) -> bool {
        let root = self.root_of(id);
        {
            let memo = self.form_facts.borrow();
            if memo.mutations == self.mutations {
                if let Some(set) = memo.invalid_containers.get(&root) {
                    return set.contains(&id);
                }
            }
        }
        let mut set = rustc_hash::FxHashSet::default();
        self.find_in_tree(root, |c, n| {
            let control = matches!(&*n.local_name, "input" | "select" | "textarea" | "button")
                || n.state & STATE_FORM_ASSOCIATED != 0;
            if control && self.will_validate(c) && self.validity(c) != 0 {
                if let Some(form) = self.form_owner(c) {
                    set.insert(form);
                }
                let mut up = self.parent_of(c);
                while let Some(p) = up {
                    if self.get(p).is_some_and(|e| e.is_html_named("fieldset")) {
                        set.insert(p);
                    }
                    up = self.parent_of(p);
                }
            }
            false
        });
        let answer = set.contains(&id);
        let mut memo = self.form_facts.borrow_mut();
        if memo.mutations != self.mutations {
            memo.clear();
            memo.mutations = self.mutations;
        }
        memo.invalid_containers.insert(root, std::rc::Rc::new(set));
        answer
    }

    // `:target`: the realm document's target element (HTML "scroll to the fragment" sets it to the indicated part of its
    // fragment, and nothing else moves it: an id written later makes no other element the target, nor the target none —
    // Chrome, Firefox) wherever it goes — removed, into a fragment, into a shadow tree — but into another document, a
    // template's contents' inert one too, as `:target` matches the target element of the element's node document alone
    // (Selectors 4 §8.2; Chrome — Firefox matches it there too) until it is adopted back; or, while the document's parser
    // runs, the indicated part as it resolves now ("try to scroll to the fragment", tried again until it is found or the
    // parser stops) — which only an element whose own id or name is one of the fragments can be, so every other answers
    // without walking the tree.
    pub(crate) fn is_target(&self, id: NodeId) -> bool {
        let Some(target) = &self.target else { return false };
        if !(target.tries && self.document_states.lifecycle(target.doc).is_parsing()) {
            return target.element == Some(id) && !target.adopted_out;
        }
        let Some(n) = self.get(id) else { return false };
        let named = |f: &str| n.is_html_named("a") && n.plain_attr("name") == Some(f);
        target.fragments.iter().any(|f| n.get_attr("id") == Some(f.as_str()) || named(f))
            && self.root_of(id) == target.doc
            && self.indicated_part(target.doc, &target.fragments) == Some(id)
    }
    // The target element of the document `doc` in realm `cid`, or none — removed from it or not: what makes it the
    // target element is the scroll to the fragment, not where it is (HTML "flush autofocus candidates" runs none while
    // there is one, connected or not — Chrome).
    pub(crate) fn target_element_of(&self, cid: i32, doc: NodeId) -> Option<NodeId> {
        let target = self.realm_state(cid)?.target.as_ref().filter(|t| t.doc == doc)?;
        if target.tries && self.document_states.lifecycle(doc).is_parsing() {
            return self.indicated_part(doc, &target.fragments);
        }
        target.element
    }
    // …its indicated part for its target fragments: the first element of its tree with the id of one of them, tried in
    // turn, else the first HTML `<a>` with that name.
    pub(crate) fn indicated_part(&self, doc: NodeId, fragments: &[String]) -> Option<NodeId> {
        let named = |n: &NodeData, f: &str| n.is_html_named("a") && n.plain_attr("name") == Some(f);
        fragments.iter().find_map(|f| {
            self.find_in_tree(doc, |_, e| e.get_attr("id") == Some(f.as_str())).or_else(|| self.find_in_tree(doc, |_, e| named(e, f)))
        })
    }
    // HTML's DIRECTIONALITY (§3.2.6.4, dom-nodes.js `_directionality`) — what `:dir()` matches, true for rtl: the
    // nearest shadow-including inclusive ancestor that decides by ITSELF (`own_directionality`), the root's ltr where
    // none does. Every element on the walk up is remembered as of `mutations`, so a page's state scan asks each once:
    // a descendant stops at its parent's answer.
    pub(crate) fn is_rtl(&self, id: NodeId) -> bool {
        if !self.direction_sources {
            return false;
        }
        {
            let mut memo = self.directionality.borrow_mut();
            if memo.0 != self.mutations {
                *memo = (self.mutations, Default::default());
            }
        }
        let mut path = Vec::new();
        let mut cur = Some(id);
        let mut rtl = false;
        while let Some(c) = cur {
            if let Some(&known) = self.directionality.borrow().1.get(&c) {
                rtl = known;
                break;
            }
            path.push(c);
            if let Some(own) = self.own_directionality(c) {
                rtl = own;
                break;
            }
            cur = self.shadow_including_parent(c);
        }
        let mut memo = self.directionality.borrow_mut();
        for c in path {
            memo.1.insert(c, rtl);
        }
        rtl
    }
    // The steps an element decides its directionality by ITSELF (`ownDirectionalityStep`), None where it inherits: an
    // HTML element's valid `dir` (an enumerated attribute, its keyword matched ASCII-case-insensitively and NOT
    // trimmed — a `dir` on an SVG or MathML element is no such attribute, Chrome and Firefox), `auto` or a `<bdi>`
    // with none resolving by its content, a telephone `<input>` with none ltr (a number is written left to right in
    // any script).
    fn own_directionality(&self, id: NodeId) -> Option<bool> {
        let n = self.get(id).filter(|n| n.kind == NodeKind::Element && n.is_html())?;
        match n.plain_attr("dir").and_then(dir_keyword) {
            Some(Dir::Ltr) => Some(false),
            Some(Dir::Rtl) => Some(true),
            Some(Dir::Auto) => Some(self.resolve_auto(id)),
            None if n.is_html_named("input") && n.input_type() == "tel" => Some(false),
            None if n.is_html_named("bdi") => Some(self.resolve_auto(id)),
            None => None,
        }
    }
    // A text control's from its VALUE (`controlAutoDir` — an `<input>` of a type whose value is no text, ltr), anything
    // else's from the first strong character of its text (`autoDirectionality`): in tree order, skipping what sets its
    // own direction (an HTML element's valid `dir`, a `<bdi>`, an HTML `<script>` / `<style>` / `<textarea>`), a
    // shadow tree's `<slot>` ending the scan with its HOST's directionality — and a `<slot>` itself scanning its
    // ASSIGNED nodes where it has any, its own children where it has none.
    fn resolve_auto(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        let strong = crate::unicode::first_strong_direction;
        if n.is_html_named("textarea") {
            return match &n.value {
                Some(v) => strong(v),
                None => n.children.iter().filter_map(|&c| self.get(c)).filter(|t| t.kind == NodeKind::Text).find_map(|t| strong(&t.data)),
            }
            .unwrap_or(false);
        }
        if n.is_html_named("input") {
            if n.input_has(crate::input_types::NO_DIRECTIONAL_VALUE) {
                return false;
            }
            return match &n.value {
                Some(v) => strong(v),
                None => n.plain_attr_units("value").and_then(|v| strong(&v)),
            }
            .unwrap_or(false);
        }
        let first: &[NodeId] = if n.is_html_named("slot") && !n.assigned.is_empty() { &n.assigned } else { &n.children };
        let mut stack: Vec<NodeId> = first.iter().rev().copied().collect();
        while let Some(c) = stack.pop() {
            let Some(k) = self.get(c) else { continue };
            match k.kind {
                NodeKind::Text => {
                    if let Some(rtl) = strong(&k.data) {
                        return rtl;
                    }
                }
                NodeKind::Element => {
                    let own = k.is_html()
                        && (["bdi", "script", "style", "textarea"].iter().any(|t| k.is_html_named(t))
                            || k.plain_attr("dir").and_then(dir_keyword).is_some());
                    if own {
                        continue;
                    }
                    if k.is_html_named("slot") {
                        if let Some(host) = self.slot_host(c) {
                            return crate::deep_stack::on_deep_stack(|| self.is_rtl(host));
                        }
                    }
                    stack.extend(k.children.iter().rev().copied());
                }
                _ => {}
            }
        }
        false
    }
    // The shadow host of the tree `id` is in, if it is in one.
    fn slot_host(&self, id: NodeId) -> Option<NodeId> {
        let mut cur = id;
        while let Some(p) = self.get(cur)?.parent {
            cur = p;
        }
        self.get(cur)?.host
    }
    // `:open`: a `<details>` or `<dialog>` with the `open` attribute, or a customizable select whose picker is showing — as
    // long as it is a drop-down box (HTML: "select elements that are a drop-down box and whose drop-down boxes are open").
    pub(crate) fn is_open(&self, id: NodeId) -> bool {
        self.get(id)
            .is_some_and(|n| ((n.is_html_named("details") || n.is_html_named("dialog")) && n.plain_attr("open").is_some()) || (self.is_drop_down(id) && self.open_picker_of(id).is_some()))
    }

    // HTML "actually disabled": a form control — a form-associated custom element included — with its own
    // `disabled`, or inside a disabled `<fieldset>` but not in that fieldset's first `<legend>`; an `<optgroup>` or
    // `<option>` with its own, or in a disabled `<optgroup>` / `<select>` it belongs to. Ancestors in its own tree: a
    // control in a shadow tree under a disabled fieldset is not disabled by it (Chrome, as the spec's "ancestor").
    pub(crate) fn is_actually_disabled(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        if !n.is_html() {
            return false;
        }
        let tag = &*n.local_name;
        let disableable = matches!(tag, "button" | "input" | "select" | "textarea" | "fieldset" | "optgroup" | "option");
        if !disableable && n.state & STATE_FORM_ASSOCIATED == 0 {
            return false;
        }
        if n.plain_attr("disabled").is_some() {
            return true;
        }
        if tag == "option" || tag == "optgroup" {
            // The list-of-options path up to the `<select>`: an option, an `<hr>` or a `<datalist>` ends it, and so
            // does a second `<optgroup>` (a nested one is no member), while any other element is a transparent
            // wrapper.
            let mut crossed_optgroup = false;
            let mut cur = self.parent_of(id);
            while let Some(c) = cur {
                let Some(p) = self.get(c) else { break };
                if p.kind == NodeKind::Element {
                    match &*p.local_name {
                        "select" => return self.is_actually_disabled(c),
                        "option" | "hr" | "datalist" => return false,
                        "optgroup" => {
                            if tag == "optgroup" || crossed_optgroup {
                                return false;
                            }
                            crossed_optgroup = true;
                            if p.plain_attr("disabled").is_some() {
                                return true;
                            }
                        }
                        _ => {}
                    }
                }
                cur = self.parent_of(c);
            }
            return false;
        }
        let mut cur = self.parent_of(id);
        while let Some(c) = cur {
            if self.get(c).is_some_and(|p| p.is_html_named("fieldset") && p.plain_attr("disabled").is_some())
                && !self.in_first_legend(id, c)
            {
                return true;
            }
            cur = self.parent_of(c);
        }
        false
    }
    // Is `id` inside `fieldset`'s first `<legend>` child?
    fn in_first_legend(&self, id: NodeId, fieldset: NodeId) -> bool {
        let Some(f) = self.get(fieldset) else { return false };
        let legend = f.children.iter().copied().find(|&c| self.get(c).is_some_and(|n| n.is_html_named("legend")));
        legend.is_some_and(|l| self.shadow_including_ancestor(l, id))
    }
    // `:enabled`: a form control (a form-associated custom element included) that is not actually disabled.
    pub(crate) fn is_enabled(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        let enableable = n.is_html()
            && (matches!(
                &*n.local_name,
                "button" | "input" | "select" | "textarea" | "optgroup" | "option" | "fieldset"
            ) || n.state & STATE_FORM_ASSOCIATED != 0);
        enableable && !self.is_actually_disabled(id)
    }
    // `:read-write`: a mutable text-entry `<input>` or `<textarea>` (not `readonly`, not actually disabled), or an
    // element in an editing host.
    pub(crate) fn is_read_write(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        if n.is_html_named("input") {
            return n.input_has(crate::input_types::READONLY) && !n.is_read_only() && !self.is_actually_disabled(id);
        }
        if n.is_html_named("textarea") {
            return !n.is_read_only() && !self.is_actually_disabled(id);
        }
        self.is_editable(id)
    }
    // Is `id` in an editing host (`editing_host`)?
    pub(crate) fn is_editable(&self, id: NodeId) -> bool {
        self.editing_host(id).is_some()
    }
    // The root editable element of `id` (Chrome's and Firefox's: what a command edits in and fires `input` at, a
    // selection moves to the ends of by `documentboundary`): its editing host's highest inclusive ancestor in an unbroken
    // chain of editable elements — a `contenteditable=false` island breaks it, a `contenteditable=true` nested in an
    // editable element does not — in design mode (or under an editable document element) the document's body
    // (`design_mode_body`). None where `id` (an element, or a node's parent element) is not editable.
    pub(crate) fn editing_root(&self, id: NodeId) -> Option<NodeId> {
        let start = if self.is_element(id) { id } else { self.parent_of(id).filter(|&p| self.is_element(p))? };
        let mut root = self.editing_host(start)?;
        while let Some(parent) = self.parent_of(root).filter(|&p| self.is_element(p) && self.is_editable(p)) {
            root = parent;
        }
        Some(self.design_mode_body(root, start))
    }
    // An editing host or root as the edits go by it: the document element a design-mode document's walk ends at — or an
    // editable document element's — its body instead, where it has one and `start` is in it, in the head, or the document
    // element itself: what a page edits there is the body's content, never the head (Chrome: a caret in the `<title>`
    // types at the body's start, `selectAll` selects the body's content; Blink's highest editable root stops at the
    // body). Another child of the document element — one a script put beside the body — edits in place, as in Chrome.
    pub(crate) fn design_mode_body(&self, root: NodeId, start: NodeId) -> NodeId {
        let doc = self.parent_of(root).filter(|&d| self.get(d).is_some_and(|n| n.kind == NodeKind::Document));
        let Some(body) = doc.and_then(|d| self.relative(d, crate::dom::RELATIVE_BODY)) else { return root };
        let head = self.get(root).and_then(|n| n.children.iter().copied().find(|&c| self.get(c).is_some_and(|h| h.is_html_named("head"))));
        let canonical = start == root || self.shadow_including_ancestor(body, start) || head.is_some_and(|h| self.shadow_including_ancestor(h, start));
        if canonical { body } else { root }
    }
    // The submittable elements whose values a form's entry list takes (HTML "construct the entry list" step 5.1), in tree
    // order: its tree's button / input / select / textarea and form-associated custom elements whose form owner it is —
    // but one with a `<datalist>` ancestor, and one actually disabled unless it is the submitter, whose name and value
    // a submission takes whatever disabled it as it fired.
    pub(crate) fn form_submittables(&self, form: NodeId, submitter: Option<NodeId>) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.find_in_tree(self.form_tree(form), |c, n| {
            let control = n.is_html() && matches!(&*n.local_name, "button" | "input" | "select" | "textarea");
            if (control || n.state & STATE_FORM_ASSOCIATED != 0)
                && self.form_owner(c) == Some(form)
                && (Some(c) == submitter || !self.is_actually_disabled(c))
                && !self.in_datalist(c)
            {
                out.push(c);
            }
            false
        });
        out
    }
    // Whether an element is a field that blocks implicit submission (HTML §4.10.21.2) of its form: an input in the
    // Text, Search, Telephone, URL, Email, Password or Number state — HTML's list has the date and time states too, which
    // block nothing in Chrome 159 and Firefox 162, and a form of one such field alone submits nothing on its Enter.
    fn blocks_implicit_submission(&self, id: NodeId) -> bool {
        self.get(id).is_some_and(|n| {
            n.is_html_named("input")
                && matches!(n.input_type(), "text" | "search" | "tel" | "url" | "email" | "password" | "number")
        })
    }
    // Whether `control` is a field the user's Enter submits from (HTML §4.10.21.2) — a text entry, a date or a number field,
    // read-only too, a checkbox or a radio button (Chrome and Firefox: HTML leaves which to the user agent, "hitting the
    // "enter" key while a text control is focused" its example), not a range (Firefox; Chrome submits), a color or a file field
    // (whose Enter opens its picker, Chrome).
    pub(crate) fn submits_implicitly(&self, control: NodeId) -> bool {
        self.get(control).is_some_and(|n| {
            n.is_html_named("input") && (n.input_has(crate::input_types::READONLY) || matches!(n.input_type(), "checkbox" | "radio"))
        })
    }
    // …and the form that submits, whatever a listener made of the field since: its form owner, where the form has a default
    // button — or, with none, where `control` is the only field that blocks implicit submission the form has (Chrome; Firefox
    // submits from a checkbox beside that one field too).
    pub(crate) fn implicit_submission_form(&self, control: NodeId) -> Option<NodeId> {
        let form = self.form_owner(control)?;
        if self.default_button_of(form).is_some() {
            return Some(form);
        }
        if !self.blocks_implicit_submission(control) {
            return None;
        }
        let mut blocking = 0;
        self.find_in_tree(self.form_tree(form), |c, _| {
            if self.blocks_implicit_submission(c) && self.form_owner(c) == Some(form) {
                blocking += 1;
            }
            blocking > 1
        });
        (blocking == 1).then_some(form)
    }
    fn in_datalist(&self, id: NodeId) -> bool {
        let mut cur = self.parent_of(id);
        while let Some(c) = cur {
            if self.get(c).is_some_and(|n| n.is_html_named("datalist")) {
                return true;
            }
            cur = self.parent_of(c);
        }
        false
    }
    // A labelable element (HTML §4.10.2): a button, input but a hidden one, meter, output, progress, select or textarea —
    // or a form-associated custom element.
    pub(crate) fn is_labelable(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id).filter(|n| n.kind == NodeKind::Element) else { return false };
        if n.state & STATE_FORM_ASSOCIATED != 0 {
            return true;
        }
        n.is_html()
            && match &*n.local_name {
                "input" => n.input_type() != "hidden",
                "button" | "meter" | "output" | "progress" | "select" | "textarea" => true,
                _ => false,
            }
    }
    // A label's labeled control (HTML §4.10.4): with a `for` attribute, the first element of its tree with that id —
    // none for an empty one — where that is labelable; else its first labelable descendant in tree order.
    pub(crate) fn labeled_control(&self, label: NodeId) -> Option<NodeId> {
        let n = self.get(label)?;
        if let Some(target) = n.plain_attr("for") {
            if target.is_empty() {
                return None;
            }
            let hit = self.element_by_id(self.root_of(label), &n.plain_attr_units("for")?)?;
            return self.is_labelable(hit).then_some(hit);
        }
        n.children.iter().find_map(|&c| self.find_in_tree(c, |c, _| self.is_labelable(c)))
    }
    // A labelable element's labels (its `labels`), in tree order: the HTML labels of its tree whose labeled control it
    // is — none for an element that is not labelable.
    pub(crate) fn labels_of(&self, control: NodeId) -> Vec<NodeId> {
        if !self.is_labelable(control) {
            return Vec::new();
        }
        let mut labels = Vec::new();
        self.find_in_tree(self.root_of(control), |c, n| {
            if n.is_html_named("label") && self.labeled_control(c) == Some(control) {
                labels.push(c);
            }
            false
        });
        labels
    }
    // Interactive content (HTML §3.2.5.2.7), as a label's activation behaviour asks: an event targeted at it, or inside
    // it, is its own, not the label's.
    fn is_interactive_content(&self, n: &NodeData) -> bool {
        if !n.is_html() {
            return false;
        }
        match &*n.local_name {
            "button" | "select" | "textarea" | "label" | "summary" | "details" | "embed" | "iframe" => true,
            "input" => n.input_type() != "hidden",
            "a" | "area" => n.plain_attr("href").is_some(),
            "audio" | "video" => n.plain_attr("controls").is_some(),
            "img" => n.plain_attr("usemap").is_some(),
            _ => false,
        }
    }
    // The label a click on `id` activates the labeled control of (HTML "click in a label"): itself, where it is an HTML
    // label; none where it is interactive content; else its nearest label ancestor short of any interactive one — in
    // the flat tree, as the click's path climbs: a node slotted into a label in a shadow tree is in it (Chrome alike).
    // None, too, where the click is on the label's labeled control or inside it — its own (Chrome: a click inside a
    // labeled form-associated custom element or `<output>` is not handed back to it).
    pub(crate) fn label_to_activate(&self, id: NodeId) -> Option<NodeId> {
        let label = self.enclosing_label(id)?;
        let inside = self.labeled_control(label).is_some_and(|control| self.shadow_including_ancestor(control, id));
        (!inside).then_some(label)
    }
    fn enclosing_label(&self, id: NodeId) -> Option<NodeId> {
        let n = self.get(id)?;
        if n.is_html_named("label") {
            return Some(id);
        }
        if self.is_interactive_content(n) {
            return None;
        }
        let up = |c: NodeId| self.get(c).and_then(|n| n.assigned_slot.filter(|&s| self.get(s).is_some()).or(n.parent).or(n.host));
        let mut cur = up(id);
        while let Some(c) = cur {
            let p = self.get(c)?;
            if p.is_html_named("label") {
                return Some(c);
            }
            if self.is_interactive_content(p) {
                return None;
            }
            cur = up(c);
        }
        None
    }
    // Whether `id` has activation behaviour (HTML), the click's activation target where it is the nearest on the path:
    // a hyperlink (an SVG one too) — an `<a>` with no `href` is none, which a summary or a label it is in still activates
    // past (WPT the-summary-element/anchor-without-link) — a button, an input of any type but hidden (HTML's input
    // activation behaviour, whatever its state's input activation behaviour is), the summary of its details, and a label with a
    // labeled control. (A select has none. One that turns out to do nothing passes the click on: `activation_past`.)
    pub(crate) fn is_click_activatable(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id).filter(|n| n.kind == NodeKind::Element) else { return false };
        if n.is_hyperlink() {
            return true;
        }
        n.is_html()
            && match &*n.local_name {
                "button" => true,
                // (…but a hidden input, which a label it is in still activates past: WPT clicking-noninteractive-…)
                "input" => !n.plain_attr("type").is_some_and(|t| t.eq_ignore_ascii_case("hidden")),
                "summary" => self.is_details_summary(id),
                "label" => self.labeled_control(id).is_some(),
                _ => false,
            }
    }
    // A click's activation target (DOM dispatch), along its event path (event_path.rs `activation_target`), each step
    // with whether it is its own shadow-adjusted target: the first element with activation behaviour — the target; an
    // ancestor in its tree only for a click that bubbles; one the path retargets to (a host) whether it does or not. A
    // summary is passed by where the click came through interactive content inside it — a `<select>`, a `<label>`, a
    // `<video controls>` — as Chrome and Firefox pass it (WPT the-summary-element/interactive-content).
    pub(crate) fn activation_target_along(&self, path: impl IntoIterator<Item = (NodeId, bool)>, bubbles: bool) -> Option<NodeId> {
        let mut through_interactive = false;
        for (c, own_target) in path {
            let n = self.get(c)?;
            if (own_target || bubbles) && self.is_click_activatable(c) && !(through_interactive && n.is_html_named("summary")) {
                return Some(c);
            }
            through_interactive |= self.is_interactive_content(n);
        }
        None
    }
    // HTML's "summary for its parent details": the first summary child of an HTML details element — the one that opens
    // and closes it.
    pub(crate) fn is_details_summary(&self, id: NodeId) -> bool {
        let Some(parent) = self.parent_of(id).and_then(|p| self.get(p)).filter(|p| p.is_html_named("details")) else { return false };
        parent.children.iter().find(|&&c| self.get(c).is_some_and(|c| c.is_html_named("summary"))) == Some(&id)
    }
    // Is `id` INERT (HTML §6.6.2)? An element in the flat tree under an HTML one with the `inert` attribute, which SVG
    // and MathML have none of (Chrome and Firefox: a `<g inert>` is hit and focused) — up through the slot a node is
    // assigned to, and from a shadow root to its host (Chrome and Firefox, measured: an `inert` around the slot makes
    // its assigned content inert) — or one a modal dialog blocks: the topmost one shown, where `id` is no flat-tree
    // inclusive descendant of it — the rest of its document is "blocked by a modal dialog". (…a fullscreen element
    // blocks as one does, a popover shown above it too: Chrome and Firefox, measured 2026-12-24, where the Fullscreen
    // API says nothing.) — or one an animation or a transition alone shows, or in one (css-display-4 §2.9: "the element is
    // inert as long as its display value would compute to none when ignoring the Transitions and Animations cascade
    // origins"). An inert node is as if absent to the hit test and focus.
    pub(crate) fn is_inert(&self, id: NodeId) -> bool {
        let up = |c: &NodeId| self.get(*c).and_then(|n| n.assigned_slot.filter(|&s| self.get(s).is_some()).or(n.parent).or(n.host));
        let modal = self.topmost_modal();
        let fading = self.shown_by_animation.borrow();
        if modal.is_none() && !self.inert_sources && fading.is_empty() {
            return false;
        }
        let mut in_modal = modal.is_none();
        for e in std::iter::successors(Some(id), up) {
            let Some(n) = self.get(e) else { break };
            // (…a customizable select's button, whose slot is an inert one: HTML §15.5.16)
            if fading.contains(&e) || crate::dom::notes_inert(n) || (n.is_html_named("button") && n.assigned_slot.is_some_and(|s| self.picker_of(s).is_some())) {
                return true;
            }
            // (…what the inert element a modal dialog is in, or one that fades out, is to it is nothing: Chrome, Firefox)
            if Some(e) == modal {
                if self.has_state(e, STATE_MODAL) {
                    return false;
                }
                in_modal = true;
            }
        }
        !in_modal && modal.is_some_and(|m| self.root_of(m) == self.root_of(id) || self.shadow_including_root(m) == self.shadow_including_root(id))
    }
    // `id`'s editing host (HTML §6.8.1): itself or its nearest ancestor HTML element whose `contenteditable` is in the
    // true or plaintext-only state, or that is the document element of a document in design mode — or none, where the
    // nearest one that says is in the false state, or none says.
    pub(crate) fn editing_host(&self, id: NodeId) -> Option<NodeId> {
        if !self.editing_sources {
            return None;
        }
        // (…the HTML element the walk last left, for the document it reaches)
        let mut child = None;
        let mut cur = Some(id);
        while let Some(c) = cur {
            let n = self.get(c)?;
            if n.kind == NodeKind::Document {
                return child.filter(|_| n.state & crate::dom::STATE_DESIGN_MODE != 0);
            }
            if n.kind != NodeKind::Element {
                return None;
            }
            match n.contenteditable_state() {
                Some(true) => return Some(c),
                Some(false) => return None,
                None => {
                    child = n.is_html().then_some(c);
                    cur = self.parent_of(c);
                }
            }
        }
        None
    }
    // `:default`: an option with the `selected` attribute, a checkbox / radio button with `checked`, and its form's
    // default button (none for a submit button with no form owner).
    pub(crate) fn is_default(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id) else { return false };
        if !n.is_html() {
            return false;
        }
        if n.local_name == local_name!("option") {
            return n.plain_attr("selected").is_some();
        }
        if n.local_name == local_name!("input") && matches!(n.input_type(), "checkbox" | "radio") {
            return n.plain_attr("checked").is_some();
        }
        self.is_submit_button(id) && self.form_owner(id).is_some_and(|f| self.default_button_of(f) == Some(id))
    }
}

// A listed element (HTML §4.10.2): an HTML button, fieldset, input, object, output, select or textarea, or a
// form-associated custom element.
fn is_listed(n: &NodeData) -> bool {
    let tag = matches!(&*n.local_name, "input" | "button" | "fieldset" | "object" | "output" | "select" | "textarea");
    (n.is_html() && tag) || n.state & STATE_FORM_ASSOCIATED != 0
}

// …and a form-associated element (HTML §4.10.2): a listed one or an HTML `<img>`.
pub(crate) fn is_form_associated(n: &NodeData) -> bool {
    is_listed(n) || n.is_html_named("img")
}

// A radio's group name: its `name`, as UTF-16 (compared exactly), where it has a non-empty one.
fn radio_name(n: &NodeData) -> Option<Vec<u16>> {
    n.plain_attr_units("name").filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::is_valid_floating_point;
    use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};

    // The tree a detached form's controls are looked for in: its own alone among many (rule 3), or what holds those the
    // parser gave it, wherever in it they are.
    #[test]
    fn the_tree_of_a_detached_form() {
        let mut arena = RealmArena::default();
        let html = |arena: &mut RealmArena, parent: Option<NodeId>, name: &str| {
            let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
            n.local_name = name.into();
            n.ns = web_atoms::ns!(html);
            arena.create(n, parent)
        };
        let root = html(&mut arena, None, "div");
        let form = html(&mut arena, Some(root), "form");
        let own = html(&mut arena, Some(form), "input");
        assert_eq!((arena.form_tree(form), arena.form_listed(form)), (form, vec![own]));
        let table = html(&mut arena, Some(root), "table");
        let split = html(&mut arena, Some(table), "form");
        let row = html(&mut arena, Some(table), "tr");
        let given = html(&mut arena, Some(row), "input");
        arena.set_parser_form_owner(given, Some(split));
        assert_eq!((arena.form_tree(split), arena.form_listed(split)), (table, vec![given]));
        let far = html(&mut arena, Some(root), "input");
        arena.set_parser_form_owner(far, Some(split));
        assert_eq!((arena.form_tree(split), arena.form_listed(split)), (root, vec![given, far]));
    }

    #[test]
    fn valid_floating_point_numbers() {
        for ok in ["0", "-1", "1.5", ".5", "-.5", "1e3", "1E-3", "2.5e+10"] {
            assert!(is_valid_floating_point(ok), "{ok}");
        }
        for bad in ["", "-", "1.", "+1", "abc", "1e", "1e+", " 1", "1 ", "0x10", "1e999", "Infinity"] {
            assert!(!is_valid_floating_point(bad), "{bad}");
        }
    }
}

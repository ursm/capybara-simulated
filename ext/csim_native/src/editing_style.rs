// The execCommand draft's inline formatting commands (§ "Inline formatting command definitions"): a value set on
// everything the selection takes some of (`set_selection_value`) — cleared from the elements that say another
// (`clear_value`), pushed down out of the ancestors that do (`push_down_values`), and forced by an element of its own
// (`force_value`) where that leaves a node without it — or, where it takes nothing, kept as the document's override for what
// is typed there next.

use std::collections::HashSet;

use crate::dom::NodeId;
use crate::editing_draft::Draft;
use crate::editing_terms::{Override, Overrides, Point, Range, Style, Terms, FONT_SIZES, RECORDED};

type Scope<'s, 'i> = v8::PinScope<'s, 'i>;

// Whether the selection is in `element` with all it takes, `shown`: what it is given then goes in the element rather than
// round it (`<i>[foo]</i>`, made bold, is `<i><b>foo</b></i>`, Chrome, Firefox and the draft's tests).
fn holds_selection(t: &Terms<'_>, element: NodeId, range: Range, shown: &[NodeId]) -> bool {
    let holds = |n: NodeId| t.arena.is_inclusive_ancestor(element, n);
    t.arena.is_element(element) && (holds(range.0 .0) || holds(range.1 .0)) && shown.iter().all(|&n| holds(n))
}

impl Terms<'_> {
    // The editable link `node` is in.
    fn link_round(&self, node: NodeId) -> Option<NodeId> {
        self.ancestors(node).find(|&a| self.is_link(a) && self.is_editable(a))
    }
    // A node's effective value of a style — of its size, what an element says of it: one in a script shows smaller.
    fn said_value(&mut self, node: NodeId, style: Style) -> Option<String> {
        match style {
            Style::Size => self.nearest_specified(node, style).map(|(_, value)| value).or_else(|| self.effective_value(node, style)),
            _ => self.effective_value(node, style),
        }
    }
    // Whether `node` has the `value` a command is to give it: its effective value that — a font size only what a `<font>` says,
    // or, with styles asked for (`css`), an inline element's style: not what the style of its block or the page makes of it
    // (`fontSize` 5 puts a `<font>` in an `<h2>`, as large already, and 3 under a `font-size: 16px`: Chrome, Firefox; the draft
    // leaves it). But text nothing gives a size is of size 3: the draft, and Chrome — Firefox puts a `<font>` on it too.
    fn has_value(&mut self, node: NodeId, style: Style, value: Option<&str>, css: bool) -> bool {
        if style != Style::Size || value.is_none() {
            return self.effectively_has(node, style, value);
        }
        let said = self.nearest_specified(node, style).is_some_and(|(says, said)| {
            (self.font_size(says).is_some() || css && self.is_inline(says)) && self.loosely_equivalent(style, Some(&said), value)
        });
        said || self.effectively_has(node, style, value) && self.has_default_font_size(node)
    }
    fn has_default_font_size(&self, node: NodeId) -> bool {
        let element = Some(node).filter(|&n| self.arena.is_element(n)).or_else(|| self.arena.parent_of(node));
        element.is_some_and(|element| self.engine.has_default_font_size(self.arena, element))
    }
    fn effectively_has(&mut self, node: NodeId, style: Style, value: Option<&str>) -> bool {
        let effective = self.effective_value(node, style);
        self.loosely_equivalent(style, effective.as_deref(), value)
    }
    fn font_size(&self, id: NodeId) -> Option<&str> {
        self.arena.get(id).filter(|_| self.is_html(id, &["font"]))?.plain_attr("size")
    }
    // Whether the caret `at` has text after it on its line that has none of the styles `over` says.
    pub(crate) fn precedes_plain_text(&mut self, at: Point, over: &Overrides) -> bool {
        let mut next = if self.is_text(at.0) && at.1 < self.length(at.0) { Some(at.0) } else { self.child(at).or_else(|| self.next_after(at.0)) };
        while let Some(n) = next.filter(|&n| !self.is_block(n) && !self.is_html(n, &["br"]) && self.in_same_host(n, at.0)) {
            if self.is_text(n) && self.length(n) != 0 {
                return over.all().into_iter().all(|(style, over)| {
                    let said = self.said_value(n, style);
                    match over {
                        Override::State(state) => said.is_some_and(|v| style.activated().contains(&v.as_str())) != state,
                        Override::Value(value) => !self.loosely_equivalent(style, said.as_deref(), Some(&value)),
                    }
                });
            }
            next = self.next(n);
        }
        false
    }
}

impl Draft<'_, '_> {
    // ── the values ───────────────────────────────────────────────────────────────────────────────────────────────────

    // "To reorder modifiable descendants of a node node, given a command command and a value new value, …": the simple
    // element beneath it that says the value, the only child all the way down, put round it.
    fn reorder_modifiable_descendants(&mut self, scope: &mut Scope<'_, '_>, node: Option<NodeId>, style: Style, value: &str, tag: &str) -> Option<()> {
        let Some(node) = node else { return Some(()) };
        let found = self.ask(scope, |t| {
            let says = |t: &mut Terms<'_>, n: NodeId| {
                let specified = t.specified_value(n, style);
                t.is_html(n, &[tag]) && t.is_simple_modifiable(n) && t.equivalent(style, specified.as_deref(), Some(value))
            };
            let mut at = node;
            while t.is_modifiable(at) && t.children(at).len() == 1 && t.is_modifiable(t.children(at)[0]) && !says(t, at) {
                at = t.children(at)[0];
            }
            if at == node || !says(t, at) {
                return None;
            }
            let effective = t.effective_value(at, style);
            t.loosely_equivalent(style, effective.as_deref(), Some(value)).then_some(at)
        });
        let Some(candidate) = found else { return Some(()) };
        let parent = self.parent(scope, candidate)?;
        for child in self.children(scope, candidate) {
            let index = self.index(scope, candidate);
            self.move_to(scope, child, parent, index)?;
        }
        self.remove(scope, candidate)?;
        self.insert_after(scope, candidate, node)?;
        self.move_to_end(scope, node, candidate)
    }
    // "To clear the value of an element element, …": what the element itself says of the command gone — the element with it
    // where that is all it says.
    fn clear_value(&mut self, scope: &mut Scope<'_, '_>, element: NodeId, style: Style) -> Option<()> {
        let (says, simple) = self.ask(scope, |t| {
            let says = t.is_editable(element) && t.specified_value(element, style).is_some();
            (says, says && t.is_simple_modifiable(element))
        });
        if !says {
            return Some(());
        }
        if simple {
            return self.unwrap(scope, element).map(|_| ());
        }
        if let Style::Strike | Style::Underline = style {
            let lines = self.ask(scope, |t| t.inline_value(element, "text-decoration-line"));
            let line = style.activated()[0];
            let kept: Vec<&str> = lines.split(' ').filter(|&l| l != line).collect();
            // (…the other line without the colour and the style they shared: Chrome, Firefox)
            if kept.len() != lines.split(' ').count() {
                self.set_style(scope, element, "text-decoration", Some(&kept.join(" ")).filter(|_| !kept.is_empty()).map(|kept| kept.as_str()));
            }
        }
        if let Style::Sub | Style::Super = style {
            self.set_style(scope, element, "vertical-align", None);
        }
        if let Some(property) = style.property() {
            self.set_style(scope, element, property, None);
        }
        let attribute = match style {
            Style::Color => "color",
            Style::Font => "face",
            Style::Size => "size",
            Style::Link => "href",
            _ => "",
        };
        if self.is_html(scope, element, &[if style == Style::Link { "a" } else { "font" }]) && !attribute.is_empty() {
            self.set_attribute(scope, element, attribute, None);
        }
        // (…a link that said its style too, no link: `<a href style>` is `<span style>`, Chrome, Firefox and the draft's
        // tests — and one with other attributes gone with them: Chrome, Firefox)
        if style == Style::Link {
            return match self.ask(scope, |t| t.arena.get(element).is_some_and(|n| n.plain_attr("style").is_some())) {
                true => self.set_tag_name(scope, element, "span").map(|_| ()),
                false => self.unwrap(scope, element).map(|_| ()),
            };
        }
        let renamed = self.ask(scope, |t| t.specified_value(element, style).is_some());
        let element = if renamed { self.set_tag_name(scope, element, "span")? } else { element };
        // (…a `span` that said nothing else gone: Chrome, Firefox and the draft's tests)
        if self.ask(scope, |t| t.is_html(element, &["span"]) && t.arena.get(element).is_some_and(|n| n.attributes.is_empty())) {
            return self.unwrap(scope, element).map(|_| ());
        }
        Some(())
    }
    // "To push down values to a node node, …": the ancestors that say another value of it cleared, and what they said forced
    // on the rest of what they held.
    pub(crate) fn push_down_values(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, style: Style, value: Option<&str>) -> Option<()> {
        let css = self.css;
        let (ancestors, mut propagated) = self.ask(scope, |t| {
            // (…a style with a property has a value everywhere: none has none)
            let valued = value.is_none() && style.property().is_some();
            // (…nor is a colour a `<font>` says one a style does, where styles are asked for: `<font color=blue>foo[bar]baz</font>`,
            // made blue, is three, a `span` in the middle, Chrome, Firefox)
            let by_font = |t: &mut Terms<'_>, n: NodeId| {
                css && style == Style::Color && value.is_some() && t.nearest_specified(n, style).is_some_and(|(says, _)| t.is_html(says, &["font"]) && t.inline_value(says, "color").is_empty())
            };
            let has = |t: &mut Terms<'_>, n: NodeId| {
                !valued && !by_font(t, n) && t.has_value(n, style, value, css)
            };
            let mut ancestors: Vec<NodeId> = Vec::new();
            if !t.arena.parent_of(node).is_some_and(|p| t.arena.is_element(p)) || has(t, node) {
                return (ancestors, None);
            }
            let mut at = t.arena.parent_of(node);
            let host = at.and_then(|p| t.host_of(p));
            while let Some(a) = at.filter(|&a| host.is_some_and(|h| h != a) && t.arena.is_element(a)) {
                if has(t, a) {
                    break;
                }
                ancestors.push(a);
                at = t.arena.parent_of(a);
            }
            let Some(&top) = ancestors.last() else { return (ancestors, None) };
            let propagated = t.specified_value(top, style);
            // (…a size what is round them has by its styles too, where they have another)
            let around = |t: &mut Terms<'_>, p: NodeId| has(t, p) || (style == Style::Size && t.effectively_has(p, style, value) && !t.effectively_has(top, style, value));
            let over = value.is_some() && !t.arena.parent_of(top).is_some_and(|p| around(t, p));
            // (…where a font is to be forced on it all the same, the elements that only say another are split round it
            // rather than hold it — as they do a weight or a background —: `<font size=1>foo[bar]baz</font>`, given 4, is
            // three, Chrome, Firefox and the draft's tests)
            if (propagated.is_none() && value.is_some()) || over {
                // (…nor does a script go in an element with a `vertical-align` of its own, whatever that is: `<span
                // style="vertical-align: top">f[oo]</span>`, made a subscript, is the `span` and a `<sub>`)
                if !matches!(style, Style::Color | Style::Font | Style::Size | Style::Sub | Style::Super) {
                    return (Vec::new(), None);
                }
                let kept = ancestors.iter().position(|&a| t.specified_value(a, style).is_some() && !t.is_simple_modifiable(a) && !t.is_split_round(a, style));
                ancestors.truncate(kept.unwrap_or(ancestors.len()));
                while ancestors.last().is_some_and(|&a| t.specified_value(a, style).is_none()) {
                    ancestors.pop();
                }
                return (ancestors, None);
            }
            (ancestors, propagated)
        });
        let mut left = ancestors.len();
        while let Some(k) = left.checked_sub(1) {
            left = k;
            // (…those that say it and no more, each all the next one holds, gone at once: what is in them moved out of one
            // after the other, a word in three hundred `<b>`s took seconds)
            let alone = self.children(scope, ancestors[k]) == [k.checked_sub(1).map_or(node, |j| ancestors[j])];
            let spent_from = |t: &mut Terms<'_>| {
                let spent = |t: &mut Terms<'_>, j: usize| {
                    let held = j.checked_sub(1).map_or(node, |j| ancestors[j]);
                    let ancestor = ancestors[j];
                    t.children(ancestor) == [held] && t.is_simple_modifiable(ancestor) && t.specified_value(ancestor, style).is_some() && t.is_editable(ancestor) && t.is_inline(ancestor)
                };
                (0..=k).rev().take_while(|&j| spent(t, j)).count()
            };
            let nest = if alone { self.ask(scope, spent_from) } else { 0 };
            if nest > 1 {
                let inner = k + 1 - nest;
                propagated = self.ask(scope, |t| t.specified_value(ancestors[inner], style));
                let held = inner.checked_sub(1).map_or(node, |j| ancestors[j]);
                let (parent, index) = (self.parent(scope, ancestors[k])?, self.index(scope, ancestors[k]));
                self.move_to(scope, held, parent, index)?;
                self.remove(scope, ancestors[k])?;
                left = inner;
                continue;
            }
            let (ancestor, next) = (ancestors[k], k.checked_sub(1).map(|k| ancestors[k]));
            let (own, simple) = self.ask(scope, |t| (t.specified_value(ancestor, style), t.is_simple_modifiable(ancestor)));
            // (…no value to take from it, nor to give the rest of it)
            if own.is_none() && propagated.is_none() {
                continue;
            }
            let children = self.children(scope, ancestor);
            if let Some(own) = own {
                propagated = Some(own);
                let target = next.unwrap_or(node);
                // (…a font or a `span` that says more too split round it: Chrome, Firefox)
                if !simple && self.ask(scope, |t| t.is_split_round(ancestor, style)) {
                    let part = self.isolate(scope, ancestor, target, target)?;
                    self.clear_value(scope, part, style)?;
                    continue;
                }
                if simple {
                    // (…the rest left in it, as the page wrote it: `<em>b[a]r</em>`, made no italic, is
                    // `<em>b</em>a<em>r</em>` — but for what shows nothing at its edge, none of a rest: `<sup>[bar]<br></sup>`,
                    // the draft, Chrome, where Firefox leaves the `<br>` in it; a link keeps it: Chrome)
                    let at = children.iter().position(|&c| c == target)?;
                    let out = self.ask(scope, |t| {
                        let mut hidden = |nodes: &[NodeId]| style != Style::Link && nodes.iter().all(|&n| !t.is_visible(n));
                        let (before, after) = (hidden(&children[..at]), hidden(&children[at + 1..]));
                        (if before { 0 } else { at })..(if after { children.len() } else { at + 1 })
                    });
                    // (…the `<br>` that ends the line out with the rest)
                    self.split_lines_out(scope, &children[out])?;
                    continue;
                }
                self.clear_value(scope, ancestor, style)?;
            }
            for child in children {
                if child == node || Some(child) == next {
                    continue;
                }
                let other = self.ask(scope, |t| {
                    let own = t.specified_value(child, style);
                    own.is_some() && !t.equivalent(style, own.as_deref(), propagated.as_deref())
                });
                if !other {
                    self.force_value(scope, child, style, propagated.as_deref())?;
                }
            }
        }
        Some(())
    }
    // "To force the value of a node node, …"
    pub(crate) fn force_value(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, style: Style, value: Option<&str>) -> Option<()> {
        self.put_in_value(scope, node, style, value, false)
    }
    // …or, `whole`, `node` put in the element that says it as it is, whatever its own style makes of it: a link, a `<mark>`
    // amid coloured text keeps its colour (Chrome, Firefox, where the draft colours what is in it).
    fn put_in_value(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, style: Style, value: Option<&str>, whole: bool) -> Option<()> {
        let (Some(value), Some(_)) = (value, self.parent(scope, node)) else { return Some(()) };
        let css = self.css;
        let holds = |t: &mut Terms<'_>, n: NodeId| t.has_value(n, style, Some(value), css);
        let spans = self.ask(scope, |t| t.allowed_in(node, "span"));
        if spans {
            // (…joined to what is beside it only where that is the element it would be put in: `<strong>foo</strong>[bar]`
            // is `<strong>foo</strong><b>bar</b>`, Chrome, Firefox and the draft's tests, where it has them one)
            let (tag, _) = self.value_tag(scope, style, value);
            for side in [-1, 1] {
                let beside = self.sibling(scope, node, side);
                self.reorder_modifiable_descendants(scope, beside, style, value, tag)?;
            }
            let says = |t: &mut Terms<'_>, n: NodeId| {
                let specified = t.specified_value(n, style);
                // (…nor, for its value, in a `<span>` that says it with its style: Firefox and the draft, where Chrome has one beside it)
                let styled = style.property().is_some() && t.is_html(n, &["span"]);
                (styled || t.is_html(n, &[tag])) && t.is_simple_modifiable(n) && t.equivalent(style, specified.as_deref(), Some(value)) && holds(t, n)
            };
            self.wrap_beside(scope, node, says)?;
        }
        let asked = if whole { self.parent(scope, node)? } else { node };
        if self.ask(scope, |t| !t.is_visible(node) || holds(t, asked)) {
            return Some(());
        }
        if !spans {
            return self.force_on_children(scope, node, style, value);
        }
        let holder = self.value_element(scope, node, style, value)?;
        self.insert_before(scope, holder, node)?;
        if let Some(property) = style.property() {
            if !self.ask(scope, |t| holds(t, holder)) {
                self.set_style(scope, holder, property, Some(value));
            }
        }
        if let Style::Strike | Style::Underline = style {
            if !self.ask(scope, |t| holds(t, holder)) {
                self.set_style(scope, holder, "text-decoration", Some(value));
            }
        }
        self.move_to_end(scope, node, holder)?;
        let overridden = self.ask(scope, |t| {
            let effective = t.effective_value(node, style);
            !whole && t.arena.is_element(node) && !t.loosely_equivalent(style, effective.as_deref(), Some(value))
        });
        if overridden {
            let (parent, index) = (self.parent(scope, holder)?, self.index(scope, holder));
            self.move_to(scope, node, parent, index)?;
            self.remove(scope, holder)?;
            self.force_on_children(scope, node, style, value)?;
        }
        Some(())
    }
    // The value put on an element there is that holds `node` with no more than the rest of `covered`, the nodes it is put
    // on, or that is `node`, rather than on one of its own nested with it (Chrome, Firefox): a font's on a `font`; what a
    // style says on a `span` with attributes, or on the inline element that is all its block holds.
    fn say_on_holder(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, style: Style, value: &str, covered: &HashSet<NodeId>) -> bool {
        let (said, css) = (self.value_tag(scope, style, value), self.css);
        let holder = self.ask(scope, |t| {
            if !t.is_visible(node) || t.has_value(node, style, Some(value), css) {
                return None;
            }
            let whole = |t: &mut Terms<'_>, n: NodeId, from: NodeId| {
                t.children(n).to_vec().into_iter().all(|c| c == from || covered.contains(&c) || !t.is_visible(c))
            };
            let mut at = t.arena.is_element(node).then_some(node).or_else(|| t.arena.parent_of(node))?;
            let mut from = node;
            while t.is_editable(at) && t.is_inline(at) && t.host_of(at) != Some(at) && whole(t, at, from) {
                let takes = match said.0 {
                    "font" => t.is_html(at, &["font"]),
                    "span" => t.takes_style(at, style, at != node),
                    _ => false,
                };
                if takes {
                    return Some(at);
                }
                from = at;
                at = t.arena.parent_of(at)?;
            }
            None
        });
        match (holder, said.1) {
            (Some(font), Some((attribute, said))) => self.set_text_attribute(scope, font, attribute, &said),
            (Some(holder), None) => match style.property() {
                Some(property) => self.set_style(scope, holder, property, Some(value)),
                None => {
                    let decorated = self.ask(scope, |t| t.inline_value(holder, "text-decoration-line"));
                    let lines = ["underline", "line-through"].into_iter().filter(|line| *line == value || decorated.split(' ').any(|l| l == *line));
                    self.set_style(scope, holder, "text-decoration", Some(&lines.collect::<Vec<_>>().join(" ")));
                }
            },
            _ => return false,
        }
        true
    }
    // (…on each child of `node` that says no other value itself)
    fn force_on_children(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, style: Style, value: &str) -> Option<()> {
        let children = self.ask(scope, |t| {
            let children = t.children(node).to_vec();
            let same = |t: &mut Terms<'_>, n: NodeId| {
                let own = t.specified_value(n, style);
                own.is_none() || t.equivalent(style, own.as_deref(), Some(value))
            };
            children.into_iter().filter(|&n| same(t, n)).collect::<Vec<_>>()
        });
        for child in children {
            self.force_value(scope, child, style, Some(value))?;
        }
        Some(())
    }
    // The element that says `value` of the command, round `node`.
    fn value_element(&mut self, scope: &mut Scope<'_, '_>, node: NodeId, style: Style, value: &str) -> Option<NodeId> {
        if style == Style::Link {
            // "While ancestor is not null: If ancestor is an a, set the tag name of ancestor to "span""
            let links = self.ask(scope, |t| t.ancestors(node).filter(|&a| t.is_html(a, &["a"]) && t.is_editable(a)).collect::<Vec<_>>());
            for link in links {
                self.set_tag_name(scope, link, "span")?;
            }
        }
        let (name, attribute) = self.value_tag(scope, style, value);
        let made = self.element(scope, name);
        if let Some((attribute, value)) = attribute {
            self.set_text_attribute(scope, made, attribute, &value);
        }
        Some(made)
    }
    // …its name, and the attribute that says it, where the two do — a `span` else, for its style to. (`strike`, where the
    // draft says `s`: Chrome, Firefox and its tests.)
    fn value_tag(&mut self, scope: &mut Scope<'_, '_>, style: Style, value: &str) -> (&'static str, Option<(&'static str, String)>) {
        let size = FONT_SIZES.iter().position(|&(keyword, _)| keyword == value).filter(|_| style == Style::Size);
        match style {
            Style::Link => ("a", Some(("href", value.to_owned()))),
            Style::Sub | Style::Super if value == "subscript" => ("sub", None),
            Style::Sub | Style::Super if value == "superscript" => ("sup", None),
            Style::Size if size.is_some_and(|k| !self.css || k == FONT_SIZES.len() - 1) => ("font", size.map(|k| ("size", (k + 1).to_string()))),
            _ if self.css => ("span", None),
            Style::Bold if matches!(value, "bold" | "700") => ("b", None),
            Style::Italic if value == "italic" => ("i", None),
            Style::Strike => ("strike", None),
            Style::Underline => ("u", None),
            Style::Font => ("font", Some(("face", value.to_owned()))),
            Style::Color => match self.ask(scope, |t| t.simple_color(value)) {
                Some(color) => ("font", Some(("color", color))),
                None => ("span", None),
            },
            _ => ("span", None),
        }
    }

    // "To set the selection's value to new value, …"
    pub(crate) fn set_selection_value(&mut self, scope: &mut Scope<'_, '_>, style: Style, value: Option<&str>) -> Option<()> {
        let range = self.range();
        if self.ask(scope, |t| t.formattable_in(range)).is_empty() {
            self.overrides().set(style, value);
            return Some(());
        }
        self.split_ends(scope)?;
        let range = self.range();
        let elements = self.ask(scope, |t| {
            let shown = if style == Style::Link { t.formattable_in(range) } else { Vec::new() };
            // (…a link that goes there already, `create_link`, left as it is where it has nothing but its address, and is in
            // nothing the new one goes round)
            let linked = |t: &mut Terms<'_>, n: NodeId| {
                let alike = style == Style::Link && value.is_some() && t.is_simple_modifiable(n) && t.specified_value(n, style).as_deref() == value;
                alike && !t.ancestors(n).any(|a| t.is_effectively_contained(a, range) && !holds_selection(t, a, range, &shown))
            };
            t.effectively_in(range, |t, n| t.arena.is_element(n) && t.is_editable(n) && !linked(t, n))
        });
        // (…all of it in `<font>`s that say the size left as it is, Chrome and Firefox — by its number: 4 over a `+1` is
        // written, the draft, Firefox)
        let sized = |t: &mut Terms<'_>, n: NodeId| {
            let said = t.nearest_specified(n, style);
            let numbered = said.and_then(|(says, _)| t.font_size(says)).is_some_and(|size| size.starts_with(|c: char| c.is_ascii_digit()));
            numbered && t.effectively_has(n, style, value)
        };
        if style == Style::Size && self.ask(scope, |t| t.formattable_in(range).into_iter().all(|n| sized(t, n))) {
            self.tighten(scope, true);
            return Some(());
        }
        for element in elements {
            self.clear_value(scope, element, style)?;
        }
        let range = self.range();
        let css = self.css;
        let nodes = self.ask(scope, |t| {
            let formattable = t.formattable_in(range);
            // (…but a line under or through the text round an element whose style draws another: Firefox, the draft; where styles are
            // asked for, in it: both)
            let drawn = |t: &mut Terms<'_>, n: NodeId| !css && matches!(style, Style::Underline | Style::Strike) && !t.inline_value(n, "text-decoration-line").is_empty();
            t.effectively_in(range, |t, n| t.is_editable(n) && !(value.is_some() && holds_selection(t, n, range, &formattable) && !drawn(t, n)))
        });
        let covered: HashSet<NodeId> = nodes.iter().copied().collect();
        // (…the elements coloured with what is beside them)
        let coloured = style == Style::Color && value.is_some();
        let wholes: HashSet<NodeId> = self.ask(scope, |t| nodes.iter().copied().filter(|&n| coloured && t.is_amid(n, &covered)).collect());
        for node in nodes {
            if self.ask(scope, |t| t.ancestors(node).any(|n| wholes.contains(&n))) {
                continue;
            }
            self.push_down_values(scope, node, style, value)?;
            if value.is_some_and(|value| self.say_on_holder(scope, node, style, value, &covered)) {
                continue;
            }
            if self.ask(scope, |t| t.allowed_in(node, "span")) {
                self.put_in_value(scope, node, style, value, wholes.contains(&node))?;
            }
        }
        self.tighten(scope, value.is_some_and(|value| value != "normal"));
        Some(())
    }
    // The selection from the first of what it takes to the last, once a command has been over it, in the elements those are
    // in: `[<a>b</a>]`, bold, is `<b><a>[b]</a></b>`, where what is typed over it goes too (Chrome, Firefox; the draft leaves
    // the selection where it is). An end of it stays where it is past a non-editable element it takes (a mention: the draft,
    // Chrome; Firefox too where text follows it), in a text of another block than the last it takes (`]` in
    // `[a<p>b</p>]c`: Chrome, Firefox), or in a block that is not round it (Firefox) — and, where a style
    // is taken off (`given` none), where that is in another block at all (Firefox).
    fn tighten(&mut self, scope: &mut Scope<'_, '_>, given: bool) {
        let (start, end) = self.range();
        let tight = self.ask(scope, |t| {
            let atom = |t: &Terms<'_>, n: NodeId| t.arena.get(n).is_some_and(|d| d.local_name.as_ref() != "br" && crate::caret::caret_atom(t.arena, d));
            let island = |t: &Terms<'_>, n: NodeId| t.arena.is_element(n) && !t.is_editable(n) && !atom(t, n);
            let taken = t.effectively_in((start, end), |t, n| {
                let inside = t.arena.parent_of(n).is_some_and(|p| t.arena.is_element(p) && t.arena.editing_root(p).is_none());
                !inside && (t.is_formattable(n) || atom(t, n) || island(t, n))
            });
            let (Some(&first), Some(&last)) = (taken.first(), taken.last()) else { return None };
            let block = |n: NodeId| crate::editing::block_of(t.arena, n, t.host_of(n).unwrap_or(n));
            let into = |from: Point, node: NodeId, past: bool| {
                let (round, of) = (block(from.0), block(node));
                if island(t, node) || round != of && !(given && !(t.is_text(from.0) && t.length(from.0) > 0) && t.arena.is_inclusive_ancestor(round, of)) {
                    from
                } else if t.is_text(node) {
                    (node, if past { t.length(node) } else { 0 })
                } else {
                    t.arena.parent_of(node).map_or(from, |parent| (parent, t.arena.child_index(node) as u32 + u32::from(past)))
                }
            };
            // (…but neither, where a style was taken off, into an element beside it — `{<a>b</a>]`, typed over, is in no link:
            // Chrome, Firefox)
            let beside = |(holder, offset): Point, node: NodeId, past: u32| {
                let child = offset.checked_sub(past).and_then(|at| t.arena.get(holder)?.children.get(at as usize).copied());
                !given && child.is_some_and(|child| t.arena.is_inclusive_ancestor(child, node))
            };
            let (from, to) = (if beside(start, first, 0) { start } else { into(start, first, false) }, if beside(end, last, 1) { end } else { into(end, last, true) });
            Some((from, to))
        });
        if let Some(range) = tight {
            self.select(range);
        }
    }
    // "If the active range's start node is an editable Text node, and its start offset is neither zero nor its start node's
    // length, call splitText() …" — and its end's: the text it takes in nodes of its own.
    fn split_ends(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let inside = |d: &mut Self, scope: &mut Scope<'_, '_>, (node, offset): Point| {
            offset != 0 && d.is_text(scope, node) && offset != d.length(scope, node) && d.ask(scope, |t| t.is_editable(node))
        };
        let (start, _) = self.range();
        if inside(self, scope, start) {
            let new = self.split_text(scope, start.0, start.1)?;
            self.points[0] = (new, 0);
        }
        let (start, end) = self.range();
        if inside(self, scope, end) {
            self.split_text(scope, end.0, end.1)?;
            self.select((start, end));
        }
        Some(())
    }

    // ── the commands ─────────────────────────────────────────────────────────────────────────────────────────────────

    // Whether the selection has a command's state: its override, or what everything it takes is (`queryCommandState`).
    pub(crate) fn state(&mut self, scope: &mut Scope<'_, '_>, style: Style) -> bool {
        let range = self.range();
        match self.overrides().state(style) {
            Some(state) => state,
            None => self.ask(scope, |t| crate::command_state::activated(t, style, range)),
        }
    }
    // A command with a state: taken off what has it all, given what hasn't.
    pub(crate) fn toggle(&mut self, scope: &mut Scope<'_, '_>, style: Style) -> Option<()> {
        let on = self.state(scope, style);
        let value = match (style, on) {
            (Style::Bold | Style::Italic, true) => Some("normal"),
            (_, true) => None,
            _ => Some(style.activated()[0]),
        };
        if let Style::Sub | Style::Super = style {
            self.set_selection_value(scope, style, None)?;
        }
        if on && value.is_none() && matches!(style, Style::Sub | Style::Super) {
            return Some(());
        }
        self.set_selection_value(scope, style, value)
    }
    // "createLink": the links the selection is in or holds given the address, and what it takes in none a link of its own.
    pub(crate) fn create_link(&mut self, scope: &mut Scope<'_, '_>, href: &[u16]) -> Option<()> {
        let value = String::from_utf16_lossy(href);
        // (…none of what is typed on an empty line: Chrome, Firefox; nor in a link, which it would split: Firefox, where
        // Chrome nests one in it)
        let (at, end) = self.range();
        let none = |t: &mut Terms<'_>| {
            let empty = !crate::editing::has_content(t.arena, crate::editing::block_of(t.arena, at.0, t.host_of(at.0).unwrap_or(at.0)));
            empty || t.ancestors(at.0).any(|a| t.is_link(a) && t.is_editable(a))
        };
        if at == end && self.ask(scope, none) {
            return Some(());
        }
        // (…what the selection leaves of a link to where it was, as in both engines, where the draft has all of it to the new
        // place: Chrome's split round the selection, Firefox leaving the whole link alone — and one it takes all the text of,
        // however deep, to the new place as it is: the draft, Firefox)
        let mut across = false;
        if at != end {
            self.split_ends(scope)?;
            let range = self.range();
            let (nodes, parts) = self.ask(scope, |t| {
                let nodes = t.formattable_in(range);
                let taken: HashSet<NodeId> = nodes.iter().copied().collect();
                let mut asked: Option<(NodeId, bool)> = None;
                let mut whole = |t: &mut Terms<'_>, link| match asked {
                    Some((of, whole)) if of == link => whole,
                    _ => {
                        let all = t.formattable_in(((link, 0), (link, t.length(link)))).iter().all(|shown| taken.contains(shown));
                        asked = Some((link, all));
                        all
                    }
                };
                let mut parts = nodes.clone();
                parts.retain(|&n| {
                    let link = t.link_round(n);
                    link.is_some_and(|link| !t.is_effectively_contained(link, range) && !whole(t, link) && t.specified_value(link, Style::Link).as_ref() != Some(&value))
                });
                (nodes, parts)
            });
            across = self.ask(scope, |t| !parts.is_empty() && nodes.first().map(|&n| t.link_round(n)) != nodes.last().map(|&n| t.link_round(n)));
            for &node in &parts {
                self.push_down_values(scope, node, Style::Link, None)?;
            }
            // (…the selection round all it took, out of the links now)
            if let (false, Some(&first), Some(&last)) = (parts.is_empty(), nodes.first(), nodes.last()) {
                let start = if self.is_text(scope, first) { (first, 0) } else { (self.parent(scope, first)?, self.index(scope, first)) };
                let end = if self.is_text(scope, last) { (last, self.length(scope, last)) } else { (self.parent(scope, last)?, self.index(scope, last) + 1) };
                self.select((start, end));
            }
        }
        self.set_links(scope, href);
        self.set_selection_value(scope, Style::Link, Some(&value))?;
        // (…to the code unit, a lone surrogate's too, which a style's value has none of)
        if !value.encode_utf16().eq(href.iter().copied()) {
            self.set_links(scope, href);
        }
        // (…one that took part of a link, and more than is in it, ending past the new one: what is typed over it is in no link,
        // as in both engines)
        let end = self.range().1;
        let left = |t: &mut Terms<'_>| t.link_round(end.0).filter(|&link| across && crate::editing_delete::ends(t.arena, link, end));
        if let Some(link) = self.ask(scope, left) {
            let past = (self.parent(scope, link)?, self.index(scope, link) + 1);
            self.select((self.range().0, past));
        }
        Some(())
    }
    // Every editable link round what the selection takes, to `href`.
    fn set_links(&mut self, scope: &mut Scope<'_, '_>, href: &[u16]) {
        let range = self.range();
        let links = self.ask(scope, |t| {
            let mut links = Vec::new();
            for node in t.effectively_in(range, |_, _| true) {
                for link in t.ancestors(node).filter(|&a| t.is_link(a) && t.is_editable(a)) {
                    if !links.contains(&link) {
                        links.push(link);
                    }
                }
            }
            links
        });
        for link in links {
            self.set_attribute(scope, link, "href", Some(href));
        }
    }
    // "unlink": what the selection takes some of out of the links it is in, each split round it, and those it holds no
    // longer links. (…Chrome and Firefox, where the draft unlinks the whole of every link it touches)
    pub(crate) fn unlink(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let range = self.range();
        if range.0 == range.1 {
            return Some(());
        }
        self.split_ends(scope)?;
        let range = self.range();
        let nodes = self.ask(scope, |t| t.formattable_in(range));
        for node in nodes {
            self.push_down_values(scope, node, Style::Link, None)?;
        }
        self.tighten(scope, false);
        Some(())
    }
    // "removeFormat": the formatting elements the selection holds taken off, and it out of those it is in; and every value
    // the inline commands set.
    pub(crate) fn remove_format(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let (start, end) = self.range();
        if start == end {
            return RECORDED.into_iter().try_for_each(|style| self.set_selection_value(scope, style, None));
        }
        const FORMATTING: [&str; 29] = [
            "abbr", "acronym", "b", "bdi", "bdo", "big", "blink", "cite", "code", "dfn", "em", "font", "i", "ins", "kbd", "mark", "nobr", "q", "s", "samp",
            "small", "span", "strike", "strong", "sub", "sup", "tt", "u", "var",
        ];
        let range = self.range();
        let elements = self.ask(scope, |t| t.effectively_in(range, |t, n| t.is_html(n, &FORMATTING) && t.is_editable(n)));
        for element in elements {
            self.unwrap(scope, element)?;
        }
        self.split_ends(scope)?;
        let range = self.range();
        let nodes = self.ask(scope, |t| t.effectively_in(range, |t, n| t.is_editable(n)));
        for node in nodes {
            while self.ask(scope, |t| t.arena.parent_of(node).is_some_and(|p| t.is_html(p, &FORMATTING) && t.is_editable(p))) {
                self.split_parent(scope, &[node])?;
            }
        }
        for style in RECORDED {
            self.set_selection_value(scope, style, None)?;
        }
        Some(())
    }

    // ── the overrides ────────────────────────────────────────────────────────────────────────────────────────────────

    // "To record current states and values, …": what the elements round the first text the selection takes some of say of
    // each command — none for none, nor for what a style sheet says of its place, which what goes there has by it — with the
    // overrides it has over them. `typed`: for what is typed over it, which has them wherever that text is; what follows a
    // deletion has none of an element the selection enters from its line's middle and leaves some of (`a[<b>b]c</b>`: Chrome
    // and the draft's tests, where Firefox has them).
    pub(crate) fn record_overrides(&mut self, scope: &mut Scope<'_, '_>, typed: bool) -> Overrides {
        let range = self.range();
        let had = self.ask(scope, |t| {
            let nodes = t.formattable_in(range);
            let Some(node) = nodes.first().copied().filter(|&n| t.is_text(n)) else { return Vec::new() };
            // (…none of another block's than the line it starts at the end of: Chrome, Firefox)
            let host = t.host_of(range.0.0).unwrap_or(node);
            let block = |t: &Terms<'_>, n: NodeId| crate::editing::block_of(t.arena, n, host);
            if !crate::editing::line_starts_at(t.arena, range.0) && block(t, node) != block(t, range.0.0) {
                return Vec::new();
            }
            let entered = !typed && !crate::editing::line_starts_at(t.arena, range.0);
            let mut had = Vec::new();
            for style in RECORDED.into_iter().chain([Style::Super]) {
                let Some((holder, _)) = t.nearest_specified(node, style) else { continue };
                let left = |t: &mut Terms<'_>, holder| !crate::editing::within(t.arena, holder, range.0.0) && !t.is_effectively_contained(holder, range);
                if entered && nodes.last().and_then(|&n| t.nearest_specified(n, style)).into_iter().any(|(last, _)| left(t, last)) {
                    continue;
                }
                // (…a link's where it has all of them: Chrome, Firefox)
                if style == Style::Link && !nodes.iter().all(|&n| crate::editing::within(t.arena, holder, n)) {
                    continue;
                }
                // (…no colour said round a link, which has its own in it)
                if style == Style::Color && t.ancestors(node).take_while(|&a| a != holder).any(|a| t.is_link(a)) {
                    continue;
                }
                had.push((style, t.said_value(node, style)));
            }
            had
        });
        let mut recorded = Overrides::default();
        recorded.of(range);
        for (style, value) in had {
            if style.activated().is_empty() {
                if let Some(value) = value {
                    recorded.set_value(style, &value);
                }
            } else {
                recorded.set_state(style, value.is_some_and(|v| style.activated().contains(&v.as_str())));
            }
        }
        recorded.add(&self.overrides().clone(), range);
        recorded
    }
    // The `<br>` right after the text typed at the end of the range out of the elements that style the rest of the line, which
    // it was in before the text was put out of them: `<b>ab[]<br></b>`, `c` typed in no bold, is `<b>ab</b>c<br>` (Chrome).
    pub(crate) fn free_line_end(&mut self, scope: &mut Scope<'_, '_>) -> Option<()> {
        let end = self.range().1 .0;
        let rest = self.sibling(scope, end, 1);
        let br = self.ask(scope, |t| {
            let first = |&n: &NodeId| t.children(n).first().copied().filter(|_| t.is_modifiable(n));
            std::iter::successors(rest, first).last().filter(|&n| Some(n) != rest && t.is_html(n, &["br"]))
        });
        let Some(br) = br else { return Some(()) };
        let mut emptied = self.parent(scope, br)?;
        let (line, at) = (self.parent(scope, rest?)?, self.index(scope, rest?));
        self.move_to(scope, br, line, at)?;
        while self.children(scope, emptied).is_empty() {
            let parent = self.parent(scope, emptied)?;
            self.remove(scope, emptied)?;
            emptied = parent;
        }
        Some(())
    }
    // "To restore states and values specified by a list overrides …": the commands carried out for what differs — or, with
    // nothing there to format, those overrides the selection's.
    pub(crate) fn restore_overrides(&mut self, scope: &mut Scope<'_, '_>, recorded: &Overrides) -> Option<()> {
        let range = self.range();
        let formats = !self.ask(scope, |t| t.formattable_in(range)).is_empty();
        let mut all = recorded.all();
        if self.css {
            // (…a style's size in the `<sub>` or `<sup>` whose own it would be less: Chrome, Firefox have the size asked for)
            all.sort_by_key(|(style, _)| *style == Style::Size);
        }
        for (style, over) in all {
            let range = self.range();
            let value = self.ask(scope, |t| {
                let node = t.formattable_in(range).first().copied().unwrap_or(range.0 .0);
                t.said_value(node, style)
            });
            match over {
                Override::State(state) if formats && self.state(scope, style) != state => self.toggle(scope, style)?,
                Override::State(state) if !formats && value.as_deref().is_some_and(|v| style.activated().contains(&v)) != state => self.overrides().set_state(style, state),
                Override::Value(new) if !self.ask(scope, |t| t.loosely_equivalent(style, value.as_deref(), Some(&new))) => {
                    if formats {
                        self.set_selection_value(scope, style, Some(&new))?;
                    } else {
                        self.overrides().set_value(style, &new);
                    }
                }
                _ => {}
            }
        }
        Some(())
    }
}

// A parse under a sanitizer's configuration (HTML "parser sanitizer configuration"): the steps of the parser
// (html_parse.rs) taken into a tree of handles, as the page's build would take them, where what the configuration removes
// is never inserted and what goes into an element it replaces with its children goes where that element would have gone
// (HTML's "insertion target redirection map") — so that the text round either is one text, and the parser, which knows
// of none of it, goes by its own stack of open elements — and then the steps that build that tree, in tree order.

use crate::html_parse::*;
use crate::sanitizer::{Action, Rules};

// The document's handle, or a fragment's root's.
const ROOT: usize = 0;

enum Child {
    Node(usize),
    Text(String),
    Doctype(Vec<Operand>),
}

// Where a node goes: into a parent, before one of its children.
type Place = (usize, Option<usize>);

struct Node {
    action: Action,
    parent: Option<usize>,
    children: Vec<Child>,
    // The steps that make it, its attributes and flags with it.
    made: Vec<Operand>,
    // A template's contents, or the declarative shadow root they are parsed into — and, of a host, the template of its
    // own, which is no child of it.
    contents: Option<usize>,
    shadow: Option<usize>,
    popped: bool,
    built: bool,
    // One replaced with its children: where they go, once it would have been inserted; what was put in it before; and
    // the replaced ones that would have gone into it.
    redirect: Option<Place>,
    carried: Vec<usize>,
    redirected: Vec<usize>,
}

impl Node {
    fn new(action: Action, made: Vec<Operand>) -> Node {
        Node {
            action,
            parent: None,
            children: Vec::new(),
            made,
            contents: None,
            shadow: None,
            popped: false,
            built: false,
            redirect: None,
            carried: Vec::new(),
            redirected: Vec::new(),
        }
    }
}

struct Tree<'a> {
    rules: &'a Rules<'a>,
    nodes: Vec<Option<Node>>,
    quirks: Option<i32>,
    forms: Vec<(usize, i32)>,
}

// The steps of `ops` that build what `rules` leave of them; with `fragment`, a fragment parse's, whose root `<html>` is
// none of the markup's.
pub(crate) fn sanitized(ops: Vec<Operand>, rules: &Rules<'_>, fragment: bool) -> Vec<Operand> {
    let mut tree = Tree { rules, nodes: vec![Some(Node::new(Action::Keep, Vec::new()))], quirks: None, forms: Vec::new() };
    let mut ends = Vec::new();
    let mut at = 0;
    while let Some(end) = op_end(&ops, at).filter(|&end| end <= ops.len()) {
        ends.push(end - at);
        at = end;
    }
    let (mut ops, mut root) = (ops.into_iter(), fragment);
    for length in ends {
        tree.take(ops.by_ref().take(length).collect(), &mut root);
    }
    tree.steps()
}

fn int(step: &[Operand], i: usize) -> i32 {
    match step.get(i) {
        Some(Operand::Int(v)) => *v,
        _ => 0,
    }
}
fn handle(step: &[Operand], i: usize) -> usize {
    int(step, i).max(0) as usize
}
fn string(step: &[Operand], i: usize) -> &str {
    match step.get(i) {
        Some(Operand::Str(s)) => s,
        _ => "",
    }
}

impl Tree<'_> {
    fn node(&self, h: usize) -> Option<&Node> {
        self.nodes.get(h)?.as_ref()
    }
    fn node_mut(&mut self, h: usize) -> Option<&mut Node> {
        self.nodes.get_mut(h)?.as_mut()
    }
    fn make(&mut self, h: usize, node: Node) {
        if self.nodes.len() <= h {
            self.nodes.resize_with(h + 1, || None);
        }
        self.nodes[h] = Some(node);
    }
    fn action(&self, h: usize) -> Action {
        self.node(h).map_or(Action::Remove, |n| n.action)
    }
    fn parent(&self, h: usize) -> Option<usize> {
        self.node(h).and_then(|n| n.parent)
    }

    // `step`, which gives `element` attributes, their count at `count`, without those the configuration takes out.
    fn attributes(&self, step: Vec<Operand>, count: usize, element: (&str, &str)) -> Vec<Operand> {
        let total = handle(&step, count);
        let mut step = step.into_iter();
        let mut out: Vec<Operand> = step.by_ref().take(count).collect();
        step.next();
        out.push(Operand::Int(0));
        let mut kept = 0;
        for _ in 0..total {
            let attribute: Vec<Operand> = step.by_ref().take(4).collect();
            if self.rules.allows(element, attribute_namespace(int(&attribute, 1)), string(&attribute, 2), string(&attribute, 3)) {
                out.extend(attribute);
                kept += 1;
            }
        }
        out[count] = Operand::Int(kept);
        out.extend(step);
        out
    }

    fn take(&mut self, step: Vec<Operand>, root: &mut bool) {
        let h = handle(&step, 1);
        match int(&step, 0) {
            OP_ELEMENT => {
                let (ns, name) = (arena_namespace(int(&step, 2)), string(&step, 3).to_owned());
                let action = if std::mem::take(root) { Action::Keep } else { self.rules.action(&ns, &name) };
                let contents = handle(&step, step.len() - 1);
                let mut node = Node::new(action, Vec::new());
                if action == Action::Keep {
                    node.made = self.attributes(step, 4, (&ns, &name));
                }
                if contents != 0 {
                    node.contents = Some(contents);
                    self.make(contents, Node::new(Action::Keep, Vec::new()));
                }
                self.make(h, node);
            }
            OP_COMMENT => {
                let action = if self.rules.comments() { Action::Keep } else { Action::Remove };
                self.make(h, Node::new(action, step));
            }
            OP_PI => {
                let action = if self.rules.allows_instruction(string(&step, 2)) { Action::Keep } else { Action::Remove };
                self.make(h, Node::new(action, step));
            }
            OP_APPEND => self.append(h, handle(&step, 2)),
            OP_APPEND_TEXT => self.insert_text((h, None), string(&step, 2)),
            // (…the foster parent as the page's build finds it — but that a table taken out has no parent, and the element
            // before it on the stack takes the node, a template in its contents)
            OP_APPEND_BASED | OP_APPEND_BASED_TEXT => {
                let place = self.parent(h).map(|p| (p, Some(h)));
                let before = handle(&step, 2);
                let into = self.node(before).and_then(|n| n.contents).unwrap_or(before);
                match (int(&step, 0) == OP_APPEND_BASED, place) {
                    (true, None) => self.append(into, handle(&step, 3)),
                    (true, Some(place)) => self.insert(place, handle(&step, 3)),
                    (false, place) => self.insert_text(place.unwrap_or((into, None)), string(&step, 3)),
                }
            }
            OP_INSERT_BEFORE | OP_INSERT_TEXT_BEFORE => {
                let Some(parent) = self.parent(h) else { return };
                if int(&step, 0) == OP_INSERT_BEFORE {
                    self.insert((parent, Some(h)), handle(&step, 2));
                } else {
                    self.insert_text((parent, Some(h)), string(&step, 2));
                }
            }
            OP_DOCTYPE => {
                if let Some(document) = self.node_mut(ROOT) {
                    document.children.push(Child::Doctype(step));
                }
            }
            OP_QUIRKS => self.quirks = Some(int(&step, 1)),
            OP_ADD_ATTRS => {
                let Some(node) = self.node(h).filter(|n| n.action == Action::Keep) else { return };
                let (ns, name) = (arena_namespace(int(&node.made, 2)), string(&node.made, 3).to_owned());
                let step = self.attributes(step, 2, (&ns, &name));
                if let Some(node) = self.node_mut(h) {
                    node.made.extend(step);
                }
            }
            OP_REMOVE => self.take_out(h),
            OP_REPARENT => self.reparent(h, handle(&step, 2)),
            OP_POP => {
                if let Some(node) = self.node_mut(h) {
                    node.popped = true;
                }
            }
            OP_FORM => self.forms.push((h, int(&step, 2))),
            OP_SHADOW_ROOT => self.shadow_root(h, handle(&step, 2), handle(&step, 3), handle(&step, 4)),
            OP_SCRIPT_STARTED => {
                if let Some(node) = self.node_mut(h) {
                    node.made.extend(step);
                }
            }
            // (…a fragment's or a scriptless document's parse: no script's line, nor its end, asked of, and an option
            // copied into no `<selectedcontent>`, as in the build)
            _ => {}
        }
    }

    // The children of `from` made those of `to`, which the parser puts at its end next (the adoption agency's): into one
    // replaced with its children they stay where they are.
    fn reparent(&mut self, from: usize, to: usize) {
        if self.action(to) == Action::Replace {
            return;
        }
        let Some(node) = self.node_mut(from) else { return };
        let (children, redirected) = (std::mem::take(&mut node.children), std::mem::take(&mut node.redirected));
        for child in &children {
            if let Child::Node(c) = child {
                if let Some(child) = self.node_mut(*c) {
                    child.parent = Some(to);
                }
            }
        }
        // (…and what the parser would still put in the replaced ones below it goes into `to`)
        for &r in &redirected {
            self.redirect(r, (to, None));
        }
        if let Some(node) = self.node_mut(to) {
            node.children.extend(children);
            node.redirected.extend(redirected);
        }
    }
    // A replaced element's children to go to `place`, and those of the replaced ones that went into it.
    fn redirect(&mut self, h: usize, place: Place) {
        let mut waiting = vec![h];
        while let Some(h) = waiting.pop() {
            let Some(node) = self.node_mut(h) else { continue };
            node.redirect = Some(place);
            waiting.extend_from_slice(&node.redirected);
        }
    }
    // A declarative shadow root's `template`, its contents parsed into `root`: `host`'s from here on, wherever its
    // children go — but where the host is replaced with its children or takes no shadow root, or the template's
    // `shadowrootmode` is taken out, the template is one like any other, in `parent`.
    fn shadow_root(&mut self, host: usize, template: usize, root: usize, parent: usize) {
        self.make(root, Node::new(Action::Keep, Vec::new()));
        let hosts = self.node(host).is_some_and(|n| {
            let html = &*arena_namespace(int(&n.made, 2)) == "http://www.w3.org/1999/xhtml";
            n.action == Action::Keep && n.shadow.is_none() && html && crate::custom_elements::shadow_host_name(string(&n.made, 3)) != 0
        });
        let Some(node) = self.node_mut(template) else { return };
        node.contents = Some(root);
        let mode = (0..handle(&node.made, 4)).any(|i| string(&node.made, 7 + 4 * i) == "shadowrootmode");
        if hosts && mode {
            if let Some(host) = self.node_mut(host) {
                host.shadow = Some(template);
            }
            return;
        }
        if !node.made.is_empty() {
            // (…its contents' handle, its element step's last operand, the one its children come by)
            let last = 5 + 4 * handle(&node.made, 4);
            node.made[last] = Operand::Int(root as i32);
        }
        self.append(parent, template);
    }

    // The place at the end of `parent`, or where the children of a replaced one go: none for one not inserted yet.
    fn end_of(&self, parent: usize) -> Option<Place> {
        if self.action(parent) == Action::Replace {
            return self.node(parent).and_then(|n| n.redirect);
        }
        Some((parent, None))
    }
    fn append(&mut self, parent: usize, child: usize) {
        let (place, replaced) = (self.end_of(parent), self.action(child) == Action::Replace);
        if let Some(node) = self.node_mut(parent) {
            if replaced {
                node.redirected.push(child);
            }
            if place.is_none() {
                node.carried.push(child);
            }
        }
        if let Some(place) = place {
            self.insert(place, child);
        }
    }
    // Where in the children of its parent `place` is: none where the node it is before has gone elsewhere.
    fn index(&self, (parent, before): Place) -> Option<usize> {
        let children = &self.node(parent)?.children;
        match before {
            None => Some(children.len()),
            Some(before) => children.iter().rposition(|c| matches!(c, Child::Node(n) if *n == before)),
        }
    }
    fn insert(&mut self, place: Place, child: usize) {
        match self.action(child) {
            Action::Remove => {}
            Action::Replace => {
                self.redirect(child, place);
                // (…a chain of them no longer than the adoption agency's inner loop makes)
                let carried = self.node_mut(child).map_or_else(Vec::new, |n| std::mem::take(&mut n.carried));
                for c in carried {
                    self.insert(place, c);
                }
            }
            Action::Keep => {
                // (…nor into itself)
                let mut at = Some(place.0);
                while let Some(h) = at {
                    if h == child {
                        return;
                    }
                    at = self.parent(h);
                }
                let Some(index) = self.index(place) else { return };
                if let Some(node) = self.node_mut(place.0) {
                    node.children.insert(index, Child::Node(child));
                }
                if let Some(node) = self.node_mut(child) {
                    node.parent = Some(place.0);
                }
            }
        }
    }
    // (…into the text before it, where there is one)
    fn insert_text(&mut self, place: Place, text: &str) {
        let place = match place {
            (parent, None) => self.end_of(parent),
            _ => Some(place),
        };
        let Some((place, index)) = place.and_then(|p| Some((p, self.index(p)?))) else { return };
        let Some(node) = self.node_mut(place.0) else { return };
        if let Some(Child::Text(before)) = index.checked_sub(1).and_then(|i| node.children.get_mut(i)) {
            before.push_str(text);
        } else {
            node.children.insert(index, Child::Text(text.to_owned()));
        }
    }
    fn take_out(&mut self, h: usize) {
        let Some(node) = self.node_mut(h) else { return };
        node.redirect = None;
        let Some(parent) = node.parent.take() else { return };
        if let Some(index) = self.index((parent, Some(h))) {
            if let Some(parent) = self.node_mut(parent) {
                parent.children.remove(index);
            }
        }
    }

    // The steps that make `h`: the handle its children go into, and its shadow root's template.
    fn build(&mut self, h: usize, out: &mut Vec<Operand>) -> Option<(usize, Option<usize>)> {
        let node = self.node_mut(h)?;
        node.built = true;
        out.append(&mut node.made);
        Some((node.contents.unwrap_or(h), node.shadow))
    }
    fn children_of(&mut self, h: usize) -> std::vec::IntoIter<Child> {
        self.node_mut(h).map_or_else(Vec::new, |n| std::mem::take(&mut n.children)).into_iter()
    }
    // The steps that build the tree: each node made, put at the end of its parent, then its shadow root, a template's
    // contents to the build, its children, and it popped.
    fn steps(mut self) -> Vec<Operand> {
        let mut out = Vec::new();
        out.extend(self.quirks.into_iter().flat_map(|mode| [OP_QUIRKS, mode].map(Operand::Int)));
        // (…each open node, the handle its children go into — a template's contents' — and those left)
        let mut open = vec![(ROOT, ROOT, self.children_of(ROOT))];
        while let Some((h, into, children)) = open.last_mut() {
            let (h, into) = (*h, *into);
            match children.next() {
                Some(Child::Text(text)) => out.extend([Operand::Int(OP_APPEND_TEXT), Operand::Int(into as i32), Operand::Str(text)]),
                Some(Child::Doctype(step)) => out.extend(step),
                Some(Child::Node(child)) => {
                    let Some((contents, shadow)) = self.build(child, &mut out) else { continue };
                    out.extend([OP_APPEND, into as i32, child as i32].map(Operand::Int));
                    open.push((child, contents, self.children_of(contents)));
                    if let Some((template, (root, _))) = shadow.and_then(|t| Some((t, self.build(t, &mut out)?))) {
                        out.extend([OP_SHADOW_ROOT, child as i32, template as i32, root as i32, child as i32].map(Operand::Int));
                        open.push((template, root, self.children_of(root)));
                    }
                }
                None => {
                    if self.node(h).is_some_and(|n| n.popped) {
                        out.extend([OP_POP, h as i32].map(Operand::Int));
                    }
                    open.pop();
                }
            }
        }
        // (…last, a form foster parenting may have put its control before made by then)
        for (element, form) in std::mem::take(&mut self.forms) {
            let built = |h: usize| self.node(h).is_some_and(|n| n.built);
            if built(element) && built(form.max(0) as usize) {
                out.extend([OP_FORM, element as i32, form, element as i32, element as i32].map(Operand::Int));
            }
        }
        out
    }
}

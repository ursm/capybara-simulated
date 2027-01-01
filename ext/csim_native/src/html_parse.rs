// The HTML parser: html5ever's tokenizer and tree builder, run here, handing the page side the tree it builds as a list
// of STEPS (`Op`) for the page side to take in order — create this element, append that node there — rather than
// building a tree of its own. The page's DOM is its own (dom-nodes.js), and a step that depends on it (whether a
// foster-parented table still has a parent, which a script may have changed) is decided where the DOM is, as it is
// taken. A parse stops at each `</script>` the page has to run before the parse goes on (html5ever's
// `TokenizerResult::Script`), and resumes when told; `document.write` puts its text at the insertion point — right after
// the `</script>` the writing script is running for — and parses up to there before it returns.
//
// A node is named by a HANDLE: 0 is the document (or a fragment parse's stand-in for one), 1 a fragment's context
// element, 2 its form element pointer, and every node the parse makes takes the next number. A template's contents
// are a handle of their own, made with the template — or, a declarative shadow root's template (`OP_SHADOW_ROOT`), the
// shadow root it attaches to its host, which its children are parsed straight into.

use std::borrow::Cow;
use std::cell::RefCell;

use html5ever::interface::{ElemName, ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts};
use html5ever::tree_builder::{TreeBuilder, TreeBuilderOpts};
use html5ever::{Attribute, LocalName, Namespace, QualName, TokenizerResult};

use crate::content_patching::{Patch, PatchPlace, TemplateFor};
use crate::document_state::ALLOWS_DECLARATIVE;
use crate::dom::register;
use crate::html_sanitize::Unkept;
use crate::html_stream::Streamed;
use crate::insertion_location::{Location, Redirections};
use crate::sanitizer::{Action, Rules};

// The steps, as the page side reads them: an op code and its operands (handles, numbers, strings), flattened.
// (…the XML parser's, xml_parse.rs, as the HTML parser's sink makes them, but for those that are its own)
pub(crate) const OP_ELEMENT: i32 = 1; // handle, ns, local name, attribute count, [prefix, ns, local name, value]…, contents handle
pub(crate) const OP_COMMENT: i32 = 2; // handle, text
pub(crate) const OP_APPEND: i32 = 3; // parent, child
pub(crate) const OP_APPEND_TEXT: i32 = 4; // parent, text
pub(crate) const OP_APPEND_BASED: i32 = 5; // element, previous element, child
pub(crate) const OP_APPEND_BASED_TEXT: i32 = 6; // element, previous element, text
pub(crate) const OP_INSERT_BEFORE: i32 = 7; // sibling, child
pub(crate) const OP_INSERT_TEXT_BEFORE: i32 = 8; // sibling, text
pub(crate) const OP_DOCTYPE: i32 = 9; // name, public id, system id
pub(crate) const OP_QUIRKS: i32 = 10; // 0 no-quirks, 1 limited-quirks, 2 quirks
pub(crate) const OP_ADD_ATTRS: i32 = 11; // handle, attribute count, [prefix, ns, local name, value]…
pub(crate) const OP_REMOVE: i32 = 12; // handle
pub(crate) const OP_REPARENT: i32 = 13; // node, new parent
pub(crate) const OP_POP: i32 = 14; // handle
pub(crate) const OP_FORM: i32 = 15; // element, form, the node it goes in or beside, the one it goes in where that has no parent
pub(crate) const OP_SELECTED_CONTENT: i32 = 16; // option
pub(crate) const OP_SCRIPT_STARTED: i32 = 17; // script
pub(crate) const OP_SHADOW_ROOT: i32 = 18; // host, template, root, parent
pub(crate) const OP_TEXT_LINE: i32 = 19; // script or style, the line its start tag ends on
// …handle, namespace, prefix, local name, attribute count, [qualified name, namespace, local name, value]…, contents handle
pub(crate) const OP_XML_ELEMENT: i32 = 20;
pub(crate) const OP_CDATA: i32 = 21; // handle, text
pub(crate) const OP_PI: i32 = 22; // handle, target, data
pub(crate) const OP_SCRIPT_END: i32 = 23; // script: its end tag, which a parse that runs scripts stops at
pub(crate) const OP_MALFORMED: i32 = 24; // (none): what the parse made so far out of the document (`Pause::Malformed`)
pub(crate) const OP_HANDLER_LINE: i32 = 25; // element, the line its event handler content attribute begins on, name
pub(crate) const OP_DUPLICATE_ATTRIBUTES: i32 = 26; // script: one whose tag has an attribute twice
pub(crate) const OP_TEMPLATE_FOR_DUE: i32 = 27; // (none): a `<template for>` comes next, which finds what came before it connected
pub(crate) const OP_TEMPLATE_FOR: i32 = 28; // template, the `<body>` on the stack of open elements or 0: it patches as it is inserted

// A namespace by number: the ones the parser ever gives an element or an attribute.
fn ns_code(ns: &Namespace) -> i32 {
    match &**ns {
        "" => 0,
        "http://www.w3.org/1999/xhtml" => 1,
        "http://www.w3.org/2000/svg" => 2,
        "http://www.w3.org/1998/Math/MathML" => 3,
        crate::dom::XLINK_NS => 4,
        "http://www.w3.org/XML/1998/namespace" => 5,
        "http://www.w3.org/2000/xmlns/" => 6,
        _ => 0,
    }
}

pub(crate) enum Operand {
    Int(i32),
    Str(String),
}

#[derive(Debug)]
pub(crate) struct Name<'a>(&'a QualName);

impl ElemName for Name<'_> {
    fn ns(&self) -> &Namespace {
        &self.0.ns
    }
    fn local_name(&self) -> &LocalName {
        &self.0.local
    }
}

// What the tree builder asks of a node it made: its name (boxed, so a reference to it outlives the list growing),
// its template contents' handle, and whether it is a MathML `annotation-xml` integration point. And where the parse put
// it — its parent and how deep that is: a document 0, a template's contents (or a declarative shadow root) as deep as
// its template (the template under its host), so nesting templates counts every element around them, as Chrome's
// stack of open elements does (`Sink::insertion_parent`).
#[derive(Default)]
struct Node {
    name: Option<Box<QualName>>,
    contents: u32,
    annotation_xml_integration_point: bool,
    parent: Option<u32>,
    depth: u32,
}

// How deep the parse nests the elements it inserts: one into an element this deep goes into that element's parent
// instead — Chrome's `kMaximumHTMLParserDOMTreeDepth`, where HTML says nothing. Its tree is then as deep as everything
// that walks it can follow (the layout, the painting, a node's rendered text), which `'<div>'.repeat(30000)` was not.
const MAX_PARSED_DEPTH: u32 = 512;

pub(crate) struct Sink {
    nodes: RefCell<Vec<Node>>,
    ops: RefCell<Vec<Operand>>,
    // Whether the parse's document allows declarative shadow roots (HTML's "allow declarative shadow roots"): a
    // navigated-to document's parse and `setHTMLUnsafe`'s, not `innerHTML`'s or DOMParser's.
    declarative: bool,
    // A page's parse (`htmlParse`)'s count of the lines of its document, for the scripts, the styles and the event handlers it
    // makes (`OP_TEXT_LINE`, `OP_HANDLER_LINE`) — none for a fragment's or a scriptless document's, whose scripts no line is
    // asked of: the line of its input the tokenizer is at, as the tree builder last told it (`set_current_line`); how many of
    // those the text `document.write` put in had, which are no lines of the document (Chrome, Firefox); and whether the input
    // it takes now is such text (`Parse::run`), whose scripts are counted from their own first line.
    lines: Option<DocumentLines>,
    // The first element popped off the stack of open elements, and the last created, by the token processed now
    // (`TreeConstruction`).
    popped: std::cell::Cell<Option<u32>>,
    created: std::cell::Cell<Option<u32>>,
    // The `<template for>` whose start tag was processed last, until the parse has stopped for it, and the `<body>` on
    // the stack of open elements.
    template_for: std::cell::Cell<Option<u32>>,
    body: std::cell::Cell<Option<u32>>,
}

struct DocumentLines {
    at: std::cell::Cell<u64>,
    written: std::cell::Cell<u64>,
    in_written: std::cell::Cell<bool>,
    // (…whether the text last written ended in a CR, which an LF the next begins with is one break with)
    written_cr: std::cell::Cell<bool>,
}

impl DocumentLines {
    // (…at the document's first line, which the tokenizer tells the tree builder of only as it leaves it)
    fn new() -> Self {
        DocumentLines { at: std::cell::Cell::new(1), written: Default::default(), in_written: Default::default(), written_cr: Default::default() }
    }
    // `text` written: its breaks as html5ever counts them — an LF, a CR, a CR LF one — added up.
    fn write(&self, text: &str) {
        let (mut breaks, mut cr) = (0, self.written_cr.get());
        for b in text.bytes() {
            breaks += u64::from(b == b'\r' || b == b'\n' && !cr);
            cr = b == b'\r';
        }
        self.written.set(self.written.get() + breaks);
        self.written_cr.set(cr);
    }
}

impl Sink {
    // (…`annotated`: the context element a MathML `annotation-xml` of HTML, an HTML integration point)
    fn new(context: Option<QualName>, annotated: bool, declarative: bool, lines: bool) -> Sink {
        // (handle 0, the document; 1 and 2 a fragment's context element and form element pointer)
        // (…room for a small fragment's from the first, which most parses are: growing to it cost each of them)
        let mut nodes = Vec::with_capacity(16);
        nodes.resize_with(3, Node::default);
        nodes[1].name = context.map(Box::new);
        nodes[1].annotation_xml_integration_point = annotated;
        nodes[2].name = Some(Box::new(QualName::new(None, html5ever::ns!(html), html5ever::local_name!("form"))));
        Sink {
            nodes: RefCell::new(nodes),
            ops: RefCell::new(Vec::with_capacity(64)),
            declarative,
            lines: lines.then(DocumentLines::new),
            popped: Default::default(),
            created: Default::default(),
            template_for: Default::default(),
            body: Default::default(),
        }
    }
    fn push(&self, items: impl IntoIterator<Item = Operand>) {
        self.ops.borrow_mut().extend(items);
    }
    // The steps made so far, taken to be built.
    fn taken(&self) -> Vec<Operand> {
        std::mem::take(&mut self.ops.borrow_mut())
    }
    fn int(&self, v: i32) {
        self.ops.borrow_mut().push(Operand::Int(v));
    }
    fn str(&self, s: &str) {
        self.ops.borrow_mut().push(Operand::Str(s.to_owned()));
    }
    fn attrs(&self, attrs: &[Attribute]) {
        self.int(attrs.len() as i32);
        for a in attrs {
            self.str(a.name.prefix.as_deref().unwrap_or(""));
            self.int(ns_code(&a.name.ns));
            self.str(&a.name.local);
            self.str(&a.value);
        }
    }
    fn node(&self, node: NodeOrText<u32>, as_node: i32, as_text: i32, operands: &[u32]) {
        match node {
            NodeOrText::AppendNode(child) => {
                self.int(as_node);
                for &o in operands {
                    self.int(o as i32);
                }
                self.int(child as i32);
            }
            NodeOrText::AppendText(text) => {
                self.int(as_text);
                for &o in operands {
                    self.int(o as i32);
                }
                self.str(&text);
            }
        }
    }
    // The node `child` goes into for the tree builder's `parent`: that, or — a node into a `parent` past
    // `MAX_PARSED_DEPTH` — the parent the parse gave it; `child` recorded as inserted there. Text stays where it is
    // put, as in Chrome (whose cap is on the nodes it attaches, not the text it appends): the deepest element keeps
    // its own text.
    fn insertion_parent(&self, parent: u32, child: &NodeOrText<u32>) -> u32 {
        let parent = match child {
            NodeOrText::AppendNode(_) => {
                let nodes = self.nodes.borrow();
                let at = &nodes[parent as usize];
                at.parent.filter(|_| at.depth > MAX_PARSED_DEPTH).unwrap_or(parent)
            }
            NodeOrText::AppendText(_) => parent,
        };
        self.inserted_into(parent, child);
        parent
    }
    // …`child` recorded as inserted into `parent`.
    fn inserted_into(&self, parent: u32, child: &NodeOrText<u32>) {
        if let NodeOrText::AppendNode(child) = *child {
            let mut nodes = self.nodes.borrow_mut();
            let depth = nodes[parent as usize].depth + 1;
            Self::place(&mut nodes, child, Some(parent), depth);
        }
    }
    // …and `child` recorded as inserted beside `sibling`, in its parent (foster parenting's).
    fn inserted_beside(&self, sibling: u32, child: &NodeOrText<u32>) {
        if let NodeOrText::AppendNode(child) = *child {
            let mut nodes = self.nodes.borrow_mut();
            let (parent, depth) = (nodes[sibling as usize].parent, nodes[sibling as usize].depth);
            Self::place(&mut nodes, child, parent, depth);
        }
    }
    // …`child` recorded at `depth` under `parent`, and its template contents, if it is a template, as deep as it.
    fn place(nodes: &mut [Node], child: u32, parent: Option<u32>, depth: u32) {
        let node = &mut nodes[child as usize];
        (node.parent, node.depth) = (parent, depth);
        let contents = node.contents;
        if contents != 0 {
            nodes[contents as usize].depth = depth;
        }
    }
    fn new_handle(&self, node: Node) -> u32 {
        let mut nodes = self.nodes.borrow_mut();
        nodes.push(node);
        (nodes.len() - 1) as u32
    }
}

impl TreeSink for Sink {
    type Handle = u32;
    type Output = ();
    type ElemName<'a> = Name<'a>;

    fn finish(self) {}
    fn parse_error(&self, _msg: Cow<'static, str>) {}
    fn set_current_line(&self, line_number: u64) {
        if let Some(lines) = &self.lines {
            lines.at.set(line_number);
        }
    }
    fn get_document(&self) -> u32 {
        0
    }
    fn elem_name<'a>(&'a self, target: &'a u32) -> Name<'a> {
        let name: *const QualName = &**self.nodes.borrow()[*target as usize].name.as_ref().expect("an element");
        // SAFETY: a node's name is boxed and set once, at its creation, and nodes are never removed: the QualName stays
        // where it is for as long as the sink lives, however the list around it grows.
        Name(unsafe { &*name })
    }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> u32 {
        let contents = if flags.template { self.new_handle(Node::default()) } else { 0 };
        let handle = self.new_handle(Node {
            name: Some(Box::new(name.clone())),
            contents,
            annotation_xml_integration_point: flags.mathml_annotation_xml_integration_point,
            ..Node::default()
        });
        self.created.set(Some(handle));
        if name.ns == html5ever::ns!(html) && name.local == html5ever::local_name!("body") {
            self.body.set(Some(handle));
        }
        let patches = flags.template && attrs.iter().any(|a| a.name.ns == html5ever::ns!() && a.name.local == html5ever::local_name!("for") && !a.value.is_empty());
        if patches {
            self.int(OP_TEMPLATE_FOR_DUE);
        }
        self.int(OP_ELEMENT);
        self.int(handle as i32);
        // (…one the parser gives by number, or that of a fragment's context element, any there is, by itself)
        match ns_code(&name.ns) {
            0 if !name.ns.is_empty() => self.str(&name.ns),
            code @ 4.. => self.str(attribute_namespace(code)),
            code => self.int(code),
        }
        self.str(&name.local);
        self.attrs(&attrs);
        self.int(contents as i32);
        if patches {
            self.template_for.set(Some(handle));
            self.push([OP_TEMPLATE_FOR, handle as i32, self.body.get().unwrap_or(0) as i32].map(Operand::Int));
        }
        // (…a script's the line of its document its text begins on, which its errors are counted from: its start tag's
        // last — and a style's, where its Content Security Policy's violation is)
        let script = &*name.local == "script" && (name.ns == html5ever::ns!(html) || name.ns == html5ever::ns!(svg));
        let style = &*name.local == "style" && name.ns == html5ever::ns!(html);
        if script && flags.had_duplicate_attributes {
            self.push([Operand::Int(OP_DUPLICATE_ATTRIBUTES), Operand::Int(handle as i32)]);
        }
        let handler = |a: &Attribute| a.name.ns == html5ever::ns!() && a.name.local.starts_with("on");
        if let Some(lines) = self.lines.as_ref().filter(|l| (script || style || attrs.iter().any(handler)) && !l.in_written.get()) {
            let line = |before: u64| Operand::Int(i32::try_from(lines.at.get().saturating_sub(lines.written.get() + before)).unwrap_or(i32::MAX));
            if script || style {
                self.push([Operand::Int(OP_TEXT_LINE), Operand::Int(handle as i32), line(0)]);
            }
            // (…an event handler's the one its value begins on: as many before the tag's last as there are in the values
            // from it on — the tokenizer tells of no other line, so one broken between those attributes is not counted)
            let mut after = 0;
            for a in attrs.iter().rev() {
                after += a.value.bytes().filter(|&b| b == b'\n').count() as u64;
                if handler(a) {
                    self.push([Operand::Int(OP_HANDLER_LINE), Operand::Int(handle as i32), line(after), Operand::Str(a.name.local.to_string())]);
                }
            }
        }
        handle
    }
    fn create_comment(&self, text: StrTendril) -> u32 {
        let handle = self.new_handle(Node::default());
        self.push([Operand::Int(OP_COMMENT), Operand::Int(handle as i32), Operand::Str(text.to_string())]);
        handle
    }
    fn create_pi(&self, target: StrTendril, data: StrTendril) -> u32 {
        let handle = self.new_handle(Node::default());
        self.push([Operand::Int(OP_PI), Operand::Int(handle as i32), Operand::Str(target.to_string()), Operand::Str(data.to_string())]);
        handle
    }
    fn append(&self, parent: &u32, child: NodeOrText<u32>) {
        let parent = self.insertion_parent(*parent, &child);
        self.node(child, OP_APPEND, OP_APPEND_TEXT, &[parent]);
    }
    fn append_based_on_parent_node(&self, element: &u32, prev_element: &u32, child: NodeOrText<u32>) {
        // (…into `element`'s parent, where it has one — inserted before it — and else into `prev_element`)
        if self.nodes.borrow()[*element as usize].parent.is_some() {
            self.inserted_beside(*element, &child);
        } else {
            self.inserted_into(*prev_element, &child);
        }
        self.node(child, OP_APPEND_BASED, OP_APPEND_BASED_TEXT, &[*element, *prev_element]);
    }
    fn append_doctype_to_document(&self, name: StrTendril, public_id: StrTendril, system_id: StrTendril) {
        self.push([
            Operand::Int(OP_DOCTYPE),
            Operand::Str(name.to_string()),
            Operand::Str(public_id.to_string()),
            Operand::Str(system_id.to_string()),
        ]);
    }
    fn mark_script_already_started(&self, node: &u32) {
        self.push([Operand::Int(OP_SCRIPT_STARTED), Operand::Int(*node as i32)]);
    }
    fn pop(&self, node: &u32) {
        if self.popped.get().is_none() {
            self.popped.set(Some(*node));
        }
        if self.body.get() == Some(*node) {
            self.body.set(None);
        }
        self.push([Operand::Int(OP_POP), Operand::Int(*node as i32)]);
    }
    fn get_template_contents(&self, target: &u32) -> u32 {
        self.nodes.borrow()[*target as usize].contents
    }
    fn same_node(&self, x: &u32, y: &u32) -> bool {
        x == y
    }
    fn set_quirks_mode(&self, mode: QuirksMode) {
        let code = match mode {
            QuirksMode::NoQuirks => 0,
            QuirksMode::LimitedQuirks => 1,
            QuirksMode::Quirks => 2,
        };
        self.push([Operand::Int(OP_QUIRKS), Operand::Int(code)]);
    }
    fn append_before_sibling(&self, sibling: &u32, new_node: NodeOrText<u32>) {
        self.inserted_beside(*sibling, &new_node);
        self.node(new_node, OP_INSERT_BEFORE, OP_INSERT_TEXT_BEFORE, &[*sibling]);
    }
    fn add_attrs_if_missing(&self, target: &u32, attrs: Vec<Attribute>) {
        self.int(OP_ADD_ATTRS);
        self.int(*target as i32);
        self.attrs(&attrs);
    }
    // (…in no fragment's parse, whose controls Chrome and Firefox leave to their ancestors)
    fn associate_with_form(&self, target: &u32, form: &u32, (place, other): (&u32, Option<&u32>)) {
        if self.nodes.borrow()[1].name.is_none() {
            let nodes = [target, form, place, other.unwrap_or(place)].map(|n| Operand::Int(*n as i32));
            self.push([Operand::Int(OP_FORM)].into_iter().chain(nodes));
        }
    }
    fn remove_from_parent(&self, target: &u32) {
        self.push([Operand::Int(OP_REMOVE), Operand::Int(*target as i32)]);
    }
    fn reparent_children(&self, node: &u32, new_parent: &u32) {
        self.push([Operand::Int(OP_REPARENT), Operand::Int(*node as i32), Operand::Int(*new_parent as i32)]);
    }
    fn is_mathml_annotation_xml_integration_point(&self, handle: &u32) -> bool {
        self.nodes.borrow()[*handle as usize].annotation_xml_integration_point
    }
    fn allow_declarative_shadow_roots(&self, _intended_parent: &u32) -> bool {
        self.declarative
    }
    // A `<template shadowrootmode>` the tree builder put on the stack of open elements alone: whether the host takes the
    // shadow root is the page side's to decide (it may host one already, a custom element's constructor having attached
    // it, or be one whose definition disables shadow), where it is — and where it does not, it inserts the template as
    // any other, its children going into its contents after all: into the host, or into its contents, a template's (a
    // declarative one's, its shadow root — `parent` says which).
    fn attach_declarative_shadow(&self, host: &u32, template: &u32, _attrs: &[Attribute]) -> bool {
        let root = self.new_handle(Node::default());
        let mut nodes = self.nodes.borrow_mut();
        nodes[*template as usize].contents = root;
        // (…as deep as the template, which is on the stack of open elements while its content is parsed)
        nodes[root as usize].depth = nodes[*host as usize].depth + 1;
        let parent = match nodes[*host as usize].contents {
            0 => *host,
            contents => contents,
        };
        drop(nodes);
        self.push([OP_SHADOW_ROOT, *host as i32, *template as i32, root as i32, parent as i32].map(Operand::Int));
        true
    }
    fn maybe_clone_an_option_into_selectedcontent(&self, option: &u32) {
        self.push([Operand::Int(OP_SELECTED_CONTENT), Operand::Int(*option as i32)]);
    }
}

// The tree construction stage, the tokenizer's sink: html5ever's tree builder, and what it leaves out of the rules for
// parsing tokens in foreign content (HTML §13.2.6.5): an end tag `script` where the current node is an SVG script
// element, and the self-closing start tag of one, pop it and process it there, as a `</script>` does an HTML one — the
// parse stops for it. (…an end tag that closes other elements on its way to the script processes none) And it stops past
// the start tag of a `<template for>`, which patches what the build has made so far: where its contents go decides the
// namespace they are parsed in.
pub(crate) struct TreeConstruction(TreeBuilder<u32, Sink>);

impl TreeConstruction {
    fn sink(&self) -> &Sink {
        &self.0.sink
    }
    // The contents of a `<template for>` go to `place`: parsed in the namespace there, and as deep.
    fn patching(&self, place: &PatchPlace) {
        let mut nodes = self.sink().nodes.borrow_mut();
        let contents = nodes[place.template as usize].contents;
        nodes[contents as usize].depth = place.depth;
        drop(nodes);
        self.0.set_template_content_namespace(&(place.template as u32), place.namespace.clone());
    }
}
impl TokenSink for TreeConstruction {
    type Handle = u32;

    fn process_token(&self, token: Token, line_number: u64) -> TokenSinkResult<u32> {
        let closes = match &token {
            Token::TagToken(Tag { kind, name, self_closing, .. }) if *name == html5ever::local_name!("script") => match kind {
                TagKind::EndTag => Some(&self.sink().popped),
                TagKind::StartTag => self_closing.then_some(&self.sink().created),
            },
            _ => None,
        };
        let Some(closed) = closes else {
            let answer = self.0.process_token(token, line_number);
            return self.sink().template_for.get().map_or(answer, TokenSinkResult::Script);
        };
        closed.set(None);
        let answer = self.0.process_token(token, line_number);
        let svg_script = |name: &QualName| name.ns == html5ever::ns!(svg) && name.local == html5ever::local_name!("script");
        match closed.get().filter(|handle| svg_script(self.sink().elem_name(handle).0)) {
            Some(script) => TokenSinkResult::Script(script),
            None => answer,
        }
    }
    fn end(&self) {
        self.0.end();
    }
    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.0.adjusted_current_node_present_but_not_in_html_namespace()
    }
}

// A page's string holds UTF-16, a LONE surrogate included — `innerHTML = "a\uD800"` keeps it, in Chrome — where the
// parser takes Rust text, which has no room for one. So a string that is not well formed (the page side asks
// `isWellFormed()`) crosses with each lone surrogate standing as a private-use character, one for one, from a block the
// parse's text has none of (`StandIns`), and every string the parse hands back crosses home with them standing for the
// surrogates again. A block is picked at the first lone surrogate, against all the text the parse has taken until then;
// text that comes later holding that block's characters itself (a `document.write` of them, after one of a lone
// surrogate) would come back as surrogates — a residual no page meets.
const SURROGATE_STANDINS: [u32; 2] = [0xF0000, 0x100000];

#[derive(Clone, Copy, Default)]
pub(crate) struct StandIns {
    // Which blocks the parse's text has characters of.
    used: [bool; 2],
    // The block standing for lone surrogates, once the text had one.
    base: Option<u32>,
}

impl StandIns {
    fn note(&mut self, text: &str) {
        // (…only a character from U+C0000 up has a lead byte from 0xF3: the scan is skipped for nearly every text)
        if !text.bytes().any(|b| b >= 0xF3) {
            return;
        }
        for c in text.chars() {
            for (i, base) in SURROGATE_STANDINS.into_iter().enumerate() {
                self.used[i] |= (base..base + 0x800).contains(&u32::from(c));
            }
        }
    }
    fn holds(&self, c: u32) -> bool {
        self.base.is_some_and(|b| (b..b + 0x800).contains(&c))
    }
    // Whether a string of the parse's has a stand-in.
    fn in_text(&self, text: &str) -> bool {
        self.base.is_some() && text.chars().any(|c| self.holds(u32::from(c)))
    }
    // …that string as the page's UTF-16: its stand-ins the lone surrogates again.
    fn units(&self, text: &str) -> Vec<u16> {
        let Some(base) = self.base.filter(|_| self.in_text(text)) else { return text.encode_utf16().collect() };
        let mut units = Vec::with_capacity(text.len());
        for c in text.chars() {
            if self.holds(u32::from(c)) {
                units.push((u32::from(c) - base + 0xD800) as u16);
            } else {
                let mut pair = [0u16; 2];
                units.extend_from_slice(c.encode_utf16(&mut pair));
            }
        }
        units
    }
}

// `value` as the parser's text: lossless where it is well formed (`well_formed`), else with its lone surrogates
// standing as the parse's block's characters (and lossy only when no block is free).
fn parser_text(scope: &mut v8::PinScope<'_, '_>, value: v8::Local<'_, v8::Value>, well_formed: bool, standins: &mut StandIns) -> String {
    if well_formed {
        let text = value.to_rust_string_lossy(scope);
        standins.note(&text);
        return text;
    }
    let Some(string) = value.to_string(scope) else { return String::new() };
    let mut units = vec![0u16; string.length()];
    string.write_v2(scope, 0, &mut units, v8::WriteFlags::empty());
    let paired: String = char::decode_utf16(units.iter().copied()).filter_map(Result::ok).collect();
    standins.note(&paired);
    if standins.base.is_none() {
        standins.base = SURROGATE_STANDINS.into_iter().zip(standins.used).find(|(_, used)| !used).map(|(base, _)| base);
    }
    let Some(base) = standins.base else { return String::from_utf16_lossy(&units) };
    char::decode_utf16(units.iter().copied())
        .map(|r| r.unwrap_or_else(|e| char::from_u32(base + u32::from(e.unpaired_surrogate()) - 0xD800).unwrap_or('\u{FFFD}')))
        .collect()
}

// …and a string of the parse's, home: its stand-ins the surrogates again.
fn page_string<'s>(scope: &mut v8::PinScope<'s, '_>, text: &str, standins: &StandIns) -> Option<v8::Local<'s, v8::String>> {
    if !standins.in_text(text) {
        return v8::String::new(scope, text);
    }
    v8::String::new_from_two_byte(scope, &standins.units(text), v8::NewStringType::Normal)
}

// One parse in progress: its tokenizer (which owns the tree builder, which owns the sink), the input not yet tokenized,
// and — for each script running with an INSERTION POINT (HTML §13.2.4.1), so as many as the script nesting level is —
// the input after it, set aside: a `document.write` puts its text at the end of `input`, which is where the insertion
// point is, and the parse stops there when `input` runs out. Once the input has all been taken, the tokenizer is ENDED (its tree builder has popped
// everything) and takes nothing more.
struct Parse {
    // (…none for an XML document's, whose steps its parser has made already: `pending`, from its beginning, what is left
    // of them)
    tokenizer: Option<Tokenizer<TreeConstruction>>,
    input: BufferQueue,
    set_aside: Vec<Vec<StrTendril>>,
    standins: StandIns,
    ended: bool,
    // The document it is the active parser of (HTML "active parser": a page's load's, or the script-created parser the
    // document open steps make — the document's `DocumentStates::parser` until the parse is over), and its realm, which
    // takes it with it (`drop_realm`).
    doc: crate::dom::NodeId,
    realm: i32,
    // A script-created parser's (`document.open()`, HTML "document open steps"): its input stream has no end until
    // `document.close()` inserts one (`closed`, `htmlClose`) — the input running out is where its insertion point is.
    script_created: bool,
    closed: bool,
    // Whether its document has a browsing context and is its realm's own — a script-created parser's scripts run, as a
    // page load's do, under the bindings' stream hooks (`ActiveParser::streaming`).
    streaming: bool,
    // The nodes by handle the engine built (`htmlRunBuilt`), and what holds them while the parse goes on: one a script
    // took out of the tree is the parser's still (an open element, the form element pointer).
    handles: Vec<Option<crate::dom::NodeId>>,
    held: Vec<v8::cppgc::Persistent<crate::node_handle::NodeHandle>>,
    // …its insertion target redirection map, the `<template for>`s on the stack of open elements that patch, and what it made
    // that its sanitizer's configuration doesn't keep.
    redirections: Redirections,
    patches: Vec<Patch>,
    unkept: Unkept,
    // A streamed fragment's (html_stream.rs).
    streamed: Option<Streamed>,
    // …and, where a build paused (`Pause`), the steps of its batch left and the status the parse stopped with
    // (`htmlRunBuilt`).
    pending: Option<(std::vec::IntoIter<Operand>, i32)>,
    // …and the `<link>`s and `<style>`s its last batch inserted, whose sheets and preloads `htmlSheetsInserted` begins.
    sheet_owners: Vec<crate::dom::NodeId>,
    // …whether that batch is of a parse that had not come to its body — a script may have made one — the `<body>` or `<frameset>` it
    // has inserted, and the script it stopped at.
    before_body: bool,
    body: Option<crate::dom::NodeId>,
    stopped_at: Option<crate::dom::NodeId>,
    // The pending parsing-blocking script (HTML "An end tag whose tag name is 'script'" in the text insertion mode): a
    // script prepared at its end tag that was not ready to run there — an external one, whose fetch is under way; an
    // inline one a style sheet blocks — by the number of what was prepared (script_lists.rs `Prepared`). Until it has run
    // nothing past it is tokenized: the PARSER PAUSE FLAG is this being some. It runs once the script nesting level is
    // back to zero and it is ready (`pending_next`) — the parse's still as the parser waits on it (`waited`: HTML "block
    // the tokenizer … such that the event loop will not run tasks that invoke the tokenizer": a task's `write` then only
    // inserts), until it runs (`htmlScriptBegin`) or is let go of (`htmlPendingOver`).
    // (…a parse a panic dropped drops it: what it would have run with it — a parser bug's cost, not a script's)
    pending_script: Option<u32>,
    waited: bool,
    // …and, of a script-created parser paused for it: whether the task that goes on with it is queued (`PENDING_QUEUE`,
    // `htmlResume`).
    resuming: bool,
    // Whether what it tokenizes now is input a script wrote — a `document.write`'s at an insertion point, a script-created
    // parser's — rather than what the network delivered, which a preload scanner sees as the parse begins.
    written: bool,
}

impl Parse {
    // A parse of `doc`, in `realm`, yet to begin, of no input.
    fn of(doc: crate::dom::NodeId, realm: i32) -> Parse {
        Parse {
            tokenizer: None,
            input: BufferQueue::default(),
            set_aside: Vec::new(),
            written: false,
            standins: StandIns::default(),
            ended: false,
            doc,
            realm,
            script_created: false,
            closed: false,
            streaming: false,
            handles: Vec::new(),
            held: Vec::new(),
            redirections: Redirections::default(),
            patches: Vec::new(),
            unkept: Unkept::default(),
            streamed: None,
            pending: None,
            sheet_owners: Vec::new(),
            before_body: false,
            body: None,
            stopped_at: None,
            pending_script: None,
            waited: false,
            resuming: false,
        }
    }
    // HTML "abort a parser": its input thrown away, nothing more of it built — ended, as one whose input ran out is.
    // (…its pending parsing-blocking script kept for the bindings to let go of, its fetch with it: `PENDING_DROP`)
    fn abort(&mut self) {
        self.ended = true;
        self.pending = None;
    }
    // Tokenize until the input runs out (-1), a script has to run first (its handle) or a `<template for>` has to be built
    // (`TEMPLATE_FOR_MADE`). The input running out with none set aside is the end of the document.
    fn run(&mut self) -> i32 {
        if self.ended {
            return -1;
        }
        let Some(tokenizer) = &self.tokenizer else {
            self.ended = true;
            return -1;
        };
        // (…the input it takes all `document.write`'s while the document's own is set aside, a script-created parse's
        // all of it)
        self.written = self.script_created || !self.set_aside.is_empty();
        if let Some(lines) = &tokenizer.sink.sink().lines {
            lines.in_written.set(self.written);
        }
        loop {
            match tokenizer.feed(&self.input) {
                TokenizerResult::Done => break,
                TokenizerResult::Script(_) if tokenizer.sink.sink().template_for.take().is_some() => return TEMPLATE_FOR_MADE,
                TokenizerResult::Script(handle) => return handle as i32,
                TokenizerResult::EncodingIndicator(_) => continue,
            }
        }
        if self.set_aside.is_empty() && (!self.script_created || self.closed) {
            self.ended = true;
            tokenizer.end();
        }
        -1
    }
}

#[derive(Default)]
struct Parses {
    next: u32,
    live: rustc_hash::FxHashMap<u32, Parse>,
}

// The highest number a parse is given: the bindings are answered a document's active parser packed with a step's flags
// above it (document_lifecycle.rs `MARKUP_PARSER_SHIFT`), so the numbers wrap within it — 0 is none, and a number is
// never given while a parse of it lives — and a number names a document's active parser only where that parse is of
// the document (`Parses::active`), a stale one of a gone parse naming a later one of another's.
pub(crate) const MAX_PARSE_ID: u32 = (1 << 28) - 1;

impl Parses {
    // The next number no live parse has.
    fn next_id(&mut self) -> u32 {
        loop {
            self.next = if self.next >= MAX_PARSE_ID { 1 } else { self.next + 1 };
            if !self.live.contains_key(&self.next) {
                return self.next;
            }
        }
    }
    // Parse `id`, where it is `doc`'s.
    fn active(&self, doc: crate::dom::NodeId, id: u32) -> Option<&Parse> {
        self.live.get(&id).filter(|p| p.doc == doc)
    }
    fn active_mut(&mut self, doc: crate::dom::NodeId, id: u32) -> Option<&mut Parse> {
        self.live.get_mut(&id).filter(|p| p.doc == doc)
    }
}

fn parses<'s>(scope: &'s mut v8::PinScope<'_, '_>) -> &'s mut Parses {
    if scope.get_slot::<Parses>().is_none() {
        scope.set_slot(Parses::default());
    }
    scope.get_slot_mut::<Parses>().expect("Parses slot was just set")
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    register(scope, ns, "htmlParse", html_parse);
    register(scope, ns, "htmlRunBuilt", html_run_built);
    register(scope, ns, "htmlSheetsInserted", html_sheets_inserted);
    register(scope, ns, "htmlHandle", html_handle);
    register(scope, ns, "htmlScriptBegin", html_script_begin);
    register(scope, ns, "htmlScriptEnd", html_script_end);
    register(scope, ns, "htmlWrite", html_write);
    register(scope, ns, "htmlParserState", html_parser_state);
    register(scope, ns, "htmlPendingNext", html_pending_next);
    register(scope, ns, "htmlPendingOver", html_pending_over);
    register(scope, ns, "htmlResume", html_resume);
    register(scope, ns, "htmlDone", html_done);
    register(scope, ns, "docParser", doc_parser);
    register(scope, ns, "htmlLiveParses", html_live_parses);
    register(scope, ns, "htmlClose", html_close);
    register(scope, ns, "htmlParseFragment", html_parse_fragment);
    register(scope, ns, "htmlParseDocument", html_parse_document);
}

// A streamed fragment's parse begun, by `tokenizer`, what it makes of `doc` (`document`) and what goes into its root into `to`:
// its number.
pub(crate) fn start_stream<'s>(scope: &mut v8::PinScope<'s, '_>, cid: i32, (doc, document): (crate::dom::NodeId, Option<v8::Local<'s, v8::Object>>), tokenizer: Tokenizer<TreeConstruction>, to: Location, streamed: Streamed) -> Option<u32> {
    let mut build = Build::new(cid, document, vec![None, None, None]);
    let root = build.fragment_root(scope, &tokenizer)?;
    build.redirections.redirect(root, to);
    let parse = Parse {
        tokenizer: Some(tokenizer),
        script_created: true,
        handles: build.nodes,
        held: build.held,
        redirections: build.redirections,
        streamed: Some(streamed),
        ..Parse::of(doc, cid)
    };
    let all = parses(scope);
    let id = all.next_id();
    all.live.insert(id, parse);
    Some(id)
}
// …and the parse `id` of one aborted (HTML "abort a parser"): what it has yet to build thrown away, all it has left to do is
// pop the elements that are open. Its pending parsing-blocking script, 0 for none.
pub(crate) fn abort_stream(scope: &mut v8::PinScope<'_, '_>, id: u32) -> u32 {
    let Some(p) = parses(scope).live.get_mut(&id) else { return 0 };
    let Some(tokenizer) = &p.tokenizer else { return 0 };
    p.ended = true;
    let sink = tokenizer.sink.sink();
    sink.ops.borrow_mut().clear();
    tokenizer.sink.end();
    // (…but one it never built)
    let popped = |step: &[Operand]| match step {
        [_, Operand::Int(handle)] if p.handles.get(*handle as usize).is_some_and(Option::is_some) => Some([Operand::Int(OP_POP), Operand::Int(*handle)]),
        _ => None,
    };
    let pops: Vec<Operand> = sink.ops.take().chunks(2).filter_map(popped).flatten().collect();
    p.pending = Some((pops.into_iter(), -1));
    p.pending_script.take().unwrap_or(0)
}
// The fragment parser's tokenizer for the context element `context` (none, or a node that is none: a body), of a context
// document `doc`: HTML "initialize an HTML fragment parser", the handle of its root 0 and, where it has one, its form element
// pointer's 2.
pub(crate) fn fragment_tokenizer(arena: &crate::dom::RealmArena, context: Option<crate::dom::NodeId>, doc: Option<crate::dom::NodeId>, declarative: bool) -> Tokenizer<TreeConstruction> {
    // (…in its context element's context, where it is one — "in body" where it is none — the form element pointer its
    // nearest `form`, the mode its node document's)
    let element = context.and_then(|c| arena.get(c).map(|n| (c, n))).filter(|(_, n)| n.kind == crate::dom::NodeKind::Element);
    let name = element.map_or_else(
        || QualName::new(None, html5ever::ns!(html), html5ever::local_name!("body")),
        |(_, n)| QualName::new(None, Namespace::from(&*n.ns), LocalName::from(&*n.local_name)),
    );
    let encoding = element.filter(|(_, n)| n.ns == web_atoms::ns!(mathml) && &*n.local_name == "annotation-xml").and_then(|(_, n)| n.plain_attr("encoding"));
    let annotated = encoding.is_some_and(|e| e.eq_ignore_ascii_case("text/html") || e.eq_ignore_ascii_case("application/xhtml+xml"));
    let form = element.and_then(|(c, _)| arena.element_ancestor(c, &web_atoms::ns!(html), "form", true)).map(|_| 2);
    let mode = doc.map_or(0, |d| arena.document_states.mode(d));
    // (…its scripting flag the context's node document's: off for one with no browsing context — a DOMParser's, a
    // `createHTMLDocument` one's — or one sandboxed against scripts, a `<noscript>`'s content then markup: HTML "parse
    // HTML from a string", "scripting is disabled")
    let scripting = doc.is_some_and(|d| arena.scripting_enabled(d));
    let opts = TreeBuilderOpts { scripting_enabled: scripting, quirks_mode: quirks_mode(i32::try_from(mode).ok()), ..Default::default() };
    let builder = TreeBuilder::new_for_fragment(Sink::new(Some(name), annotated, declarative, false), 1, form, opts);
    let initial_state = Some(builder.tokenizer_state_for_context_elem(scripting));
    Tokenizer::new(TreeConstruction(builder), TokenizerOpts { initial_state, discard_bom: false, ..Default::default() })
}

// Run a parser op, catching a panic (a bug in the parser, or one a page's input found) where it would otherwise unwind
// into V8's callback frame and abort the process: the parse it was running is ended — what it built so far stands,
// the rest of its input is lost (`Parse::abort`) — the bug goes to stderr, and the op answers `panicked` (steps that
// end the parse, so the page side winds it down as it would one whose input ran out, `htmlDone` and all).
pub(crate) fn parser_op(
    scope: &mut v8::PinScope<'_, '_>,
    id: Option<u32>,
    rv: &mut v8::ReturnValue<'_, v8::Value>,
    panicked: &[i32],
    op: impl FnOnce(&mut v8::PinScope<'_, '_>, &mut v8::ReturnValue<'_, v8::Value>),
) {
    if guarded(scope, id, |scope| op(scope, rv)).is_some() {
        return;
    }
    let items: Vec<v8::Local<v8::Value>> = panicked.iter().map(|&n| v8::Integer::new(scope, n).into()).collect();
    let answer = v8::Array::new_with_elements(scope, &items);
    rv.set(answer.into());
}
// …the catching of it, for an op of the engine's own that runs the parser: what `op` answered, none where it panicked.
fn guarded<R>(scope: &mut v8::PinScope<'_, '_>, id: Option<u32>, op: impl FnOnce(&mut v8::PinScope<'_, '_>) -> R) -> Option<R> {
    let panic = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| op(scope))) {
        Ok(answer) => return Some(answer),
        Err(panic) => panic,
    };
    let what = panic.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| panic.downcast_ref::<String>().cloned());
    eprintln!("csim: the HTML parser panicked: {}", what.unwrap_or_default());
    if let Some(p) = id.and_then(|id| parses(scope).live.get_mut(&id)) {
        p.abort();
    }
    None
}

// __dom.htmlParse(html, wellFormed, docNid, text) -> [id]: a live document's parse, its active parser from now on,
// whose batches `htmlRunBuilt` builds — an iframe srcdoc document's, at a URL that matches about:srcdoc, one no missing
// or legacy doctype puts in quirks mode; with `text`, a text document's (`ParseStart::plaintext`).
fn html_parse(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    // (…a parse that panicked starting is parse 0, which there is none of)
    parser_op(scope, None, &mut rv, &[0], |scope, rv| {
        let Some(doc) = crate::dom::nid_arg(scope, &args, 2) else { return };
        let mut standins = StandIns::default();
        let well_formed = args.get(1).boolean_value(scope);
        let html = parser_text(scope, args.get(0), well_formed, &mut standins);
        let cid = crate::dom::realm_id(scope);
        let start = ParseStart {
            scripting: true,
            iframe_srcdoc: crate::url_ops::url_matches_about_srcdoc(&crate::dom::realm(scope, cid).document_url(doc, false)),
            script_created: false,
            streaming: true,
            plaintext: args.get(3).boolean_value(scope),
        };
        let id = begin_parse(scope, cid, doc, html, standins, start);
        rv.set(v8::Array::new_with_elements(scope, &[v8::Integer::new_from_unsigned(scope, id).into()]).into());
    });
}
// How a parse begins: with its scripting flag, as an iframe srcdoc document's, as a script-created parser's, under the
// bindings' stream hooks, and as a text document's: HTML "load a text document" steps 2-4 — the parser cannot change
// the document's mode, no-quirks (html5ever's `iframe_srcdoc` is that flag), and the tokenizer acts as if it had
// emitted a `pre` start tag and a U+000A LF, then goes on in the PLAINTEXT state: the text is the `<pre>`'s, every
// character of it — a `<` or `&` no markup, a U+0000 a U+FFFD, a leading newline kept (the LF after `<pre>` is the one
// the tree builder drops).
struct ParseStart {
    scripting: bool,
    iframe_srcdoc: bool,
    script_created: bool,
    streaming: bool,
    plaintext: bool,
}
// A parse of `doc`, of `html`, begun: the document's active parser — its number.
fn begin_parse(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: crate::dom::NodeId, html: String, standins: StandIns, start: ParseStart) -> u32 {
    // (…its scripting flag off, too, in a document sandboxed against scripts: HTML "scripting is disabled", which a
    // `<noscript>`'s content is then parsed as markup for)
    let scripting = start.scripting && !crate::dom::realm(scope, cid).scripts_sandboxed(cid);
    let opts = TreeBuilderOpts { scripting_enabled: scripting, iframe_srcdoc: start.iframe_srcdoc || start.plaintext, ..Default::default() };
    let declarative = crate::dom::dom(scope).arena.document_states.flag(doc, ALLOWS_DECLARATIVE);
    // (…the text is decoded already, its byte order mark gone with the decoding: a U+FEFF left is text)
    let tokenizer = Tokenizer::new(TreeConstruction(TreeBuilder::new(Sink::new(None, false, declarative, true), opts)), TokenizerOpts { discard_bom: false, ..Default::default() });
    if start.plaintext {
        let preamble = BufferQueue::default();
        preamble.push_back(StrTendril::from("<pre>\n"));
        let _ = tokenizer.feed(&preamble);
        tokenizer.set_plaintext_state();
    }
    let input = BufferQueue::default();
    input.push_back(StrTendril::from(html));
    register_parse(scope, doc, Parse {
        tokenizer: Some(tokenizer),
        input,
        standins,
        script_created: start.script_created,
        streaming: start.streaming,
        ..Parse::of(doc, cid)
    })
}
// An XML document's parse: its steps made already (xml_parse.rs), which the build stops in at each script's end tag.
pub(crate) fn begin_xml_parse(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: crate::dom::NodeId, steps: Vec<Operand>) -> u32 {
    register_parse(scope, doc, Parse { streaming: true, pending: Some((steps.into_iter(), -1)), ..Parse::of(doc, cid) })
}
// …begun: the document's active parser from now on, its number.
fn register_parse(scope: &mut v8::PinScope<'_, '_>, doc: crate::dom::NodeId, parse: Parse) -> u32 {
    // (…a script-created parser the document had goes: nothing reaches it once it is no longer the document's — one a
    // page left open, which its next load replaces)
    let old = crate::dom::dom(scope).arena.document_states.parser(doc);
    let all = parses(scope);
    if all.active(doc, old).is_some_and(|p| p.script_created) {
        all.live.remove(&old);
    }
    let id = all.next_id();
    all.live.insert(id, parse);
    crate::dom::dom(scope).arena.document_states.set_parser(doc, id);
    id
}
// HTML document open steps 16-17: a script-created parser of `doc`'s, its active parser, from no input, its insertion
// point at the end of its input stream, which `document.write` feeds and only `document.close` ends. The parser it had
// is done with: an earlier script-created one dropped (`begin_parse`); a page load's — which `open()` from no script of
// its own leaves on the stack (a custom element's callback, a frame's load as the parse built the frame) — aborted, as
// "stop loading" aborts it, its run building nothing more into the document written. With `streaming` (a document with
// a browsing context, the realm's own) its scripts run at their end tags, as a page load's do; without, none does. An
// iframe srcdoc document's, which no doctype written puts in quirks mode (Chrome; Firefox departs from it). Its number
// — 0 where the parser panicked making it (`guarded`), and none was made.
pub(crate) fn begin_script_created(scope: &mut v8::PinScope<'_, '_>, cid: i32, doc: crate::dom::NodeId, streaming: bool, iframe_srcdoc: bool) -> u32 {
    let old = crate::dom::dom(scope).arena.document_states.parser(doc);
    if let Some(p) = parses(scope).active_mut(doc, old).filter(|p| !p.script_created) {
        p.abort();
    }
    let start = ParseStart { scripting: streaming, iframe_srcdoc, script_created: true, streaming, plaintext: false };
    guarded(scope, None, |scope| begin_parse(scope, cid, doc, String::new(), StandIns::default(), start)).unwrap_or(0)
}
// The parses of realm `realm` gone with it (its context reset for the next page, or dropped): a script-created one never
// closed holds its nodes (`held`) for as long as it is kept. With `destroyed` (its document destroyed: HTML "destroy a
// document" → "abort a document"), each document whose active parser went has that parser aborted — a later
// `write` returns, and `open()` with it, where they would open the document anew; a realm reset keeps its Document for
// the next page, which `begin` numbers anew.
pub(crate) fn drop_realm(scope: &mut v8::PinScope<'_, '_>, realm: i32, destroyed: bool) {
    let Some(all) = scope.get_slot_mut::<Parses>() else { return };
    let mut docs = Vec::new();
    all.live.retain(|&id, p| {
        let gone = p.realm == realm;
        if gone {
            docs.push((p.doc, id));
        }
        !gone
    });
    if !destroyed {
        return;
    }
    let states = &mut crate::dom::dom(scope).arena.document_states;
    for (doc, id) in docs {
        if states.parser(doc) == id {
            states.lifecycle_mut(doc).abort_active_parser();
        }
    }
}
// __dom.htmlLiveParses() -> how many parses the isolate keeps — a diagnostic: none is left of a realm that went.
fn html_live_parses(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let count = parses(scope).live.len();
    rv.set_uint32(u32::try_from(count).unwrap_or(u32::MAX));
}
// What a document's active parser lets markup do (HTML §8.4.3 "insertion point"): whether a script it runs has an
// insertion point — its script nesting level above zero — whether it is a script-created parser whose input's end is
// one — until its parse is over ("stop parsing" makes it undefined) — and whether it runs under the stream hooks: none
// of a parse that is gone (`live`).
#[derive(Clone, Copy, Default)]
pub(crate) struct ActiveParser {
    pub(crate) live: bool,
    pub(crate) script_running: bool,
    pub(crate) script_created: bool,
    pub(crate) streaming: bool,
    pub(crate) written: bool,
}
pub(crate) fn active_parser(scope: &mut v8::PinScope<'_, '_>, doc: crate::dom::NodeId, id: u32) -> ActiveParser {
    parses(scope).active(doc, id).map_or_else(ActiveParser::default, |p| ActiveParser {
        live: true,
        script_running: !p.set_aside.is_empty(),
        script_created: p.script_created && !p.ended,
        streaming: p.script_created && p.streaming,
        written: p.written,
    })
}

// Whether `doc`'s active parser is paused for a pending parsing-blocking script.
pub(crate) fn paused(scope: &mut v8::PinScope<'_, '_>, doc: crate::dom::NodeId) -> bool {
    let id = crate::dom::dom(scope).arena.document_states.parser(doc);
    parses(scope).active(doc, id).is_some_and(|p| p.pending_script.is_some())
}

fn parse_id(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>) -> u32 {
    args.get(0).uint32_value(scope).unwrap_or(0)
}

// What the bindings say of a live document's next batch (`htmlRunBuilt`'s `flags`): whether custom elements are defined,
// whose constructors the parser runs, whether the page observes mutations, and whether the document has a browsing
// context (a script-created parser's in `createHTMLDocument`'s has none: its selects' options set up as they close).
const CE_DEFINED: u32 = 1 << 1;
const OBSERVED: u32 = 1 << 2;
const IN_BROWSING_CONTEXT: u32 = 1 << 3;
// What `htmlRunBuilt` answers for a build that PAUSED (`Pause`), the rest of its batch built once the bindings have
// acted and ask for it: a custom element it constructed went in — they connect what it inserted — a customizable
// select's node went in or was popped — they run its selectedness and show it in its `<selectedcontent>` — or an
// element that connects now went in (`connects_now`) — they connect what it inserted, a frame's load fired at once where
// it navigates to about:blank — or
// an XML document turned out not well-formed — they take out what was made of it.
const CUSTOM_ELEMENT_INSERTED: i32 = -2;
const SELECT_NODE_INSERTED: i32 = -3;
const SELECT_NODE_POPPED: i32 = -4;
const CONNECT_INSERTED: i32 = -5;
const MALFORMED: i32 = -6;
// …and for one that stopped past the start tag of a `<template for>`, from which the parse goes on at once.
const TEMPLATE_FOR_MADE: i32 = -7;
// …and a build that paused at a script a `<template for>` gave a text, which they prepare.
const SCRIPT_PATCHED: i32 = -8;
// (…or, of a streamed fragment, what was to go before a child of its target found it there no more — they error its stream)
const DISPLACED: i32 = -9;
// (…or the adoption agency moved custom elements, which hear of it, or something into the document, which connects)
const SUBTREE_MOVED: i32 = -10;

// Whether a token's attributes hold `customelementregistry` (no namespace): the element's registry the null one, and no
// constructor run for it.
fn names_null_registry(attrs: &[TokenAttribute]) -> bool {
    attrs.iter().any(|(name, _, ns)| ns.is_none() && name == "customelementregistry")
}
// …and the value of its `is` attribute, where it has one: HTML "create an element for the token" step 3's is value.
fn is_attribute(attrs: &[TokenAttribute]) -> Option<&str> {
    attrs.iter().find(|(name, _, ns)| ns.is_none() && name == "is").map(|(_, v, _)| v.as_str())
}

// An attribute of a parser's token: its qualified name, its value, and — where it has one — its namespace and local name.
pub(crate) type TokenAttribute = (String, String, Option<(String, String)>);

// The element a parser's token asks for.
struct ElementToken {
    ns: web_atoms::Namespace,
    prefix: Option<Box<str>>,
    local: String,
    attrs: Vec<TokenAttribute>,
}

// The text of a step whose operands before it, its code first, were `of` — and of the steps after it that put more text there:
// one insertion, as the tree builder's pending text is (HTML "flush pending text").
fn text_run(ops: &mut std::vec::IntoIter<Operand>, of: &[i32]) -> Option<String> {
    let Some(Operand::Str(mut text)) = ops.next() else { return None };
    while let Some((Operand::Str(next), head)) = ops.as_slice().get(..=of.len()).and_then(|step| step.split_last()) {
        if !head.iter().zip(of).all(|(o, n)| matches!(o, Operand::Int(i) if i == n)) {
            break;
        }
        text.push_str(next);
        ops.nth(of.len());
    }
    Some(text)
}

// Where the step of `ops` at `i` ends: the index of the next one's code.
pub(crate) fn op_end(ops: &[Operand], i: usize) -> Option<usize> {
    let int = |k: usize| match ops.get(k) {
        Some(Operand::Int(v)) => Some(*v),
        _ => None,
    };
    let count = |k: usize| int(k).map(|n| n.max(0) as usize);
    Some(match int(i)? {
        OP_ELEMENT => i + 6 + 4 * count(i + 4)?,
        OP_MALFORMED | OP_TEMPLATE_FOR_DUE => i + 1,
        OP_XML_ELEMENT => i + 7 + 4 * count(i + 5)?,
        OP_ADD_ATTRS => i + 3 + 4 * count(i + 2)?,
        OP_SHADOW_ROOT | OP_FORM => i + 5,
        OP_DOCTYPE | OP_PI | OP_APPEND_BASED | OP_APPEND_BASED_TEXT | OP_HANDLER_LINE => i + 4,
        OP_QUIRKS | OP_REMOVE | OP_POP | OP_SELECTED_CONTENT | OP_SCRIPT_STARTED | OP_SCRIPT_END | OP_DUPLICATE_ATTRIBUTES => i + 2,
        _ => i + 3,
    })
}
// The node the step of `ops` that inserts `handle` first puts it under — the parser's insertion parent for it, which it
// knows only once it has made it — as a handle; for a foster-parented one, the table and the element before it on the
// stack of open elements (`based`).
fn insertion_parent(ops: &[Operand], handle: i32) -> Option<(i32, Option<i32>)> {
    let int = |k: usize| match ops.get(k) {
        Some(Operand::Int(v)) => Some(*v),
        _ => None,
    };
    let mut i = 0;
    while i < ops.len() {
        match int(i)? {
            OP_APPEND if int(i + 2) == Some(handle) => return Some((int(i + 1)?, None)),
            OP_INSERT_BEFORE if int(i + 2) == Some(handle) => return Some((int(i + 1)?, Some(-1))),
            OP_APPEND_BASED if int(i + 3) == Some(handle) => return Some((int(i + 1)?, int(i + 2))),
            // (…a declarative shadow root's template, which stands beside it under the host)
            OP_SHADOW_ROOT if int(i + 2) == Some(handle) => return Some((int(i + 1)?, None)),
            _ => {}
        }
        i = op_end(ops, i)?;
    }
    None
}

// Where the adoption agency's step that begins at `ops` — the last node `handle` taken out of its parent — leads: the place
// (`insertion_parent`'s) of the whole of what it moves, past the clones of the formatting elements between, each made by then
// and given the last node to hold before it is moved itself.
fn adopted_into(mut ops: &[Operand], mut handle: i32) -> Option<(i32, Option<i32>)> {
    loop {
        let (parent, based) = insertion_parent(ops, handle)?;
        let mut i = 0;
        // (…its insertion, and the making of the next clone, skipped)
        while matches!(ops.get(i), Some(Operand::Int(OP_APPEND | OP_APPEND_BASED | OP_ELEMENT | OP_HANDLER_LINE | OP_TEXT_LINE))) {
            i = op_end(ops, i)?;
        }
        match ops.get(i..i + 2) {
            Some([Operand::Int(OP_REMOVE), Operand::Int(removed)]) if *removed == parent && based.is_none() => {
                (ops, handle) = (&ops[i + 2..], parent);
            }
            _ => return Some((parent, based)),
        }
    }
}

// __dom.htmlRunBuilt(id, flags, document, html, head, body) -> [status, sheets, connect, images, reused, count, nodes…,
// element, names, flags, …]: the parse run on to where it stops — a script to run first (its handle), or the input run
// out (-1) — and the batch built as the page's own insertions are (`Build`'s live mode), its nodes in `document`, the
// first `<html>`, `<head>` and `<body>` it parses the document's own (`html`, `head`, `body`): whether a style sheet's
// element came in (`sheets`), and the elements the bindings act on — `connect` with a connection step, `images` that
// may fetch one, `reused` skeleton elements, and the node a build that paused at a select's node paused at (the last of
// `nodes`), or those a move brought into the document — then the elements the bindings have steps for (`Build::answer`).
// [-1] alone for a parse a panic wound down.
fn html_run_built(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    parser_op(scope, Some(id), &mut rv, &[-1], |scope, rv| {
        let flags = args.get(1).uint32_value(scope).unwrap_or(0);
        // (…or the steps a build that paused left of its batch, which stopped where it stopped — built on as they are)
        let resumed = parses(scope).live.get_mut(&id).and_then(|p| p.pending.take());
        let status = match &resumed {
            Some((_, status)) => *status,
            None => parses(scope).live.get_mut(&id).map_or(-1, Parse::run),
        };
        let doc = v8::Local::<v8::Object>::try_from(args.get(2)).ok().map(|d| v8::Local::new(scope, d));
        let Some(document) = doc.and_then(|d| crate::node_handle::nid_of(scope, d.into())) else { return };
        let skeleton: [Option<crate::dom::NodeId>; 3] = [3, 4, 5].map(|k| crate::node_handle::nid_of(scope, args.get(k)));
        let Some(cid) = crate::dom::dom(scope).arena.get(document).map(|n| n.realm) else { return };
        let Some(p) = parses(scope).live.get_mut(&id) else { return };
        let ops = match resumed {
            Some((rest, _)) => rest,
            None => p.tokenizer.as_ref().map(|t| t.sink.sink().taken()).unwrap_or_default().into_iter(),
        };
        let mut handles = std::mem::take(&mut p.handles);
        if handles.is_empty() {
            handles = vec![Some(document), None, None];
        }
        let (standins, redirections, patches) = (p.standins, std::mem::take(&mut p.redirections), std::mem::take(&mut p.patches));
        let unkept = std::mem::take(&mut p.unkept);
        let streamed = p.streamed.as_ref().map(|s| (s.sanitizer.clone(), s.run_scripts));
        let live = Live {
            observed: flags & OBSERVED != 0,
            ce_defined: flags & CE_DEFINED != 0,
            browsing_context: flags & IN_BROWSING_CONTEXT != 0,
            streamed: p.streamed.as_ref().map(|s| s.before),
            skeleton,
            ..Live::default()
        };
        let mut build = Build::new(cid, doc, handles);
        build.standins = standins;
        build.redirections = redirections;
        build.patches = patches;
        build.unkept = unkept;
        build.live = Some(live);
        // (…a streamed fragment's scripts, where they are not to run, already started in a template too)
        let (sanitizer, run_scripts) = streamed.unwrap_or((None, true));
        build.contents_script = if run_scripts { 0 } else { crate::script::SCRIPT_ALREADY_STARTED };
        let built = build.take(scope, ops, rules_of(&sanitizer).as_ref());
        let live = build.live.take().unwrap_or_default();
        let (paused, failed) = (build.paused.take(), built.is_none());
        if let Some(p) = parses(scope).live.get_mut(&id) {
            p.handles = std::mem::take(&mut build.nodes);
            p.redirections = std::mem::take(&mut build.redirections);
            p.patches = std::mem::take(&mut build.patches);
            if let (Some(place), Some(tokenizer)) = (build.patching.take(), &p.tokenizer) {
                tokenizer.sink.patching(&place);
            }
            p.held.append(&mut build.held);
            if let (Some(_), Some(rest)) = (&paused, built) {
                p.pending = Some((rest, status));
            }
        }
        if failed {
            build.built_tree(scope);
            return;
        }
        let (status, stepped) = match paused {
            Some(Pause::CustomElement) => (CUSTOM_ELEMENT_INSERTED, None),
            Some(Pause::Connect) => (CONNECT_INSERTED, None),
            Some(Pause::Select(node, false)) => (SELECT_NODE_INSERTED, Some(node)),
            Some(Pause::Select(node, true)) => (SELECT_NODE_POPPED, Some(node)),
            Some(Pause::Script(handle)) => (handle, None),
            Some(Pause::Patched(script)) => (SCRIPT_PATCHED, Some(script)),
            Some(Pause::Malformed) => (MALFORMED, None),
            Some(Pause::Displaced) => (DISPLACED, None),
            Some(Pause::Moved) => (SUBTREE_MOVED, None),
            None => (status, None),
        };
        let arena = crate::dom::realm(scope, cid);
        // (…a streamed fragment's style sheets its document's or its shadow tree's at once, as a script's insertion makes them)
        for &style in &live.styles {
            if let Some(n) = arena.get_mut_quietly(style) {
                n.element_flags |= crate::element_flags::STYLE_BEING_PARSED;
            }
            arena.style_block_changed(style);
        }
        if live.streamed.is_some() {
            for &el in &live.inserted {
                if arena.is_connected(el) && arena.get(el).is_some_and(crate::sheet_owners::is_sheet_owner) {
                    arena.stale_cascade_of(el);
                }
            }
        }
        arena.note_parsed_request_policies(&live.inserted);
        let named = |e: &crate::dom::NodeId, names: &[&str]| arena.get(*e).is_some_and(|n| names.iter().any(|t| *t == &*n.local_name));
        let connect: Vec<crate::dom::NodeId> = live.inserted.iter().copied().filter(|&e| arena.get(e).is_some_and(crate::connection_steps::has_connection_step) && (live.streamed.is_none() || arena.is_connected(e) || upgrades(arena, e))).collect();
        let images: Vec<crate::dom::NodeId> = live.inserted.iter().copied().filter(|&e| arena.get(e).is_some_and(crate::image_requests::is_image_element)).collect();
        let sheets = live.inserted.iter().any(|e| named(e, &["style", "link"]));
        let sheet_owners = connect.iter().copied().filter(|&e| arena.get(e).is_some_and(crate::sheet_owners::is_sheet_owner)).collect();
        let body = live.inserted.iter().chain(&live.reused).copied().find(|e| arena.get(*e).is_some_and(|n| (n.is_html_named("body") || n.is_html_named("frameset")) && n.parent == arena.first_element_child(document)));
        if let Some(p) = parses(scope).live.get_mut(&id) {
            p.sheet_owners = sheet_owners;
            p.before_body = p.body.is_none();
            p.body = p.body.or(body);
            p.stopped_at = usize::try_from(status).ok().and_then(|handle| p.handles.get(handle).copied().flatten());
        }
        let counts = [status, i32::from(sheets), connect.len() as i32, images.len() as i32, live.reused.len() as i32];
        let tops: Vec<crate::dom::NodeId> = connect.into_iter().chain(images).chain(live.reused).chain(stepped).chain(live.connected).collect();
        let answer = build.answer(scope, &tops);
        if let Some(p) = parses(scope).live.get_mut(&id) {
            p.unkept = std::mem::take(&mut build.unkept);
        }
        let Some(answer) = answer else { return };
        let mut out: Vec<v8::Local<'_, v8::Value>> = counts.iter().map(|&n| v8::Integer::new(scope, n).into()).collect();
        out.extend(answer);
        rv.set(v8::Array::new_with_elements(scope, &out).into());
    });
}

// Whether the parser put `el`, of its last batch, in ahead of its body: `before_body` and `body` the parse's.
fn ahead_of_body(arena: &crate::dom::RealmArena, (before_body, body): (bool, Option<crate::dom::NodeId>), el: crate::dom::NodeId) -> bool {
    before_body && body.is_none_or(|body| !arena.shadow_including_inclusive_ancestor(body, el))
}

// __dom.htmlSheetsInserted(id, host): the `<link>`s and `<style>`s the parse's last batch inserted begin what the parser
// begins for them as each comes in, before their connection steps: one whose style sheet blocks scripts blocks them from
// now (script_lists.rs `sheet_begins`), and a preload's fetch is planned, under the policy the parse noted as it inserted
// it — its consumers may come before its connection steps (link_loads.rs `preload_inserted`). The cascade is the parser's
// to make fresh for them (sheet_feed.rs `parsedSheets`).
fn html_sheets_inserted(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    let Ok(host) = v8::Local::<v8::Function>::try_from(args.get(1)) else { return };
    let cid = crate::dom::realm_id(scope);
    let (owners, parsed_body) = parses(scope).live.get_mut(&id).map_or((Vec::new(), (false, None)), |p| (std::mem::take(&mut p.sheet_owners), (p.before_body, p.body)));
    if let Some(state) = crate::dom::realm(scope, cid).realm_state_mut(cid) {
        state.script_lists.sheets_parsed = true;
    }
    for el in owners {
        let Ok(blocks) = crate::sheet_feed::blocks_scripts(scope, cid, host, el) else { return };
        let arena = crate::dom::realm(scope, cid);
        let ahead_of_body = ahead_of_body(arena, parsed_body, el);
        if blocks {
            crate::script_lists::sheet_begins(arena, cid, el);
        }
        if ahead_of_body {
            arena.sheet_owner_parsed(cid, el, blocks);
        }
        crate::render_blocking::process_expect(scope, cid, el, ahead_of_body);
        if crate::link_loads::preload_inserted(scope, cid, host, el).is_err() {
            return;
        }
    }
}

// __dom.htmlHandle(id, handle) -> the node a parse's handle names (the engine's build made, or the bindings), or null.
fn html_handle(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    let handle = args.get(1).uint32_value(scope).unwrap_or(u32::MAX) as usize;
    let node = parses(scope).live.get(&id).and_then(|p| p.handles.get(handle).copied().flatten());
    rv.set(crate::dom::node_value(scope, node));
}
// __dom.htmlScriptBegin(id, prepared): a script is prepared, or — `prepared`, its number — runs, with an insertion point:
// just past its `</script>`, or before the next input character for the pending parsing-blocking one, which is pending no
// more. The input after it is set aside until `htmlScriptEnd`.
fn html_script_begin(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    let prepared = args.get(1).uint32_value(scope).unwrap_or(0);
    parser_op(scope, Some(id), &mut rv, &[], |scope, _| {
        if let Some((realm, stopped_at)) = parses(scope).live.get(&id).map(|p| (p.realm, p.stopped_at)) {
            crate::dom::realm(scope, realm).settle_expects(realm, stopped_at);
        }
        if let Some(p) = parses(scope).live.get_mut(&id) {
            p.pending_over(prepared);
            let mut rest = Vec::new();
            // (…none of a streamed fragment's, no insertion point of whose its script writes at: what it writes to the stream goes
            // to its input's end)
            while let Some(chunk) = (p.streamed.is_none()).then(|| p.input.pop_front()).flatten() {
                rest.push(chunk);
            }
            p.set_aside.push(rest);
        }
    });
}

// __dom.htmlScriptEnd(id, prepared) -> whether the script prepared runs where it stands: …and has run, or — `prepared`,
// the number of what its preparation came to (0: nothing to run) — has been prepared: what it wrote and the parse did not
// take stays where it is, and the input set aside goes back after it. One prepared that is ready runs at once, whatever
// the nesting level: an inline script no style sheet blocks, or any inline one prepared at a script nesting level above
// one — a script a parser-run script's `write` wrote (HTML "prepare the script element": the pending parsing-blocking
// script is a sheet-blocked inline one only where "the script nesting level is not greater than one"; "Otherwise,
// immediately execute the script element el, even if other scripts are already executing" — Firefox, `i w:#text next`,
// csim-bench pp15 `p16_at_script_sheet`; Chrome holds it). One that is not ready is the parse's pending
// parsing-blocking script from here (`pending_next`).
fn html_script_end(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    let prepared = args.get(1).uint32_value(scope).unwrap_or(0);
    rv.set_bool(false);
    parser_op(scope, Some(id), &mut rv, &[], |scope, rv| {
        let Some(p) = parses(scope).live.get_mut(&id) else { return };
        for chunk in p.set_aside.pop().unwrap_or_default() {
            p.input.push_back(chunk);
        }
        if prepared == 0 {
            return;
        }
        let (realm, nested, doc, script, parsed_body) = (p.realm, !p.set_aside.is_empty(), p.doc, p.stopped_at, (p.before_body && !p.script_created, p.body));
        let arena = crate::dom::realm(scope, realm);
        let ready = crate::script_lists::prepared_ready(arena, realm, prepared, nested);
        if !ready {
            // (…which blocks rendering whatever its `blocking` says: HTML "implicitly potentially render-blocking" — one
            // ahead of the body too where a script, a mutation observer's callback at its end tag, has made one since, but in a
            // document a script opened)
            if let Some(el) = script.filter(|&el| arena.allows_render_blocking(doc) || ahead_of_body(arena, parsed_body, el)) {
                arena.block_rendering_by_parser(realm, el, prepared);
            }
            if let Some(p) = parses(scope).live.get_mut(&id) {
                p.pending_script = Some(prepared);
            }
        }
        rv.set_bool(ready);
    });
}

// __dom.htmlWrite(id, html, wellFormed) -> whether it went in: `document.write(html)` from a script with an insertion
// point puts its text there — at the end of the input the parse has not taken, before what is set aside.
// (`htmlRunBuilt` parses it, but for a pending parsing-blocking script.) Nothing goes into a parse that has ended.
fn html_write(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    parser_op(scope, Some(id), &mut rv, &[], |scope, rv| {
        let well_formed = args.get(2).boolean_value(scope);
        let Some(mut standins) = parses(scope).live.get_mut(&id).filter(|p| !p.ended).map(|p| std::mem::take(&mut p.standins)) else {
            return rv.set_bool(false);
        };
        let html = parser_text(scope, args.get(1), well_formed, &mut standins);
        if let Some(p) = parses(scope).live.get_mut(&id) {
            p.standins = standins;
            // (…its lines none of the document's)
            if let Some(lines) = p.tokenizer.as_ref().and_then(|t| t.sink.sink().lines.as_ref()) {
                lines.write(&html);
            }
            p.input.push_back(StrTendril::from(html));
        }
        rv.set_bool(true);
    });
}

// What `htmlParserState` answers of a parse: a script runs with an insertion point — the script nesting level is above
// zero — a pending parsing-blocking script waits (the parser pause flag), and its input has run out at its end.
const PARSER_NESTED: u32 = 1;
const PARSER_BLOCKED: u32 = 2;
const PARSER_ENDED: u32 = 4;
// __dom.htmlParserState(id) -> `PARSER_*` of the parse (none for one that is gone).
fn html_parser_state(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    let state = parses(scope).live.get(&id).map_or(0, |p| {
        let flag = |on: bool, bit: u32| if on { bit } else { 0 };
        flag(!p.set_aside.is_empty(), PARSER_NESTED) | flag(p.pending_script.is_some(), PARSER_BLOCKED) | flag(p.ended, PARSER_ENDED)
    });
    rv.set_uint32(state);
}
// What becomes of a parse's pending parsing-blocking script next (`htmlPendingNext`): none is pending; it runs now — the
// parser's wait on it over, or the event loop's to spin; its parser was aborted — taken, to let go of; it waits on — for
// the scripts it is nested in to return, for the wait under way, or for the task queued for it; or the parser stays
// paused and that task is to be queued — as the script is due, or, a task that found it not ready yet, a moment on.
const PENDING_NONE: u32 = 0;
const PENDING_RUN: u32 = 1;
const PENDING_DROP: u32 = 2;
const PENDING_WAITS: u32 = 3;
const PENDING_QUEUE: u32 = 4;
const PENDING_QUEUE_AGAIN: u32 = 5;
impl Parse {
    // The pending parsing-blocking script `prepared` is pending no more: it runs, or was let go of.
    fn pending_over(&mut self, prepared: u32) {
        if prepared != 0 && self.pending_script == Some(prepared) {
            self.pending_script = None;
            self.waited = false;
        }
    }
}
// HTML "An end tag whose tag name is 'script'", from "if the pending parsing-blocking script is not null": with the script
// nesting level above zero the parser stays paused, its caller — the `document.write` that reentered it — returning to
// the script that runs; at zero it spins the event loop until the script is ready, and runs it.
// A SCRIPT-CREATED parser never spins: it stays paused and goes on from a task once the script is `ready` — its fetch
// landed, no style sheet whose load task is queued blocking it (`PENDING_QUEUE`, once a pause; a task that comes early,
// a sheet's `@import`s learnt since, queues the next) — never beneath a script (`on_stack`), whose `write` it is.
// "Spin the event loop" there would hold the running script mid-call while other tasks run, which no script's run to
// completion allows and neither engine does: Chrome and Firefox both return from `write` and run the script from the
// event loop (csim-bench pp15 `p01_basic`, `p10_timer_self`, `p29_listener_write`, `p30_micro_write`; WPT
// document-write/iframe_005.html), as HTML's `document.close()` steps have their run of the tokenizer do — "stopping
// when the tokenizer reaches the explicit EOF character or spins the event loop" — and as the same end tag's streaming
// branch does, a task queued for the pending scripts: "Queuing a task avoids spinning the event loop while script might
// be on the call stack". And a spin in the task itself would run a later `write`'s task inside it, that write's script
// then ahead of this one (Chrome and Firefox `w1 w2:nobody A B w3:ab C`, csim-bench rvpp `r04_import_sheet`).
// A page load's parser spins (bridge.entry.js `waitOnFetch`): beneath a script its wait is over as it begins — the
// document of a window `window.open` made, navigated and parsed inside that call (the suite's every case, 2026-12-08).
fn pending_next(p: &mut Parse, on_stack: bool, ready: bool) -> (u32, u32) {
    let Some(prepared) = p.pending_script else { return (PENDING_NONE, 0) };
    if p.ended {
        p.pending_script = None;
        p.waited = false;
        return (PENDING_DROP, prepared);
    }
    if p.waited || !p.set_aside.is_empty() {
        return (PENDING_WAITS, prepared);
    }
    if p.script_created && (on_stack || !ready) {
        if std::mem::replace(&mut p.resuming, true) {
            return (PENDING_WAITS, prepared);
        }
        return (if on_stack { PENDING_QUEUE } else { PENDING_QUEUE_AGAIN }, prepared);
    }
    p.waited = true;
    p.resuming = false;
    (PENDING_RUN, prepared)
}
// __dom.htmlPendingNext(id, onStack) -> `[what, prepared]`: `pending_next` of the parse, `onStack` whether a script runs
// beneath the caller. A parser paused holds its container's document's load from here (document_lifecycle.rs
// `hold_written_load`).
fn html_pending_next(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    let on_stack = args.get(1).is_true();
    let facts = parses(scope).live.get(&id).and_then(|p| Some((p.realm, p.doc, p.pending_script?)));
    let ready = facts.is_some_and(|(realm, _, prepared)| crate::script_lists::prepared_ready_now(scope, realm, prepared));
    let (what, prepared) = parses(scope).live.get_mut(&id).map_or((PENDING_NONE, 0), |p| pending_next(p, on_stack, ready));
    // (…but for a streamed fragment's, no part of the document's load but for its scripts' fetches)
    let streamed = parses(scope).live.get(&id).is_some_and(|p| p.streamed.is_some());
    if let (PENDING_QUEUE | PENDING_QUEUE_AGAIN, Some((realm, doc, _)), false) = (what, facts, streamed) {
        crate::document_lifecycle::hold_written_load(crate::dom::realm(scope, realm), realm, doc);
    }
    let items = [v8::Integer::new_from_unsigned(scope, what).into(), v8::Integer::new_from_unsigned(scope, prepared).into()];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}
// __dom.htmlPendingOver(id, prepared): the parser's wait on its pending parsing-blocking script `prepared` ended with
// none run (its document aborted, opened again): pending no more.
fn html_pending_over(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    let prepared = args.get(1).uint32_value(scope).unwrap_or(0);
    if let Some(p) = parses(scope).live.get_mut(&id) {
        p.pending_over(prepared);
    }
}
// What the task queued for a paused parse finds (`htmlResume`): the parse its document's no more — opened anew, gone,
// what was prepared the caller's to let go of; the parse another's to go on with (its pending script not this task's);
// or its own.
const RESUME_GONE: u32 = 0;
const RESUME_STALE: u32 = 1;
const RESUME_GO: u32 = 2;
// __dom.htmlResume(id, docNid, prepared) -> `RESUME_*`: what the task queued for the paused parse `id`, its pending
// parsing-blocking script `prepared`, finds.
fn html_resume(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    let prepared = args.get(2).uint32_value(scope).unwrap_or(0);
    rv.set_uint32(RESUME_GONE);
    let Some(doc) = crate::dom::nid_arg(scope, &args, 1) else { return };
    let active = crate::dom::dom(scope).arena.document_states.parser(doc) == id;
    // (…a streamed fragment's its own, whatever document its target has come to be in)
    let Some(p) = parses(scope).live.get_mut(&id).filter(|p| p.streamed.is_some() || active && p.doc == doc) else { return };
    if p.pending_script != Some(prepared) {
        return rv.set_uint32(RESUME_STALE);
    }
    p.resuming = false;
    rv.set_uint32(RESUME_GO);
}

// __dom.htmlClose(id): a script-created parse's input stream has its end (`document.close()`): it ends where the input
// runs out from now on.
fn html_close(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    if let Some(p) = parses(scope).live.get_mut(&id) {
        p.closed = true;
    }
}

// __dom.htmlDone(id): the parse is over (or abandoned); its state goes, and its document's active parser with it, where
// it is that still.
fn html_done(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let id = parse_id(scope, &args);
    let Some(p) = parses(scope).live.remove(&id) else { return };
    let states = &mut crate::dom::dom(scope).arena.document_states;
    if states.parser(p.doc) == id {
        states.set_parser(p.doc, 0);
    }
}

// __dom.docParser(docNid) -> the document's active parser — its number — or 0 for none.
fn doc_parser(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(doc) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_uint32(0) };
    let id = crate::dom::dom(scope).arena.document_states.parser(doc);
    rv.set_uint32(if parses(scope).active(doc, id).is_some() { id } else { 0 });
}

// ── a fragment parse, built by the engine ───────────────────────────────────────────────────────────────────────────
//
// `innerHTML` and the like parse a fragment no script runs in and no page is told of until it is inserted: its steps are
// taken here, into the arena, the nodes made in the engine (their objects made when the page is handed them:
// node_handle.rs `object_of`) — as html-tree-builder.js takes them for a parse that runs scripts. What the bindings'
// own steps are for — an element's event handler, named property, details or autofocus, a namespaced attribute's
// names, a select's options — they run after, for the elements the build names.

// The namespace of an element, as `Sink` gives it (`OP_ELEMENT`), as the arena names it.
fn element_namespace(ns: Operand) -> Option<web_atoms::Namespace> {
    Some(match ns {
        Operand::Int(0) => web_atoms::ns!(),
        Operand::Int(1) => web_atoms::ns!(html),
        Operand::Int(2) => web_atoms::ns!(svg),
        Operand::Int(3) => web_atoms::ns!(mathml),
        Operand::Int(_) => return None,
        Operand::Str(ns) => web_atoms::Namespace::from(ns),
    })
}

// …and an attribute's: the foreign attributes' namespaces too (xlink, xml, xmlns), as `ns_code` numbers them.
pub(crate) fn attribute_namespace(code: i32) -> &'static str {
    match code {
        4 => crate::dom::XLINK_NS,
        5 => "http://www.w3.org/XML/1998/namespace",
        6 => "http://www.w3.org/2000/xmlns/",
        2 => "http://www.w3.org/2000/svg",
        3 => "http://www.w3.org/1998/Math/MathML",
        1 => "http://www.w3.org/1999/xhtml",
        _ => "",
    }
}

// The form-associated elements the parser associates with its form element pointer (HTML "create an element for the
// token" step 12), and an `<img>`, as Chrome and Firefox do — no custom element.
const FORM_ASSOCIATED: [&str; 8] = ["button", "fieldset", "img", "input", "object", "output", "select", "textarea"];

// What the bindings run for an element the build made, after it: its attributes' steps (`names`), and — `BUILT_*` —
// a select's options set up, its insertion steps, — a `<details>` its name group has another open one of before it —
// its closing, which the build made (its `open` added, then removed: both its toggle's states, the bindings' task), an
// image element's "update the image data" (`Build::images`), and what its insertion where a `<template for>` patches asks
// of the element there (content_patching.rs).
const BUILT_SELECT: u32 = 1;
const BUILT_INSERTED: u32 = 1 << 2;
pub(crate) const BUILT_CLOSED: u32 = 1 << 3;
const BUILT_IMAGE: u32 = 1 << 4;
pub(crate) const BUILT_PATCHED: u32 = 1 << 5;

// One build — the HTML parser's, and the XML parser's (xml_parse.rs): the realm it is in and the one whose
// code asked, the node document of what it makes and of what template contents hold (the inert one), the nodes by
// handle — each held until its object is made or a tree holds it — the nodes in template contents, and the elements the
// bindings have steps for.
pub(crate) struct Build<'s> {
    pub(crate) cid: i32,
    maker: i32,
    doc: Option<v8::Local<'s, v8::Object>>,
    // (…its inert template document, once one of its templates asked: `template_document`)
    template_doc: Option<v8::Local<'s, v8::Object>>,
    nodes: Vec<Option<crate::dom::NodeId>>,
    pub(crate) redirections: Redirections,
    // …and what it made that a sanitizer's configuration doesn't keep.
    unkept: Unkept,
    pub(crate) held: Vec<v8::cppgc::Persistent<crate::node_handle::NodeHandle>>,
    in_contents: rustc_hash::FxHashSet<crate::dom::NodeId>,
    // …the template contents it made, roots of trees no later insertion runs steps over
    contents: Vec<crate::dom::NodeId>,
    // …the declarative shadow roots it attached, whose slots no insertion into them assigned (one out of a live document)
    shadows: Vec<crate::dom::NodeId>,
    steps: Vec<(crate::dom::NodeId, Vec<String>, u32)>,
    // The flag a script in template contents takes: none, a fragment's "already started" — the fragment parser marks every
    // script it makes.
    pub(crate) contents_script: u8,
    // A live document's build (`htmlRunBuilt`): what it does as the page's own insertions do, none otherwise.
    pub(crate) live: Option<Live>,
    // The registry association every element it makes takes (ce_reactions.rs codes, and the registry a code names): a
    // fragment parse's context's, where it has one — a scoped registry, the null one or the tracking null.
    pub(crate) registry: Option<(u32, Option<v8::Local<'s, v8::Object>>)>,
    // …and where it paused, for the bindings to act before it goes on (`Pause`).
    paused: Option<Pause>,
    // A script given a text where a `<template for>` patches, which it pauses at once all of the text is in (`goes_on`).
    pub(crate) patched_script: Option<crate::dom::NodeId>,
    // A `<template for>` it made and is yet to insert; those on the stack of open elements that patch; and the place the
    // contents of the last of them go, which the tree builder is told of (content_patching.rs).
    template_for: Option<TemplateFor>,
    pub(crate) patches: Vec<Patch>,
    patching: Option<PatchPlace>,
    // A fragment parse's context element, which its top-level nodes are as good as in.
    pub(crate) context: Option<crate::dom::NodeId>,
    // A fragment's: the image elements among its top-level nodes' shadow-including inclusive descendants updated
    // (`BUILT_IMAGE`) — the spec's parse builds them in a document of its own, and their adoption into the context's,
    // fully active or not, is a relevant mutation ("update the image data"): an innerHTML `<img src=x onerror=…>` fires
    // its `error`.
    pub(crate) images: bool,
    // The stand-ins of the parse's lone surrogates (`StandIns`): its text, comments, doctype and attribute values made the
    // page's UTF-16 again, as the bindings would have them.
    pub(crate) standins: StandIns,
}

// Where a live document's build pauses for the bindings: after a custom element it constructed went in — connected
// before the next start tag's constructor runs — at a customizable select's node (`select_node`), inserted or popped
// (`true`): the select's selectedness run and its `<selectedcontent>` made to mirror it as the parser goes, the steps
// the bindings' (custom-elements.js) — or after an element whose connection steps run before the parser goes on
// (`connects_now`) went in: a frame container's, a load they fire at once (HTML "process the iframe attributes") seeing
// none of what follows it; a policy's, which governs no element before it — or at
// the end tag of an XML document's script, its handle (an HTML document's parse stops there itself).
enum Pause {
    CustomElement,
    Select(crate::dom::NodeId, bool),
    Connect,
    Script(i32),
    // …or as a script got a text where a `<template for>` patches: run as the text goes in.
    Patched(crate::dom::NodeId),
    // …or at the first error of an XML document that is not well-formed, whose tree so far the bindings take out
    Malformed,
    // …or as what the adoption agency moved went in: the reactions of the custom elements in it run, and what is new to the
    // document (`Live::connected`) connects.
    Moved,
    // …or where a streamed fragment has no place left for what comes next (`Build::location`)
    Displaced,
}

// Whether the parser goes on only once `n`, which it inserted, is connected (`Pause::Connect`): a frame container, or a
// `<meta http-equiv=Content-Security-Policy>`, whose policy governs what comes after it alone.
fn connects_now(n: &crate::dom::NodeData) -> bool {
    n.is_frame() || (n.is_html_named("meta") && crate::csp::sets_policy(n))
}

// Whether `el`, which a streamed fragment's parser inserted, is of a custom element's name, whose constructor and reactions run
// as its insertion ends — no fragment parser makes its element custom.
fn upgrades(arena: &crate::dom::RealmArena, el: crate::dom::NodeId) -> bool {
    arena.get(el).is_some_and(|n| n.ns == web_atoms::ns!(html) && arena.ce_reactions.defined_anywhere(&n.local_name, n.plain_attr("is")))
}

// Whether `node`, just inserted or `popped`, is a customizable select's node the bindings act on: a `<selectedcontent>`
// in a select — which makes it one — and an option of one, as it goes in and as it closes, and the select closing.
pub(crate) fn select_node(arena: &crate::dom::RealmArena, node: crate::dom::NodeId, popped: bool) -> bool {
    let customizable = |select: Option<crate::dom::NodeId>| {
        select.and_then(|s| arena.get(s)).is_some_and(|n| n.element_flags & crate::element_flags::SELECT_HAS_SELECTED_CONTENT != 0)
    };
    match arena.get(node) {
        Some(n) if n.is_html_named("selectedcontent") => !popped && arena.html_ancestor(node, "select", false).is_some(),
        Some(n) if n.is_html_named("option") => customizable(arena.option_select(node)),
        Some(n) if n.is_html_named("select") => popped && customizable(Some(node)),
        _ => false,
    }
}

// A live document parse's batch the engine builds: the document's `<html>`, `<head>` and `<body>` not taken yet, which
// the parser's first of each takes the place of (their identities kept); the nodes it made — a text one of an earlier
// batch is the page's already, its data changed as any write changes it — and what the bindings act on after it: the
// elements it inserted out of template contents, in order, and the skeleton elements it reused.
#[derive(Default)]
pub(crate) struct Live {
    // (…and whether the page observes mutations, each insertion and removal then queuing its childList record, as the
    // page's own do)
    observed: bool,
    // (…whether custom elements are defined, whose constructors it runs as it makes their elements)
    ce_defined: bool,
    // (…whether its document has a browsing context, whose connection sets a select's options up)
    pub(crate) browsing_context: bool,
    // (…whether it is a streamed fragment's, whose target may be in no document: the child of that it inserts before, if any)
    streamed: Option<Option<crate::dom::NodeId>>,
    skeleton: [Option<crate::dom::NodeId>; 3],
    made: rustc_hash::FxHashSet<crate::dom::NodeId>,
    inserted: Vec<crate::dom::NodeId>,
    reused: Vec<crate::dom::NodeId>,
    // (…the style elements it has not closed, whose sheets wait for that)
    styles: Vec<crate::dom::NodeId>,
    // (…what was taken out of its place, until it is put back, and whether that was in the document: `Build::moved_in`)
    moved: rustc_hash::FxHashMap<crate::dom::NodeId, bool>,
    // (…what of it came into the document for the first time, the bindings' to connect)
    connected: Vec<crate::dom::NodeId>,
}

impl Live {
    // The skeleton element a start tag of `local` (in the HTML namespace) takes the place of — the first of its name,
    // where the document has one.
    fn reuse(&mut self, token: &ElementToken) -> Option<crate::dom::NodeId> {
        let k = ["html", "head", "body"].iter().position(|&n| n == token.local).filter(|_| token.ns == web_atoms::ns!(html))?;
        let node = self.skeleton[k].take()?;
        self.reused.push(node);
        Some(node)
    }
}

impl<'s> Build<'s> {
    pub(crate) fn node(&self, handle: i32) -> Option<crate::dom::NodeId> {
        self.nodes.get(handle as usize).copied().flatten()
    }
    pub(crate) fn set(&mut self, handle: i32, id: crate::dom::NodeId) {
        let at = handle as usize;
        // (…the next one of them, as good as always)
        if self.nodes.len() == at {
            return self.nodes.push(Some(id));
        }
        if self.nodes.len() < at {
            self.nodes.resize(at + 1, None);
        }
        self.nodes[at] = Some(id);
    }
    // A new node of `data`, in the parse's node document.
    pub(crate) fn make(&mut self, scope: &mut v8::PinScope<'s, '_>, data: crate::dom::NodeData) -> crate::dom::NodeId {
        let id = crate::dom::realm(scope, self.cid).create(data, None);
        if let Some(live) = self.live.as_mut() {
            live.made.insert(id);
        }
        self.held.push(crate::node_handle::bare(scope, id, self.doc, self.maker));
        id
    }
    // An element of the parser's token: its attributes — the first of a name taken, as "create an element for the token"
    // appends them — written as any element's are (`replace_attributes`), a namespaced one's names with them; its `is`
    // value; the steps its attributes have that are the bindings'. A name holding a stand-in of a lone surrogate is the
    // page's again exactly (`name_u16`), beside its lossy interned one — Chrome's and Firefox's `<a\uD800>` keeps it.
    // With an `action` of a sanitizer's other than to keep it, or made in something it removes (`inert`), one of the inert
    // document and the null registry, which what is put into it takes after it (HTML "Removed elements keep the null registry,
    // so their descendants, which look up their registry from them, don't run constructors either").
    fn element(&mut self, scope: &mut v8::PinScope<'s, '_>, token: ElementToken, action: Action, inert: bool) -> crate::dom::NodeId {
        let ElementToken { ns, prefix, local, attrs } = token;
        let (local_name, name_u16) = if self.standins.in_text(&local) {
            let units = self.standins.units(&local);
            let exact = crate::dom::ExactName { ns: ns.encode_utf16().collect(), local: units.clone(), prefix: None };
            (web_atoms::LocalName::from(String::from_utf16_lossy(&units)), Some(Box::new(exact)))
        } else {
            (web_atoms::LocalName::from(local.as_str()), None)
        };
        let id = self.make(scope, crate::dom::NodeData {
            local_name,
            ns,
            prefix,
            name_u16,
            ..crate::dom::NodeData::of_kind(crate::dom::NodeKind::Element, Vec::new())
        });
        self.unkept.add(id, action);
        if inert || action != Action::Keep {
            if inert || action == Action::Remove {
                self.set_inert(scope, id, true, None);
            }
            if let Some(handle) = crate::dom::realm(scope, self.cid).get(id).and_then(|n| n.link.handle()) {
                handle.set_registry_state(crate::ce_reactions::NULL);
            }
        } else {
            self.stamp_registry(scope, id);
        }
        self.attributes(scope, id, attrs, Vec::new());
        self.is_value(scope, id);
        id
    }
    // HTML "create an element for the token" where it will execute script — a live document's, where the registry of the
    // element's intended parent — its document's, or a scoped one — defines a custom element of the token's name, or a
    // customized built-in of its name and `is` value: its constructor run now, as the parser makes it (a page's hook,
    // which holds the throw-on-dynamic-markup-insertion counters while it runs). Template contents' registry and the null
    // one define none, and a streamed fragment's parser runs none (`upgrades`). The element, and whether it is custom (a
    // constructor that failed leaves an HTMLUnknownElement); None where no constructor runs. `rest` the steps after the token's.
    fn construct(&mut self, scope: &mut v8::PinScope<'s, '_>, token: &ElementToken, handle: i32, rest: &[Operand]) -> Option<(crate::dom::NodeId, bool)> {
        if !self.live.as_ref().is_some_and(|l| l.ce_defined && l.streamed.is_none()) || token.ns != web_atoms::ns!(html) || names_null_registry(&token.attrs) {
            return None;
        }
        let (local, is) = (token.local.as_str(), is_attribute(&token.attrs));
        if !local.contains('-') && is.is_none() {
            return None;
        }
        // (…a name holding a stand-in of a lone surrogate looked up exactly, as the registry keys it)
        let exact = |name: &str| self.standins.in_text(name).then(|| crate::ce_reactions::name_key(&self.standins.units(name)));
        let (exact_local, exact_is) = (exact(local), is.and_then(exact));
        let (local, is) = (exact_local.as_deref().unwrap_or(local), exact_is.as_deref().or(is));
        if !crate::dom::dom(scope).arena.ce_reactions.defined_anywhere(local, is) {
            return None;
        }
        let parent = self.intended_parent(scope, handle, rest)?;
        let parent = crate::dom::node_value(scope, Some(parent));
        let definition = crate::ce_reactions::definition_under(scope, self.cid, parent, local, is)?;
        let hook = crate::dom::host_step(scope, "constructParsedElement")?;
        let prefix = token.prefix.as_deref().and_then(|p| page_string(scope, p, &self.standins)).map_or_else(|| v8::null(scope).into(), Into::into);
        let recv = v8::undefined(scope).into();
        let made = hook.call(scope, recv, &[definition, parent, prefix])?;
        let made = v8::Local::<v8::Array>::try_from(made).ok()?;
        let element = made.get_index(scope, 0)?;
        let custom = made.get_index(scope, 1).is_some_and(|c| c.is_true());
        let id = crate::node_handle::nid_of(scope, element)?;
        // (…held until a tree holds it, as every node the build made)
        let held = crate::dom::dom(scope).arena.get(id).and_then(|n| crate::node_handle::holding(&n.link))?;
        self.held.push(held);
        if let Some(live) = self.live.as_mut() {
            live.made.insert(id);
        }
        Some((id, custom))
    }
    // The node the element of `handle`, yet to be made, goes into, as `rest`, the steps after its own, say: none for one
    // whose place isn't known yet.
    fn intended_parent(&self, scope: &mut v8::PinScope<'s, '_>, handle: i32, rest: &[Operand]) -> Option<crate::dom::NodeId> {
        let (parent, based) = insertion_parent(rest, handle)?;
        let arena = crate::dom::realm(scope, self.cid);
        let parent = match based {
            // (…a foster parent: the table's parent, where it has one, else the element before it)
            Some(prev) if prev >= 0 => arena.parent_of(self.node(parent)?).or_else(|| self.inside(scope, prev))?,
            Some(_) => arena.parent_of(self.node(parent)?)?,
            None => self.node(parent)?,
        };
        Some(self.redirections.of(Location { parent, before: None }).map_or(parent, |to| to.parent))
    }
    // …and whether that is in something the sanitizer removes, or an element it replaces with its children whose place is gone.
    fn goes_nowhere(&self, scope: &mut v8::PinScope<'s, '_>, handle: i32, rest: &[Operand]) -> bool {
        let Some(parent) = self.intended_parent(scope, handle, rest) else { return false };
        if self.unkept.inert.contains(&parent) {
            return true;
        }
        let arena = crate::dom::realm(scope, self.cid);
        let to = insertion_parent(rest, handle).and_then(|(parent, _)| self.redirections.of(Location { parent: self.node(parent)?, before: None }));
        to.is_some_and(|to| to.before.is_some_and(|b| arena.parent_of(b) != Some(to.parent)))
    }
    // HTML's declarative shadow root steps for a `<template shadowrootmode>` (the bindings', a hook: dom-nodes.js
    // `attachDeclarativeShadow`): the shadow root they attached to `host`, as its attributes ask — none where the host
    // takes none.
    fn attach_shadow(&mut self, scope: &mut v8::PinScope<'s, '_>, host: crate::dom::NodeId, template: crate::dom::NodeId) -> Option<crate::dom::NodeId> {
        let hook = crate::dom::host_step(scope, "attachParsedShadow")?;
        let host = crate::dom::node_value(scope, Some(host));
        let template = crate::dom::node_value(scope, Some(template));
        if crate::dom::factory_threw(scope) {
            return None;
        }
        let recv = v8::undefined(scope).into();
        let root = hook.call(scope, recv, &[host, template])?;
        crate::node_handle::nid_of(scope, root)
    }
    // …and the token's attributes appended to what its constructor made, each as a script's write is — its mutation record
    // queued, its attributeChanged reaction run as the element is made (the page's hook), a value the constructor of a
    // customized built-in set replaced (Chrome, Firefox) — but to what a constructor that failed left, as to any element.
    fn constructed(&mut self, scope: &mut v8::PinScope<'s, '_>, id: crate::dom::NodeId, token: ElementToken, custom: bool) {
        if !custom {
            return self.attributes(scope, id, token.attrs, Vec::new());
        }
        let element = crate::dom::node_value(scope, Some(id));
        let Some(hook) = crate::dom::host_step(scope, "appendParsedAttributes") else { return };
        let mut list: Vec<v8::Local<'_, v8::Value>> = Vec::new();
        for (name, value, ns) in &token.attrs {
            let (url, prefix, local) = match ns {
                Some((url, local)) => (Some(url.as_str()), name.split_once(':').map(|(prefix, _)| prefix), local.as_str()),
                None => (None, None, name.as_str()),
            };
            for part in [url, prefix, Some(local), Some(value.as_str())] {
                let part = part.and_then(|p| page_string(scope, p, &self.standins));
                list.push(part.map_or_else(|| v8::null(scope).into(), Into::into));
            }
        }
        let list = v8::Array::new_with_elements(scope, &list).into();
        let recv = v8::undefined(scope).into();
        hook.call(scope, recv, &[element, list]);
    }
    // An HTML element's `is` attribute its `is` value — fixed as "create an element" makes it.
    pub(crate) fn is_value(&mut self, scope: &mut v8::PinScope<'s, '_>, id: crate::dom::NodeId) {
        if crate::dom::realm(scope, self.cid).get(id).is_some_and(|n| n.ns == web_atoms::ns!(html)) {
            let arena = crate::dom::realm(scope, self.cid);
            let is = arena.get(id).and_then(|n| n.plain_attr("is").map(|v| v.encode_utf16().collect::<Vec<u16>>()));
            if let Some(is) = is {
                // (…as it is made, in no tree yet: no generation moves for it)
                if let Some(n) = arena.get_mut_quietly(id) {
                    n.is_value = Some(is.into_boxed_slice());
                    n.state |= crate::dom::STATE_IS_VALUE;
                }
            }
        }
    }
    // An HTML token's attribute, as the sink wrote it (prefix, namespace code, local name, value).
    // (…a name holding a stand-in of a lone surrogate lossy, as a page's write of one is: the attribute list keeps no
    // exact name of its own)
    fn token_attribute(&self, prefix: String, ns: i32, local: String, value: String) -> TokenAttribute {
        let lossy = |name: String| if self.standins.in_text(&name) { String::from_utf16_lossy(&self.standins.units(&name)) } else { name };
        let (prefix, local) = (lossy(prefix), lossy(local));
        let name = if prefix.is_empty() { local.clone() } else { format!("{prefix}:{local}") };
        (name, value, (ns != 0).then(|| (attribute_namespace(ns).to_owned(), local)))
    }
    // `attrs` given to `id` after `existing` — none already there taken again — and the steps they have that are the
    // bindings'.
    fn attributes(&mut self, scope: &mut v8::PinScope<'s, '_>, id: crate::dom::NodeId, attrs: Vec<TokenAttribute>, existing: Vec<(String, String)>) {
        self.null_registry(scope, id, &attrs);
        // (…a value holding a stand-in kept exactly beside its lossy text, as a page's write of one is: `attr_u16`)
        let el = crate::dom::realm(scope, self.cid).get(id);
        let media = el.is_some_and(crate::media::is_media);
        let (mut namespaced, mut exact) = el.map_or_else(Default::default, |n| (n.attr_ns.clone(), n.attr_u16.clone()));
        let mut list = existing;
        exact.retain(|(k, _)| list.iter().any(|(name, _)| name == k));
        let mut names = Vec::new();
        for (name, value, ns) in attrs {
            if list.iter().any(|(k, _)| *k == name) {
                continue;
            }
            if let Some((ns, local)) = ns {
                namespaced.push((name.clone(), ns, local));
            }
            if crate::cloning::bindings_steps(&name, media) || matches!(name.as_str(), "autofocus") {
                names.push(name.clone());
            }
            let value = if self.standins.in_text(&value) {
                let units = self.standins.units(&value);
                let lossy = String::from_utf16_lossy(&units);
                exact.push((name.clone(), units));
                lossy
            } else {
                value
            };
            list.push((name, value));
        }
        crate::dom::replace_attributes(scope, self.cid, id, list, exact, Some((namespaced, Vec::new())));
        self.style_attribute_checked(scope, id);
        if media {
            crate::dom::realm(scope, self.cid).media_created(id);
        }
        if !names.is_empty() {
            self.steps.push((id, names, 0));
        }
    }
    // The node what goes into a handle's goes into: a template's contents, or itself.
    fn inside(&self, scope: &mut v8::PinScope<'s, '_>, handle: i32) -> Option<crate::dom::NodeId> {
        let node = self.node(handle)?;
        Some(crate::dom::realm(scope, self.cid).get(node).filter(|n| n.is_html_named("template")).and_then(|n| n.template_content).unwrap_or(node))
    }
    // The adjusted insertion location (HTML) of what the tree builder puts into `parent` before `before` (none: last): there,
    // or where the redirection map has it — none where the child that is to go before has left its parent since, and what
    // would go there is dropped, but for a `<template for>`'s, which goes on at that parent's end ("the appropriate place
    // for inserting a node"). (…none redirected, the overwhelming case, told inline)
    #[inline(always)]
    fn location(&mut self, scope: &mut v8::PinScope<'s, '_>, parent: crate::dom::NodeId, before: Option<crate::dom::NodeId>) -> Option<Location> {
        let at = Location { parent, before };
        if self.redirections.is_empty() { Some(at) } else { self.redirected(scope, at) }
    }
    #[cold]
    fn redirected(&mut self, scope: &mut v8::PinScope<'s, '_>, at: Location) -> Option<Location> {
        let Some(to) = self.redirections.of(at) else { return Some(at) };
        let arena = crate::dom::realm(scope, self.cid);
        if to.before.is_none_or(|b| arena.parent_of(b) == Some(to.parent)) {
            return Some(to);
        }
        if self.patches.iter().any(|p| p.contents == at.parent) {
            return Some(Location { before: None, ..to });
        }
        // (…the child a stream inserts before, that is: one it replaced an element with its children before is none of its own)
        if self.live.as_ref().is_some_and(|l| l.streamed.is_some_and(|before| before == to.before)) {
            self.paused = Some(Pause::Displaced);
        }
        None
    }
    // …of what is foster parented: before the table `el`, where that has a parent, else into the element before it on the
    // stack of open elements, the handle `prev`'s.
    fn foster(&self, scope: &mut v8::PinScope<'s, '_>, el: crate::dom::NodeId, prev: i32) -> Option<Location> {
        match crate::dom::realm(scope, self.cid).parent_of(el) {
            Some(parent) => Some(Location { parent, before: Some(el) }),
            None => Some(Location { parent: self.inside(scope, prev)?, before: None }),
        }
    }
    // Whether what the adoption agency takes `handle` out of its parent for, the steps `rest` after that, has a place to go: it
    // stays where it is otherwise.
    fn has_place(&mut self, scope: &mut v8::PinScope<'s, '_>, handle: i32, rest: &[Operand]) -> bool {
        if self.redirections.is_empty() {
            return true;
        }
        let Some((parent, based)) = adopted_into(rest, handle) else { return true };
        let Some(parent) = self.node(parent) else { return true };
        let at = match based {
            Some(prev) => self.foster(scope, parent, prev),
            None => Some(Location { parent, before: None }),
        };
        let Some(at) = at else { return true };
        self.location(scope, at.parent, at.before).is_some()
    }
    // …`child`, and a text, inserted at it.
    fn insert_at(&mut self, scope: &mut v8::PinScope<'s, '_>, parent: crate::dom::NodeId, child: crate::dom::NodeId, before: Option<crate::dom::NodeId>) {
        if !self.unkept.is_empty() && self.unkept.waits(parent, child, before, &self.redirections) {
            return;
        }
        if let Some(at) = self.location(scope, parent, before) {
            self.insert_kept(scope, at, child);
        }
    }
    // `child` at `at`, as the sanitizer's configuration has it: there, nowhere, or its children there.
    fn insert_kept(&mut self, scope: &mut v8::PinScope<'s, '_>, at: Location, child: crate::dom::NodeId) {
        let arena = crate::dom::realm(scope, self.cid);
        // (…not beside a document's element, nor, of a stream, what the adoption agency left where it was (`has_place`): HTML "insert an
        // element at the adjusted insertion location" — whose "element's parent is non-null" Chrome and Firefox have a page's parser
        // move from there, where an attributeChangedCallback put it)
        let left = |live: &Live| live.streamed.is_some() && arena.parent_of(child).is_some();
        let second = |parent: &crate::dom::NodeData| parent.kind == crate::dom::NodeKind::Document && arena.is_element(child) && parent.children.iter().any(|&c| arena.is_element(c));
        if self.live.as_ref().is_some_and(|live| left(live) || arena.get(at.parent).is_some_and(second)) {
            return;
        }
        match self.unkept.action(child) {
            Action::Keep => self.insert(scope, at.parent, child, at.before),
            Action::Remove => {}
            // (…a chain of them no longer than the adoption agency's inner loop makes)
            Action::Replace => {
                for waited in self.unkept.place(child, at, &mut self.redirections) {
                    self.insert_kept(scope, at, waited);
                }
            }
        }
    }
    // `node` and what is in it out of the page's tree, in something the sanitizer removes, or (`!inert`) out of there and into
    // `parent`: of the inert document while it is, as what is in a template's contents.
    fn set_inert(&mut self, scope: &mut v8::PinScope<'s, '_>, node: crate::dom::NodeId, inert: bool, parent: Option<crate::dom::NodeId>) {
        let inert_doc = self.template_document(scope);
        let in_contents = parent.is_some_and(|p| self.in_template_contents(scope, p));
        let mut rest = vec![(node, !inert && in_contents)];
        while let Some((node, in_contents)) = rest.pop() {
            let arena = crate::dom::realm(scope, self.cid);
            let Some(n) = arena.get(node) else { continue };
            rest.extend(n.children.iter().chain(&n.shadow_root).map(|&c| (c, in_contents)));
            rest.extend(n.template_content.map(|c| (c, true)));
            let handle = n.link.handle().map(|h| h as *const crate::node_handle::NodeHandle);
            let element = n.kind == crate::dom::NodeKind::Element;
            if inert {
                self.unkept.inert.insert(node);
            } else {
                self.unkept.inert.remove(&node);
            }
            let in_contents = inert || in_contents;
            if in_contents {
                self.in_contents.insert(node);
            } else {
                self.in_contents.remove(&node);
            }
            // SAFETY: the node's handle lives while the build holds it, which it does every node it made.
            if let Some(h) = handle {
                unsafe { &*h }.set_document(scope, if in_contents { inert_doc } else { self.doc });
            }
            if !inert && element {
                self.style_attribute_checked(scope, node);
                if let Some(live) = self.live.as_mut().filter(|_| !in_contents) {
                    live.inserted.push(node);
                }
            }
        }
    }
    // The `style` attribute of `id` held to the page's policy — but of an element of the inert document, which has none.
    fn style_attribute_checked(&self, scope: &mut v8::PinScope<'s, '_>, id: crate::dom::NodeId) {
        if crate::dom::dom(scope).csp_seen && !self.unkept.inert.contains(&id) {
            crate::dom::realm(scope, self.cid).csp_style_attribute_set(id);
        }
    }
    // The `<style>` `id` popped off the stack of open elements: its sheet made, where an earlier batch left it open.
    fn style_closed(&mut self, scope: &mut v8::PinScope<'s, '_>, id: crate::dom::NodeId) {
        let Some(live) = self.live.as_mut() else { return };
        live.styles.retain(|&style| style != id);
        let arena = crate::dom::realm(scope, self.cid);
        let Some(n) = arena.get(id).filter(|n| n.element_flags & crate::element_flags::STYLE_BEING_PARSED != 0).map(|n| n.element_flags) else { return };
        if let Some(style) = arena.get_mut_quietly(id) {
            style.element_flags = n & !crate::element_flags::STYLE_BEING_PARSED;
        }
        arena.style_block_changed(id);
        arena.stale_cascade_of(id);
    }
    fn text_at(&mut self, scope: &mut v8::PinScope<'s, '_>, parent: crate::dom::NodeId, text: &str, before: Option<crate::dom::NodeId>) {
        // (…what is put at the end of an element, and nowhere else)
        if before.is_none() && self.redirections.is_empty() {
            return self.text(scope, parent, text, None);
        }
        // (…none in a document: HTML "insert a character")
        let document = |at: &Location, arena: &crate::dom::RealmArena| arena.get(at.parent).is_some_and(|p| p.kind == crate::dom::NodeKind::Document);
        if let Some(at) = self.location(scope, parent, before).filter(|at| !document(at, crate::dom::realm(scope, self.cid))) {
            self.text(scope, at.parent, text, at.before);
            // (…the style element a stream has for its target another block: its sheet renewed as its child came)
            let arena = crate::dom::realm(scope, self.cid);
            if self.live.as_ref().is_some_and(|l| l.streamed.is_some()) && at.parent != parent && arena.get(at.parent).is_some_and(|n| &*n.local_name == "style") {
                arena.stale_cascade_of(at.parent);
            }
        }
    }
    // `child` into `parent` before `before` (none: last) — its node document `parent`'s where that is in template contents, or
    // a script moved it into another document — and what the parser making it gives it (`script_made`). (…but for a
    // `<template for>` that finds its marker, whose contents go there instead)
    pub(crate) fn insert(&mut self, scope: &mut v8::PinScope<'s, '_>, parent: crate::dom::NodeId, child: crate::dom::NodeId, before: Option<crate::dom::NodeId>) {
        if let Some(template) = self.template_for.take_if(|t| t.element == child) {
            self.patching = self.patch(scope, &template, parent);
            if self.patching.is_some() {
                return;
            }
        }
        // (…none into itself, its target moved there: HTML "element is a host-including inclusive ancestor of targetParent")
        if self.live.as_ref().is_some_and(|l| l.streamed.is_some()) && crate::mutation::host_including_ancestor(crate::dom::realm(scope, self.cid), child, parent) {
            return;
        }
        // (…what the adoption agency moves from where it is, which a script may have taken out of there: an element just made has
        // nothing in it)
        let moves = self.live.as_ref().is_some_and(|live| {
            live.moved.contains_key(&child) || crate::dom::realm(scope, self.cid).get(child).is_some_and(|n| n.parent.is_some() || !n.children.is_empty())
        });
        if moves && crate::dom::realm(scope, self.cid).parent_of(child).is_some() {
            self.take_out(scope, child);
        }
        if !self.unkept.inert.is_empty() {
            let [inert, was_inert] = [parent, child].map(|n| self.unkept.inert.contains(&n));
            if inert != was_inert {
                self.set_inert(scope, child, inert, Some(parent));
            }
        }
        if moves {
            self.adopted(scope, parent, child);
        }
        let patching = !self.patches.is_empty();
        // (…a live document's as any insertion into it: its style engine told, its ranges, slots and insertion steps)
        if let Some(live) = self.live.as_ref() {
            let observed = live.observed;
            crate::dom::insert_nodes(scope, self.cid, parent, &[child], before);
            if observed {
                crate::mutation::record_child_list(scope, self.maker, parent, &[child], &[], None, None);
            }
            if !patching {
                crate::dom::realm(scope, self.cid).track_parsed(parent, child);
            }
        } else {
            crate::dom::realm(scope, self.cid).insert_child(parent, child, before);
        }
        if patching {
            self.patched_into(scope, parent, child);
        }
        self.inherit_registry(scope, parent, child);
        let contents = self.in_template_contents(scope, parent);
        let moved = moves && self.moved_in(scope, child);
        if let Some(live) = self.live.as_mut().filter(|_| !contents && !moved) {
            let arena = crate::dom::realm(scope, self.cid);
            if arena.is_element(child) && arena.parent_of(child) == Some(parent) {
                live.inserted.push(child);
                // (…a custom element it constructed: HTML "insert an element at the adjusted insertion location" pops
                // the element queue it pushed, its connectedCallback before the next start tag's constructor — a pause)
                if live.made.contains(&child) && arena.get(child).is_some_and(|n| n.state & crate::dom::STATE_CUSTOM != 0) {
                    self.paused = Some(Pause::CustomElement);
                } else if live.browsing_context && select_node(arena, child, false) {
                    self.paused = Some(Pause::Select(child, false));
                } else if live.browsing_context && arena.get(child).is_some_and(connects_now) {
                    self.paused = Some(Pause::Connect);
                } else if live.streamed.is_some() && live.ce_defined && upgrades(arena, child) {
                    self.paused = Some(Pause::Connect);
                }
            }
        }
        if contents && self.in_contents.insert(child) {
            let document = crate::editing::document_of(scope, parent);
            let handle = crate::dom::realm(scope, self.cid).get(child).and_then(|n| n.link.handle().map(|h| h as *const crate::node_handle::NodeHandle));
            // SAFETY: the node's handle lives while the build holds it, which it does every node it made.
            if let Some(h) = handle {
                unsafe { &*h }.set_document(scope, document);
            }
        }
        self.script_made(scope, child, contents);
        // (…an open details element with a name closed where its tree has another of its name group open: its
        // insertion steps, HTML "ensure details exclusivity by closing the given element if needed" — its `open`
        // removed now, its record among the insertion's and what a constructor after it sees; its toggle the bindings')
        let arena = crate::dom::realm(scope, self.cid);
        let open_named = arena.get(child).is_some_and(|n| n.is_html_named("details") && n.plain_attr("open").is_some() && n.plain_attr("name").is_some_and(|v| !v.is_empty()));
        if open_named && !arena.open_details_in_group(child).is_empty() {
            self.close_details(scope, child);
        }
    }
    // `child`, which a script put in another document or in template contents, adopted into the document of `parent`, where it
    // goes (DOM "insert").
    fn adopted(&mut self, scope: &mut v8::PinScope<'s, '_>, parent: crate::dom::NodeId, child: crate::dom::NodeId) {
        if !crate::mutation::foreign(scope, self.cid, parent, &[child]) {
            return;
        }
        let arena = crate::dom::realm(scope, self.cid);
        self.in_contents.retain(|&n| !arena.shadow_including_inclusive_ancestor(child, n));
        let nodes = [parent, child].map(|n| crate::dom::node_value(scope, Some(n)));
        if !crate::dom::factory_threw(scope) {
            crate::dom::call_host_step(scope, "adoptParsed", &nodes);
        }
    }
    // `child` inserted where the parser had it somewhere else — what the adoption agency moves, with all that is in
    // it — and whether its connection is told here. What was in the document before: its custom elements are owed their
    // connected callbacks. What a script had taken out of it with the element it was parsed into comes in for the first time, as
    // what a script inserts does: the bindings' walk connects all of it (`Live::connected`), each of it that this batch made no
    // more the batch's.
    fn moved_in(&mut self, scope: &mut v8::PinScope<'s, '_>, child: crate::dom::NodeId) -> bool {
        let Some(live) = self.live.as_mut() else { return false };
        let before = live.moved.remove(&child).unwrap_or(false);
        let arena = crate::dom::realm(scope, self.cid);
        if !arena.is_connected(child) {
            // (…into an element that is yet to go in: its own insertion moves them)
            live.moved.entry(arena.root_of(child)).and_modify(|all| *all &= before).or_insert(before);
            return arena.get(child).is_some_and(|n| n.state & crate::dom::STATE_CUSTOM != 0);
        }
        // (…in a document with a browsing context: nothing connects in any other)
        if !before && live.browsing_context {
            live.inserted.retain(|&el| !arena.shadow_including_inclusive_ancestor(child, el));
            live.connected.push(child);
            self.paused = Some(Pause::Moved);
            return true;
        }
        let custom = arena.get(child).is_some_and(|n| n.state & crate::dom::STATE_CUSTOM != 0);
        if self.tell_custom_elements(scope, child, crate::ce_reactions::CONNECTED) {
            self.paused = Some(Pause::Moved);
        }
        custom
    }
    // A `customelementregistry` attribute the parser gives an element: its registry the null one, which the elements the
    // parser inserts under it take after it — where it makes the element, and where a later `<body>` or `<html>` tag adds
    // it to the one there (Chrome 155: the body's registry null, and an element parsed into it after not defined).
    fn null_registry(&self, scope: &mut v8::PinScope<'s, '_>, id: crate::dom::NodeId, attrs: &[TokenAttribute]) {
        if names_null_registry(attrs) {
            if let Some(handle) = crate::dom::realm(scope, self.cid).get(id).and_then(|n| n.link.handle()) {
                handle.set_registry_state(crate::ce_reactions::NULL);
            }
        }
    }
    // …the registry association the build's elements take, given to one it made (`registry`).
    fn stamp_registry(&self, scope: &mut v8::PinScope<'s, '_>, id: crate::dom::NodeId) {
        let Some((code, object)) = self.registry else { return };
        let handle = crate::dom::realm(scope, self.cid).get(id).and_then(|n| n.link.handle().map(|h| h as *const crate::node_handle::NodeHandle));
        // SAFETY: the node's handle lives while the build holds it, which it does every node it made.
        if let Some(h) = handle {
            unsafe { &*h }.set_registry(scope, code, object);
        }
    }
    // The parser's registry for an element it inserts under a node of a null one — its intended parent's, which "create
    // an element for the token" looks a definition up in: the tracking null passed on, the null registry given to one
    // that has none set but the build's own (`registry`: a declarative shadow root of the null registry in a scoped
    // context's fragment holds elements of none, Chrome 155) — and a scoped one, a declarative shadow root's that a
    // script of its own initialized, given to one that has none set.
    fn inherit_registry(&self, scope: &mut v8::PinScope<'s, '_>, parent: crate::dom::NodeId, child: crate::dom::NodeId) {
        let d = crate::dom::dom(scope);
        let arena = d.arena.enter(self.cid);
        let from = arena.get(parent).and_then(|n| n.link.handle()).map(|h| h as *const crate::node_handle::NodeHandle);
        let to = arena.get(child).filter(|n| n.kind == crate::dom::NodeKind::Element).and_then(|n| n.link.handle()).map(|h| h as *const crate::node_handle::NodeHandle);
        let (Some(from), Some(to)) = (from, to) else { return };
        // SAFETY: both handles live while the build holds the nodes, which it does every node it made and their parents.
        let (from, to) = unsafe { (&*from, &*to) };
        let stamped = self.registry.is_some_and(|(code, _)| code == to.registry());
        match from.registry() {
            crate::ce_reactions::TRACKING => to.set_registry_state(crate::ce_reactions::TRACKING),
            crate::ce_reactions::NULL if to.registry() == 0 || stamped => to.set_registry_state(crate::ce_reactions::NULL),
            code if code >= crate::ce_reactions::FIRST_REGISTRY && to.registry() == 0 && !d.arena.ce_reactions.is_window_registry(code) => {
                let object = from.registry_object(scope);
                to.set_registry(scope, code, object);
            }
            _ => {}
        }
    }
    // What the parser making `node` gives it, a script's flags: no longer "force async", and "already started" — in
    // template `contents`, where the build says so (`contents_script`).
    pub(crate) fn script_made(&mut self, scope: &mut v8::PinScope<'s, '_>, node: crate::dom::NodeId, contents: bool) {
        let arena = crate::dom::realm(scope, self.cid);
        let Some(n) = arena.get(node) else { return };
        let script = &*n.local_name == "script" && (n.ns == web_atoms::ns!(html) || n.ns == web_atoms::ns!(svg));
        // (…once, as the parser first inserts it: one it moves later may be preparable again, `leave_preparable`)
        if script && n.script_flags & (crate::script::SCRIPT_NOT_FORCE_ASYNC | crate::script::SCRIPT_OWN_TEXT) == 0 {
            if let Some(n) = arena.get_mut_quietly(node) {
                n.script_flags |= crate::script::SCRIPT_NOT_FORCE_ASYNC | crate::script::SCRIPT_OWN_TEXT | if contents { self.contents_script } else { crate::script::SCRIPT_ALREADY_STARTED };
            }
        }
    }
    // A fragment's scripts as preparing each at its end tag, where it was connected to nothing, leaves them (HTML "prepare
    // the script element"): to run once they are inserted, as one `createElement` made is — but for one the markup ended in.
    fn scripts_to_run(&self, scope: &mut v8::PinScope<'s, '_>) {
        use crate::script::{SCRIPT_ALREADY_STARTED, SCRIPT_NOT_FORCE_ASYNC, SCRIPT_UNCLOSED};
        let arena = crate::dom::realm(scope, self.cid);
        for &id in self.nodes.iter().flatten() {
            let Some(n) = arena.get(id).filter(|n| n.script_flags & (SCRIPT_ALREADY_STARTED | SCRIPT_UNCLOSED) == SCRIPT_ALREADY_STARTED) else { continue };
            let force_async = if n.plain_attr("async").is_none() { SCRIPT_NOT_FORCE_ASYNC } else { 0 };
            if let Some(n) = arena.get_mut_quietly(id) {
                n.script_flags &= !(SCRIPT_ALREADY_STARTED | force_async);
            }
        }
    }
    // Text into `parent` before `before` (none: last): into the text node there before it, where there is one — a script's
    // script text with it (trusted_types.rs).
    fn text(&mut self, scope: &mut v8::PinScope<'s, '_>, parent: crate::dom::NodeId, text: &str, before: Option<crate::dom::NodeId>) {
        self.put_text(scope, parent, text, before);
        let standins = &self.standins;
        crate::dom::realm(scope, self.cid).parser_wrote(parent, || standins.units(text));
    }
    fn put_text(&mut self, scope: &mut v8::PinScope<'s, '_>, parent: crate::dom::NodeId, text: &str, before: Option<crate::dom::NodeId>) {
        let arena = crate::dom::realm(scope, self.cid);
        let prev = match before {
            Some(b) => arena.sibling(b, -1),
            None => arena.get(parent).and_then(|p| p.children.last().copied()),
        };
        if let Some(t) = prev.filter(|&t| arena.get(t).is_some_and(|n| n.kind == crate::dom::NodeKind::Text && !n.cdata)) {
            // (…a live document's text of an earlier batch the page's already: its data changed as any write does)
            if self.live.as_ref().is_some_and(|l| !l.made.contains(&t)) {
                let at = arena.get(t).map_or(0, |n| n.data.len());
                let object = crate::dom::node_value(scope, Some(t));
                let Some(more) = page_string(scope, text, &self.standins).filter(|_| !crate::dom::factory_threw(scope)) else { return };
                let _ = crate::character_data::replace_data(scope, self.maker, t, object, at, 0, more);
                return;
            }
            let units = self.standins.units(text);
            if let Some(n) = crate::dom::realm(scope, self.cid).get_mut_quietly(t) {
                n.data.extend(units);
            }
            return;
        }
        let t = self.make(scope, crate::dom::NodeData::of_kind(crate::dom::NodeKind::Text, self.standins.units(text)));
        self.insert(scope, parent, t, before);
    }

    // Whether the build goes on to `next`: not where it paused, nor past the last of the text a `<template for>` gives a
    // script — the tokenizer's in several pieces, at each `&` and `<`.
    fn goes_on(&mut self, next: Option<&Operand>) -> bool {
        let text = matches!(next, Some(Operand::Int(OP_APPEND_TEXT | OP_APPEND_BASED_TEXT | OP_INSERT_TEXT_BEFORE)));
        if let Some(script) = self.patched_script.take_if(|_| !text) {
            self.paused.get_or_insert(Pause::Patched(script));
        }
        self.paused.is_none()
    }
    // `flags` added to those the bindings run for `id` — the element last made, whose entry is the last one where it has
    // one.
    // A details element the parser's insertion steps close: its `open` removed — as any removal, its record queued — and
    // its toggle the bindings' to queue (`BUILT_CLOSED`: the `open` it was made with, then none).
    fn close_details(&mut self, scope: &mut v8::PinScope<'s, '_>, id: crate::dom::NodeId) {
        crate::attributes::remove_plain(scope, self.cid, self.maker, id, "open");
        self.flag(id, BUILT_CLOSED);
    }
    pub(crate) fn flag(&mut self, id: crate::dom::NodeId, flags: u32) {
        match self.steps.iter_mut().rev().find(|(e, ..)| *e == id) {
            Some((_, _, had)) => *had |= flags,
            None => self.steps.push((id, Vec::new(), flags)),
        }
    }
    // Whether `node` is in template contents: one the build made — or, a live document's, whose batches go on from where
    // an earlier one left a template open, one whose node document is not the page's: the inert one template contents
    // are in (a fragment a script moved an open element into is the page's), or another a script moved it to.
    fn in_template_contents(&self, scope: &mut v8::PinScope<'s, '_>, node: crate::dom::NodeId) -> bool {
        if self.live.is_none() || self.in_contents.contains(&node) {
            return self.in_contents.contains(&node);
        }
        let handle = crate::dom::realm(scope, self.cid).get(node).and_then(|n| n.link.handle().map(|h| h as *const crate::node_handle::NodeHandle));
        // SAFETY: the node's handle lives while its node is in the arena, which this reads before anything allocates.
        let document = handle.and_then(|h| unsafe { &*h }.document(scope));
        match (document, self.doc) {
            (Some(document), Some(page)) => !document.strict_equals(page.into()),
            _ => false,
        }
    }
    // The custom elements under `node`, which the adoption agency moves, owed their connected or disconnected callbacks: whether
    // there are any.
    fn tell_custom_elements(&self, scope: &mut v8::PinScope<'s, '_>, node: crate::dom::NodeId, which: usize) -> bool {
        if !self.live.as_ref().is_some_and(|l| l.ce_defined) {
            return false;
        }
        let told = crate::dom::realm(scope, self.cid).custom_elements_in(node);
        for &id in &told {
            crate::ce_reactions::enqueue_callback(scope, id, which, &[]);
        }
        !told.is_empty()
    }
    // `node` out of its parent — a live document's as any removal from it.
    pub(crate) fn take_out(&mut self, scope: &mut v8::PinScope<'s, '_>, node: crate::dom::NodeId) {
        if let Some(live) = self.live.as_ref() {
            let observed = live.observed;
            let arena = crate::dom::realm(scope, self.cid);
            let (parent, siblings) = (arena.parent_of(node), (arena.sibling(node, -1), arena.sibling(node, 1)));
            let connected = arena.is_connected(node);
            self.live.iter_mut().for_each(|l| _ = l.moved.insert(node, connected));
            if connected {
                self.tell_custom_elements(scope, node, crate::ce_reactions::DISCONNECTED);
            }
            crate::dom::take_out(scope, self.cid, node);
            if let Some(parent) = parent.filter(|_| observed) {
                crate::mutation::record_child_list(scope, self.maker, parent, &[], &[node], Some(siblings), None);
            }
        } else {
            crate::dom::realm(scope, self.cid).detach(node);
        }
    }
    // A reused skeleton element given the start tag's attributes in place of those it had, and its `is` value.
    fn reset(&mut self, scope: &mut v8::PinScope<'s, '_>, el: crate::dom::NodeId, attrs: Vec<TokenAttribute>) {
        crate::dom::replace_attributes(scope, self.cid, el, Vec::new(), Vec::new(), Some((Vec::new(), Vec::new())));
        let arena = crate::dom::realm(scope, self.cid);
        if let Some(n) = arena.get_mut_quietly(el) {
            n.is_value = None;
        }
        let had = arena.get(el).map_or(0, |n| n.state);
        arena.set_state(el, had & !crate::dom::STATE_IS_VALUE);
        self.attributes(scope, el, attrs, Vec::new());
        self.is_value(scope, el);
    }
    // The inert document its template contents are in: its document's "appropriate template contents owner document" (HTML),
    // asked for once a template of the build has contents.
    fn template_document(&mut self, scope: &mut v8::PinScope<'s, '_>) -> Option<v8::Local<'s, v8::Object>> {
        if self.template_doc.is_none() {
            self.template_doc = self.doc.and_then(|doc| crate::documents::inert_template_document(scope, doc)).or(self.doc);
        }
        self.template_doc
    }
    // A template's contents: a fragment of their own, in the inert document, with template contents' null registry.
    pub(crate) fn contents_of(&mut self, scope: &mut v8::PinScope<'s, '_>, template: crate::dom::NodeId) -> crate::dom::NodeId {
        let frag = crate::dom::realm(scope, self.cid).create(crate::dom::NodeData::of_kind(crate::dom::NodeKind::Fragment, Vec::new()), None);
        let template_doc = self.template_document(scope);
        let held = crate::node_handle::bare(scope, frag, template_doc, self.maker);
        if let Some(h) = held.get() {
            h.set_registry_state(crate::ce_reactions::TRACKING);
        }
        self.held.push(held);
        self.in_contents.insert(frag);
        self.contents.push(frag);
        crate::dom::realm(scope, self.cid).set_template_content(template, Some(frag));
        frag
    }

    // Take the parser's steps — up to where it pauses (`paused`): the steps left.
    // …under a sanitizer's configuration, its `rules`, where the parse has one.
    pub(crate) fn take(&mut self, scope: &mut v8::PinScope<'s, '_>, mut ops: std::vec::IntoIter<Operand>, rules: Option<&Rules<'_>>) -> Option<std::vec::IntoIter<Operand>> {
        let int = |o: Option<Operand>| match o {
            Some(Operand::Int(i)) => Some(i),
            _ => None,
        };
        let string = |o: Option<Operand>| match o {
            Some(Operand::Str(s)) => Some(s),
            _ => None,
        };
        // (…those of an element the configuration keeps of it: `(namespace, name)`)
        let attrs = |build: &Self, ops: &mut std::vec::IntoIter<Operand>, element: (&str, &str)| -> Option<Vec<TokenAttribute>> {
            let n = int(ops.next())?;
            let mut kept = Vec::with_capacity(n.max(0) as usize);
            for _ in 0..n {
                let (prefix, ns, local, value) = (string(ops.next())?, int(ops.next())?, string(ops.next())?, string(ops.next())?);
                if rules.is_none_or(|r| r.allows(element, attribute_namespace(ns), &local, &value)) {
                    kept.push(build.token_attribute(prefix, ns, local, value));
                }
            }
            Some(kept)
        };
        while let Some(op) = self.goes_on(ops.as_slice().first()).then(|| ops.next()).flatten() {
            let Operand::Int(op) = op else { return None };
            match op {
                OP_ELEMENT | OP_XML_ELEMENT => {
                    let handle = int(ops.next())?;
                    let token = if op == OP_ELEMENT {
                        let (ns, local) = (element_namespace(ops.next()?)?, string(ops.next())?);
                        let attrs = attrs(self, &mut ops, (&ns, &local))?;
                        ElementToken { ns, prefix: None, local, attrs }
                    } else {
                        let (ns, prefix, local) = (web_atoms::Namespace::from(string(ops.next())?), string(ops.next())?, string(ops.next())?);
                        let prefix = (!prefix.is_empty()).then(|| prefix.into_boxed_str());
                        let count = int(ops.next())?;
                        // (…an attribute in no namespace its name alone)
                        let attrs = (0..count).map(|_| {
                            let (name, ns, local, value) = (string(ops.next())?, string(ops.next())?, string(ops.next())?, string(ops.next())?);
                            let named = (!ns.is_empty()).then_some((ns, local));
                            Some((name, value, named))
                        });
                        ElementToken { ns, prefix, local, attrs: attrs.collect::<Option<Vec<_>>>()? }
                    };
                    let contents = int(ops.next())?;
                    // (…a template has no children to replace it with: HTML "replacing it with its children has the same effect as
                    // removing it")
                    let action = match rules.map_or(Action::Keep, |r| r.action(&token.ns, &token.local)) {
                        Action::Replace if contents != 0 => Action::Remove,
                        action => action,
                    };
                    let inert = !self.unkept.is_empty() && self.goes_nowhere(scope, handle, ops.as_slice());
                    let reused = self.live.as_mut().and_then(|l| l.reuse(&token));
                    let el = if let Some(el) = reused {
                        self.reset(scope, el, token.attrs);
                        el
                    } else if let Some((el, custom)) = self.construct(scope, &token, handle, ops.as_slice()) {
                        self.constructed(scope, el, token, custom);
                        el
                    } else {
                        let token = if action == Action::Keep { token } else { ElementToken { attrs: Vec::new(), ..token } };
                        self.element(scope, token, action, inert)
                    };
                    self.set(handle, el);
                    if action == Action::Keep && crate::dom::realm(scope, self.cid).get(el).is_some_and(|n| n.is_html_named("style")) {
                        self.live.iter_mut().for_each(|l| l.styles.push(el));
                    }
                    if contents != 0 {
                        let frag = self.contents_of(scope, el);
                        self.unkept.inherit(frag, el);
                        self.set(contents, frag);
                    }
                }
                OP_COMMENT => {
                    let (handle, text) = (int(ops.next())?, string(ops.next())?);
                    let c = self.make(scope, crate::dom::NodeData::of_kind(crate::dom::NodeKind::Comment, self.standins.units(&text)));
                    self.set(handle, c);
                    if rules.is_some_and(|r| !r.comments()) {
                        self.unkept.add(c, Action::Remove);
                    }
                }
                OP_CDATA => {
                    let (handle, text) = (int(ops.next())?, string(ops.next())?);
                    let c = self.make(scope, crate::dom::NodeData { cdata: true, ..crate::dom::NodeData::of_kind(crate::dom::NodeKind::Text, self.standins.units(&text)) });
                    self.set(handle, c);
                }
                OP_PI => {
                    let (handle, target, data) = (int(ops.next())?, string(ops.next())?, string(ops.next())?);
                    let allowed = rules.is_none_or(|r| r.allows_instruction(&target));
                    let local_name = web_atoms::LocalName::from(target);
                    let pi = self.make(scope, crate::dom::NodeData { local_name, ..crate::dom::NodeData::of_kind(crate::dom::NodeKind::ProcessingInstruction, self.standins.units(&data)) });
                    self.set(handle, pi);
                    if !allowed {
                        self.unkept.add(pi, Action::Remove);
                    }
                }
                OP_APPEND => {
                    let (parent, child) = (self.node(int(ops.next())?)?, self.node(int(ops.next())?)?);
                    self.insert_at(scope, parent, child, None);
                    // (…a CDATA section a script's text too)
                    let arena = crate::dom::realm(scope, self.cid);
                    if let Some(section) = arena.get(child).filter(|n| n.cdata).map(|n| n.data.clone()) {
                        arena.parser_wrote(parent, || section);
                    }
                }
                OP_APPEND_TEXT => {
                    let handle = int(ops.next())?;
                    let (parent, text) = (self.node(handle)?, text_run(&mut ops, &[OP_APPEND_TEXT, handle])?);
                    self.text_at(scope, parent, &text, None);
                }
                OP_APPEND_BASED | OP_APPEND_BASED_TEXT => {
                    let [el, prev] = [int(ops.next())?, int(ops.next())?];
                    let to = self.foster(scope, self.node(el)?, prev)?;
                    if op == OP_APPEND_BASED_TEXT {
                        let text = text_run(&mut ops, &[OP_APPEND_BASED_TEXT, el, prev])?;
                        self.text_at(scope, to.parent, &text, to.before);
                    } else {
                        let child = self.node(int(ops.next())?)?;
                        self.insert_at(scope, to.parent, child, to.before);
                    }
                }
                OP_INSERT_BEFORE | OP_INSERT_TEXT_BEFORE => {
                    let sibling = self.node(int(ops.next())?)?;
                    let parent = crate::dom::realm(scope, self.cid).parent_of(sibling);
                    if op == OP_INSERT_TEXT_BEFORE {
                        let text = string(ops.next())?;
                        if let Some(p) = parent {
                            self.text_at(scope, p, &text, Some(sibling));
                        }
                    } else {
                        let child = self.node(int(ops.next())?)?;
                        if let Some(p) = parent {
                            self.insert_at(scope, p, child, Some(sibling));
                        }
                    }
                }
                // (…a second `<html>` or `<body>` start tag: the attributes its element does not have yet added to it, an
                // observer's record of each in the token's order, as DOM "append an attribute" queues them — Chrome)
                OP_ADD_ATTRS => {
                    let id = self.node(int(ops.next())?)?;
                    let name = crate::dom::realm(scope, self.cid).get(id).map(|n| (n.ns.clone(), n.local_name.clone()))?;
                    let mut list = attrs(self, &mut ops, (&name.0, &name.1))?;
                    if self.unkept.action(id) != Action::Keep {
                        continue;
                    }
                    let existing = crate::dom::realm(scope, self.cid).get(id).map_or_else(Vec::new, |n| n.attributes.clone());
                    let observed = self.live.as_ref().is_some_and(|l| l.observed) && !self.in_template_contents(scope, id);
                    let mut added: Vec<String> = Vec::new();
                    if observed {
                        for (name, ..) in &list {
                            if !existing.iter().any(|(k, _)| k == name) && !added.contains(name) {
                                added.push(name.clone());
                            }
                        }
                    }
                    // (…a nonce hidden as it is added to an element in a document: nonce.rs)
                    let nonce = crate::dom::realm(scope, self.cid).hidden_nonce(id, &mut list, &existing);
                    self.attributes(scope, id, list, existing);
                    if let Some(nonce) = nonce {
                        crate::dom::realm(scope, self.cid).set_nonce(id, nonce);
                    }
                    for name in added {
                        let target = crate::dom::node_value(scope, Some(id));
                        let null: v8::Local<'_, v8::Value> = v8::null(scope).into();
                        let name = page_string(scope, &name, &self.standins).map_or(null, Into::into);
                        let kind = v8::Integer::new(scope, 1).into();
                        crate::mutation_observers::queue_record(scope, self.cid, id, &[kind, target, null, null, null, null, name, null, null]);
                    }
                }
                OP_REMOVE => {
                    let handle = int(ops.next())?;
                    let id = self.node(handle)?;
                    if self.unkept.action(id) == Action::Replace {
                        self.redirections.forget(id);
                    } else if crate::dom::realm(scope, self.cid).parent_of(id).is_some() && self.has_place(scope, handle, ops.as_slice()) {
                        self.take_out(scope, id);
                    }
                }
                // (…into one replaced with its children they stay where they are)
                OP_REPARENT => {
                    let (node, to) = (self.node(int(ops.next())?)?, self.node(int(ops.next())?)?);
                    if self.unkept.action(to) == Action::Replace {
                        continue;
                    }
                    self.unkept.reparented(node, to, &mut self.redirections);
                    let kids = crate::dom::realm(scope, self.cid).get(node).map_or_else(Vec::new, |n| n.children.to_vec());
                    for c in kids {
                        self.take_out(scope, c);
                        self.insert(scope, to, c, None);
                    }
                }
                // (…a select closed: its options set up — in a document with a browsing context by its connection, out of
                // template contents)
                OP_POP => {
                    let handle = int(ops.next())?;
                    let id = self.node(handle)?;
                    if self.unkept.action(id) != Action::Keep {
                        continue;
                    }
                    self.style_closed(scope, id);
                    self.patched(scope, handle);
                    let connected = self.live.as_ref().is_some_and(|l| l.browsing_context) && !self.in_template_contents(scope, id);
                    let arena = crate::dom::realm(scope, self.cid);
                    let connected = connected && (self.live.as_ref().is_some_and(|l| l.streamed.is_none()) || arena.is_connected(id));
                    // (…a media element's text tracks selected at once in a document's parse, in a fragment's by the
                    // task its insertion queues: Chrome, Firefox)
                    arena.media_made(id, if self.live.is_some() { crate::text_tracks::Made::Closed } else { crate::text_tracks::Made::Whole });
                    if !connected && arena.get(id).is_some_and(|n| n.is_html_named("select")) {
                        self.steps.push((id, Vec::new(), BUILT_SELECT));
                    } else if connected && select_node(arena, id, true) {
                        self.paused = Some(Pause::Select(id, true));
                    }
                }
                OP_FORM => {
                    let el = self.node(int(ops.next())?)?;
                    let [form, place, other] = [int(ops.next())?, int(ops.next())?, int(ops.next())?].map(|n| self.nodes.get(n as usize).copied().flatten());
                    let arena = crate::dom::realm(scope, self.cid);
                    // (…"the intended parent is in the same tree as the element pointed to by the form element pointer", which a
                    // script may have parted, or the sanitizer taken out of it)
                    let parent = place.filter(|&p| arena.parent_of(p).is_some()).or(other);
                    let parent = parent.map(|parent| self.redirections.of(Location { parent, before: None }).map_or(parent, |to| to.parent));
                    let form = form.filter(|&f| parent.is_some_and(|p| arena.root_of(p) == arena.root_of(f)));
                    let associated = form.is_some() && arena.get(el).is_some_and(|n| n.ns == web_atoms::ns!(html) && FORM_ASSOCIATED.contains(&&*n.local_name) && (n.plain_attr("form").is_none() || n.is_html_named("img")));
                    if associated {
                        crate::dom::realm(scope, self.cid).set_parser_form_owner(el, form);
                    }
                }
                OP_SELECTED_CONTENT => {
                    int(ops.next())?;
                }
                OP_TEXT_LINE => {
                    let (id, line) = (self.node(int(ops.next())?)?, int(ops.next())?);
                    crate::dom::realm(scope, self.cid).text_lines.insert(id, line as u32);
                }
                OP_HANDLER_LINE => {
                    let (id, line, name) = (self.node(int(ops.next())?)?, int(ops.next())?, string(ops.next())?);
                    crate::dom::realm(scope, self.cid).handler_lines.entry(id).or_default().push((name.to_owned(), line as u32));
                }
                OP_SCRIPT_END => {
                    let handle = int(ops.next())?;
                    if self.live.as_ref().is_some_and(|l| l.browsing_context) {
                        self.paused = Some(Pause::Script(handle));
                    }
                }
                OP_MALFORMED => self.paused = Some(Pause::Malformed),
                OP_TEMPLATE_FOR_DUE => self.paused = self.live.as_ref().filter(|l| l.browsing_context).map(|_| Pause::Connect),
                OP_TEMPLATE_FOR => {
                    let (handle, body) = (int(ops.next())?, int(ops.next())?);
                    let element = self.node(handle)?;
                    if self.unkept.action(element) == Action::Keep {
                        self.template_for = Some(TemplateFor { handle, element, body: self.node(body).filter(|_| body != 0) });
                    }
                }
                OP_SCRIPT_STARTED | OP_DUPLICATE_ATTRIBUTES => {
                    let id = self.node(int(ops.next())?)?;
                    if let Some(n) = crate::dom::realm(scope, self.cid).get_mut_quietly(id) {
                        n.script_flags |= match op {
                            // (…told twice of a fragment's: as it is made, and as the text ends before its end tag)
                            OP_SCRIPT_STARTED if n.script_flags & crate::script::SCRIPT_ALREADY_STARTED != 0 => crate::script::SCRIPT_UNCLOSED,
                            // (…a streamed fragment's as any live parse's: `script_made`)
                            OP_SCRIPT_STARTED if self.live.is_some() && n.script_flags & crate::script::SCRIPT_NOT_FORCE_ASYNC == 0 => 0,
                            OP_SCRIPT_STARTED => crate::script::SCRIPT_ALREADY_STARTED | crate::script::SCRIPT_NOT_FORCE_ASYNC,
                            _ => crate::script::SCRIPT_DUPLICATE_ATTRIBUTES,
                        };
                    }
                }
                // (…a document's doctype and mode — none in a fragment parse — and no declarative shadow root)
                // (…appended whatever the document holds already — a doctype a script appended before a `document.write` of
                // another: HTML §13.2.6.4.1 "append a DocumentType node", with no check, as Firefox does; Chrome keeps one)
                OP_DOCTYPE => {
                    let (name, public, system) = (string(ops.next())?, string(ops.next())?, string(ops.next())?);
                    let doc = self.node(0)?;
                    let ids = Some(Box::new((self.standins.units(&public), self.standins.units(&system))));
                    let dt = self.make(scope, crate::dom::NodeData { doctype_ids: ids, ..crate::dom::NodeData::of_kind(crate::dom::NodeKind::Other, self.standins.units(&name)) });
                    self.insert(scope, doc, dt, None);
                }
                OP_QUIRKS => {
                    let mode = int(ops.next())?.unsigned_abs();
                    if let Some(doc) = self.doc.and_then(|d| crate::node_handle::nid_of(scope, d.into())) {
                        crate::dom::dom(scope).arena.document_states.set_mode(doc, mode);
                    }
                }
                // (…a declarative shadow root attached to its host — the template not inserted, the root what its
                // contents go into — or, where the host takes none, or isn't there to take it, or a sanitizer's configuration
                // leaves the template or its `shadowrootmode` out, the template inserted, its contents theirs, or a patch where
                // it has a `for`: whatwg/html#13075, where HTML's text has it inserted with no regard to that)
                OP_SHADOW_ROOT => {
                    let (host, template, root, parent) = (self.node(int(ops.next())?)?, self.node(int(ops.next())?)?, int(ops.next())?, int(ops.next())?);
                    let kept = [host, template].iter().all(|&n| self.unkept.action(n) == Action::Keep);
                    let asks = kept && crate::dom::realm(scope, self.cid).get(template).is_some_and(|n| n.plain_attr("shadowrootmode").is_some());
                    let into = match asks.then(|| self.attach_shadow(scope, host, template)).flatten() {
                        Some(shadow) => {
                            self.unkept.inherit(shadow, host);
                            // (…the template in no tree, its customized built-in element upgraded all the same)
                            if let Some(live) = self.live.as_mut().filter(|l| l.streamed.is_some() && l.ce_defined) {
                                live.inserted.push(template);
                            }
                            if self.live.is_none() {
                                self.shadows.push(shadow);
                            }
                            shadow
                        }
                        None => {
                            let parent = self.node(parent)?;
                            self.insert_at(scope, parent, template, None);
                            crate::dom::realm(scope, self.cid).get(template).and_then(|n| n.template_content)?
                        }
                    };
                    self.set(root, into);
                }
                _ => return None,
            }
        }
        Some(ops)
    }
}

// __dom.htmlParseFragment(html, wellFormed, contextNid, document, declarative, registry, registryObject, sanitizer, runScripts) -> [count, nodes…, element, names, flags, …]: HTML's fragment parsing algorithm in the context of an
// element (none: a body), built by the engine — the nodes
// in `document`, those in template contents in its inert template document — and answered as the parse's top-level nodes, out
// of any parent, then the elements the bindings have steps for (`BUILT_*`), each with the names of its attributes whose
// steps are theirs (undefined for none). With `declarative` (setHTMLUnsafe's), the declarative shadow roots the markup
// makes are attached; with a `registry` code (ce_reactions.rs: 0 none), the context's registry association, which every
// element made takes — `registryObject` the registry it names — and with a `sanitizer`, a configuration's text
// (sanitizer.rs), what that leaves of the markup. With `runScripts` its scripts run once they are inserted, else they are
// already started. [-1] for a parse a panic wound down.
fn html_parse_fragment(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    parser_op(scope, None, &mut rv, &[-1], |scope, rv| {
        let mut standins = StandIns::default();
        let well_formed = args.get(1).boolean_value(scope);
        let html = parser_text(scope, args.get(0), well_formed, &mut standins);
        let context = crate::dom::nid_arg(scope, &args, 2);
        let context_doc = crate::node_handle::nid_of(scope, args.get(3));
        let cid = crate::dom::realm_id(scope);
        let tokenizer = fragment_tokenizer(crate::dom::realm(scope, cid), context, context_doc, args.get(4).is_true());
        // (…re-rooted in this scope, as the build's other handles are)
        let doc = v8::Local::<v8::Object>::try_from(args.get(3)).ok().map(|d| v8::Local::new(scope, d));
        let mut build = Build::new(cid, doc, vec![None, None, None]);
        build.contents_script = crate::script::SCRIPT_ALREADY_STARTED;
        let registry = args.get(5).uint32_value(scope).unwrap_or(0);
        let registry_object = v8::Local::<v8::Object>::try_from(args.get(6)).ok().map(|r| v8::Local::new(scope, r));
        build.registry = (registry != 0).then_some((registry, registry_object));
        build.images = true;
        build.context = context.filter(|&c| crate::dom::realm(scope, cid).is_element(c));
        build.standins = standins;
        let held = sanitizer_of(scope, args.get(7));
        let document = build.fragment_document(scope);
        // (…the root before the rest where a configuration takes some of that out, which has no say in it)
        if held.is_some() && build.take(scope, tokenizer.sink.sink().taken().into_iter(), None).is_none() {
            return;
        }
        if build.parse(scope, tokenizer, html, rules_of(&held).as_ref()).is_none() {
            return;
        }
        build.finish(scope, None);
        if args.get(8).is_true() {
            build.scripts_to_run(scope);
        }
        // (…the parse's nodes: the children of its root, taken out of it)
        let root = build.first_child(scope, document);
        let tops = root.map_or_else(Vec::new, |root| build.detached_children(scope, root));
        if let Some(out) = build.answer(scope, &tops) {
            rv.set(v8::Array::new_with_elements(scope, &out).into());
        }
    });
}

// __dom.htmlParseDocument(html, wellFormed, document, sanitizer) -> [0, element, names, flags, …] ([-2] for a parse a panic wound
// down): HTML's parse of a whole document no script runs in (DOMParser's, scripting off), built by the engine into
// `document` (empty) as a fragment parse is (`htmlParseFragment`) — its doctype and its mode too, and where it allows
// them its declarative shadow roots, and what a `sanitizer` leaves of it — answered as the elements the bindings have steps for.
fn html_parse_document(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    parser_op(scope, None, &mut rv, &[-2], |scope, rv| {
        let mut standins = StandIns::default();
        let well_formed = args.get(1).boolean_value(scope);
        let html = parser_text(scope, args.get(0), well_formed, &mut standins);
        let Some(document) = crate::node_handle::nid_of(scope, args.get(2)) else { return };
        let opts = TreeBuilderOpts { scripting_enabled: false, ..Default::default() };
        let declarative = crate::dom::dom(scope).arena.document_states.flag(document, ALLOWS_DECLARATIVE);
        let tokenizer = Tokenizer::new(TreeConstruction(TreeBuilder::new(Sink::new(None, false, declarative, false), opts)), TokenizerOpts { discard_bom: false, ..Default::default() });
        let cid = crate::dom::realm_id(scope);
        let doc = v8::Local::<v8::Object>::try_from(args.get(2)).ok().map(|d| v8::Local::new(scope, d));
        let held = sanitizer_of(scope, args.get(3));
        let mut build = Build::new(cid, doc, vec![Some(document), None, None]);
        build.standins = standins;
        if build.parse(scope, tokenizer, html, rules_of(&held).as_ref()).is_none() {
            return;
        }
        build.finish(scope, Some(document));
        if let Some(out) = build.answer(scope, &[]) {
            rv.set(v8::Array::new_with_elements(scope, &out).into());
        }
    });
}

// The configuration the bindings hand a parse, by its text: none where they hand none.
pub(crate) fn sanitizer_of(scope: &mut v8::PinScope<'_, '_>, text: v8::Local<'_, v8::Value>) -> Option<std::rc::Rc<crate::sanitizer::Held>> {
    let held = |text: &str| crate::sanitizer::Held::of(text);
    // (…a text of no configuration, which the bindings have none of, sanitizing all the same)
    text.is_string().then(|| held(&text.to_rust_string_lossy(scope)).or_else(|| held("default")))?
}
// …as a build asks it.
fn rules_of(held: &Option<std::rc::Rc<crate::sanitizer::Held>>) -> Option<Rules<'_>> {
    held.as_ref().map(|h| Rules::of(&h.config))
}

// A document mode as `htmlParse` numbers it.
fn quirks_mode(code: Option<i32>) -> QuirksMode {
    match code {
        Some(2) => QuirksMode::Quirks,
        Some(1) => QuirksMode::LimitedQuirks,
        _ => QuirksMode::NoQuirks,
    }
}

impl<'s> Build<'s> {
    pub(crate) fn new(cid: i32, doc: Option<v8::Local<'s, v8::Object>>, nodes: Vec<Option<crate::dom::NodeId>>) -> Build<'s> {
        Build {
            cid,
            maker: cid,
            doc,
            template_doc: None,
            nodes,
            redirections: Redirections::default(),
            unkept: Unkept::default(),
            held: Vec::new(),
            in_contents: rustc_hash::FxHashSet::default(),
            contents: Vec::new(),
            shadows: Vec::new(),
            steps: Vec::new(),
            contents_script: 0,
            live: None,
            registry: None,
            paused: None,
            patched_script: None,
            template_for: None,
            patches: Vec::new(),
            patching: None,
            context: None,
            images: false,
            standins: StandIns::default(),
        }
    }
    // The document of a fragment parse, which its root `<html>` goes into.
    fn fragment_document(&mut self, scope: &mut v8::PinScope<'s, '_>) -> crate::dom::NodeId {
        let document = self.make(scope, crate::dom::NodeData::of_kind(crate::dom::NodeKind::Fragment, Vec::new()));
        self.set(0, document);
        document
    }
    fn first_child(&self, scope: &mut v8::PinScope<'s, '_>, parent: crate::dom::NodeId) -> Option<crate::dom::NodeId> {
        crate::dom::realm(scope, self.cid).get(parent).and_then(|n| n.children.first().copied())
    }
    // …that root, which `tokenizer` has made before any of the markup: no configuration's to take out.
    fn fragment_root(&mut self, scope: &mut v8::PinScope<'s, '_>, tokenizer: &Tokenizer<TreeConstruction>) -> Option<crate::dom::NodeId> {
        let document = self.fragment_document(scope);
        self.take(scope, tokenizer.sink.sink().taken().into_iter(), None)?;
        self.first_child(scope, document)
    }
    // `html` parsed to its end and built, as `rules` have it — a fragment's or a scriptless document's: no script runs anywhere —
    // stopping past the start tag of each `<template for>`, which patches what came before it.
    fn parse(&mut self, scope: &mut v8::PinScope<'s, '_>, tokenizer: Tokenizer<TreeConstruction>, html: String, rules: Option<&Rules<'_>>) -> Option<()> {
        let input = BufferQueue::default();
        input.push_back(StrTendril::from(html));
        while let TokenizerResult::Script(_) | TokenizerResult::EncodingIndicator(_) = tokenizer.feed(&input) {
            if tokenizer.sink.sink().template_for.take().is_some() {
                self.take(scope, tokenizer.sink.sink().taken().into_iter(), rules)?;
                if let Some(place) = self.patching.take() {
                    tokenizer.sink.patching(&place);
                }
            }
        }
        tokenizer.end();
        let sink = tokenizer.sink.sink();
        let more = sink.nodes.borrow().len().saturating_sub(self.nodes.len());
        self.nodes.reserve(more);
        self.held.reserve(more);
        self.take(scope, sink.taken().into_iter(), rules)?;
        Some(())
    }
    // The insertion steps of the engine's own over what no later insertion runs them for — a document's children, every
    // template's contents (a fragment's top-level nodes have theirs as they are inserted): its radio buttons' (a group's
    // last checked one the one left checked, as each insertion in turn left it: dom.rs `insertion_steps`), and its
    // shadow trees' slots'.
    pub(crate) fn finish(&mut self, scope: &mut v8::PinScope<'s, '_>, document: Option<crate::dom::NodeId>) {
        let arena = crate::dom::realm(scope, self.cid);
        let mut roots: Vec<crate::dom::NodeId> = document.and_then(|d| arena.get(d)).map_or_else(Vec::new, |n| n.children.to_vec());
        for &c in &self.contents {
            roots.extend(arena.get(c).map_or(&[][..], |n| &n.children[..]).iter().copied());
        }
        arena.element_insertion_steps(&roots);
        // (…and the slots of each shadow tree it attached assigned, as the insertions into a live one assign them)
        for &shadow in &self.shadows {
            crate::dom::assign_slots_in(scope, self.cid, Some(shadow), &[]);
        }
    }
    // The children of `parent`, a fragment parse's root, taken out of it: the nodes it answers.
    pub(crate) fn detached_children(&self, scope: &mut v8::PinScope<'s, '_>, parent: crate::dom::NodeId) -> Vec<crate::dom::NodeId> {
        let arena = crate::dom::realm(scope, self.cid);
        let children = arena.get(parent).map_or_else(Vec::new, |n| n.children.to_vec());
        arena.detach_all(&children);
        children
    }
    // The tree it built a change of the tree's, which its memos key on — no settle generation's: the parser's mutations are
    // silent — whether the build went to its end or stopped at a node factory that threw, having put nodes in.
    pub(crate) fn built_tree(&self, scope: &mut v8::PinScope<'s, '_>) {
        let generations = &crate::dom::realm(scope, self.cid).generations;
        generations.bump(crate::dom::GEN_TREE);
        generations.bump(crate::dom::GEN_NODES);
    }
    // What the page is handed: the count of `tops` and their objects, then each element the bindings have steps for,
    // the names of its attributes whose steps are theirs and its flags — an element with an id, autofocus or an
    // `open` given its insertion steps too (`BUILT_INSERTED`), a fragment's image elements their update (`BUILT_IMAGE`).
    // None past a node factory that threw: its exception is what the op ends with.
    pub(crate) fn answer(&mut self, scope: &mut v8::PinScope<'s, '_>, tops: &[crate::dom::NodeId]) -> Option<Vec<v8::Local<'s, v8::Value>>> {
        self.built_tree(scope);
        // (…none of what the sanitizer took out, but as it moves out of there)
        if !self.unkept.is_empty() {
            let steps = std::mem::take(&mut self.unkept.steps).into_iter().chain(std::mem::take(&mut self.steps));
            (self.unkept.steps, self.steps) = steps.partition(|(id, ..)| self.unkept.inert.contains(id));
        }
        if self.images {
            let arena = crate::dom::realm(scope, self.cid);
            let images: Vec<crate::dom::NodeId> = tops.iter().flat_map(|&t| arena.shadow_including_elements(t, crate::image_requests::is_image_element)).collect();
            // (…each the last entry it has, as `flag` finds it — by an index, not a search per image)
            let mut at: rustc_hash::FxHashMap<crate::dom::NodeId, usize> = self.steps.iter().enumerate().map(|(k, (id, ..))| (*id, k)).collect();
            for id in images {
                match at.get(&id) {
                    Some(&k) => self.steps[k].2 |= BUILT_IMAGE,
                    None => {
                        at.insert(id, self.steps.len());
                        self.steps.push((id, Vec::new(), BUILT_IMAGE));
                    }
                }
            }
        }
        for (_, names, flags) in self.steps.iter_mut() {
            if names.iter().any(|n| matches!(n.as_str(), "id" | "autofocus" | "open")) {
                *flags |= BUILT_INSERTED;
            }
            names.retain(|n| n != "autofocus");
        }
        let mut out: Vec<v8::Local<'s, v8::Value>> = Vec::with_capacity(1 + tops.len() + 3 * self.steps.len());
        out.push(v8::Integer::new_from_unsigned(scope, tops.len() as u32).into());
        let nodes = v8::Local::<v8::Array>::try_from(crate::dom::nodes_value(scope, self.cid, tops)).ok()?;
        if crate::dom::factory_threw(scope) {
            return None;
        }
        for i in 0..tops.len() as u32 {
            out.push(nodes.get_index(scope, i).unwrap_or_else(|| v8::null(scope).into()));
        }
        let ids: Vec<crate::dom::NodeId> = self.steps.iter().map(|(id, ..)| *id).collect();
        let elements = v8::Local::<v8::Array>::try_from(crate::dom::nodes_value(scope, self.cid, &ids)).ok()?;
        if crate::dom::factory_threw(scope) {
            return None;
        }
        for (k, (_, names, flags)) in self.steps.iter().enumerate() {
            out.push(elements.get_index(scope, k as u32).unwrap_or_else(|| v8::null(scope).into()));
            out.push(crate::cloning::names_value(scope, names));
            out.push(v8::Integer::new_from_unsigned(scope, *flags).into());
        }
        // (…and what its elements' `style` attributes violated reported)
        crate::csp::flush(scope, self.cid);
        crate::text_tracks::settle(scope);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::{DocumentLines, Parses, MAX_PARSE_ID};

    // A parse's number wraps within what the bindings' answers carry of it, past 0, which is none.
    #[test]
    fn parse_numbers_wrap_within_their_field() {
        let mut all = Parses { next: MAX_PARSE_ID - 1, ..Default::default() };
        assert_eq!(all.next_id(), MAX_PARSE_ID);
        assert_eq!(all.next_id(), 1);
        assert_eq!(all.next_id(), 2);
    }

    // The breaks of written text as html5ever counts them: an LF, a CR and a CR LF one each — a CR LF split between two
    // writes one too.
    #[test]
    fn counts_written_breaks_as_the_tokenizer_does() {
        let lines = DocumentLines::new();
        lines.write("a\nb\r\nc\rd");
        assert_eq!(lines.written.get(), 3);
        lines.write("<p>\r");
        lines.write("\n</p>");
        assert_eq!(lines.written.get(), 4);
    }
}

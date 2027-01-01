// A namespace-aware XML / XHTML parser — DOMParser's and XHR's XML documents, and the XML fragment parsing algorithm
// (`innerHTML` and its kin in an XML document). Unlike the HTML parser it honours `<tag/>` on any element, keeps the case
// of tag and attribute names, makes processing instructions and CDATA sections real nodes, resolves namespaces from the
// in-scope `xmlns` / `xmlns:foo` declarations, and parses a `<script>` / `<style>` body as markup. It is not a validating
// parser (xml_dtd.rs): of a DOCTYPE it takes the entities its internal subset declares — in text, their replacement text
// parsed as markup in the scope there — and the attributes an element has by default.
//
// Its steps (`parse_into`) are html_parse.rs's, which its `Build` takes to build the nodes: at once — DOMParser's document,
// a fragment (`xmlBuild`) — or, a document's that loads, script by script, as an HTML one's (`xmlParse`). A source that is
// not well-formed makes a fragment's SyntaxError; a document's steps then go as far as its first error, and leave a
// `<parsererror>` in place of what they made, as Firefox does (Chrome puts it beside that).

use std::collections::HashMap;

use crate::dom::{nid_arg, NodeData, NodeKind};
use crate::html_parse::{
    Build, Operand, OP_APPEND, OP_APPEND_TEXT, OP_CDATA, OP_COMMENT, OP_DOCTYPE, OP_MALFORMED, OP_PI, OP_POP, OP_SCRIPT_END, OP_TEXT_LINE, OP_XML_ELEMENT,
};
use crate::xml_dtd::{doctype, is_reserved_target, xml_declaration, Entities, Reference};

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";
const SVG_NS: &str = "http://www.w3.org/2000/svg";

pub(crate) type Units = Vec<u16>;
// The in-scope namespace declarations: prefix (empty: the default) → namespace (None: undeclared by an empty value).
type Scope = HashMap<Units, Option<Units>>;

pub(crate) fn units(s: &str) -> Units {
    s.encode_utf16().collect()
}

fn string(u: &[u16]) -> Operand {
    Operand::Str(String::from_utf16_lossy(u))
}

// The steps made so far, and the handle the next node takes (0 the document or the fragment, 1 and 2 an HTML fragment's).
struct Steps {
    ops: Vec<Operand>,
    next: i32,
}

impl Steps {
    fn new() -> Steps {
        Steps { ops: Vec::new(), next: 3 }
    }
    fn handle(&mut self) -> i32 {
        let handle = self.next;
        self.next += 1;
        handle
    }
    fn int(&mut self, items: &[i32]) {
        self.ops.extend(items.iter().copied().map(Operand::Int));
    }
    // A node of `op`'s kind, its operands `texts`, put last in `parent`.
    fn node(&mut self, op: i32, parent: i32, texts: &[&[u16]]) {
        let handle = self.handle();
        self.int(&[op, handle]);
        self.ops.extend(texts.iter().map(|t| string(t)));
        self.int(&[OP_APPEND, parent, handle]);
    }
}

// XML's white space (XML 1.0 §2.3 S).
pub(crate) fn is_ws(c: u16) -> bool {
    matches!(c, 0x20 | 0x09 | 0x0A | 0x0D)
}
// …and the characters it has (§2.2 Char).
pub(crate) fn is_xml_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{FFFD}' | '\u{10000}'..)
}
// XML's name productions (XML 1.0 §2.3 NameStartChar / NameChar, Namespaces §3 NCName: no colon) — a lone surrogate in
// none.
fn is_name_start(c: char) -> bool {
    matches!(c, 'A'..='Z' | '_' | 'a'..='z' | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}' | '\u{2070}'..='\u{218F}'
        | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}'
        | '\u{10000}'..='\u{EFFFF}')
}
pub(crate) fn is_name_char(c: char) -> bool {
    is_name_start(c) || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}
// XML's Name production (XML 1.0 §2.3): NCName's characters and `:` too — a processing instruction's target, a
// pseudo-attribute's name.
pub(crate) fn is_xml_name(s: &[u16]) -> bool {
    let mut chars = char::decode_utf16(s.iter().copied());
    matches!(chars.next(), Some(Ok(c)) if c == ':' || is_name_start(c)) && chars.all(|c| c.is_ok_and(|c| c == ':' || is_name_char(c)))
}
pub(crate) fn is_nc_name(s: &[u16]) -> bool {
    let mut chars = char::decode_utf16(s.iter().copied());
    matches!(chars.next(), Some(Ok(c)) if is_name_start(c)) && chars.all(|c| c.is_ok_and(is_name_char))
}
pub(crate) fn is_q_name(s: &[u16]) -> bool {
    match s.iter().position(|&c| c == u16::from(b':')) {
        None => is_nc_name(s),
        Some(colon) => is_nc_name(&s[..colon]) && is_nc_name(&s[colon + 1..]),
    }
}
pub(crate) fn starts_with(s: &[u16], at: usize, prefix: &str) -> bool {
    s.get(at..).is_some_and(|s| s.len() >= prefix.len() && prefix.bytes().zip(s).all(|(p, &c)| c == u16::from(p)))
}
pub(crate) fn find(s: &[u16], from: usize, needle: &str) -> Option<usize> {
    (from..=s.len().saturating_sub(needle.len())).find(|&i| starts_with(s, i, needle))
}
fn find_unit(s: &[u16], from: usize, c: u8) -> Option<usize> {
    s.get(from..)?.iter().position(|&u| u == u16::from(c)).map(|p| p + from)
}

// A start tag's inside (`name attr="v" …`): its name and its attributes, their values as `entities` reads them;
// None where its attributes are not well-formed (a name missing or given twice, no white space before one, a value missing
// or unquoted, a quote unclosed).
fn parse_tag(inner: &[u16], entities: &Entities) -> Option<(Units, Vec<(Units, Units)>)> {
    let skip_ws = |i: usize| i + inner[i..].iter().take_while(|&&c| is_ws(c)).count();
    let mut i = inner.iter().position(|&c| is_ws(c)).unwrap_or(inner.len());
    let name = inner[..i].to_vec();
    let mut attrs: Vec<(Units, Units)> = Vec::new();
    loop {
        let start = skip_ws(i);
        if start == inner.len() {
            return Some((name, attrs));
        }
        let end = start + inner[start..].iter().position(|&c| is_ws(c) || c == u16::from(b'='))?;
        let attr_name = inner[start..end].to_vec();
        let equals = skip_ws(end);
        if start == i || attrs.iter().any(|(a, _)| *a == attr_name) || inner.get(equals) != Some(&u16::from(b'=')) {
            return None;
        }
        let open = skip_ws(equals + 1);
        let &quote = inner.get(open).filter(|&&q| q == u16::from(b'"') || q == u16::from(b'\''))?;
        let close = open + 1 + inner[open + 1..].iter().position(|&c| c == quote)?;
        let mut value = Units::new();
        if !entities.attribute_value(&inner[open + 1..close], &mut value) {
            return None;
        }
        attrs.push((attr_name, value));
        i = close + 1;
    }
}

// The `>` that ends the tag whose `<` is at `lt`, past any in a quoted value.
fn tag_end(s: &[u16], lt: usize) -> Option<usize> {
    let mut quote: Option<u16> = None;
    for (i, &c) in s.iter().enumerate().skip(lt + 1) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == u16::from(b'"') || c == u16::from(b'\'') => quote = Some(c),
            None if c == u16::from(b'>') => return Some(i),
            None => {}
        }
    }
    None
}

// An open element: its handle, the one its children go into — a template's contents' — its qualified name, and whether it
// is a script.
struct Open {
    handle: i32,
    into: i32,
    name: Units,
    script: bool,
}

// The parser's state for one source: the steps it makes, the open elements and their scopes, the entities it can refer to,
// whether the source is not well-formed, whether it stands alone (its XML declaration's word), whether it had a doctype, and how many elements are at the top.
struct Parser<'a> {
    steps: &'a mut Steps,
    fragment: bool,
    standalone: bool,
    open: Vec<Open>,
    scopes: Vec<Scope>,
    entities: Entities,
    err: bool,
    doctype: bool,
    roots: u32,
    // (…the line of the last script, and where that was: the next one's counted from there)
    line: (usize, usize),
    // (…where the top level's nodes go: an entity's replacement text, into the node it is referred in)
    top: i32,
}

impl Parser<'_> {
    fn parent(&self) -> i32 {
        self.open.last().map_or(self.top, |o| o.into)
    }
    // Whether it is at a document's top level, where there is no text, and no element but the one.
    fn outside(&self) -> bool {
        !self.fragment && self.open.is_empty()
    }
    // An element's end: popped, and a script's the parse stops at.
    fn close(&mut self, element: &Open) {
        self.steps.int(&[OP_POP, element.handle]);
        if element.script {
            self.steps.int(&[OP_SCRIPT_END, element.handle]);
        }
    }

    // A run of character data: its references replaced, a declared entity's by its replacement text parsed as markup in the
    // scope here — a fragment, which a malformed one makes not well-formed. (Nor has text a `]]>`: XML 1.0 §2.4.)
    fn chars(&mut self, text: &[u16]) {
        self.err |= find(text, 0, "]]>").is_some();
        let mut run = Units::new();
        let mut rest = text;
        while let (Some(at), false) = (rest.iter().position(|&c| c == u16::from(b'&')), self.err) {
            run.extend(&rest[..at]);
            rest = &rest[at + 1..];
            let Some((reference, len)) = self.entities.reference(rest) else {
                self.err = true;
                break;
            };
            rest = &rest[len..];
            match reference {
                Reference::Text(text) => run.extend(text),
                Reference::Entity(name) => {
                    self.text_node(&std::mem::take(&mut run));
                    let scope = self.scopes.last().cloned().unwrap_or_default();
                    let parent = self.parent();
                    self.err |= !self.entities.expand(&name).is_some_and(|(text, inner)| parse_into(&text, self.steps, scope, inner, true, parent));
                }
                // (…one not read: nothing in its place)
                Reference::External => {}
            }
        }
        if !self.err {
            run.extend(rest);
        }
        self.text_node(&run);
    }
    fn text_node(&mut self, text: &[u16]) {
        if text.is_empty() {
            return;
        }
        let parent = self.parent();
        self.steps.int(&[OP_APPEND_TEXT, parent]);
        self.steps.ops.push(string(text));
    }
}

// Parse the source `src` into `steps`, as `parse_into` does, its line ends made line feeds (XML 1.0 §2.11) — up to the first
// character XML has not, a lone surrogate among them. (…a byte order mark before a document's is no part of it: §4.3.3)
fn parse_source(src: &[u16], steps: &mut Steps, scope: Scope, fragment: bool) -> bool {
    let src = src.strip_prefix(&[0xFEFF]).filter(|_| !fragment).unwrap_or(src);
    let mut lines = Units::with_capacity(src.len());
    for (i, &c) in src.iter().enumerate() {
        match c {
            0x0D => lines.push(0x0A),
            0x0A if i > 0 && src[i - 1] == 0x0D => {}
            _ => lines.push(c),
        }
    }
    let mut valid = 0;
    for c in char::decode_utf16(lines.iter().copied()) {
        match c {
            Ok(c) if is_xml_char(c) => valid += c.len_utf16(),
            _ => break,
        }
    }
    parse_into(&lines[..valid], steps, scope, Entities::default(), fragment, 0) && valid == lines.len()
}

// Parse `src` into `steps` — its top-level nodes into `top` — in the namespace scope `scope`, its references to
// `entities`: as a document, or a fragment (its top level may hold text and more than one element). Whether it is
// well-formed: where it is not, its steps go up to the token of its first error.
fn parse_into(src: &[u16], steps: &mut Steps, scope: Scope, entities: Entities, fragment: bool, top: i32) -> bool {
    let mut p = Parser { steps, fragment, standalone: false, open: Vec::new(), scopes: vec![scope], entities, err: false, doctype: false, roots: 0, line: (1, 0), top };
    let s = src;
    let n = s.len();
    let mut i = 0;
    while i < n && !p.err {
        if s[i] != u16::from(b'<') {
            let j = find_unit(s, i, b'<').unwrap_or(n);
            let text = &s[i..j];
            // (…the white space around the document element is no node)
            if !p.outside() || text.iter().any(|&c| !is_ws(c)) {
                p.err |= p.outside();
                p.chars(text);
            }
            i = j;
            continue;
        }
        if starts_with(s, i, "<!--") {
            let end = find(s, i + 4, "-->");
            let parent = p.parent();
            p.steps.node(OP_COMMENT, parent, &[&s[i + 4..end.unwrap_or(n)]]);
            // (…nor has a comment a `--`: XML 1.0 §2.5)
            p.err |= end.is_none_or(|e| find(&s[..e + 1], i + 4, "--").is_some());
            i = end.map_or(n, |e| e + 3);
        } else if starts_with(s, i, "<![CDATA[") {
            let end = find(s, i + 9, "]]>");
            let parent = p.parent();
            p.steps.node(OP_CDATA, parent, &[&s[i + 9..end.unwrap_or(n)]]);
            p.err |= end.is_none() || p.outside();
            i = end.map_or(n, |e| e + 3);
        } else if starts_with(s, i, "<!") {
            // (…a DOCTYPE, before the document element: the only `<!…>` content may hold besides those two)
            let allowed = p.outside() && p.roots == 0 && !std::mem::replace(&mut p.doctype, true);
            let Some(declared) = allowed.then(|| doctype(s, i, p.standalone, &mut p.entities)).flatten() else {
                p.err = true;
                break;
            };
            p.steps.int(&[OP_DOCTYPE]);
            p.steps.ops.extend([declared.name, declared.public, declared.system].iter().map(|t| string(t)));
            i = declared.end;
        } else if s.get(i + 1) == Some(&u16::from(b'?')) {
            let (start, end) = (i, find(s, i + 2, "?>"));
            let raw = &s[i + 2..end.unwrap_or(n)];
            i = end.map_or(n, |e| e + 2);
            let target_end = raw.iter().position(|&c| is_ws(c)).unwrap_or(raw.len());
            let target = &raw[..target_end];
            if target == units("xml") {
                // (…the XML declaration, no processing instruction: there is none but at a document's beginning)
                match xml_declaration(&raw[target_end..]).filter(|_| p.outside() && start == 0) {
                    Some(standalone) => p.standalone = standalone,
                    None => p.err = true,
                }
            } else if is_nc_name(target) && !is_reserved_target(target) {
                let data_start = target_end + raw[target_end..].iter().take_while(|&&c| is_ws(c)).count();
                let parent = p.parent();
                p.steps.node(OP_PI, parent, &[target, &raw[data_start..]]);
            } else {
                p.err = true;
            }
            p.err |= end.is_none();
        } else if s.get(i + 1) == Some(&u16::from(b'/')) {
            let end = find_unit(s, i, b'>');
            let raw = &s[i + 2..end.unwrap_or(n)];
            let trimmed_end = raw.len() - raw.iter().rev().take_while(|&&c| is_ws(c)).count();
            let end_name = &raw[..trimmed_end];
            // (…unterminated, white space before the name, or no name; trailing white space is allowed)
            if end.is_none() || raw.first().is_some_and(|&c| is_ws(c)) || end_name.is_empty() {
                p.err = true;
                break;
            }
            match p.open.pop() {
                Some(open) if end_name == &open.name[..] => {
                    p.close(&open);
                    p.scopes.pop();
                }
                _ => p.err = true,
            }
            i = end.map_or(n, |e| e + 1);
        } else {
            let Some(end) = tag_end(s, i) else {
                p.err = true;
                break;
            };
            let mut inner = &s[i + 1..end];
            let self_close = inner.last() == Some(&u16::from(b'/'));
            if self_close {
                inner = &inner[..inner.len() - 1];
            }
            let Some((name, mut attrs)) = parse_tag(inner, &p.entities).filter(|(name, _)| is_q_name(name)) else {
                p.err = true;
                break;
            };
            i = end + 1;
            p.entities.declared_attributes(&name, &mut attrs);
            // (…this element's scope: its parent's and its own declarations — all of them first, as their order on the
            // element does not matter to which prefix an attribute has)
            let mut scope = p.scopes.last().cloned().unwrap_or_default();
            for (an, av) in &attrs {
                // (…`xml` and its namespace are each other's alone, and `xmlns`'s is no prefix's: Namespaces §3)
                let reserved = *av == units(XML_NS) || *av == units(XMLNS_NS);
                if an == &units("xmlns") {
                    p.err |= reserved;
                    scope.insert(Vec::new(), (!av.is_empty()).then(|| av.clone()));
                } else if let Some(prefix) = an.strip_prefix(&units("xmlns:")[..]) {
                    let xml = prefix == units("xml") && *av == units(XML_NS);
                    p.err |= !is_nc_name(prefix) || prefix == units("xmlns") || av.is_empty() || (reserved || prefix == units("xml")) && !xml;
                    scope.insert(prefix.to_vec(), Some(av.clone()));
                }
            }
            // (…each attribute's namespace — an `xmlns` one's, or the one its prefix is declared for — and local name, no two
            // the same: Namespaces §6.3)
            let mut names: Vec<(Units, Units)> = Vec::new();
            for (an, _) in &attrs {
                let colon = an.iter().position(|&c| c == u16::from(b':'));
                let (prefix, local) = colon.map_or((&[][..], &an[..]), |c| (&an[..c], &an[c + 1..]));
                let ns = if prefix == units("xmlns") || an == &units("xmlns") {
                    Some(units(XMLNS_NS))
                } else if prefix.is_empty() {
                    Some(Units::new())
                } else {
                    scope.get(prefix).cloned().flatten()
                };
                let expanded = (ns.unwrap_or_default(), local.to_vec());
                p.err |= !is_q_name(an) || colon.is_some() && (expanded.0.is_empty() || names.contains(&expanded));
                names.push(expanded);
            }
            let colon = name.iter().position(|&c| c == u16::from(b':'));
            let (prefix, local) = match colon {
                Some(c) => (Some(name[..c].to_vec()), name[c + 1..].to_vec()),
                None => (None, name.clone()),
            };
            if prefix.as_ref().is_some_and(|pfx| !scope.contains_key(pfx)) {
                p.err = true;
            }
            let ns = scope.get(prefix.as_deref().unwrap_or(&[])).cloned().flatten();
            // (…a second element at a document's top level: an XML document has one)
            if p.outside() {
                p.roots += 1;
                if p.roots > 1 {
                    p.err = true;
                }
            }
            if p.err {
                break;
            }
            let (parent, handle) = (p.parent(), p.steps.handle());
            let ns = ns.map_or_else(String::new, |ns| String::from_utf16_lossy(&ns));
            let script = local == units("script") && matches!(&*ns, XHTML_NS | SVG_NS);
            let ns_html = ns == XHTML_NS;
            let contents = if ns_html && local == units("template") { p.steps.handle() } else { 0 };
            p.steps.int(&[OP_XML_ELEMENT, handle]);
            p.steps.ops.extend([Operand::Str(ns), string(prefix.as_deref().unwrap_or(&[])), string(&local), Operand::Int(attrs.len() as i32)]);
            for ((an, av), (ans, al)) in attrs.iter().zip(&names) {
                p.steps.ops.extend([string(an), string(ans), string(al), string(av)]);
            }
            p.steps.int(&[contents, OP_APPEND, parent, handle]);
            if script || (ns_html && local == units("style")) {
                let (line, from) = p.line;
                p.line = (line + s[from..i].iter().filter(|&&c| c == u16::from(b'\n')).count(), i);
                p.steps.int(&[OP_TEXT_LINE, handle, p.line.0 as i32]);
            }
            let element = Open { handle, into: if contents != 0 { contents } else { handle }, name, script };
            if self_close {
                p.close(&element);
            } else {
                p.open.push(element);
                p.scopes.push(scope);
            }
        }
    }
    // (…an element left open, or a document of none)
    !p.err && p.open.is_empty() && (p.fragment || p.roots == 1)
}

// The in-scope namespace declarations of `context` — a fragment's context element, or a shadow root's host — its own
// and its ancestors' prefixes and `xmlns` / `xmlns:foo` declarations, the nearest winning, and where none declares the
// default, the context's own namespace (one `createElementNS` made carries no `xmlns`).
fn context_scope(arena: &crate::dom::RealmArena, context: crate::dom::NodeId) -> Scope {
    let mut scope = Scope::new();
    scope.insert(units("xml"), Some(units(XML_NS)));
    let start = arena.get(context).and_then(|n| n.host).unwrap_or(context);
    let mut chain = Vec::new();
    let mut at = Some(start);
    while let Some(id) = at.filter(|&id| arena.get(id).is_some_and(|n| n.kind == NodeKind::Element)) {
        chain.push(id);
        at = arena.parent_of(id);
    }
    for &id in chain.iter().rev() {
        let Some(n) = arena.get(id) else { continue };
        // (…an element's own prefix names its namespace, declared or not: `createElementNS('urn:x', 'c:e')`'s `c`)
        if let Some(prefix) = n.prefix.as_deref() {
            scope.insert(units(prefix), (!n.ns.is_empty()).then(|| units(&n.ns)));
        }
        // (…and a declaration is an attribute in the XMLNS namespace — `setAttribute('xmlns', …)` makes one in none,
        // which declares nothing — its value exactly)
        for (key, attr_ns, local) in &n.attr_ns {
            if attr_ns != XMLNS_NS {
                continue;
            }
            let value = n.get_attr(key).map(|v| n.get_attr_u16(key).map_or_else(|| units(v), <[u16]>::to_vec)).filter(|v| !v.is_empty());
            scope.insert(if local == "xmlns" { Vec::new() } else { units(local) }, value);
        }
    }
    if !scope.contains_key(&Vec::new()) {
        if let Some(n) = arena.get(start).filter(|n| n.kind == NodeKind::Element && !n.ns.is_empty()) {
            scope.insert(Vec::new(), Some(units(&n.ns)));
        }
    }
    scope
}

// The steps of a document of `src`. Where it is not well-formed, they are a `<parsererror>` element's, holding its text —
// after, where its scripts run (`loads`), those up to its first error, what they made taken out again (`OP_MALFORMED`).
fn document_steps(src: &[u16], loads: bool) -> Vec<Operand> {
    let mut steps = Steps::new();
    let scope = Scope::from([(units("xml"), Some(units(XML_NS)))]);
    if parse_source(src, &mut steps, scope, false) {
        return steps.ops;
    }
    if loads {
        steps.int(&[OP_MALFORMED]);
    } else {
        steps.ops.clear();
    }
    let handle = steps.handle();
    steps.int(&[OP_XML_ELEMENT, handle]);
    steps.ops.extend(["http://www.mozilla.org/newlayout/xml/parsererror.xml", "", "parsererror"].map(|s| Operand::Str(s.to_owned())));
    steps.int(&[0, 0, OP_APPEND, 0, handle, OP_APPEND_TEXT, handle]);
    steps.ops.push(Operand::Str("XML parsing error".to_owned()));
    steps.int(&[OP_POP, handle]);
    steps.ops
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "xmlBuild", xml_build);
    crate::dom::register(scope, ns, "xmlParse", xml_parse);
}

// __dom.xmlParse(source, docNid) -> the number of the XML document's parse: the document's active parser from now on, whose
// batches `htmlRunBuilt` builds, as an HTML document's (html_parse.rs `begin_xml_parse`).
fn xml_parse(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let src = crate::dom::utf16_arg(scope, args.get(0));
    let Some(doc) = nid_arg(scope, &args, 1) else { return };
    let cid = crate::dom::realm_id(scope);
    rv.set_uint32(crate::html_parse::begin_xml_parse(scope, cid, doc, document_steps(&src, true)));
}

// __dom.xmlBuild(source, contextNid, document) -> [count, nodes…, element, names, flags, …], or null where the source is
// a fragment's and not well-formed: the XML parse of `source` no script runs in built by the engine — a document's,
// `contextNid` -1, into `document` (empty); or a fragment's in that element's namespace scope, its top-level nodes answered
// out of any parent — every node in `document`, an XHTML `<template>`'s contents in its inert template document; then the
// elements the bindings have steps for (html_parse.rs `Build::answer`).
fn xml_build(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let src = crate::dom::utf16_arg(scope, args.get(0));
    let context = nid_arg(scope, &args, 1);
    let steps = match context {
        Some(c) => {
            let mut steps = Steps::new();
            let initial = context_scope(&crate::dom::dom(scope).arena, c);
            if !parse_source(&src, &mut steps, initial, true) {
                return rv.set_null();
            }
            steps.ops
        }
        None => document_steps(&src, false),
    };
    let Ok(doc) = v8::Local::<v8::Object>::try_from(args.get(2)) else { return };
    let Some(document) = crate::node_handle::nid_of(scope, doc.into()) else { return };
    let Some(cid) = crate::dom::dom(scope).arena.get(document).map(|n| n.realm) else { return };
    let doc = v8::Local::new(scope, doc);
    let mut build = Build::new(cid, Some(doc), Vec::new());
    let root = if context.is_some() {
        build.contents_script = crate::script::SCRIPT_ALREADY_STARTED;
        build.images = true;
        build.make(scope, NodeData::of_kind(NodeKind::Fragment, Vec::new()))
    } else {
        document
    };
    build.set(0, root);
    if build.take(scope, steps.into_iter(), None).is_none() {
        return;
    }
    build.finish(scope, context.is_none().then_some(document));
    let tops = if context.is_some() { build.detached_children(scope, root) } else { Vec::new() };
    if let Some(out) = build.answer(scope, &tops) {
        rv.set(v8::Array::new_with_elements(scope, &out).into());
    }
}

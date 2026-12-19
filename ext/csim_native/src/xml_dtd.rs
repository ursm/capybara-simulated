// What an XML document's prolog says of the rest of it (XML 1.0 §2.8 – §4.7): its XML declaration, and its document type
// declaration — its names and ids, and the declarations of its internal subset, every one held to its production, as a
// non-validating processor holds them (§5.1): the general entities its references name, the parameter entities of the
// subset's own, the attributes an element has by default and the ones whose values are tokens. No external entity is read,
// the external subset among them: after a reference to one, the entity and attribute-list declarations are not taken,
// unless the document stands alone.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::xml_parse::{find, is_name_char, is_nc_name, is_q_name, is_ws, is_xml_char, starts_with, units, Units};

// An entity a document type declaration declares: its replacement text, or one outside the document — a parsed one, which
// no reference reads, or an unparsed one, which none may name.
#[derive(Clone)]
enum Entity {
    Internal(Units),
    External,
    Unparsed,
}

// An attribute declared of an element: its name, whether its type is one of tokens (any but CDATA), and its default value,
// none for a required or an implied one.
#[derive(Clone)]
struct AttributeDecl {
    name: Units,
    tokens: bool,
    default: Option<Units>,
}

#[derive(Clone, Default)]
struct Declarations {
    entities: HashMap<Units, Entity>,
    parameters: HashMap<Units, Entity>,
    attributes: HashMap<Units, Vec<AttributeDecl>>,
    // (…HTML's named characters, where it is one of the XHTML ones HTML gives them to: HTML §14.2)
    html: bool,
    // (…whether there are declarations it has not read: a reference to an entity it does not declare is no error then,
    // §4.1 "Entity Declared")
    unread: bool,
}

// What a source's references can name, beside XML's own five, from the one or the replacement text they are in: the
// declarations, the entities that text is of — none may refer to itself, however indirectly (§4.1 "No Recursion") — and the
// replacement text taken so far, of any of the source's.
#[derive(Clone, Default)]
pub(crate) struct Entities {
    declared: Rc<Declarations>,
    within: Vec<Units>,
    expanded: Rc<Cell<usize>>,
}

// The replacement text one source's references may take: entities that refer to each other can make exponentially more of
// it than there is source — and how deep in each other.
const MAX_EXPANSION: usize = 10_000_000;
const MAX_DEPTH: usize = 200;

// What a reference is to: text — a character, one of XML's or HTML's, none for an entity there is no declaration read of — an
// entity the source declares, or an external one.
pub(crate) enum Reference {
    Text(Units),
    Entity(Units),
    External,
}

impl Entities {
    // The replacement text of `entity`, named `name`, and what its references can name.
    fn enter(&self, name: &Units, entity: Option<&Entity>) -> Option<(Units, Entities)> {
        let Some(Entity::Internal(text)) = entity else { return None };
        if self.within.contains(name) || self.within.len() >= MAX_DEPTH {
            return None;
        }
        self.expanded.set(self.expanded.get() + text.len());
        let mut inner = self.clone();
        inner.within.push(name.clone());
        (self.expanded.get() <= MAX_EXPANSION).then(|| (text.clone(), inner))
    }
    // …of the general entity `name`; None where it cannot be taken.
    pub(crate) fn expand(&self, name: &Units) -> Option<(Units, Entities)> {
        self.enter(name, self.declared.entities.get(name))
    }

    // The reference `s` goes on with after its `&`, and its length, the `;` included; None where it is none, or to nothing
    // there is: not well-formed (§4.1).
    pub(crate) fn reference(&self, s: &[u16]) -> Option<(Reference, usize)> {
        let end = s.iter().position(|&c| c == u16::from(b';'))?;
        let key = &s[..end];
        let name = String::from_utf16(key).ok()?;
        let reference = match name.as_str() {
            "amp" => Reference::Text(units("&")),
            "lt" => Reference::Text(units("<")),
            "gt" => Reference::Text(units(">")),
            "quot" => Reference::Text(units("\"")),
            "apos" => Reference::Text(units("'")),
            _ if name.starts_with('#') => Reference::Text(character(&name)?),
            _ => match self.declared.entities.get(key) {
                Some(Entity::Internal(_)) => Reference::Entity(key.to_vec()),
                Some(Entity::External) => Reference::External,
                Some(Entity::Unparsed) => return None,
                None => Reference::Text(match self.html_character(&name) {
                    Some(text) => text,
                    None => (self.declared.unread && is_nc_name(key)).then(Units::new)?,
                }),
            },
        };
        Some((reference, end + 1))
    }
    fn html_character(&self, name: &str) -> Option<Units> {
        let &(first, second) = web_atoms::NAMED_ENTITIES.get(&format!("{name};")).filter(|e| self.declared.html && e.0 != 0)?;
        Some(units(&[first, second].into_iter().filter(|&c| c != 0).filter_map(char::from_u32).collect::<String>()))
    }

    // The value of an attribute written as `raw` (§3.3.3): its references replaced, its white space — none a reference
    // makes — spaces, appended to `out`. Whether it is well-formed: it holds no `<`, and refers to no external entity.
    pub(crate) fn attribute_value(&self, raw: &[u16], out: &mut Units) -> bool {
        let mut i = 0;
        while i < raw.len() {
            let c = raw[i];
            i += 1;
            if c == u16::from(b'<') {
                return false;
            } else if c == u16::from(b'&') {
                let Some((reference, len)) = self.reference(&raw[i..]) else { return false };
                i += len;
                match reference {
                    Reference::Text(text) => out.extend(text),
                    Reference::Entity(name) => match self.expand(&name) {
                        Some((text, inner)) if inner.attribute_value(&text, out) => {}
                        _ => return false,
                    },
                    Reference::External => return false,
                }
            } else {
                out.push(if is_ws(c) { u16::from(b' ') } else { c });
            }
        }
        true
    }

    // The attributes `attrs` of an element named `element` as its declarations leave them: the value of one of tokens
    // without the spaces around and between them but one (§3.3.3), and the ones it has by default.
    pub(crate) fn declared_attributes(&self, element: &Units, attrs: &mut Vec<(Units, Units)>) {
        for declared in self.declared.attributes.get(element).into_iter().flatten() {
            match attrs.iter_mut().find(|(name, _)| *name == declared.name) {
                Some((_, value)) if declared.tokens => *value = tokens(value),
                Some(_) => {}
                None => attrs.extend(declared.default.clone().map(|value| (declared.name.clone(), value))),
            }
        }
    }
}

fn tokens(value: &[u16]) -> Units {
    value.split(|&c| c == u16::from(b' ')).filter(|token| !token.is_empty()).collect::<Vec<_>>().join(&u16::from(b' '))
}

// The character `#n` or `#xh` (`name`) refers to; None for one XML has not.
fn character(name: &str) -> Option<Units> {
    let number = name.strip_prefix('#')?;
    let (digits, radix) = number.strip_prefix('x').map_or((number, 10), |hex| (hex, 16));
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let c = char::from_u32(u32::from_str_radix(digits, radix).ok()?).filter(|&c| is_xml_char(c))?;
    Some(units(c.encode_utf8(&mut [0; 4])))
}

// The replacement text of an entity whose literal value is `value` (§4.5): its character references replaced, its general
// ones left as they are. None where it is not well-formed: a `&` that begins neither, or a `%` — the internal subset's
// declarations have no parameter entity reference in them (§2.8 "PEs in Internal Subset").
fn replacement_text(value: &[u16]) -> Option<Units> {
    let mut out = Units::new();
    let mut i = 0;
    while let Some(&c) = value.get(i) {
        if c == u16::from(b'%') {
            return None;
        }
        if c != u16::from(b'&') {
            out.push(c);
            i += 1;
            continue;
        }
        let end = i + value[i..].iter().position(|&c| c == u16::from(b';'))?;
        let name = &value[i + 1..end];
        if name.first() == Some(&u16::from(b'#')) {
            out.extend(character(&String::from_utf16(name).ok()?)?);
        } else if is_nc_name(name) {
            out.extend(&value[i..=end]);
        } else {
            return None;
        }
        i = end + 1;
    }
    Some(out)
}

// The public identifiers of the DOCTYPEs whose documents can refer to HTML's named characters (HTML §14.2).
const XHTML_DTDS: [&str; 9] = [
    "-//W3C//DTD XHTML 1.0 Transitional//EN",
    "-//W3C//DTD XHTML 1.1//EN",
    "-//W3C//DTD XHTML 1.0 Strict//EN",
    "-//W3C//DTD XHTML 1.0 Frameset//EN",
    "-//W3C//DTD XHTML Basic 1.0//EN",
    "-//W3C//DTD XHTML 1.1 plus MathML 2.0//EN",
    "-//W3C//DTD XHTML 1.1 plus MathML 2.0 plus SVG 1.1//EN",
    "-//W3C//DTD MathML 2.0//EN",
    "-//WAPFORUM//DTD XHTML Mobile 1.0//EN",
];

// A document type declaration: its name, public and system ids, and where it ends.
pub(crate) struct Doctype {
    pub(crate) name: Units,
    pub(crate) public: Units,
    pub(crate) system: Units,
    pub(crate) end: usize,
}

// The `<!DOCTYPE …>` at `at` of `s` (§2.8), what its internal subset declares left in `entities`; None where it is not
// well-formed, as another declaration there is not. (…`standalone` what the document's XML declaration says of it)
pub(crate) fn doctype(s: &[u16], at: usize, standalone: bool, entities: &mut Entities) -> Option<Doctype> {
    let mut c = Cursor { s, i: at };
    c.keyword("<!DOCTYPE")?;
    let name = c.name(is_q_name)?.to_vec();
    let spaced = c.ws();
    let mut ids = None;
    if !c.at("[") && !c.at(">") {
        ids = Some(spaced.then(|| c.external_id(false)).flatten()?);
        c.ws();
    }
    let external = ids.is_some();
    let (public, system) = ids.unwrap_or_default();
    let declared = Rc::make_mut(&mut entities.declared);
    declared.html = XHTML_DTDS.iter().any(|dtd| units(dtd) == public);
    declared.unread = external && !standalone;
    if c.eat("[") {
        subset(&mut c, entities, standalone, &mut true)?;
        c.eat("]").then_some(())?;
        c.ws();
    }
    c.eat(">").then_some(Doctype { name, public, system, end: c.i })
}

// The internal subset's declarations, or those of a parameter entity's replacement text, up to the end of it or to the `]`
// after it; None where one is not well-formed. `taken`: whether the entity and attribute-list ones are taken, as they are
// until a reference to a parameter entity that is not read (§5.1).
fn subset(c: &mut Cursor<'_>, entities: &mut Entities, standalone: bool, taken: &mut bool) -> Option<()> {
    loop {
        c.ws();
        if c.i == c.s.len() || c.at("]") {
            return Some(());
        } else if c.at("<!--") {
            c.comment()?;
        } else if c.at("<?") {
            c.instruction()?;
        } else if c.eat("%") {
            let name = c.name(is_nc_name)?.to_vec();
            c.eat(";").then_some(())?;
            match entities.declared.parameters.get(&name) {
                internal @ Some(Entity::Internal(_)) => {
                    let (text, mut inner) = entities.enter(&name, internal)?;
                    let mut declarations = Cursor { s: &text, i: 0 };
                    subset(&mut declarations, &mut inner, standalone, taken)?;
                    (declarations.i == text.len()).then_some(())?;
                    entities.declared = inner.declared;
                }
                _ => {
                    *taken &= standalone;
                    Rc::make_mut(&mut entities.declared).unread |= !standalone;
                }
            }
        } else if c.at("<!ENTITY") {
            let (parameter, name, entity) = c.entity()?;
            if *taken {
                let declared = Rc::make_mut(&mut entities.declared);
                // (…the first declaration of a name the one that counts: §4.2)
                (if parameter { &mut declared.parameters } else { &mut declared.entities }).entry(name).or_insert(entity);
            }
        } else if c.at("<!ATTLIST") {
            let (element, attributes) = c.attribute_list(entities)?;
            if *taken {
                let of = Rc::make_mut(&mut entities.declared).attributes.entry(element).or_default();
                for attribute in attributes {
                    if of.iter().all(|a| a.name != attribute.name) {
                        of.push(attribute);
                    }
                }
            }
        } else if c.at("<!ELEMENT") {
            c.element()?;
        } else {
            c.notation()?;
        }
    }
}

// The XML declaration whose inside — between `<?xml` and `?>` — is `s` (§2.8): whether the document stands alone; None
// where it is not well-formed.
pub(crate) fn xml_declaration(s: &[u16]) -> Option<bool> {
    let mut c = Cursor { s, i: 0 };
    let version = c.pseudo_attribute("version").flatten()?;
    let minor = version.strip_prefix(&units("1.")[..])?;
    (!minor.is_empty() && minor.iter().all(|&d| matches!(d, 0x30..=0x39))).then_some(())?;
    if let Some(encoding) = c.pseudo_attribute("encoding") {
        let encoding = String::from_utf16(encoding?).ok()?;
        let named = encoding.starts_with(|c: char| c.is_ascii_alphabetic()) && encoding.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        named.then_some(())?;
    }
    let standalone = match c.pseudo_attribute("standalone") {
        Some(value) => Some(value?).filter(|&v| v == units("yes") || v == units("no"))? == units("yes"),
        None => false,
    };
    c.ws();
    (c.i == s.len()).then_some(standalone)
}

// A place in a source, its productions read from there on: each answers None where what is there is none of it.
struct Cursor<'a> {
    s: &'a [u16],
    i: usize,
}

impl<'a> Cursor<'a> {
    fn at(&self, text: &str) -> bool {
        starts_with(self.s, self.i, text)
    }
    fn eat(&mut self, text: &str) -> bool {
        let there = self.at(text);
        self.i += if there { text.len() } else { 0 };
        there
    }
    // S?: whether there was any.
    fn ws(&mut self) -> bool {
        let start = self.i;
        self.i += self.s[start..].iter().take_while(|&&c| is_ws(c)).count();
        self.i > start
    }
    // S
    fn space(&mut self) -> Option<()> {
        self.ws().then_some(())
    }
    // `text` and the white space after it.
    fn keyword(&mut self, text: &str) -> Option<()> {
        self.eat(text).then(|| self.space())?
    }
    // S? '>'
    fn end(&mut self) -> Option<()> {
        self.ws();
        self.eat(">").then_some(())
    }
    // Nmtoken
    fn token(&mut self) -> Option<&'a [u16]> {
        let start = self.i;
        let mut len = 0;
        for c in char::decode_utf16(self.s[start..].iter().copied()) {
            let Some(c) = c.ok().filter(|&c| c == ':' || is_name_char(c)) else { break };
            len += c.len_utf16();
        }
        self.i += len;
        (len > 0).then(|| &self.s[start..start + len])
    }
    // …that is a name of `kind`.
    fn name(&mut self, kind: fn(&[u16]) -> bool) -> Option<&'a [u16]> {
        self.token().filter(|name| kind(name))
    }
    // A literal, in either quotes: what is between them.
    fn literal(&mut self) -> Option<&'a [u16]> {
        let &quote = self.s.get(self.i).filter(|&&c| c == u16::from(b'"') || c == u16::from(b'\''))?;
        let start = self.i + 1;
        let end = start + self.s[start..].iter().position(|&c| c == quote)?;
        self.i = end + 1;
        Some(&self.s[start..end])
    }
    // S name Eq literal: none where it is not `name` that comes next, its value none where it is not well-formed.
    fn pseudo_attribute(&mut self, name: &str) -> Option<Option<&'a [u16]>> {
        let start = self.i;
        if !(self.ws() && self.eat(name)) {
            self.i = start;
            return None;
        }
        self.ws();
        Some(self.eat("=").then(|| {
            self.ws();
            self.literal()
        }).flatten())
    }
    // ExternalID — or, a notation's (`public_alone`), PublicID: the public and the system id.
    fn external_id(&mut self, public_alone: bool) -> Option<(Units, Units)> {
        if self.eat("SYSTEM") {
            self.space()?;
            return Some((Units::new(), self.literal()?.to_vec()));
        }
        self.keyword("PUBLIC")?;
        let public = self.literal()?;
        let allowed = |&c: &u16| u8::try_from(c).is_ok_and(|c| c.is_ascii_alphanumeric() || b" \r\n-'()+,./:=?;!*#@$_%".contains(&c));
        public.iter().all(allowed).then_some(())?;
        let after = self.i;
        if self.ws() {
            if let Some(system) = self.literal() {
                return Some((public.to_vec(), system.to_vec()));
            }
        }
        self.i = after;
        public_alone.then(|| (public.to_vec(), Units::new()))
    }

    // Comment: no `--` in it.
    fn comment(&mut self) -> Option<()> {
        self.i = find(self.s, self.i + 4, "--")? + 2;
        self.eat(">").then_some(())
    }
    // PI: its target any name but `xml`'s.
    fn instruction(&mut self) -> Option<()> {
        self.i += 2;
        let target = self.name(is_nc_name)?;
        let end = find(self.s, self.i, "?>")?;
        let apart = end == self.i || is_ws(self.s[self.i]);
        self.i = end + 2;
        (apart && !is_reserved_target(target)).then_some(())
    }
    // EntityDecl: whether it is a parameter entity's, its name, and the entity.
    fn entity(&mut self) -> Option<(bool, Units, Entity)> {
        self.keyword("<!ENTITY")?;
        let parameter = self.eat("%");
        if parameter {
            self.space()?;
        }
        let name = self.name(is_nc_name)?.to_vec();
        self.space()?;
        let entity = if self.at("\"") || self.at("'") {
            Entity::Internal(replacement_text(self.literal()?)?)
        } else {
            self.external_id(false)?;
            let spaced = self.ws();
            if !parameter && self.at("NDATA") {
                spaced.then(|| self.keyword("NDATA"))??;
                self.name(is_nc_name)?;
                Entity::Unparsed
            } else {
                Entity::External
            }
        };
        self.end()?;
        Some((parameter, name, entity))
    }
    // AttlistDecl: the element's name, and the attributes it declares — their defaults of the entities declared so far.
    fn attribute_list(&mut self, entities: &Entities) -> Option<(Units, Vec<AttributeDecl>)> {
        self.keyword("<!ATTLIST")?;
        let element = self.name(is_q_name)?.to_vec();
        let mut attributes = Vec::new();
        loop {
            let spaced = self.ws();
            if self.eat(">") {
                return Some((element, attributes));
            }
            spaced.then_some(())?;
            let name = self.name(is_q_name)?.to_vec();
            self.space()?;
            let tokens = self.attribute_type()?;
            self.space()?;
            let default = if self.eat("#REQUIRED") || self.eat("#IMPLIED") {
                None
            } else {
                if self.eat("#FIXED") {
                    self.space()?;
                }
                let mut value = Units::new();
                entities.attribute_value(self.literal()?, &mut value).then_some(())?;
                Some(if tokens { self::tokens(&value) } else { value })
            };
            attributes.push(AttributeDecl { name, tokens, default });
        }
    }
    // AttType: whether it is one of tokens.
    fn attribute_type(&mut self) -> Option<bool> {
        if self.at("(") {
            return self.choice(|_| true).map(|()| true);
        }
        match &*String::from_utf16_lossy(self.token()?) {
            "CDATA" => Some(false),
            "ID" | "IDREF" | "IDREFS" | "ENTITY" | "ENTITIES" | "NMTOKEN" | "NMTOKENS" => Some(true),
            "NOTATION" => {
                self.space()?;
                self.choice(is_nc_name).map(|()| true)
            }
            _ => None,
        }
    }
    // '(' S? name (S? '|' S? name)* S? ')'
    fn choice(&mut self, kind: fn(&[u16]) -> bool) -> Option<()> {
        self.eat("(").then_some(())?;
        loop {
            self.ws();
            self.name(kind)?;
            self.ws();
            if self.eat(")") {
                return Some(());
            }
            self.eat("|").then_some(())?;
        }
    }
    // elementdecl
    fn element(&mut self) -> Option<()> {
        self.keyword("<!ELEMENT")?;
        self.name(is_q_name)?;
        self.space()?;
        if !(self.eat("EMPTY") || self.eat("ANY")) {
            self.eat("(").then_some(())?;
            self.ws();
            if self.eat("#PCDATA") { self.mixed() } else { self.children() }?;
        }
        self.end()
    }
    // Mixed, from after its `#PCDATA`.
    fn mixed(&mut self) -> Option<()> {
        let mut named = false;
        loop {
            self.ws();
            if self.eat(")") {
                return (self.eat("*") || !named).then_some(());
            }
            self.eat("|").then_some(())?;
            self.ws();
            self.name(is_q_name)?;
            named = true;
        }
    }
    // children, from after its first `(`: a group's particles all separated by `|`, or all by `,`.
    fn children(&mut self) -> Option<()> {
        // (…the separator of each group open, none yet for one of a single particle)
        let mut groups: Vec<Option<&str>> = vec![None];
        loop {
            self.ws();
            if self.eat("(") {
                groups.push(None);
                continue;
            }
            self.name(is_q_name)?;
            self.occurrence();
            loop {
                self.ws();
                if self.eat(")") {
                    self.occurrence();
                    groups.pop();
                    if groups.is_empty() {
                        return Some(());
                    }
                    continue;
                }
                let separator = ["|", ","].into_iter().find(|s| self.eat(s))?;
                let group = groups.last_mut()?;
                (*group.get_or_insert(separator) == separator).then_some(())?;
                break;
            }
        }
    }
    // ('?' | '*' | '+')?
    fn occurrence(&mut self) {
        let _ = self.eat("?") || self.eat("*") || self.eat("+");
    }
    // NotationDecl
    fn notation(&mut self) -> Option<()> {
        self.keyword("<!NOTATION")?;
        self.name(is_nc_name)?;
        self.space()?;
        self.external_id(true)?;
        self.end()
    }
}

// Whether `target` is none a processing instruction may have: `xml`, in any case (§2.6 PITarget).
pub(crate) fn is_reserved_target(target: &[u16]) -> bool {
    String::from_utf16_lossy(target).eq_ignore_ascii_case("xml")
}

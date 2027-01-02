// CSSOM's declaration blocks — an element's `style` attribute and a rule's block, as `CSSStyleDeclaration` reads and
// writes them — over stylo's own, which are Gecko's: a style rule's (and a keyframe's, a page's) `PropertyDeclarationBlock`
// and an `@font-face` rule's `Descriptors`. Parsing a declaration, serializing a value and a shorthand, the priority,
// `setProperty`'s and `removeProperty`'s effect on the block and `cssText` are the style system's, so a page's CSSOM
// agrees with the style the engine computes from the same text.
//
// The block lives as TEXT on the JS side (the attribute's value, the rule's text), and every op here takes that text and
// answers from its parse — kept per (text, kind, mode, base) in a bounded map, so the reads a page makes of one block
// between two writes parse it once. A write answers the new text, or nothing where the block did not change (no
// attribute write, no mutation record: CSSOM "update style attribute" only runs on a change) — and the block it MADE,
// which an element keeps (dom.rs `NodeData::written_style`) and the style engine computes the element's style from: the
// text is its serialization, six significant digits to a number, and parsing that back would lose what the write said
// (`cubic-bezier(0, 1.123456789, …)`), where a browser's attribute steps leave the written block in place.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use cssparser::{Parser, ParserInput, SourceLocation};
use style::context::QuirksMode;
use style::font_face::{parse_font_face_block, DescriptorId, Descriptors};
use style::parser::ParserContext;
use style::properties::{
    parse_one_declaration_into, parse_style_attribute, Importance, NonCustomPropertyId, PropertyDeclaration,
    PropertyDeclarationBlock, PropertyDeclarationId, PropertyId, ShorthandId, SourcePropertyDeclaration,
    SourcePropertyDeclarationUpdate,
};
use style::stylesheets::supports_rule::parse_condition_or_declaration;
use style::stylesheets::{CssRuleType, Origin, UrlExtraData};
use style_traits::{CssWriter, ParsingMode, ToCss};

// What a block belongs to, which decides what it may declare: the properties of a style rule (an element's `style`
// attribute is one), of a keyframe, of a page, of a position option (`@position-try`) — or an `@font-face` rule's descriptors.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Style,
    Keyframe,
    Page,
    FontFace,
    PositionTry,
}
// …by the number the bindings give it (cssom.js): a style rule's, any other.
const KEYFRAME_BLOCK: u32 = 1;
const PAGE_BLOCK: u32 = 2;
const FONT_FACE_BLOCK: u32 = 3;
const POSITION_TRY_BLOCK: u32 = 4;
impl Kind {
    pub(crate) fn from_u32(n: u32) -> Kind {
        match n {
            KEYFRAME_BLOCK => Kind::Keyframe,
            PAGE_BLOCK => Kind::Page,
            FONT_FACE_BLOCK => Kind::FontFace,
            POSITION_TRY_BLOCK => Kind::PositionTry,
            _ => Kind::Style,
        }
    }
    fn rule_type(self) -> CssRuleType {
        match self {
            Kind::Style => CssRuleType::Style,
            Kind::Keyframe => CssRuleType::Keyframe,
            Kind::Page => CssRuleType::Page,
            Kind::FontFace => CssRuleType::FontFace,
            Kind::PositionTry => CssRuleType::PositionTry,
        }
    }
}

// The base a block's `url()`s resolve against — the document's — one per base. (A specified `url()` serializes as
// written, whatever its base; the computed one the engine makes of the block is resolved.)
pub(crate) fn url_data(base: &str) -> UrlExtraData {
    thread_local! {
        static URLS: RefCell<HashMap<String, UrlExtraData>> = RefCell::new(HashMap::new());
    }
    URLS.with(|u| {
        let mut u = u.borrow_mut();
        if let Some(url) = u.get(base) {
            return url.clone();
        }
        let url = UrlExtraData::from(url::Url::parse(base).unwrap_or_else(|_| url::Url::parse("about:blank").unwrap()));
        if u.len() >= 64 {
            u.clear();
        }
        u.insert(base.to_owned(), url.clone());
        url
    })
}

fn mode(quirks: bool) -> QuirksMode {
    if quirks { QuirksMode::Quirks } else { QuirksMode::NoQuirks }
}

fn context(url: &UrlExtraData, kind: Kind, quirks: bool) -> ParserContext<'_> {
    rule_context(url, kind.rule_type(), quirks)
}
// …and for a rule of any type (cssom_rule.rs).
pub(crate) fn rule_context(url: &UrlExtraData, rule_type: CssRuleType, quirks: bool) -> ParserContext<'_> {
    ParserContext::new(
        Origin::Author,
        url,
        Some(rule_type),
        ParsingMode::DEFAULT,
        mode(quirks),
        Default::default(),
        None,
        None,
        Default::default(),
    )
}

// A parsed block of either sort.
pub(crate) enum Block {
    Properties(PropertyDeclarationBlock),
    Descriptors(Descriptors),
}

// What a write made: the block's new text, and the block itself.
pub(crate) struct Written {
    pub(crate) text: String,
    block: Block,
}
impl Written {
    pub(crate) fn into_block(self) -> Block {
        self.block
    }
}

// The block a CSSOM write made of an element's `style` attribute, which the element keeps (dom.rs
// `NodeData::written_style`): what its style is computed from and its next write starts from, while its attribute holds
// the text the write wrote — in a document of the base and mode it was written in, where that text says what the block
// does. Anywhere else the text is parsed afresh. Or the block of any attribute that names a URL, `kept` as its document's
// base moves (document_state.rs `base_moves`): the attribute's whatever the base, its `url()`s of the one it was parsed at.
#[derive(Clone)]
pub(crate) struct WrittenStyle {
    text: String,
    // …none for one kept.
    base: Option<UrlExtraData>,
    quirks: bool,
    block: Rc<Block>,
}
impl WrittenStyle {
    // What a write to the block of `key` made, where it is a block of properties.
    pub(crate) fn new(key: &Key, written: Written) -> Option<WrittenStyle> {
        matches!(written.block, Block::Properties(_)).then(|| WrittenStyle {
            text: written.text,
            base: Some(url_data(&key.base)),
            quirks: key.quirks,
            block: Rc::new(written.block),
        })
    }
    // …and the block an attribute of `key` has — the one `written`, where it is its — kept as the document's base moves.
    pub(crate) fn kept(written: Option<Box<WrittenStyle>>, key: &Key) -> WrittenStyle {
        let block = current(key, written.and_then(|w| w.for_key(key)));
        WrittenStyle { text: key.text.clone(), base: None, quirks: key.quirks, block }
    }
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
    // The block, where an attribute holding `text` in a document of `base` and mode `quirks` declares it.
    pub(crate) fn declared_by(&self, text: &str, base: &UrlExtraData, quirks: bool) -> Option<&PropertyDeclarationBlock> {
        let here = self.text == text && self.quirks == quirks && self.base.as_ref().is_none_or(|b| b == base);
        match &*self.block {
            Block::Properties(block) if here => Some(block),
            _ => None,
        }
    }
    // …and as the block a read or a write of `key` is of.
    pub(crate) fn for_key(&self, key: &Key) -> Option<Rc<Block>> {
        self.declared_by(&key.text, &url_data(&key.base), key.quirks).map(|_| self.block.clone())
    }
}

const CACHE_LIMIT: usize = 4096;
// Where a block's parse is kept: its text, its kind, its document's mode and base.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    text: String,
    kind: Kind,
    quirks: bool,
    base: String,
}
impl Key {
    pub(crate) fn new(text: &str, kind: Kind, quirks: bool, base: &str) -> Key {
        Key { text: text.to_owned(), kind, quirks, base: base.to_owned() }
    }
    // …its base `base`.
    pub(crate) fn at(self, base: String) -> Key {
        Key { base, ..self }
    }
}
thread_local! {
    static BLOCKS: RefCell<HashMap<Key, Rc<Block>>> = RefCell::new(HashMap::new());
}

// The parse of the key's text — the declaration list inside the block's braces — as a block of its kind, in its
// document.
fn parsed(key: &Key) -> Rc<Block> {
    if let Some(block) = BLOCKS.with(|b| b.borrow().get(key).cloned()) {
        return block;
    }
    let block = Rc::new(parse(key));
    BLOCKS.with(|b| {
        let mut b = b.borrow_mut();
        if b.len() >= CACHE_LIMIT {
            b.clear();
        }
        b.insert(key.clone(), block.clone());
    });
    block
}
fn parse(key: &Key) -> Block {
    let url = url_data(&key.base);
    match key.kind {
        Kind::FontFace => {
            let context = context(&url, key.kind, key.quirks);
            let mut input = ParserInput::new(&key.text);
            let mut parser = Parser::new(&mut input);
            Block::Descriptors(parse_font_face_block(&context, &mut parser, SourceLocation { line: 0, column: 0 }).descriptors)
        }
        kind => {
            let mut block = parse_style_attribute(&key.text, &url, None, mode(key.quirks), kind.rule_type());
            // (…which the engine's own parse admits, and a page's block holds none of — but for the CSS-wide keyword an
            // `all` gives every longhand it covers, which is what lets the block serialize as `all` again)
            let internal: Vec<PropertyId> = block
                .declarations()
                .iter()
                .filter(|d| !matches!(d, PropertyDeclaration::CSSWideKeyword(_)))
                .map(|d| d.id())
                .filter(|id| !exposed(&id.name()))
                .filter_map(|id| PropertyId::parse_enabled_for_all_content(&id.name()).ok())
                .collect();
            for id in internal {
                if let Some(first) = block.first_declaration_to_remove(&id) {
                    block.remove_property(&id, first);
                }
            }
            Block::Properties(block)
        }
    }
}

// The engine's internal properties — the UA sheet's and its own bookkeeping, which it parses wherever it parses
// author CSS — are no page's to see: Gecko keeps them out of content, as Chrome has none of them.
fn exposed(name: &str) -> bool {
    !(name.starts_with("-moz-") || name.starts_with("-x-") || name.starts_with("-servo-") ||
      matches!(name, "masonry-auto-flow" | "link-parameters"))
}

// `name` as a property a block of the key's kind may declare (a keyframe takes no animation property, a page no
// `display`), and one a page can see.
pub(crate) fn property(name: &str, key: &Key) -> Option<PropertyId> {
    let url = url_data(&key.base);
    let id = PropertyId::parse(name, &context(&url, key.kind, key.quirks)).ok()?;
    exposed(&name.to_ascii_lowercase()).then_some(id)
}

// A property a page can name: what CSSOM's IDL attributes, `getComputedStyle`'s enumeration and a keyframe's members are
// made of. The JS side has it as data (js/src/css-properties.js, written from this by script/gen_css_properties.rb and
// held to it by spec/css_properties_spec.rb), because a realm's interfaces are built where no engine is attached yet.
pub(crate) struct Property {
    pub(crate) name: &'static str,
    // The property it names: an alias's, or its own name.
    pub(crate) property: &'static str,
    pub(crate) animatable: bool,
    // Whether it is a longhand, not a shorthand.
    pub(crate) longhand: bool,
}

pub(crate) fn properties() -> Vec<Property> {
    crate::style::enable_properties();
    let page_sees = |id: NonCustomPropertyId| exposed(id.name()) && id.to_property_id().enabled_for_all_content();
    NonCustomPropertyId::iter()
        .filter(|&id| page_sees(id))
        .map(|id| {
            let own = id.unaliased();
            Property {
                name: id.name(),
                property: own.name(),
                animatable: own.is_animatable(),
                longhand: own.as_longhand().is_some(),
            }
        })
        .collect()
}

fn descriptor(name: &str) -> Option<DescriptorId> {
    let mut input = ParserInput::new(name);
    let mut parser = Parser::new(&mut input);
    parser.parse_entirely(|i| DescriptorId::parse(i)).ok()
}

fn serialize(block: &Block) -> String {
    let mut out = String::new();
    match block {
        Block::Properties(block) => {
            let _ = block.to_css(&mut out);
        }
        Block::Descriptors(descriptors) => {
            let _ = descriptors.to_css(&mut CssWriter::new(&mut out));
            // (…which writes `; ` after each descriptor, the last one too)
            out.truncate(out.trim_end().len());
        }
    }
    out
}

// `getPropertyValue(name)`: '' for what the block does not set, and for a name it cannot hold.
pub(crate) fn value(key: &Key, made: Option<Rc<Block>>, name: &str) -> String {
    let mut out = String::new();
    match &*current(key, made) {
        Block::Properties(block) => {
            if let Some(id) = property(name, key) {
                let _ = block.property_value_to_css(&id, &mut out);
                if out.is_empty() && id.as_shorthand() == Ok(ShorthandId::All) {
                    out.push_str(value_of_all(block).map_or("", |(keyword, _)| keyword));
                }
            }
        }
        Block::Descriptors(descriptors) => {
            if let Some(id) = descriptor(name) {
                let _ = descriptors.get(id, &mut out);
            }
        }
    }
    out
}

// …that of an `all` whose longhands a script set one by one, which can't set those no page sees (`exposed`): the CSS-wide keyword they
// all are, of one priority, and that.
fn value_of_all(block: &PropertyDeclarationBlock) -> Option<(&'static str, Importance)> {
    let mut found = ShorthandId::All.longhands().filter(|id| exposed(id.name())).map(|id| {
        let (declaration, importance) = block.get(PropertyDeclarationId::Longhand(id))?;
        Some((declaration.get_css_wide_keyword()?, importance))
    });
    let first = found.next()??;
    found.all(|other| other == Some(first)).then(|| (first.0.to_str(), first.1))
}

// `getPropertyPriority(name)` is `important` (a descriptor never is).
pub(crate) fn important(key: &Key, made: Option<Rc<Block>>, name: &str) -> bool {
    match &*current(key, made) {
        Block::Properties(block) => property(name, key).is_some_and(|id| {
            let all = || id.as_shorthand() == Ok(ShorthandId::All) && value_of_all(block).is_some_and(|(_, importance)| importance.important());
            block.property_priority(&id).important() || all()
        }),
        Block::Descriptors(_) => false,
    }
}

// `cssText`.
pub(crate) fn css_text(key: &Key, made: Option<Rc<Block>>) -> String {
    serialize(&current(key, made))
}

// The names `length`, `item()` and iteration walk, in the block's order: every longhand, custom property or descriptor
// it sets that a page can see.
pub(crate) fn names(key: &Key, made: Option<Rc<Block>>) -> Vec<String> {
    match &*current(key, made) {
        Block::Properties(block) => {
            block.declarations().iter().map(|d| d.id().name().to_string()).filter(|n| exposed(n)).collect()
        }
        Block::Descriptors(descriptors) => {
            (0..descriptors.len()).filter_map(|i| descriptors.at(i)).map(|id| id.name().to_owned()).collect()
        }
    }
}

fn written(block: Block) -> Written {
    Written { text: serialize(&block), block }
}

// The block a read or a write is of: the one the last write MADE where the caller still holds it (an element's
// `written_style`, while its attribute holds the text that write wrote) — a parse of that text would round what it
// said, and lose what its serialization cannot say — else the parse of the key's text.
pub(crate) fn current(key: &Key, made: Option<Rc<Block>>) -> Rc<Block> {
    made.unwrap_or_else(|| parsed(key))
}

// `setProperty(name, value, important)` — what the write made, or None where the block did not change: a name the
// block cannot hold, a value that does not parse, or the same declaration again. (An empty value is `removeProperty`,
// the caller's.)
pub(crate) fn set(
    key: &Key,
    made: Option<Rc<Block>>,
    name: &str,
    value: &str,
    important: bool,
) -> Option<Written> {
    let url = url_data(&key.base);
    match &*current(key, made) {
        Block::Properties(current) => {
            let id = property(name, key)?;
            // (…and a keyframe holds no `!important` declaration: its parse drops one, so a write would only lose it)
            if important && key.kind == Kind::Keyframe {
                return None;
            }
            let mut source = SourcePropertyDeclaration::default();
            parse_one_declaration_into(
                &mut source,
                id,
                value,
                Origin::Author,
                &url,
                None,
                ParsingMode::DEFAULT,
                mode(key.quirks),
                key.kind.rule_type(),
            )
            .ok()?;
            let importance = if important { Importance::Important } else { Importance::Normal };
            let mut block = current.clone();
            let mut updates = SourcePropertyDeclarationUpdate::default();
            if !block.prepare_for_update(&source, importance, &mut updates) {
                return None;
            }
            block.update(source.drain(), importance, &mut updates);
            Some(written(Block::Properties(block)))
        }
        Block::Descriptors(current) => {
            if important {
                return None;
            }
            let context = context(&url, key.kind, key.quirks);
            let id = descriptor(name)?;
            let mut descriptors = current.clone();
            let mut input = ParserInput::new(value);
            let mut parser = Parser::new(&mut input);
            if !descriptors.set(id, &context, &mut parser).ok()? {
                return None;
            }
            Some(written(Block::Descriptors(descriptors)))
        }
    }
}

// `removeProperty(name)` — the value it had, and what the write made where the block set the name at all.
pub(crate) fn remove(key: &Key, made: Option<Rc<Block>>, name: &str) -> (String, Option<Written>) {
    let old = value(key, made.clone(), name);
    match &*current(key, made) {
        Block::Properties(current) => {
            let Some(id) = property(name, key) else { return (old, None) };
            let Some(first) = current.first_declaration_to_remove(&id) else { return (old, None) };
            let mut block = current.clone();
            block.remove_property(&id, first);
            (old, Some(written(Block::Properties(block))))
        }
        Block::Descriptors(current) => {
            let Some(id) = descriptor(name) else { return (old, None) };
            let mut descriptors = current.clone();
            if !descriptors.remove(id) {
                return (old, None);
            }
            (old, Some(written(Block::Descriptors(descriptors))))
        }
    }
}

// `cssText`'s setter: the block the key's text parses to, as a write made it.
pub(crate) fn replace(key: &Key) -> Written {
    written(parse(key))
}

// `CSS.supports(name, value)`: the property is one the engine implements and a page can see, and the value parses as
// it.
pub(crate) fn supports(name: &str, value: &str) -> bool {
    declaration(name, value).is_some()
}
// …and a value that does, as a declaration of the property serializes it.
pub(crate) fn serialized(name: &str, value: &str) -> Option<String> {
    let (id, mut source) = declaration(name, value)?;
    let mut block = PropertyDeclarationBlock::new();
    block.extend(source.drain(), Importance::Normal);
    let mut out = String::new();
    block.property_value_to_css(&id, &mut out).ok()?;
    Some(out)
}
fn declaration(name: &str, value: &str) -> Option<(PropertyId, SourcePropertyDeclaration)> {
    let id = property(name, &Key::new("", Kind::Style, false, "about:blank"))?;
    let mut source = SourcePropertyDeclaration::default();
    let parsed = parse_one_declaration_into(
        &mut source,
        id.clone(),
        value,
        Origin::Author,
        &url_data("about:blank"),
        None,
        ParsingMode::DEFAULT,
        QuirksMode::NoQuirks,
        CssRuleType::Style,
    );
    parsed.ok().map(|()| (id, source))
}

// A `<number>` as CSS reads it — a math function of numbers reduced (`calc(0.5)`, `min(1, 2 / 4)`) — or None where it
// is none, or one that needs a style to resolve. The engine reduces in f32, so the answer is the shortest decimal that
// f32 rounds back to, read as a double: `calc(0.1 + 0.1)` is 0.2, as script has it, not 0.20000000298023224. (A value
// f32 cannot hold to a double's digits stays an f32's: `calc(1 / 3)` is 0.33333334 where Chrome, reducing in double,
// says 0.3333333333333333.)
pub(crate) fn number(text: &str) -> Option<f64> {
    use style::parser::Parse;
    let url = url_data("about:blank");
    let context = context(&url, Kind::Style, false);
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    let n = parser.parse_entirely(|p| style::values::specified::Number::parse(&context, p)).ok()?;
    n.resolve()?.to_string().parse().ok()
}

// The longhands a `font` shorthand sets: its style, small-caps, weight, stretch, size and family, specified — None
// where it is no `font` value (a CSS-wide keyword, a `var()`, nothing that parses). A system font's are what it stands for, as
// Chrome has a canvas's `font` (Firefox gives the keyword back; 2026-12-28).
struct FontShorthand {
    style: String,
    variant_caps: String,
    weight: style::values::specified::FontWeight,
    stretch: String,
    size: style::values::specified::FontSize,
    family: style::values::computed::font::FontFamilyList,
}
fn font_shorthand(text: &str) -> Option<FontShorthand> {
    use style::properties::ShorthandId;
    use style::values::specified::font::{AbsoluteFontWeight, SystemFont};
    use style::values::specified::length::NoCalcLength;
    use style::values::specified::{FontFamily, FontSize, FontWeight, LengthPercentage};
    let mut source = SourcePropertyDeclaration::default();
    parse_one_declaration_into(
        &mut source,
        PropertyId::NonCustom(ShorthandId::Font.into()),
        text,
        Origin::Author,
        &url_data("about:blank"),
        None,
        ParsingMode::DEFAULT,
        QuirksMode::NoQuirks,
        CssRuleType::Style,
    )
    .ok()?;
    let (mut style, mut variant_caps, mut weight, mut stretch, mut size, mut family) = (None, None, None, None, None, None);
    for declaration in source.drain().declarations {
        match declaration {
            PropertyDeclaration::FontStyle(v) => style = Some(v.to_css_string()),
            PropertyDeclaration::FontVariantCaps(v) => variant_caps = Some(v.to_css_string()),
            PropertyDeclaration::FontWeight(v) => weight = Some(v),
            PropertyDeclaration::FontStretch(v) => stretch = Some(v.to_css_string()),
            PropertyDeclaration::FontSize(v) => size = Some(v),
            PropertyDeclaration::FontFamily(FontFamily::Values(list)) => family = Some(list),
            PropertyDeclaration::FontFamily(FontFamily::System(_)) => {
                return Some(FontShorthand {
                    style: SystemFont::font_style().to_css_string(),
                    variant_caps: "normal".to_owned(),
                    weight: FontWeight::Absolute(AbsoluteFontWeight::Normal),
                    stretch: "normal".to_owned(),
                    size: FontSize::Length(LengthPercentage::Length(NoCalcLength::from_px(SystemFont::font_size().px()))),
                    family: SystemFont::font_family().families,
                });
            }
            _ => {}
        }
    }
    // (…a CSS-wide keyword is no family name written bare, `revert-layer` included, which the engine takes for one: CSS
    // Fonts 4 §4.2)
    let family = family?;
    let keyword = |f: &style::values::computed::font::SingleFontFamily| match f {
        style::values::computed::font::SingleFontFamily::FamilyName(name) => {
            name.syntax == style::values::computed::font::FontFamilyNameSyntax::Identifiers
                && ["initial", "inherit", "unset", "default", "revert", "revert-layer"].iter().any(|k| name.name.to_string().eq_ignore_ascii_case(k))
        }
        _ => false,
    };
    if family.iter().any(keyword) {
        return None;
    }
    Some(FontShorthand { style: style?, variant_caps: variant_caps?, weight: weight?, stretch: stretch?, size: size?, family })
}

// A canvas's `font` (HTML §4.12.5.1.11): the `font` shorthand `text` computed — its size in px, `em` and `%` of `em`,
// `rem` of `rem`, `lh` / `rlh` of the line heights (NaN where there is none to resolve against) — serialized as a
// computed `font` is, its line height left out (style, small-caps, weight, stretch, size, family, each omitted at its
// initial value), and the parts its text is drawn with. None where it is no `font` value, or its size cannot be
// resolved.
pub(crate) struct CanvasFont {
    pub(crate) css: String,
    pub(crate) px: f64,
    pub(crate) weight: f64,
    // Its style's slant: `italic`, or the angle of an `oblique` — none, upright.
    pub(crate) slant: crate::font_faces::Slant,
    pub(crate) small_caps: bool,
    // The family stack, serialized: what a page's `font-family` resolves to a face by (font-metrics.js).
    pub(crate) family: String,
}
// What a canvas `font`'s relative units resolve against (HTML §4.12.5.1.4: "relative to the computed values of the font
// properties of the canvas element … if the canvas element is not being rendered or … not associated with an element,
// relative to the default font, 10px sans-serif"): a font's size, line height, x-height, `0` advance, cap height and
// ideographic advance, in px — NaN where it has none to give, which refuses a size in that unit — and the `zoom` they are at.
#[derive(Clone, Copy)]
pub(crate) struct FontBase {
    pub(crate) size: f64,
    pub(crate) line: f64,
    pub(crate) ex: f64,
    pub(crate) ch: f64,
    pub(crate) cap: f64,
    pub(crate) ic: f64,
    pub(crate) zoom: f64,
}
impl FontBase {
    // The px one of a font's unit is.
    pub(crate) fn unit(&self, unit: &str) -> f64 {
        match unit {
            "em" => self.size,
            "ex" => self.ex,
            "ch" => self.ch,
            "cap" => self.cap,
            "ic" => self.ic,
            _ => self.line,
        }
    }
}
// …the canvas element's (`em`, `ex`, `ch`, `cap`, `ic`, `lh`, a percentage), its root element's (`rem`, `rex`, …) and the units of
// the areas it is in.
pub(crate) struct FontBases {
    pub(crate) own: FontBase,
    pub(crate) root: FontBase,
    pub(crate) area: Option<AreaUnits>,
}
// What a hundredth of an element's viewport and of its query containers is in px: its width, its height, its inline size and its
// block size.
pub(crate) struct AreaUnits {
    pub(crate) viewport: [f64; 4],
    pub(crate) container: [f64; 4],
}
impl AreaUnits {
    // One of `unit` in px, None for a unit of no area.
    fn px(&self, unit: style::values::specified::length::LengthUnit) -> Option<f64> {
        use style::values::specified::length::LengthUnit::*;
        let ([vw, vh, vi, vb], [cqw, cqh, cqi, cqb]) = (self.viewport, self.container);
        Some(match unit {
            Vw | Svw | Lvw | Dvw => vw,
            Vh | Svh | Lvh | Dvh => vh,
            Vi | Svi | Lvi | Dvi => vi,
            Vb | Svb | Lvb | Dvb => vb,
            Vmin | Svmin | Lvmin | Dvmin => vw.min(vh),
            Vmax | Svmax | Lvmax | Dvmax => vw.max(vh),
            Cqw => cqw,
            Cqh => cqh,
            Cqi => cqi,
            Cqb => cqb,
            Cqmin => cqi.min(cqb),
            Cqmax => cqi.max(cqb),
            _ => return None,
        })
    }
}

// A canvas's `font` of `text`, its size in a relative unit resolved against `bases` — asked only for such a size.
pub(crate) fn canvas_font(text: &str, bases: impl FnOnce() -> FontBases) -> Option<CanvasFont> {
    use style::values::specified::font::{AbsoluteFontWeight, FontSizeKeyword};
    use style::values::generics::calc::CalcNodeLeaf;
    use style::values::specified::calc::Leaf;
    use style::values::specified::length::{LengthUnit, NoCalcLength};
    use style::values::specified::{FontSize, FontWeight, LengthPercentage};
    let font = font_shorthand(text)?;
    let bases = std::cell::LazyCell::new(bases);
    let length = |l: &NoCalcLength| match l.to_px_if_absolute() {
        Some(px) => Some(f64::from(px)),
        None => {
            let FontBases { own, root, area } = &*bases;
            let base = match l.length_unit() {
                LengthUnit::Em => own.size,
                LengthUnit::Ex => own.ex,
                LengthUnit::Ch => own.ch,
                LengthUnit::Cap => own.cap,
                LengthUnit::Ic => own.ic,
                LengthUnit::Lh => own.line,
                LengthUnit::Rem => root.size,
                LengthUnit::Rex => root.ex,
                LengthUnit::Rch => root.ch,
                LengthUnit::Rcap => root.cap,
                LengthUnit::Ric => root.ic,
                LengthUnit::Rlh => root.line,
                unit => area.as_ref()?.px(unit)?,
            };
            Some(f64::from(l.unitless_value()) * base)
        }
    };
    let slant = slant_of(&font.style);
    let small_caps = font.variant_caps == "small-caps";
    let mut parts: Vec<String> = [font.style, font.variant_caps].into_iter().filter(|p| p != "normal").collect();
    let weight = match font.weight {
        FontWeight::Absolute(AbsoluteFontWeight::Normal) => 400.0,
        FontWeight::Absolute(AbsoluteFontWeight::Bold) | FontWeight::Bolder => {
            parts.push("bold".to_owned());
            700.0
        }
        // (…relative to the initial weight, 400)
        FontWeight::Lighter => {
            parts.push("100".to_owned());
            100.0
        }
        FontWeight::Absolute(AbsoluteFontWeight::Weight(n)) => {
            let n = f64::from(n.resolve()?);
            if n != 400.0 {
                parts.push(crate::numbers::to_js_string(n));
            }
            n
        }
        FontWeight::System(_) => return None,
    };
    if font.stretch != "normal" {
        parts.push(font.stretch);
    }
    let px = match font.size {
        // (…the fixed table browsers size the absolute keywords by, `medium` 16px)
        FontSize::Keyword(info) => match info.kw {
            FontSizeKeyword::XXSmall => 9.0,
            FontSizeKeyword::XSmall => 10.0,
            FontSizeKeyword::Small => 13.0,
            FontSizeKeyword::Medium => 16.0,
            FontSizeKeyword::Large => 18.0,
            FontSizeKeyword::XLarge => 24.0,
            FontSizeKeyword::XXLarge => 32.0,
            FontSizeKeyword::XXXLarge => 48.0,
            _ => return None,
        },
        // (…the relative keywords a ratio of the canvas element's font size: 1.2, as the cascade scales them — Chrome's
        // `larger` of a 13px canvas is 15.6px)
        FontSize::Larger => bases.own.size * 1.2,
        FontSize::Smaller => bases.own.size / 1.2,
        FontSize::Length(LengthPercentage::Percentage(p)) => f64::from(p.get()) * bases.own.size,
        FontSize::Length(LengthPercentage::Length(l)) => length(&l)?,
        FontSize::Length(LengthPercentage::Calc(c)) => {
            let sum = c.0.node.resolve_map(|leaf| match leaf {
                Leaf::Length(l) => length(l).map(|px| Leaf::Length(NoCalcLength::from_px(px as f32))).ok_or(()),
                Leaf::Percentage(p) => Ok(Leaf::Length(NoCalcLength::from_px((f64::from(p.get()) * bases.own.size) as f32))),
                other => Ok(other.clone()),
            });
            f64::from(sum.ok()?.unitless_value()?.max(0.0))
        }
        _ => return None,
    };
    // (…one of no size a font as any: Chrome and Firefox draw nothing in it)
    if !(px >= 0.0 && px.is_finite()) {
        return None;
    }
    let px = (px * 1e6).round() / 1e6;
    parts.push(format!("{}px", crate::numbers::to_js_string(px)));
    let family = font.family.iter().map(|f| f.to_css_string()).collect::<Vec<_>>().join(", ");
    parts.push(family.clone());
    Some(CanvasFont { css: parts.join(" "), px, weight, slant, small_caps, family })
}
// A family as a name: a family name as written, a generic family's keyword.
fn family_name(f: &style::values::computed::font::SingleFontFamily) -> String {
    use style::values::computed::font::SingleFontFamily;
    match f {
        SingleFontFamily::FamilyName(name) => name.name.to_string(),
        SingleFontFamily::Generic(generic) => generic.to_css_string(),
    }
}

// A canvas's `letterSpacing` / `wordSpacing` (HTML §4.12.5.1.11): the CSS `<length>` `text`, serialized, and in px —
// a font-relative one of the current font's size `em` (`ex` and `ch` half of it, `ic` all of it, absent the glyphs
// that would say), `rem` of the root's, one of a viewport or a container of the element's `area`; one that needs what a canvas
// has not (a line height, an area for none) 0. None where it is no length, or a `calc()` that is not of absolute lengths.
pub(crate) fn canvas_spacing(text: &str, em: f64, rem: f64, area: Option<&AreaUnits>) -> Option<(String, f64)> {
    use style::parser::Parse;
    use style::values::specified::length::LengthUnit;
    use style::values::specified::{Length, LengthPercentage};
    let url = url_data("about:blank");
    let context = context(&url, Kind::Style, false);
    let mut input = ParserInput::new(text.trim());
    let mut parser = Parser::new(&mut input);
    let length = parser.parse_entirely(|p| Length::parse(&context, p)).ok()?;
    let css = length.to_css_string();
    let px = match LengthPercentage::from(length) {
        LengthPercentage::Length(l) => {
            let v = f64::from(l.unitless_value());
            match l.length_unit() {
                LengthUnit::Em | LengthUnit::Ic => v * em,
                LengthUnit::Ex | LengthUnit::Ch => v * 0.5 * em,
                LengthUnit::Rem => v * rem,
                unit => l.to_px_if_absolute().map(f64::from).or_else(|| Some(area?.px(unit)? * v)).unwrap_or(0.0),
            }
        }
        // (…a `calc()` of absolute lengths only: one of the font's is refused, as Chrome refuses every `calc()`, rather
        // than measured as nothing)
        LengthPercentage::Calc(c) => f64::from(c.to_computed_pixel_length_without_context().ok()?),
        LengthPercentage::Percentage(_) => return None,
    };
    Some((css, px))
}

// …and what CSS Font Loading's "find the matching font faces" (§2.4, `document.fonts.check()` / `load()`) reads of it:
// the families it names, as names, and the styling its faces are matched by — its weight (a relative one against the
// initial `normal`), its slant and its stretch. None where it is no `font` value.
pub(crate) fn font_shorthand_match(text: &str) -> Option<(Vec<String>, crate::font_faces::Styling)> {
    use style::values::specified::FontWeight;
    let font = font_shorthand(text)?;
    let weight = match &font.weight {
        FontWeight::Absolute(w) => w.compute().map_or(400.0, |w| f64::from(w.value())),
        FontWeight::Bolder => 700.0,
        FontWeight::Lighter => 100.0,
        _ => 400.0,
    };
    // (…a `font` shorthand's stretch is one of the CSS3 keywords, CSS Fonts 4 §2.2's percentages)
    let stretch = match font.stretch.as_str() {
        "ultra-condensed" => 50.0,
        "extra-condensed" => 62.5,
        "condensed" => 75.0,
        "semi-condensed" => 87.5,
        "semi-expanded" => 112.5,
        "expanded" => 125.0,
        "extra-expanded" => 150.0,
        "ultra-expanded" => 200.0,
        other => other.strip_suffix('%').and_then(|p| p.parse().ok()).unwrap_or(100.0),
    };
    Some((font.family.iter().map(family_name).collect(), crate::font_faces::Styling::of(weight, slant_of(&font.style), stretch)))
}
// The slant of a specified `font-style`, as it serializes: `normal` an oblique of no angle, a bare `oblique` one of 14deg
// (CSS Fonts 4 §2.4).
fn slant_of(style: &str) -> crate::font_faces::Slant {
    use crate::font_faces::Slant;
    match style {
        "normal" => Slant::NORMAL,
        "italic" => Slant::Italic,
        oblique => Slant::Oblique(oblique.strip_prefix("oblique ").and_then(|a| a.strip_suffix("deg")).and_then(|a| a.parse().ok()).unwrap_or(Slant::DEFAULT_OBLIQUE)),
    }
}

// `CSS.supports(conditionText)`: a `<supports-condition>`, or a bare declaration (`display: grid`), as the engine
// evaluates one in an `@supports` rule.
pub(crate) fn supports_condition(text: &str) -> bool {
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    let Ok(condition) = parser.parse_entirely(parse_condition_or_declaration) else { return false };
    let url = url_data("about:blank");
    condition.eval(&context(&url, Kind::Style, false))
}

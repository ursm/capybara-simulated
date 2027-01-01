// The style engine's side of the CSS Typed OM (typed-om.js): what a property's value comes to as typed values — a
// declaration of a block's, a computed value, the text `CSSStyleValue.parse()` is given — as stylo reifies it
// (`style::typed_om`), and, where stylo has none for a value, by what the value serializes to: a keyword alone, a number
// and its unit, a math function, an image. A property that takes a comma-separated list has a value for each item of it;
// a shorthand's, and any other the Typed OM has no object for, is its text alone.

use std::rc::Rc;

use cssparser::{Parser, ParserInput, Token, TokenSerializationType};
use style::properties::{CustomDeclarationValue, LonghandId, PropertyDeclaration, PropertyDeclarationId, PropertyId};
use style::custom_properties::AttrTaint;
use style::properties_and_values::rule::SyntaxDescriptor;
use style::properties_and_values::syntax::data_type::DataType;
use style::properties_and_values::syntax::{Component, ComponentName, Multiplier};
use style::properties_and_values::value::{AllowComputationallyDependent, SpecifiedValue as RegisteredValue};
use style::stylesheets::CssRuleType;
use style::typed_om::{
    KeywordValue, MathValue, NumericType, NumericValue, PerspectiveValue, ToTyped, TransformComponent, TypedValue,
    TypedValueList, UnitValue,
};
use style::values::generics::calc::CalcUnits;
use style::values::resolved;
use style::values::specified::calc::{CalcNode, CalcParseFlags};
use style_traits::{StyleParseErrorKind, ToCss};

use crate::cssom_decl::{self, Block, Key, Kind};
use crate::dom::{NodeId, RealmArena};
use crate::style::StyleEngine;

pub(crate) enum Value {
    // (…with no object of the Typed OM's of its own: its text)
    Opaque(String),
    Keyword(String),
    Unparsed(Vec<Segment>),
    Image(String),
    Numeric(NumericValue),
    Transform(Vec<TransformComponent>),
}
pub(crate) enum Segment {
    Text(String),
    // A `var()`: its custom property's name, and its fallback.
    Variable(String, Option<Vec<Segment>>),
}

// The values of the property `name` in the block of `key` (cssom_decl.rs): None where it does not set it.
fn declared(key: &Key, made: Option<Rc<Block>>, name: &str) -> Option<Vec<Value>> {
    let id = cssom_decl::property(name, key)?;
    let current = cssom_decl::current(key, made);
    let Block::Properties(block) = &*current else { return None };
    match id.as_shorthand() {
        Ok(_) => {
            let mut text = String::new();
            let _ = block.property_value_to_css(&id, &mut text);
            (!text.is_empty()).then(|| vec![of_shorthand(name, text)])
        }
        Err(longhand) => Some(of_declaration(name, block.get(longhand)?.0)),
    }
}

// The values `text` comes to as the property `name`: None where it is no value of it.
fn parsed(name: &str, text: &str) -> Option<Vec<Value>> {
    let (key, block) = block_of(name, text)?;
    declared(&key, Some(Rc::new(block)), name)
}
// …the block that declares it, alone.
fn block_of(name: &str, text: &str) -> Option<(Key, Block)> {
    let key = Key::new("", Kind::Style, false, "about:blank");
    let block = cssom_decl::set(&key, None, name, text, false)?.into_block();
    Some((key, block))
}

// The computed values of the property `name` of `id`: None for an element of no style, and a custom property it has none
// of.
fn computed(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, name: &str, now: f64) -> Option<Vec<Value>> {
    let property = PropertyId::parse_enabled_for_all_content(name).ok()?;
    let longhand = match property.as_shorthand() {
        Ok(_) => return engine.property_value(arena, id, &property, None, now).map(|text| vec![of_shorthand(name, text)]),
        Err(PropertyDeclarationId::Custom(wanted)) => {
            let style = engine.computed_style(arena, id, None, now)?;
            let custom = style.custom_properties();
            let value = custom.inherited.get(wanted).or_else(|| custom.non_inherited.get(wanted))?;
            return Some(of_registered(engine.registration_of(wanted).syntax.as_ref(), &value.to_css_string()));
        }
        Err(PropertyDeclarationId::Longhand(longhand)) => longhand,
    };
    let style = engine.computed_style(arena, id, None, now)?;
    let mut text = String::new();
    style.computed_or_resolved_value(longhand, None, &mut text).ok()?;
    // (…a length as the page wrote it: a zoom scales used values (CSS Viewport 1 §4), but the engine computes them scaled. Chrome;
    // Firefox tells the scaled ones, though not of a `matrix()`)
    let mut unscaled = (!style.effective_zoom.is_one() && (text.contains("px") || text.contains("matrix"))).then(|| resolved::Context {
        style: &style,
        for_property: PropertyId::NonCustom(longhand.into()),
        current_longhand: Some(longhand),
    });
    if unscaled.is_some() {
        text.clear();
        style.computed_or_resolved_value(longhand, unscaled.as_mut(), &mut text).ok()?;
    }
    let text = crate::style::declared_or_remembered(&style, longhand, text);
    if longhand == LonghandId::D {
        let path = crate::svg_geometry::computed_path(arena.get(id)?, &style);
        return Some(vec![of_item(name, &path.to_css_string())]);
    }
    if COMPUTED_TEXT_ALONE.contains(&name) {
        return Some(vec![Value::Opaque(text)]);
    }
    Some(of_value(name, style.computed_or_resolved_typed_value_list(longhand, unscaled.as_mut()), &text))
}

// The computed value of a custom property, by the syntax it is registered with (css-properties-values-api-1 §6.2) — the
// first of its components `text` is a value of, as in the parse — or, of any syntax or none, its tokens.
fn of_registered(syntax: Option<&SyntaxDescriptor>, text: &str) -> Vec<Value> {
    let takes = |component: &&Component| {
        let alone = SyntaxDescriptor::from_str(&component.to_css_string(), false);
        alone.is_ok_and(|alone| {
            let url = cssom_decl::url_data("about:blank");
            let mut input = ParserInput::new(text);
            let mut parser = Parser::new(&mut input);
            parser
                .parse_entirely(|input| RegisteredValue::parse(input, &alone, &url, None, AllowComputationallyDependent::Yes, AttrTaint::default()))
                .is_ok()
        })
    };
    let Some(component) = syntax.and_then(|syntax| syntax.components.iter().find(takes)) else {
        return vec![Value::Unparsed(segments(text))];
    };
    let items = match component.multiplier() {
        Some(Multiplier::Comma) => list_items(text),
        Some(Multiplier::Space) => words(text),
        None => vec![text],
    };
    let items: Vec<Value> = items.into_iter().map(|item| of_component(component.name(), item)).collect();
    // (…a list with an item no object says, a transform function or a gradient among them, its text whole; but of colors, each
    // its own: both browsers')
    let whole = !matches!(component.name(), ComponentName::DataType(DataType::Color)) && items.iter().any(|item| matches!(item, Value::Opaque(_)));
    if whole { vec![Value::Opaque(text.to_owned())] } else { items }
}
fn of_component(name: &ComponentName, text: &str) -> Value {
    let opaque = || Value::Opaque(text.to_owned());
    match name {
        ComponentName::Ident(_) | ComponentName::DataType(DataType::CustomIdent) => Value::Keyword(text.to_owned()),
        ComponentName::DataType(DataType::Color) if text.eq_ignore_ascii_case("currentcolor") => Value::Keyword(text.to_owned()),
        ComponentName::DataType(DataType::Image) if is_url(text) => Value::Image(text.to_owned()),
        ComponentName::DataType(
            DataType::Color | DataType::Image | DataType::Url | DataType::String | DataType::TransformFunction | DataType::TransformList,
        ) => opaque(),
        ComponentName::DataType(_) => numeric(text).map_or_else(opaque, Value::Numeric),
    }
}

// The name of the `index`th of the custom properties `id` has computed values of, by the code units of a JavaScript
// string: None past the last.
fn custom_name(engine: &mut StyleEngine, arena: &RealmArena, id: NodeId, index: usize, now: f64) -> Option<String> {
    let style = engine.computed_style(arena, id, None, now)?;
    let custom = style.custom_properties();
    let mut names: Vec<&str> = custom.inherited.iter().chain(custom.non_inherited.iter()).map(|(name, _)| &**name).collect();
    let by_units = |a: &&str, b: &&str| a.encode_utf16().cmp(b.encode_utf16());
    (index < names.len()).then(|| format!("--{}", names.select_nth_unstable_by(index, by_units).1))
}

// (…its text, a `var()` or a CSS-wide keyword too, which the draft has its own objects for: both browsers' — but `all`,
// which takes nothing but keywords)
fn of_shorthand(name: &str, text: String) -> Value {
    if name == "all" { Value::Keyword(text) } else { Value::Opaque(text) }
}

fn of_declaration(name: &str, declaration: &PropertyDeclaration) -> Vec<Value> {
    match declaration {
        PropertyDeclaration::CSSWideKeyword(wide) => vec![Value::Keyword(wide.keyword.to_str().to_owned())],
        PropertyDeclaration::WithVariables(_) => {
            // (…none of its own where a shorthand's `var()` sets it)
            let text = css(declaration);
            vec![if text.is_empty() { Value::Opaque(text) } else { Value::Unparsed(segments(&text)) }]
        }
        PropertyDeclaration::Custom(custom) => vec![match custom.value {
            CustomDeclarationValue::CSSWideKeyword(keyword) => Value::Keyword(keyword.to_str().to_owned()),
            _ => Value::Unparsed(segments(&css(declaration))),
        }],
        _ => of_value(name, declaration.to_typed_value_list(), &css(declaration)),
    }
}
fn css(declaration: &PropertyDeclaration) -> String {
    let mut text = String::new();
    let _ = declaration.to_css(&mut text);
    text
}

// ── what a property's values reify as ──
// The Typed OM's draft (§5.2) has a rule for each property, a third of them left blank; those here are the ones that
// part from the common one — a keyword, a numeric value, an image, a transform each its object — as the draft, or both
// browsers where it is silent, have them.
//
// The properties whose value is its text alone, whatever it is but a CSS-wide keyword.
const TEXT_ALONE: &[&str] = &[
    "-webkit-line-clamp", "align-content", "align-items", "align-self", "animation-range-end", "animation-range-start",
    "aspect-ratio", "background-position-x", "background-position-y", "border-image-repeat", "border-spacing",
    "color-scheme", "fill", "font-family", "hyphenate-limit-chars", "justify-content", "justify-items", "justify-self",
    "list-style-type", "overflow-clip-margin", "scroll-timeline-name", "stroke", "timeline-scope", "view-timeline-inset",
    "view-timeline-name", "zoom",
];
// …those whose computed value is, being a value for each side, corner or axis, or for each gap (but for the logical corners,
// of which WPT's logical.html has one value: Chrome's, as it has of the physical ones; neither draft nor Firefox has any)…
const COMPUTED_TEXT_ALONE: &[&str] = &[
    "border-bottom-left-radius", "border-bottom-right-radius", "border-image-outset", "border-image-slice",
    "border-image-width", "border-top-left-radius", "border-top-right-radius", "column-rule-style", "column-rule-width",
    "scroll-snap-align",
];
// …those with no object but for the keywords that stand alone in them — `none`, `normal`, `auto` — what else they take a
// name of the author's or a compound…
const KEYWORD_ALONE: &[&str] = &[
    "anchor-name", "anchor-scope", "content", "font-palette", "font-variant-alternates", "grid-column-end",
    "grid-column-start", "grid-row-end", "grid-row-start", "paint-order", "position-try-fallbacks", "rotate", "scale",
    "text-decoration-inset", "text-emphasis-style", "transition-property", "view-transition-name", "will-change",
];
// …and the list-valued ones, with a value for each item of a list: those whose lists are matched up with each other's.
const LISTS: &[&str] = &[
    "animation-composition", "animation-delay", "animation-direction", "animation-duration", "animation-fill-mode",
    "animation-iteration-count", "animation-name", "animation-play-state", "animation-timeline", "animation-timing-function",
    "background-attachment", "background-blend-mode", "background-clip", "background-image", "background-origin",
    "background-repeat", "background-size", "mask-clip", "mask-composite", "mask-image", "mask-mode", "mask-origin",
    "mask-repeat", "mask-size", "transition-behavior", "transition-delay", "transition-duration", "transition-timing-function",
];
fn is_list(name: &str) -> bool {
    LISTS.contains(&name)
}
// Whether a numeric value of the property is an object, and so one out of the property's range is kept, in a `calc()`.
fn takes_numbers(name: &str) -> bool {
    let shorthand = PropertyId::parse_enabled_for_all_content(name).is_ok_and(|id| id.as_shorthand().is_ok());
    !shorthand && !TEXT_ALONE.contains(&name) && !KEYWORD_ALONE.contains(&name)
}
fn reifies(name: &str, value: &Value) -> bool {
    match value {
        _ if TEXT_ALONE.contains(&name) => false,
        Value::Keyword(keyword) if KEYWORD_ALONE.contains(&name) => {
            matches!((name, &**keyword), (_, "none" | "normal" | "auto") | ("anchor-scope", "all") | ("font-palette", "light" | "dark"))
        }
        _ => !KEYWORD_ALONE.contains(&name),
    }
}

// A value as stylo reifies it, where it does, or else by the text it serializes to.
fn of_value(name: &str, typed: Option<TypedValueList>, text: &str) -> Vec<Value> {
    // (…a `contain-intrinsic-*` of `auto`, to stylo what comes after that: Chrome's; Firefox has that too, and the whole of
    // `auto none` a `CSSKeywordValue`)
    if let Some(values) = typed.filter(|_| !text.starts_with("auto ")).and_then(objects) {
        if (values.len() == 1 || is_list(name)) && values.iter().all(|value| reifies(name, value)) {
            return values;
        }
    }
    // (…a list an object for each item where every one has its own, or else its text whole: both browsers')
    if is_list(name) {
        let items: Vec<Value> = list_items(text).into_iter().map(|item| of_item(name, item)).collect();
        if !items.iter().any(|item| matches!(item, Value::Opaque(_))) {
            return items;
        }
    }
    vec![of_item(name, text)]
}
fn objects(list: TypedValueList) -> Option<Vec<Value>> {
    let values: Option<Vec<Value>> = list
        .values
        .into_iter()
        .map(|value| match value {
            // (…`border-area text`, one keyword to stylo, but no `CSSKeywordValue`: both browsers')
            TypedValue::Keyword(KeywordValue(keyword)) => Some(keyword.to_string()).filter(|keyword| !keyword.contains(' ')).map(Value::Keyword),
            TypedValue::Numeric(numeric) => Some(Value::Numeric(numeric)),
            TypedValue::Transform(components) => Some(Value::Transform(components.into_iter().collect())),
            // (…read as it is written, by `of_item`; and one with a `var()`, before stylo is asked: `of_declaration`)
            TypedValue::Image(_) | TypedValue::Unparsed(_) => None,
        })
        .collect();
    values.filter(|values| !values.is_empty())
}
fn of_item(name: &str, text: &str) -> Value {
    Some(object(name, text)).filter(|value| reifies(name, value)).unwrap_or_else(|| Value::Opaque(text.to_owned()))
}
fn object(name: &str, text: &str) -> Value {
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    let Ok(token) = parser.next().cloned() else { return Value::Opaque(text.to_owned()) };
    match token {
        // (…a named colour is no keyword, `currentcolor` one)
        Token::Ident(ident) if parser.is_exhausted() && (ident.eq_ignore_ascii_case("currentcolor") || !is_color(name, &ident)) => {
            Value::Keyword(ident.to_string())
        }
        Token::UnquotedUrl(_) | Token::Function(_) if is_url(text) && takes_images(name) => Value::Image(text.to_owned()),
        _ => match numeric(text) {
            Some(value) => Value::Numeric(value),
            None => Value::Opaque(text.to_owned()),
        },
    }
}
fn is_url(text: &str) -> bool {
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    parser.expect_url().is_ok() && parser.is_exhausted()
}
// (…an image of a `url()` alone an object, a gradient's its text: both browsers', where the draft has any image one)
fn takes_images(name: &str) -> bool {
    cssom_decl::supports(name, "linear-gradient(red, red)")
}
// Whether `ident` is a colour, in a property that takes one.
fn is_color(name: &str, ident: &str) -> bool {
    cssom_decl::supports("color", ident) && cssom_decl::supports(name, "rgb(1, 2, 3)")
}
// The items of a comma-separated list, by its top-level commas.
fn list_items(text: &str) -> Vec<&str> {
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    let (mut items, mut from) = (Vec::new(), 0);
    loop {
        match parser.next_including_whitespace_and_comments() {
            // (…by where it ends: a function before it is passed over only as it is read)
            Ok(Token::Comma) => {
                let end = parser.position().byte_index();
                items.push(text[from..end - 1].trim());
                from = end;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    items.push(text[from..].trim());
    items
}

// …and of a space-separated one, by its top-level white space.
fn words(text: &str) -> Vec<&str> {
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    let (mut items, mut from) = (Vec::new(), 0);
    loop {
        match parser.next_including_whitespace_and_comments() {
            Ok(Token::WhiteSpace(_)) => {
                let end = parser.position().byte_index();
                items.push(text[from..end].trim());
                from = end;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    items.push(text[from..].trim());
    items
}

// The numeric value `text` is, alone — a number, a percentage, a dimension of a unit CSS has, a math function — or None
// (`CSSNumericValue.parse()`).
fn numeric(text: &str) -> Option<NumericValue> {
    let url = cssom_decl::url_data("about:blank");
    let context = cssom_decl::rule_context(&url, CssRuleType::Style, false);
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    parser
        .parse_entirely(|input| {
            let location = input.current_source_location();
            let value = match input.next()?.clone() {
                Token::Number { value, .. } => unit(value, "number"),
                Token::Percentage { unit_value, .. } => unit(unit_value * 100.0, "percent"),
                Token::Dimension { value, unit: name, .. } => unit(value, &name.to_ascii_lowercase()),
                Token::Function(name) => {
                    let function = CalcNode::math_function(&context, &name, location)?;
                    // (…simplified, but where it divides by a dimension, which stylo has no simplification of)
                    let flags = CalcParseFlags::new(CalcUnits::ALL);
                    let node = match input.try_parse(|input| CalcNode::parse(&context, input, function, flags)) {
                        Ok(mut node) => {
                            node.simplify_and_sort();
                            node
                        }
                        Err(_) => CalcNode::parse(&context, input, function, flags.new_without_in_place_operations())?,
                    };
                    match node.to_typed_value() {
                        Some(TypedValue::Numeric(value)) => Some(value),
                        _ => None,
                    }
                }
                _ => None,
            };
            value.ok_or_else(|| location.new_custom_error(StyleParseErrorKind::UnspecifiedError))
        })
        .ok()
}
fn unit(value: f32, unit: &str) -> Option<NumericValue> {
    let numeric_type = NumericType::try_from_unit(unit).ok()?;
    Some(NumericValue::Unit(UnitValue { numeric_type, value, unit: unit.into() }))
}

// Whether `first` and `second`, one written after the other, would run together into a token neither has: a comment between
// them keeps them apart, by the pairs CSS Syntax §9 tells — but a delimiter's, whose two browsers leave as they are.
fn runs_together(first: &str, second: &str) -> bool {
    // (…in a block it leaves open, by what is in that; one it closes ends in a token nothing joins)
    let first = first.rfind(['(', '[', '{']).filter(|at| at + 1 < first.len()).map_or(first, |at| &first[at + 1..]);
    if first.ends_with([')', ']', '}']) || second.starts_with(['=', '|']) {
        return false;
    }
    let kind = |text: &str, last: bool| {
        let mut input = ParserInput::new(text);
        let mut parser = Parser::new(&mut input);
        let mut kind = TokenSerializationType::Nothing;
        while let Ok(token) = parser.next_including_whitespace_and_comments() {
            kind = token.serialization_type();
            if !last {
                break;
            }
        }
        kind
    };
    kind(first, true).needs_separator_when_before(kind(second, false))
}

// The segments of a value with `var()`s in it (Typed OM §5.1), whatever else of it they are in: the text between them,
// and each one's custom property and fallback.
fn segments(text: &str) -> Vec<Segment> {
    let mut input = ParserInput::new(text);
    let mut parser = Parser::new(&mut input);
    let (mut out, mut from) = (Vec::new(), 0);
    gather(&mut parser, text, &mut from, &mut out);
    if from < text.len() {
        out.push(Segment::Text(text[from..].to_owned()));
    }
    out
}
fn gather<'i>(parser: &mut Parser<'i, '_>, text: &str, from: &mut usize, out: &mut Vec<Segment>) {
    loop {
        let start = parser.position().byte_index();
        let is_reference = match parser.next_including_whitespace_and_comments() {
            Ok(Token::Function(name)) => name.eq_ignore_ascii_case("var"),
            Ok(Token::ParenthesisBlock | Token::SquareBracketBlock | Token::CurlyBracketBlock) => false,
            Ok(_) => continue,
            Err(_) => return,
        };
        if !is_reference {
            let _ = parser.parse_nested_block(|block| {
                gather(block, text, from, out);
                Ok::<_, cssparser::ParseError<'i, ()>>(())
            });
            continue;
        }
        let reference = parser.parse_nested_block(|block| {
            let name = block.expect_ident_cloned()?;
            let fallback = block.try_parse(|b| b.expect_comma()).is_ok().then(|| {
                let at = block.position().byte_index();
                while block.next_including_whitespace_and_comments().is_ok() {}
                at..block.position().byte_index()
            });
            Ok::<_, cssparser::ParseError<'i, ()>>((name, fallback))
        });
        let Ok((name, fallback)) = reference else { continue };
        if *from < start {
            out.push(Segment::Text(text[*from..start].to_owned()));
        }
        out.push(Segment::Variable(name.to_string(), fallback.map(|range| segments(&text[range]))));
        *from = parser.position().byte_index();
    }
}

// ── the wire ──
// A value as typed-om.js reads one: an array, its first member the kind.
const OPAQUE: u32 = 0;
const KEYWORD: u32 = 1;
const UNPARSED: u32 = 2;
const IMAGE: u32 = 3;
const UNIT: u32 = 4;
const MATH: u32 = 5;
const TRANSFORM: u32 = 6;
// …a calculation's second its operator…
const SUM: u32 = 0;
const PRODUCT: u32 = 1;
const NEGATE: u32 = 2;
const INVERT: u32 = 3;
const MIN: u32 = 4;
const MAX: u32 = 5;
const CLAMP: u32 = 6;
// …and a transform's component, its function and whether it is a 2D one, then its values — a matrix's its entries.
const TRANSLATE: u32 = 0;
const ROTATE: u32 = 1;
const SCALE: u32 = 2;
const SKEW: u32 = 3;
const SKEW_X: u32 = 4;
const SKEW_Y: u32 = 5;
const PERSPECTIVE: u32 = 6;
const MATRIX: u32 = 7;

type Local<'s> = v8::Local<'s, v8::Value>;
fn kind_of<'s>(scope: &mut v8::PinScope<'s, '_>, kind: u32) -> Local<'s> {
    v8::Integer::new_from_unsigned(scope, kind).into()
}
// (…an f32 the shortest decimal that is it, read as a double: 0.1, as script has it)
fn number_of<'s>(scope: &mut v8::PinScope<'s, '_>, n: f32) -> Local<'s> {
    v8::Number::new(scope, n.to_string().parse().unwrap_or(f64::from(n))).into()
}
fn text_of<'s>(scope: &mut v8::PinScope<'s, '_>, text: &str) -> Local<'s> {
    v8::String::new(scope, text).unwrap_or_else(|| v8::String::empty(scope)).into()
}
fn list_of<'s>(scope: &mut v8::PinScope<'s, '_>, items: &[Local<'s>]) -> Local<'s> {
    v8::Array::new_with_elements(scope, items).into()
}
fn value_of<'s>(scope: &mut v8::PinScope<'s, '_>, value: &Value) -> Local<'s> {
    let (kind, text) = match value {
        Value::Numeric(numeric) => return numeric_of(scope, numeric),
        Value::Unparsed(segments) => return unparsed_of(scope, segments),
        Value::Transform(components) => {
            let mut items = vec![kind_of(scope, TRANSFORM)];
            for component in components {
                items.push(component_of(scope, component));
            }
            return list_of(scope, &items);
        }
        Value::Opaque(text) => (OPAQUE, text),
        Value::Keyword(text) => (KEYWORD, text),
        Value::Image(text) => (IMAGE, text),
    };
    let items = [kind_of(scope, kind), text_of(scope, text)];
    list_of(scope, &items)
}
fn unparsed_of<'s>(scope: &mut v8::PinScope<'s, '_>, segments: &[Segment]) -> Local<'s> {
    let mut items = vec![kind_of(scope, UNPARSED)];
    for segment in segments {
        items.push(match segment {
            Segment::Text(text) => text_of(scope, text),
            Segment::Variable(name, fallback) => {
                let fallback = match fallback {
                    Some(segments) => unparsed_of(scope, segments),
                    None => v8::null(scope).into(),
                };
                let reference = [text_of(scope, name), fallback];
                list_of(scope, &reference)
            }
        });
    }
    list_of(scope, &items)
}
fn numeric_of<'s>(scope: &mut v8::PinScope<'s, '_>, value: &NumericValue) -> Local<'s> {
    let math = match value {
        NumericValue::Unit(unit) => {
            let items = [kind_of(scope, UNIT), number_of(scope, unit.value), text_of(scope, unit.unit_str())];
            return list_of(scope, &items);
        }
        NumericValue::Math(math) => math,
    };
    let (operator, operands): (u32, &[NumericValue]) = match math {
        MathValue::Sum(sum) => (SUM, &sum.values),
        MathValue::Product(values) => (PRODUCT, values),
        MathValue::Negate(value) => (NEGATE, std::slice::from_ref(value)),
        MathValue::Invert(value) => (INVERT, std::slice::from_ref(value)),
        MathValue::Min(values) => (MIN, values),
        MathValue::Max(values) => (MAX, values),
        MathValue::Clamp(values) => (CLAMP, &**values),
    };
    let mut items = vec![kind_of(scope, MATH), kind_of(scope, operator)];
    for operand in operands {
        items.push(numeric_of(scope, operand));
    }
    list_of(scope, &items)
}
fn component_of<'s>(scope: &mut v8::PinScope<'s, '_>, component: &TransformComponent) -> Local<'s> {
    let (function, is_2d, values): (u32, bool, Vec<&NumericValue>) = match component {
        TransformComponent::Translate(t) => (TRANSLATE, t.is_2d, vec![&t.x, &t.y, &t.z]),
        TransformComponent::Rotate(r) => (ROTATE, r.is_2d, vec![&r.x, &r.y, &r.z, &r.angle]),
        TransformComponent::Scale(s) => (SCALE, s.is_2d, vec![&s.x, &s.y, &s.z]),
        TransformComponent::Skew(s) => (SKEW, true, vec![&s.ax, &s.ay]),
        TransformComponent::SkewX(ax) => (SKEW_X, true, vec![ax]),
        TransformComponent::SkewY(ay) => (SKEW_Y, true, vec![ay]),
        TransformComponent::Perspective(p) => {
            let length = match &p.length {
                PerspectiveValue::Numeric(length) => numeric_of(scope, length),
                PerspectiveValue::Keyword(KeywordValue(keyword)) => value_of(scope, &Value::Keyword(keyword.to_string())),
            };
            let items = [kind_of(scope, PERSPECTIVE), v8::Boolean::new(scope, false).into(), length];
            return list_of(scope, &items);
        }
        TransformComponent::Matrix(m) => {
            let e = &m.matrix;
            let entries = [
                e.m11, e.m12, e.m13, e.m14, e.m21, e.m22, e.m23, e.m24, e.m31, e.m32, e.m33, e.m34, e.m41, e.m42, e.m43, e.m44,
            ];
            let mut items = vec![kind_of(scope, MATRIX), v8::Boolean::new(scope, m.is_2d).into()];
            for entry in entries {
                items.push(number_of(scope, entry));
            }
            return list_of(scope, &items);
        }
    };
    let mut items = vec![kind_of(scope, function), v8::Boolean::new(scope, is_2d).into()];
    for value in values {
        items.push(numeric_of(scope, value));
    }
    list_of(scope, &items)
}
fn answer(scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>, values: Option<Vec<Value>>) {
    let Some(values) = values else { return rv.set_null() };
    let items: Vec<_> = values.iter().map(|value| value_of(scope, value)).collect();
    rv.set(list_of(scope, &items));
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "typedParse", parse_op);
    crate::dom::register(scope, ns, "typedNumeric", numeric_op);
    crate::dom::register(scope, ns, "typedDeclared", declared_op);
    crate::dom::register(scope, ns, "typedComputed", computed_op);
    crate::dom::register(scope, ns, "typedCustomName", custom_name_op);
    crate::dom::register(scope, ns, "typedIsList", is_list_op);
    crate::dom::register(scope, ns, "typedTakesNumbers", takes_numbers_op);
    crate::dom::register(scope, ns, "cssNumberText", number_text_op);
    crate::dom::register(scope, ns, "cssRunsTogether", runs_together_op);
}
// __dom.typedParse(name, text) -> the values `text` comes to as the property (`parsed`); null where it is none of it.
fn parse_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (name, text) = (args.get(0).to_rust_string_lossy(scope), args.get(1).to_rust_string_lossy(scope));
    answer(scope, &mut rv, parsed(&name, &text));
}
// __dom.typedNumeric(text) -> the numeric value it is (`numeric`), or null.
fn numeric_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let text = args.get(0).to_rust_string_lossy(scope);
    match numeric(&text) {
        Some(value) => rv.set(numeric_of(scope, &value)),
        None => rv.set_null(),
    }
}
// __dom.typedDeclared(text, kind, docNid, base, name, nid, rule) -> the values the block has of the property
// (`declared`); null where it does not set it.
fn declared_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let key = crate::dom::decl_key(scope, &args);
    let made = crate::dom::written_style(scope, &args, &key, 5);
    let name = args.get(4).to_rust_string_lossy(scope);
    answer(scope, &mut rv, declared(&key, made, &name));
}
// __dom.typedComputed(nid, name) -> the element's computed values of the property (`computed`); null where it has none.
fn computed_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let name = args.get(1).to_rust_string_lossy(scope);
    // (…the layout first where a computed value is its to say: a box an anchor places)
    if crate::resolved::settled_read(scope, |engine, arena, now| crate::resolved::is_anchored(engine, arena, id, None, now)) == Some(true) {
        let cid = crate::dom::realm_id(scope);
        if crate::walk_ops::lay_out_around(scope, cid, id).is_err() {
            return;
        }
    }
    let values = crate::resolved::settled_read(scope, |engine, arena, now| computed(engine, arena, id, &name, now)).flatten();
    answer(scope, &mut rv, values);
}
// __dom.typedCustomName(nid, index) -> the `index`th of its custom properties' names (`custom_name`); undefined past them.
fn custom_name_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let index = args.get(1).uint32_value(scope).unwrap_or(u32::MAX) as usize;
    let name = crate::resolved::settled_read(scope, |engine, arena, now| custom_name(engine, arena, id, index, now)).flatten();
    if let Some(name) = name.and_then(|name| v8::String::new(scope, &name)) {
        rv.set(name.into());
    }
}
// __dom.typedIsList(name) -> whether the property is a list-valued one (`LISTS`).
fn is_list_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(is_list(&args.get(0).to_rust_string_lossy(scope)));
}
// __dom.typedTakesNumbers(name) -> whether a numeric value of the property is an object (`takes_numbers`).
fn takes_numbers_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    rv.set_bool(takes_numbers(&args.get(0).to_rust_string_lossy(scope)));
}
// "Serialize a CSS <number>" (CSSOM §6.7.2): no more than six decimals, and no exponent but from 1e16 on: both
// browsers'.
fn number_text(n: f64) -> String {
    if n.abs() >= 1e16 {
        return format!("{n:e}").replace('e', "e+");
    }
    let text = format!("{n:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0".to_owned() } else { text.to_owned() }
}
// __dom.cssNumberText(number) -> the number as CSS writes it.
fn number_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let n = args.get(0).number_value(scope).unwrap_or(f64::NAN);
    if let Some(text) = v8::String::new(scope, &number_text(n)) {
        rv.set(text.into());
    }
}
// __dom.cssRunsTogether(first, second) -> whether the two texts need a comment between them (`runs_together`).
fn runs_together_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let (first, second) = (args.get(0).to_rust_string_lossy(scope), args.get(1).to_rust_string_lossy(scope));
    rv.set_bool(runs_together(&first, &second));
}

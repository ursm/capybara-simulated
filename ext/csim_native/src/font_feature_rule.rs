// CSSOM's writes of an `@font-feature-values` rule (css-fonts-4 §CSSFontFeatureValuesRule, §CSSFontFeatureValuesMap): its
// family list, and the feature value declarations of one of its blocks. The engine holds such a rule immutably, so a write
// makes another of it, which takes its place in the list of rules it is in (the sheet's, or a grouping rule's) and under
// the handle its CSSOM object names it by. (KNOWN LIMIT: no `@historical-forms` block, which the engine's rule has none of:
// what a script sets in that map is the map's alone.)

use cssparser::{Parser, ParserInput};
use style::servo_arc::Arc;
use style::shared_lock::{Locked, SharedRwLock};
use style::stylesheets::font_feature_values_rule::{
    parse_family_name_list, FFVDeclaration, FontFeatureValuesRule, PairValues, SingleValue, VectorValues,
};
use style::stylesheets::{CssRule, CssRuleType, CssRules};
use style::Atom;

use crate::dom::{handle_arg, register, rules_moved, with_sheets};
use crate::sheets::{Rule, SheetStore};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "fontFeatureFamily", family_op, context_id);
    register(scope, ns, "fontFeatureSet", set_op, context_id);
    register(scope, ns, "fontFeatureDelete", delete_op, context_id);
}

// Rule `handle` made the one `edit` makes of it, in `list` — the list of rules holding it, none for a rule removed — and for
// its CSSOM object: whether it is an `@font-feature-values` rule that `edit` took.
fn rewrite(
    store: &mut SheetStore,
    lock: &SharedRwLock,
    handle: u32,
    list: Option<Arc<Locked<CssRules>>>,
    edit: impl FnOnce(&mut FontFeatureValuesRule) -> bool,
) -> bool {
    let Some(Rule::Css(CssRule::FontFeatureValues(old))) = store.rule(handle).map(|r| r.rule.clone()) else { return false };
    let mut made = (*old).clone();
    if !edit(&mut made) {
        return false;
    }
    let made = Arc::new(made);
    if let Some(list) = list {
        let mut guard = lock.write();
        let held = |rule: &&mut CssRule| matches!(rule, CssRule::FontFeatureValues(r) if Arc::ptr_eq(r, &old));
        if let Some(slot) = list.write_with(&mut guard).0.iter_mut().find(held) {
            *slot = CssRule::FontFeatureValues(made.clone());
        }
    }
    store.set_rule(handle, Rule::Css(CssRule::FontFeatureValues(made)));
    true
}

// What each op takes first: (handle, sheetId, parentHandle) — the rule, and the sheet and the rule holding it (-1 each for
// none) — and what it does with them: the rule rewritten (`rewrite`) by `edit`, the cascade told.
fn write(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, edit: impl FnOnce(&mut FontFeatureValuesRule) -> bool) {
    let Some(handle) = handle_arg(scope, args, 0) else { return };
    let (sheet, parent) = (handle_arg(scope, args, 1), handle_arg(scope, args, 2));
    let took = with_sheets(scope, args, |store, lock| {
        let list = if sheet.is_none() && parent.is_none() { None } else { crate::cssom_rule::target_list(store, lock, sheet.unwrap_or(0), parent) };
        rewrite(store, lock, handle, list.map(|(rules, _)| rules), edit)
    });
    if took {
        rules_moved(scope, args, sheet);
    }
}

// __dom.fontFeatureFamily(handle, sheetId, parentHandle, text): the rule's families the ones `text` parses to — text that is
// no family name list leaving them as they were, as a value that does not parse leaves any CSSOM attribute.
fn family_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let text = args.get(3).to_rust_string_lossy(scope);
    let url = crate::cssom_decl::url_data("about:blank");
    let context = crate::cssom_decl::rule_context(&url, CssRuleType::FontFeatureValues, false);
    let mut input = ParserInput::new(&text);
    let Ok(families) = Parser::new(&mut input).parse_entirely(|p| parse_family_name_list(&context, p)) else { return };
    write(scope, &args, |rule| {
        rule.family_names = families;
        true
    });
}

// `name` given `value` in a block's `declarations`: in the place it has there, or after every other.
fn put<T>(declarations: &mut Vec<FFVDeclaration<T>>, name: Atom, value: T) -> bool {
    match declarations.iter_mut().find(|d| d.name == name) {
        Some(d) => d.value = value,
        None => declarations.push(FFVDeclaration { name, value }),
    }
    true
}

// How many values a declaration of the block `block` takes at most (css-fonts-4 §"Multi-valued feature value definitions").
fn limit(block: &str) -> usize {
    match block {
        "styleset" => usize::MAX,
        "character-variant" => 2,
        _ => 1,
    }
}
// __dom.fontFeatureSet(handle, sheetId, parentHandle, block, name, values): the feature value `name` of the block `block` (its
// at-rule's name) set to `values` — an InvalidAccessError where they are more than the block takes, or none at all.
fn set_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let (block, name) = (args.get(3).to_rust_string_lossy(scope), args.get(4).to_rust_string_lossy(scope));
    let Ok(list) = v8::Local::<v8::Array>::try_from(args.get(5)) else { return };
    let values: Vec<u32> = (0..list.length()).filter_map(|i| list.get_index(scope, i)).filter_map(|v| v.uint32_value(scope)).collect();
    if values.is_empty() || values.len() > limit(&block) {
        let words = "Failed to execute 'set' on 'CSSFontFeatureValuesMap': Invalid number of values for this feature type.";
        return crate::clone::throw_named(scope, "InvalidAccessError", words);
    }
    let name = Atom::from(name);
    write(scope, &args, |rule| match block.as_str() {
        "swash" => put(&mut rule.swash, name, SingleValue(values[0])),
        "stylistic" => put(&mut rule.stylistic, name, SingleValue(values[0])),
        "ornaments" => put(&mut rule.ornaments, name, SingleValue(values[0])),
        "annotation" => put(&mut rule.annotation, name, SingleValue(values[0])),
        "character-variant" => put(&mut rule.character_variant, name, PairValues(values[0], values.get(1).copied())),
        "styleset" => put(&mut rule.styleset, name, VectorValues(values)),
        _ => false,
    });
}

// __dom.fontFeatureDelete(handle, sheetId, parentHandle, block, name): the feature value `name` of the block `block` removed —
// every one where it is null.
fn delete_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let block = args.get(3).to_rust_string_lossy(scope);
    let name = args.get(4).is_string().then(|| Atom::from(args.get(4).to_rust_string_lossy(scope)));
    fn remove<T>(declarations: &mut Vec<FFVDeclaration<T>>, name: &Option<Atom>) -> bool {
        declarations.retain(|d| name.as_ref().is_some_and(|n| d.name != *n));
        true
    }
    write(scope, &args, |rule| match block.as_str() {
        "swash" => remove(&mut rule.swash, &name),
        "stylistic" => remove(&mut rule.stylistic, &name),
        "ornaments" => remove(&mut rule.ornaments, &name),
        "annotation" => remove(&mut rule.annotation, &name),
        "character-variant" => remove(&mut rule.character_variant, &name),
        "styleset" => remove(&mut rule.styleset, &name),
        _ => false,
    });
}

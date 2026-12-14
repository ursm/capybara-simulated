// A CSSStyleSheet's own steps (CSSOM §6.1): what makes a constructed one, what makes it of other text, and who may read or
// edit a sheet's rules — its origin-clean and disallow modification flags (sheets.rs `StoredSheet`), refused here in the
// DOMExceptions CSSOM names. Its rules are cssom_rule.rs's; the object, and the promise `replace()` returns, the bindings'
// (cssom.js).

use crate::dom::{handle_arg, own_sheet, realm, realm_id, register, rule_array, rules_moved, with_sheets};
use crate::sheets::{SheetSource, StoredSheet};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>, context_id: i32) {
    register(scope, ns, "sheetConstruct", construct_op, context_id);
    register(scope, ns, "sheetReplace", replace_op, context_id);
    register(scope, ns, "sheetReplacePending", replace_pending_op, context_id);
    register(scope, ns, "sheetRules", rules_op, context_id);
}

// Realm `cid`'s document's base URL, and whether it is in quirks mode: what a constructed sheet is made in.
fn document_of(scope: &mut v8::PinScope<'_, '_>, cid: i32) -> (String, bool) {
    let arena = realm(scope, cid);
    let doc = arena.realm_document(cid);
    let base = doc.map(|d| arena.document_base_url(d)).unwrap_or_default();
    (base, arena.document_mode(doc).0)
}

// __dom.sheetConstruct(baseURL, media, disabled) -> [id, location, base URL] of a new constructed sheet, empty until it is
// given text (CSSOM "create a constructed CSSStyleSheet"): its location its document's base URL, its stylesheet base URL
// the `baseURL` given (null for none) parsed against that — a NotAllowedError where it is no URL — and its media list
// `media` as the engine serializes it.
fn construct_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = realm_id(scope, &args);
    let (location, quirks) = document_of(scope, cid);
    let base = if args.get(0).is_string() {
        let given = args.get(0).to_rust_string_lossy(scope);
        match ada_url::Url::parse(&given, Some(&location)) {
            Ok(url) => url.href().to_owned(),
            Err(_) => {
                let words = "Failed to construct 'CSSStyleSheet': Constructing a constructed stylesheet with an invalid base URL is not allowed.";
                return crate::clone::throw_named(scope, "NotAllowedError", words);
            }
        }
    } else {
        location.clone()
    };
    let media = crate::cssom_rule::media_text(&args.get(1).to_rust_string_lossy(scope));
    let disabled = args.get(2).is_true();
    let source = SheetSource { css: String::new(), base: base.clone(), media: media.clone(), constructed: true, located: false };
    let id = with_sheets(scope, &args, |store, lock| {
        let (id, _) = store.make(lock, &source, quirks);
        if let Some(sheet) = store.stored_mut(id) {
            sheet.media_text = media.encode_utf16().collect();
            sheet.disabled = disabled;
        }
        id
    });
    let items = [
        v8::Integer::new_from_unsigned(scope, id).into(),
        crate::subresource_obtain::text(scope, &location),
        crate::subresource_obtain::text(scope, &base),
    ];
    rv.set(v8::Array::new_with_elements(scope, &items).into());
}

// Whether the sheet argument 0 names may be made of other text by `member`, `replace` or `replaceSync`: a constructed one
// alone, that no `replace()` is making of some already — else a NotAllowedError.
fn may_replace(scope: &mut v8::PinScope<'_, '_>, args: &v8::FunctionCallbackArguments<'_>, sheet: u32, member: &str) -> bool {
    let (constructed, pending) =
        with_sheets(scope, args, |store, _| store.get(sheet).map_or((false, false), |s| (s.constructed, s.modification_disallowed)));
    if !constructed {
        let words = format!("Failed to execute '{member}' on 'CSSStyleSheet': Can't call {member} on non-constructed CSSStyleSheets.");
        crate::clone::throw_named(scope, "NotAllowedError", &words);
    } else if pending {
        throw_pending(scope, &format!("execute '{member}' on"));
    }
    constructed && !pending
}
// …a modification refused as a `replace()` is pending.
fn throw_pending(scope: &mut v8::PinScope<'_, '_>, what: &str) {
    let words = format!("Failed to {what} 'CSSStyleSheet': Can't modify the stylesheet while a replace() is pending.");
    crate::clone::throw_named(scope, "NotAllowedError", &words);
}
// __dom.sheetReplacePending(sheet): `replace()` begun — the text its task's to make the sheet of, modification disallowed
// until then.
fn replace_pending_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(sheet) = handle_arg(scope, &args, 0) else { return };
    if may_replace(scope, &args, sheet, "replace") {
        with_sheets(scope, &args, |store, _| store.stored_mut(sheet).map(|s| s.modification_disallowed = true));
    }
}
// __dom.sheetReplace(sheet, text, landed): the constructed sheet made of `text` — its `@import`s ignored, at the base URL it
// was made at, under the media list it has — as `replaceSync()` makes it, or (`landed`) as the task `replace()` queued does,
// modification allowed again. The engine takes it as the new sheet it is at its next set.
fn replace_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(sheet) = handle_arg(scope, &args, 0) else { return };
    let landed = args.get(2).is_true();
    if !landed && !may_replace(scope, &args, sheet, "replaceSync") {
        return;
    }
    let css = args.get(1).to_rust_string_lossy(scope);
    let cid = realm_id(scope, &args);
    let (_, quirks) = document_of(scope, cid);
    with_sheets(scope, &args, |store, lock| {
        let Some(stored) = store.stored_mut(sheet) else { return };
        if landed {
            stored.modification_disallowed = false;
        }
        let base = stored.sheet.0.contents.read_with(&lock.read()).url_data.as_str().to_owned();
        let media = String::from_utf16_lossy(&stored.media_text);
        let source = SheetSource { css, base, media, constructed: true, located: false };
        store.replace(lock, sheet, &source, quirks);
    });
    rules_moved(scope, &args, Some(sheet));
}

// __dom.sheetRules(sheet, version, what, modifying) -> [version, handle, interface, …]: the sheet's rules, or undefined where
// it is of the text it was of at `version` still, whose rules the caller has. `what` — "read the 'cssRules' property from",
// "execute 'insertRule' on" — is for a script: a SecurityError where the sheet's origin-clean flag is unset, its rules no
// script of another origin's to read nor edit; and, `modifying`, a NotAllowedError where modification is disallowed.
fn rules_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(sheet) = handle_arg(scope, &args, 0) else { return };
    let state = |s: &StoredSheet| (s.version, s.origin_dirty, s.modification_disallowed);
    let Some((version, dirty, disallowed)) = with_sheets(scope, &args, |store, _| store.get(sheet).map(state)) else { return };
    let what = args.get(2).to_rust_string_lossy(scope);
    if dirty {
        return crate::clone::throw_named(scope, "SecurityError", &format!("Failed to {what} 'CSSStyleSheet': Cannot access rules"));
    }
    if disallowed && args.get(3).is_true() {
        return throw_pending(scope, &what);
    }
    if args.get(1).uint32_value(scope) == Some(version) && args.get(1).is_number() {
        return;
    }
    own_sheet(scope, &args, sheet);
    let rules = with_sheets(scope, &args, |store, lock| crate::cssom_rule::sheet_rules(store, lock, sheet)).unwrap_or_default();
    rv.set(rule_array(scope, Some(version), &rules));
}

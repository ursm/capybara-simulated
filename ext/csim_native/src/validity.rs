// HTML constraint validation over the arena: whether a control is a candidate (`willValidate`), which of its
// constraints it suffers from (`validity`), and the pseudo-classes read off those — `:valid`, `:invalid` (a form or a
// fieldset by its controls), `:user-valid`, `:user-invalid`, `:in-range`, `:out-of-range`. dom-nodes.js `validity`
// is what a page reads them through (`validityFlags`, `willValidate`).
//
// `pattern` is an ECMAScript regular expression, compiled with the `v` flag: regress (a JS-syntax engine in Rust)
// evaluates it over the value's UTF-16 code units, as a page's RegExp does, from a cache of compiled patterns.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::deep_stack::on_deep_stack;
use crate::input_value::{number_of, parse_float, step_scale};
use web_atoms::local_name;
use crate::dom::{
    NodeData, NodeId, NodeKind, RealmArena, STATE_CHECKED, STATE_CHECKED_DIRTY, STATE_DIRTY_BY_USER, STATE_FORM_ASSOCIATED,
    STATE_HAS_FILES, STATE_SELECTED, STATE_SELECTED_DIRTY, STATE_SELECTED_INIT, STATE_USER_INTERACTED,
};

// The ValidityState flags.
pub(crate) const VALUE_MISSING: u16 = 1;
pub(crate) const TYPE_MISMATCH: u16 = 1 << 1;
pub(crate) const PATTERN_MISMATCH: u16 = 1 << 2;
pub(crate) const TOO_LONG: u16 = 1 << 3;
pub(crate) const TOO_SHORT: u16 = 1 << 4;
pub(crate) const RANGE_UNDERFLOW: u16 = 1 << 5;
pub(crate) const RANGE_OVERFLOW: u16 = 1 << 6;
pub(crate) const STEP_MISMATCH: u16 = 1 << 7;
pub(crate) const BAD_INPUT: u16 = 1 << 8;
// (…the bindings' to set, `setCustomValidity`'s)
#[cfg(test)]
pub(crate) const CUSTOM_ERROR: u16 = 1 << 9;

// HTML "normalize newlines": every CRLF and every lone CR a LF.
pub(crate) fn normalize_newlines(units: impl Iterator<Item = u16>) -> Vec<u16> {
    let mut units = units.peekable();
    let mut out = Vec::new();
    while let Some(u) = units.next() {
        if u == 0x0D {
            units.next_if_eq(&0x0A);
            out.push(0x0A);
        } else {
            out.push(u);
        }
    }
    out
}

// An element's custom validity: the flags it suffers from that no constraint of its own decides — a listed control's
// custom error (`setCustomValidity`), a form-associated custom element's every flag (its internals' `setValidity`) — and
// the validation message given with them.
pub(crate) struct CustomValidity {
    flags: u16,
    message: Box<[u16]>,
}

fn is_ascii_ws(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ')
}
fn trim_ascii_ws(s: &str) -> &str {
    s.trim_matches(is_ascii_ws)
}

// HTML "rules for parsing non-negative integers" — the rules for parsing integers, a negative value none (`-0` is 0) —
// or None.
pub(crate) fn parse_non_negative(s: &str) -> Option<u64> {
    parse_html_integer(s).and_then(|v| u64::try_from(v).ok())
}
// …one above 0 that fits an IDL `unsigned long` attribute, which a field's `size` and a textarea's `cols` and `rows` are no
// count without (HTML §2.6.1; Chrome and Firefox size their boxes so too).
pub(crate) fn parse_positive(s: &str) -> Option<u64> {
    parse_non_negative(s).filter(|v| (1..=crate::reflect::MAX_LONG as u64).contains(v))
}

// An exact decimal (coefficient, digits after the point), for a step check a double cannot resolve.
fn exact_decimal(s: &str) -> Option<(i128, i32)> {
    let s = trim_ascii_ws(s);
    let (mantissa, exp) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], s[i + 1..].parse::<i32>().ok()?),
        None => (s, 0),
    };
    let (neg, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => (true, m),
        None => (false, mantissa.strip_prefix('+').unwrap_or(mantissa)),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{int}{frac}");
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) || digits.len() > 36 {
        return None;
    }
    let mut coeff: i128 = digits.parse().ok()?;
    if neg {
        coeff = -coeff;
    }
    let mut scale = frac.len() as i32 - exp;
    if scale < 0 {
        coeff = coeff.checked_mul(10i128.checked_pow((-scale) as u32)?)?;
        scale = 0;
    }
    Some((coeff, scale))
}
fn decimal_step_mismatch(value: &str, step: &str, base: &str) -> Option<bool> {
    let (v, s, b) = (exact_decimal(value)?, exact_decimal(step)?, exact_decimal(base)?);
    if s.0 == 0 {
        return None;
    }
    let scale = v.1.max(s.1).max(b.1);
    let lift = |d: (i128, i32)| d.0.checked_mul(10i128.checked_pow((scale - d.1) as u32)?);
    Some((lift(v)? - lift(b)?) % lift(s)? != 0)
}

// HTML's "valid e-mail address" (dom-nodes.js's `emailRe`): a local part of the permitted characters, `@`, and a
// domain of labels of letters, digits and inner hyphens (63 at most) — one label is enough. The JS side validates the
// value the `value` getter returns, whose domain is IDNA-converted to ASCII (`user@お.com` → `user@xn--t8j.com`);
// the arena has no UTS 46 tables yet, so a label with non-ASCII characters in it stands for its conversion — taken as
// one that converts (the ASCII among it still held to the rule), its length unchecked.
fn valid_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else { return false };
    let local_ok = !local.is_empty()
        && local.bytes().all(|c| c.is_ascii_alphanumeric() || b".!#$%&'*+/=?^_`{|}~-".contains(&c));
    let label_ok = |l: &str| {
        let unicode = !l.is_ascii();
        (unicode && !l.is_empty() || (1..=63).contains(&l.len()))
            && l.chars().all(|c| !c.is_ascii() || c.is_ascii_alphanumeric() || c == '-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    local_ok && domain.split('.').all(label_ok)
}

// A numeric or temporal input's range and step, in its type's numbers: its `min` and `max` where they are valid, its
// step base (`min`, else the `value` attribute, else the type's default) and its step (the type's default for none or
// an invalid one) — none for a type without one, a step of 0 for `any`.
struct StepRange {
    min: Option<f64>,
    max: Option<f64>,
    base: f64,
    step: f64,
}
fn step_range(n: &NodeData, ty: &str) -> Option<StepRange> {
    let (scale, default_step) = step_scale(ty)?;
    let min = n.plain_attr("min").and_then(|m| number_of(ty, m));
    let max = n.plain_attr("max").and_then(|m| number_of(ty, m));
    let base = min.or_else(|| n.plain_attr("value").and_then(|x| number_of(ty, x))).unwrap_or(if ty == "week" {
        number_of("week", "1970-W01").unwrap_or(0.0)
    } else {
        0.0
    });
    let step = match n.plain_attr("step") {
        Some(s) if s.eq_ignore_ascii_case("any") => 0.0,
        s => s.and_then(parse_float).filter(|&x| x > 0.0).unwrap_or(default_step) * scale,
    };
    Some(StepRange { min, max, base, step })
}

// A value of `ty` as Chrome's validation messages write it, en-US: a number as JavaScript does (to 15 significant
// digits, as a step's arithmetic leaves it), a date `01/05/2020`, a time `1:05:30.250 PM` (seconds and their fraction
// where there are any, a U+202F before the day period), a local date and time the two with a comma between, a month
// `May 2020`, a week `Week 05, 2020`.
fn localized_value(ty: &str, x: f64) -> String {
    if matches!(ty, "number" | "range") {
        return crate::numbers::to_js_string(crate::numbers::to_precision(x, 15));
    }
    let value = crate::input_value::value_of(ty, x);
    let date = |d: &str| match d.splitn(3, '-').collect::<Vec<_>>()[..] {
        [y, m, d] => format!("{m}/{d}/{y}"),
        _ => d.to_owned(),
    };
    let clock = |t: &str| {
        let (hm, sec) = t.split_at(t.len().min(5));
        let (h, m) = hm.split_once(':').unwrap_or((hm, "00"));
        let h: u32 = h.parse().unwrap_or(0);
        let mut out = format!("{}:{m}", if h % 12 == 0 { 12 } else { h % 12 });
        if let Some(sec) = sec.strip_prefix(':') {
            let (whole, frac) = sec.split_once('.').unwrap_or((sec, ""));
            out.push(':');
            out.push_str(whole);
            if !frac.is_empty() {
                out.push_str(&format!(".{frac:0<3}"));
            }
        }
        // (…U+202F NARROW NO-BREAK SPACE before the day period, as Chrome's ICU writes it)
        out + if h < 12 { "\u{202F}AM" } else { "\u{202F}PM" }
    };
    match ty {
        "date" => date(&value),
        "time" => clock(&value),
        "datetime-local" => match value.split_once('T') {
            Some((d, t)) => format!("{}, {}", date(d), clock(t)),
            None => value,
        },
        "month" => match value.split_once('-') {
            Some((y, m)) => {
                const MONTHS: [&str; 12] = [
                    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
                ];
                let name = m.parse::<usize>().ok().and_then(|m| MONTHS.get(m.wrapping_sub(1))).copied().unwrap_or(m);
                format!("{name} {y}")
            }
            None => value,
        },
        "week" => match value.split_once("-W") {
            Some((y, w)) => format!("Week {w}, {y}"),
            None => value,
        },
        _ => value,
    }
}

// The typeMismatch message of an email input of value `val` (a list of addresses where `multiple`), as Chrome words it:
// of the first address that is no valid e-mail address, what is wrong with it — no `@`, nothing before or after it, a
// character neither part may hold (one of no ASCII the domain may: it stands for its IDNA conversion), a dot where a
// label should be — or that it is none.
fn email_mismatch(val: &str, multiple: bool) -> String {
    let address = if multiple { val.split(',').map(trim_ascii_ws).find(|a| !valid_email(a)).unwrap_or("") } else { val };
    if address.is_empty() {
        return "Please enter a non-empty email address.".into();
    }
    let Some((local, domain)) = address.split_once('@') else {
        return format!("Please include an '@' in the email address. '{address}' is missing an '@'.");
    };
    if local.is_empty() {
        return format!("Please enter a part followed by '@'. '{address}' is incomplete.");
    }
    if domain.is_empty() {
        return format!("Please enter a part following '@'. '{address}' is incomplete.");
    }
    if let Some(c) = local.chars().find(|&c| !c.is_ascii_alphanumeric() && !".!#$%&'*+/=?^_`{|}~-".contains(c)) {
        return format!("A part followed by '@' should not contain the symbol '{c}'.");
    }
    if let Some(c) = domain.chars().find(|&c| c.is_ascii() && !c.is_ascii_alphanumeric() && c != '-' && c != '.') {
        return format!("A part following '@' should not contain the symbol '{c}'.");
    }
    if domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return format!("'.' is used at a wrong position in '{domain}'.");
    }
    "Please enter an email address.".into()
}

impl RealmArena {
    // A control's value as its `value` getter reads it before sanitization: the live value once dirty, else the
    // `value` attribute — a `<textarea>`'s child text, newlines normalized.
    pub(crate) fn raw_value(&self, n: &NodeData) -> String {
        String::from_utf16_lossy(&self.raw_value_units(n))
    }
    // …exactly, as UTF-16.
    pub(crate) fn raw_value_units(&self, n: &NodeData) -> Vec<u16> {
        if let Some(v) = &n.value {
            return v.to_vec();
        }
        if n.local_name == local_name!("textarea") {
            let text = n.children.iter().filter_map(|&c| self.get(c)).filter(|t| t.kind == NodeKind::Text).flat_map(|t| t.data.iter().copied());
            return normalize_newlines(text);
        }
        n.plain_attr_units("value").unwrap_or_default()
    }
    // An `<input>`'s value, sanitized for its type as the `value` getter returns it (`input_value::sanitize`) — for the
    // types a constraint reads the value of (a colour is none of them).
    pub(crate) fn sanitized_value(&self, n: &NodeData, ty: &str) -> String {
        crate::input_value::sanitize(ty, &self.raw_value(n), &crate::input_value::Attrs::of(n), &|v, _| v.to_string())
    }

    // `id`'s custom validity becomes `flags`, with `message` its validation message, newlines normalized — none, and no
    // message, for no flags — and whether that changed it (what `:valid` / `:invalid` read).
    pub(crate) fn set_custom_validity(&mut self, id: NodeId, flags: u16, message: &[u16]) -> bool {
        let next = (flags != 0).then(|| CustomValidity { flags, message: normalize_newlines(message.iter().copied()).into() });
        let had = self.custom_validity.get(&id);
        if had.map(|c| (c.flags, &c.message)) == next.as_ref().map(|c| (c.flags, &c.message)) {
            return false;
        }
        match next {
            Some(c) => self.custom_validity.insert(id, c),
            None => self.custom_validity.remove(&id),
        };
        self.mutations += 1;
        self.state_epoch += 1;
        self.generations.bump(crate::dom::GEN_STYLE_STATE);
        true
    }
    // `validationMessage`: a form-associated custom element's, the one its internals were given; a listed control's, none
    // unless it is a candidate that suffers from a constraint — then its custom one, else the user agent's for the first
    // it suffers from that has one (Chrome's words).
    pub(crate) fn validation_message(&self, id: NodeId) -> Vec<u16> {
        let custom = self.custom_validity.get(&id).map_or(&[][..], |c| &c.message);
        if self.get(id).is_some_and(|n| n.state & STATE_FORM_ASSOCIATED != 0) {
            return custom.to_vec();
        }
        if !self.will_validate(id) {
            return Vec::new();
        }
        if !custom.is_empty() {
            return custom.to_vec();
        }
        self.constraint_message(id, self.validity(id)).encode_utf16().collect()
    }
    // The user agent's message for a control suffering from the constraints `v`: the first of them, in Chrome's order —
    // bad input, valueMissing, typeMismatch, patternMismatch, tooLong, tooShort, rangeUnderflow, rangeOverflow,
    // stepMismatch — in Chrome's words, en-US, a value in it as Chrome's message writes it (`localized_value`). HTML asks
    // for "a suitable message" wherever a candidate suffers from a constraint; Firefox's words are others.
    fn constraint_message(&self, id: NodeId, v: u16) -> String {
        let Some(n) = self.get(id) else { return String::new() };
        let tag = &*n.local_name;
        let ty = if tag == "input" { n.input_type() } else { "" };
        if v & BAD_INPUT != 0 {
            let half_filled = "Please enter a valid value. The field is incomplete or has an invalid date.";
            return if ty == "number" { "Please enter a number." } else { half_filled }.into();
        }
        if v & VALUE_MISSING != 0 {
            let message = match (tag, ty) {
                ("select", _) => "Please select an item in the list.",
                (_, "checkbox") => "Please check this box if you want to proceed.",
                (_, "radio") => "Please select one of these options.",
                (_, "file") if n.plain_attr("multiple").is_some() => "Please select one or more files.",
                (_, "file") => "Please select a file.",
                _ => "Please fill out this field.",
            };
            return message.into();
        }
        let val = if tag == "textarea" { self.raw_value(n) } else { self.sanitized_value(n, ty) };
        if v & TYPE_MISMATCH != 0 {
            return if ty == "email" { email_mismatch(&val, n.plain_attr("multiple").is_some()) } else { "Please enter a URL.".into() };
        }
        if v & PATTERN_MISMATCH != 0 {
            return "Please match the requested format.".into();
        }
        let len = val.encode_utf16().count();
        if v & TOO_LONG != 0 {
            let max = n.plain_attr("maxlength").and_then(parse_non_negative).unwrap_or_default();
            return format!("Please shorten this text to {max} characters or less (you are currently using {len} characters).");
        }
        if v & TOO_SHORT != 0 {
            let min = n.plain_attr("minlength").and_then(parse_non_negative).unwrap_or_default();
            let unit = if len == 1 { "character" } else { "characters" };
            return format!("Please lengthen this text to {min} characters or more (you are currently using {len} {unit}).");
        }
        let (Some(range), Some(num)) = (step_range(n, ty), number_of(ty, &val)) else { return String::new() };
        let numeric = matches!(ty, "number" | "range");
        if v & (RANGE_UNDERFLOW | RANGE_OVERFLOW) != 0 {
            if let (Some(min), Some(max)) = (range.min, range.max) {
                let (lo, hi) = (localized_value(ty, min), localized_value(ty, max));
                // (…a range of one value; a reversed one — a time's, which accepts what lies outside it; any other
                // type's, which accepts nothing, its bounds the author's mistake)
                if min == max {
                    return format!("Value must be {lo}.");
                }
                if min > max {
                    return match ty {
                        "time" => format!("Value must be between {lo} and {hi}."),
                        _ if numeric => format!("Minimum value ({lo}) must be less than the maximum value ({hi})."),
                        _ => format!("Minimum date ({lo}) must come before Maximum date ({hi})."),
                    };
                }
            }
        }
        if let Some(min) = range.min.filter(|_| v & RANGE_UNDERFLOW != 0) {
            let min = localized_value(ty, min);
            return if numeric { format!("Value must be greater than or equal to {min}.") } else { format!("Value must be {min} or later.") };
        }
        if let Some(max) = range.max.filter(|_| v & RANGE_OVERFLOW != 0) {
            let max = localized_value(ty, max);
            return if numeric { format!("Value must be less than or equal to {max}.") } else { format!("Value must be {max} or earlier.") };
        }
        if v & STEP_MISMATCH == 0 {
            return String::new();
        }
        // (…the valid values nearest the value: the one it rounds to on the step grid within the range, and the one a
        // step from that on its other side — or that one alone, the other past the range: Blink's StepRange)
        let (lo, hi) = (range.min.unwrap_or(f64::NEG_INFINITY), range.max.unwrap_or(f64::INFINITY));
        let rounded = range.base + ((num.clamp(lo, hi.max(lo)) - range.base) / range.step).round() * range.step;
        let near = if rounded > hi { rounded - range.step } else if rounded < lo { rounded + range.step } else { rounded };
        let other = if near < num { near + range.step } else { near - range.step };
        if other < lo || other > hi {
            return format!("Please enter a valid value. The nearest valid value is {}.", localized_value(ty, near));
        }
        let (a, b) = if near < other { (near, other) } else { (other, near) };
        format!("Please enter a valid value. The two nearest valid values are {} and {}.", localized_value(ty, a), localized_value(ty, b))
    }

    // `willValidate`: a submittable control of a validating kind — an `<input>` but a hidden / reset / button one, a
    // Submit-state `<button>`, a `<select>`, a `<textarea>`, a form-associated custom element — that is not actually
    // disabled, not `readonly` (an input, a textarea, a form-associated custom element), and not in a `<datalist>`.
    pub(crate) fn will_validate(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id).filter(|n| n.is_html()) else { return false };
        let face = n.state & STATE_FORM_ASSOCIATED != 0;
        let candidate = face
            || match &*n.local_name {
                "input" => !matches!(n.input_type(), "hidden" | "reset" | "button"),
                "button" => self.is_submit_button(id),
                "select" | "textarea" => true,
                _ => false,
            };
        if !candidate || self.is_actually_disabled(id) {
            return false;
        }
        // (…`readonly` specified, whatever the input's type — the attribute's constraint validation clause bars an
        // `<input>` with it, a color, a file or a submit one too (form-validation-willValidate) — and a textarea's, a
        // form-associated custom element's)
        if (face || matches!(&*n.local_name, "input" | "textarea")) && n.plain_attr("readonly").is_some() {
            return false;
        }
        let mut cur = self.parent_of(id);
        while let Some(c) = cur {
            if self.get(c).is_some_and(|p| p.is_html_named("datalist")) {
                return false;
            }
            cur = self.parent_of(c);
        }
        true
    }

    // The constraints `id` suffers from (dom-nodes.js `validity`), as the flags above.
    pub(crate) fn validity(&self, id: NodeId) -> u16 {
        let Some(n) = self.get(id).filter(|n| n.is_html()) else { return 0 };
        let mut v = self.custom_validity.get(&id).map_or(0, |c| c.flags);
        let tag = &*n.local_name;
        if !matches!(tag, "input" | "textarea" | "select") {
            return v;
        }
        let ty = if tag == "input" { n.input_type() } else { "" };
        let dirty_by_user = n.state & STATE_DIRTY_BY_USER != 0;
        if tag == "select" {
            if n.plain_attr("required").is_some() && self.select_suffers_value_missing(id) {
                v |= VALUE_MISSING;
            }
            return v;
        }
        let val = if tag == "textarea" { self.raw_value(n) } else { self.sanitized_value(n, ty) };
        let checkable = matches!(ty, "checkbox" | "radio");
        let empty = match ty {
            "checkbox" | "radio" => !self.is_checked(id),
            "file" => n.state & STATE_HAS_FILES == 0,
            _ => val.is_empty(),
        };
        if tag == "input" && ty == "number" && dirty_by_user {
            let raw = self.raw_value(n);
            if !raw.is_empty() && crate::validity::parse_number_field(&raw).is_none() {
                v |= BAD_INPUT;
            }
        } else if self.is_half_filled(id) {
            v |= BAD_INPUT;
        }
        // valueMissing: a radio by its GROUP — some member required, none checked; any other where `required`
        // applies, on a mutable control (disabled / readonly spare only the types readonly applies to), when empty.
        if ty == "radio" {
            if n.plain_attr("name").is_some_and(|name| !name.is_empty()) && self.radio_group_misses_required(id) {
                v |= VALUE_MISSING;
            }
        } else {
            let required_applies = tag != "input" || crate::input_types::facts(ty) & crate::input_types::REQUIRED != 0;
            let readonly_applies = tag == "textarea" || crate::input_types::facts(ty) & crate::input_types::READONLY != 0;
            let mutable = !(readonly_applies && self.is_actually_disabled(id)) && !n.is_read_only();
            if required_applies && n.plain_attr("required").is_some() && empty && mutable {
                v |= VALUE_MISSING;
            }
        }
        if checkable || tag != "input" && tag != "textarea" || empty {
            return v;
        }
        if tag == "input" && crate::input_types::facts(ty) & crate::input_types::FREE_TEXT != 0 && self.pattern_mismatch(n, ty) {
            v |= PATTERN_MISMATCH;
        }
        if tag == "input" {
            let bad_type = match ty {
                "email" if n.plain_attr("multiple").is_some() => !val.split(',').map(trim_ascii_ws).all(valid_email),
                "email" => !valid_email(&val),
                "url" => {
                    let scheme = val.find("://").map(|i| &val[..i]);
                    !scheme.is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphabetic()))
                }
                _ => false,
            };
            if bad_type {
                v |= TYPE_MISMATCH;
            }
        }
        if dirty_by_user && (tag == "textarea" || crate::input_types::facts(ty) & crate::input_types::FREE_TEXT != 0) {
            let len = val.encode_utf16().count() as u64;
            if n.plain_attr("minlength").and_then(parse_non_negative).is_some_and(|min| len < min) {
                v |= TOO_SHORT;
            }
            if n.plain_attr("maxlength").and_then(parse_non_negative).is_some_and(|max| len > max) {
                v |= TOO_LONG;
            }
        }
        // (A range's value is sanitized into its range and onto its step — it suffers from neither.)
        if tag == "input" && ty != "range" {
            v |= self.range_and_step(n, ty, &val);
        }
        v
    }

    // rangeUnderflow / rangeOverflow / stepMismatch of a numeric or temporal input with value `val`.
    fn range_and_step(&self, n: &NodeData, ty: &str, val: &str) -> u16 {
        let Some(range) = step_range(n, ty) else { return 0 };
        let Some(num) = number_of(ty, val) else { return 0 };
        let mut v = 0;
        let (min, max) = (range.min, range.max);
        match (min, max) {
            // A reversed range — a time's, the one type of a periodic domain — accepts value <= max or >= min: a value
            // between suffers both. Any other type's min above its max leaves no value in range.
            (Some(lo), Some(hi)) if lo > hi && ty == "time" => {
                if num > hi && num < lo {
                    v |= RANGE_UNDERFLOW | RANGE_OVERFLOW;
                }
            }
            _ => {
                if min.is_some_and(|lo| num < lo) {
                    v |= RANGE_UNDERFLOW;
                }
                if max.is_some_and(|hi| num > hi) {
                    v |= RANGE_OVERFLOW;
                }
            }
        }
        if range.step <= 0.0 {
            return v;
        }
        let (base, step_value) = (range.base, range.step);
        let explicit = n.plain_attr("step").filter(|s| parse_float(s).is_some_and(|x| x > 0.0));
        let exact = if matches!(ty, "number" | "range") {
            let step_str = explicit.map(str::to_string).unwrap_or_else(|| format!("{step_value}"));
            let base_str = n
                .plain_attr("min")
                .filter(|m| parse_float(m).is_some())
                .or_else(|| n.plain_attr("value").filter(|x| parse_float(x).is_some()))
                .unwrap_or("0");
            decimal_step_mismatch(val, &step_str, base_str)
        } else {
            None
        };
        let mismatch = exact.unwrap_or_else(|| {
            let rem = ((num - base) % step_value).abs();
            let tol = if matches!(ty, "number" | "range") { 1e-9 * step_value.abs().max(1.0) } else { 0.0 };
            rem > tol && (rem - step_value).abs() > tol
        });
        if mismatch {
            v |= STEP_MISMATCH;
        }
        v
    }

    // A `<select>`'s valueMissing: nothing selected — or, for a drop-down box,
    // only its placeholder label option (an empty-valued first option, in no optgroup).
    fn select_suffers_value_missing(&self, id: NodeId) -> bool {
        let options = self.list_of_options(id);
        let selected: Vec<NodeId> = options.iter().copied().filter(|&o| self.is_selected(o)).collect();
        if self.is_list_box(id) {
            return selected.is_empty();
        }
        let placeholder = options
            .first()
            .copied()
            .filter(|&o| self.option_value(o).is_empty() && self.element_ancestor(o, &web_atoms::ns!(html), "optgroup", false).is_none_or(|g| !self.shadow_including_ancestor(id, g)));
        selected.is_empty() || (selected.len() == 1 && Some(selected[0]) == placeholder)
    }
    // The select's list of options: its option descendants in tree order past transparent wrappers, an optgroup's
    // (not a nested optgroup's), none under an `<hr>`, a `<datalist>`, a nested `<select>` or a `<selectedcontent>`, whose
    // options are copies or the page's own — HTML elements each, an
    // element of another namespace named so only a wrapper.
    pub(crate) fn list_of_options(&self, select: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        self.find_option(select, false, &mut |o| {
            out.push(o);
            false
        });
        out
    }
    pub(crate) fn first_selected_option(&self, select: NodeId) -> Option<NodeId> {
        let mut first = None;
        self.find_option(select, false, &mut |o| {
            first = self.is_selected(o).then_some(o);
            first.is_some()
        });
        first
    }
    // …its options in order until `found` says one is the one wanted: whether one was.
    fn find_option(&self, node: NodeId, in_optgroup: bool, found: &mut impl FnMut(NodeId) -> bool) -> bool {
        self.find_item(node, in_optgroup, &mut |item, option| option && found(item))
    }
    // …and the items of its list, the rows that are no option — an optgroup's label, an hr — among them (`found`'s second
    // argument: whether the item is an option).
    pub(crate) fn find_item(&self, node: NodeId, in_optgroup: bool, found: &mut impl FnMut(NodeId, bool) -> bool) -> bool {
        let Some(n) = self.get(node) else { return false };
        n.children.iter().any(|&c| self.find_item_from(c, in_optgroup, found))
    }
    // …of the list `node` is in, `node` itself among them.
    fn find_item_from(&self, node: NodeId, in_optgroup: bool, found: &mut impl FnMut(NodeId, bool) -> bool) -> bool {
        let Some(e) = self.get(node).filter(|e| e.kind == NodeKind::Element) else { return false };
        match if e.is_html() { &*e.local_name } else { "" } {
            "option" => found(node, true),
            "hr" => found(node, false),
            "datalist" | "select" | "selectedcontent" => false,
            "optgroup" if in_optgroup => false,
            "optgroup" => found(node, false) || on_deep_stack(|| self.find_item(node, true, found)),
            _ => on_deep_stack(|| self.find_item(node, in_optgroup, found)),
        }
    }
    // The select whose list of options `option` is in (`collect_options` the other way): its parent, or past one
    // optgroup, or past the elements a customizable select wraps them in — none across an option, a datalist, an hr,
    // a selectedcontent or a second optgroup, or out of the elements.
    pub(crate) fn option_select(&self, option: NodeId) -> Option<NodeId> {
        let mut crossed_optgroup = false;
        let mut cur = self.parent_of(option);
        while let Some(c) = cur {
            let n = self.get(c).filter(|n| n.kind == NodeKind::Element)?;
            match if n.is_html() { &*n.local_name } else { "" } {
                "select" => return Some(c),
                "option" | "datalist" | "hr" | "selectedcontent" => return None,
                "optgroup" if crossed_optgroup => return None,
                "optgroup" => crossed_optgroup = true,
                _ => {}
            }
            cur = n.parent;
        }
        None
    }
    // `id` (`inclusive`) or its nearest ancestor that is an HTML element named `name` — none out of the elements…
    pub(crate) fn html_ancestor(&self, id: NodeId, name: &str, inclusive: bool) -> Option<NodeId> {
        self.element_ancestor(id, &web_atoms::ns!(html), name, inclusive)
    }
    // …or one of namespace `ns`.
    pub(crate) fn element_ancestor(&self, id: NodeId, ns: &web_atoms::Namespace, name: &str, inclusive: bool) -> Option<NodeId> {
        let mut cur = if inclusive { Some(id) } else { self.parent_of(id) };
        while let Some(c) = cur {
            let n = self.get(c).filter(|n| n.kind == NodeKind::Element)?;
            if n.ns == *ns && &*n.local_name == name {
                return Some(c);
            }
            cur = n.parent;
        }
        None
    }
    // An option's state with its selectedness initialised from its `selected` attribute where nothing has done it yet —
    // the default the attribute gives one that is not dirty — however the option entered the tree.
    pub(crate) fn option_initialised(&self, option: NodeId) -> u32 {
        let Some(n) = self.get(option) else { return 0 };
        let state = n.state;
        if state & STATE_SELECTED_INIT != 0 {
            return state;
        }
        let selected = if state & STATE_SELECTED_DIRTY != 0 {
            state & STATE_SELECTED
        } else if n.plain_attr("selected").is_some() {
            STATE_SELECTED
        } else {
            0
        };
        (state & !STATE_SELECTED) | selected | STATE_SELECTED_INIT
    }
    // A select's selected options, in its list of options' order — the first only, with `first` — with each one's index
    // there.
    pub(crate) fn selected_options(&self, select: NodeId, first: bool) -> Vec<(usize, NodeId)> {
        let selected = self
            .list_of_options(select)
            .into_iter()
            .enumerate()
            .filter(|&(_, o)| self.get(o).is_some_and(|n| n.state & STATE_SELECTED != 0));
        if first { selected.take(1).collect() } else { selected.collect() }
    }
    // `select.selectedIndex = …` / `select.value = …`: every option of the select initialised, the first that `pick`
    // takes (by its index and itself) selected and dirty — as a user's pick, not through its `selected` attribute — and
    // every other deselected; none, where it takes none (the select reads back -1, not re-defaulted, as Chrome). The
    // options whose selectedness changed.
    pub(crate) fn select_option(&mut self, select: NodeId, pick: impl Fn(&Self, usize, NodeId) -> bool) -> Vec<NodeId> {
        // (…and a list box's user extends from it from now on: list_box.rs)
        self.list_boxes.forget(select);
        let mut changed = Vec::new();
        let mut picked = false;
        for (i, o) in self.list_of_options(select).into_iter().enumerate() {
            let Some(had) = self.get(o).map(|n| n.state) else { continue };
            let initialised = self.option_initialised(o);
            let next = if !picked && pick(self, i, o) {
                picked = true;
                initialised | STATE_SELECTED | STATE_SELECTED_DIRTY
            } else {
                initialised & !STATE_SELECTED
            };
            if next != had {
                self.set_state(o, next);
            }
            if (next ^ had) & STATE_SELECTED != 0 {
                changed.push(o);
            }
        }
        changed
    }
    // Whether an option is disabled for its select's selectedness (HTML §4.10.10): its own `disabled`, or its nearest
    // optgroup's — across a wrapper of a customizable select — not its select's.
    pub(crate) fn option_disabled(&self, option: NodeId) -> bool {
        if self.get(option).is_some_and(|n| n.plain_attr("disabled").is_some()) {
            return true;
        }
        let mut at = self.parent_of(option);
        while let Some(id) = at {
            let Some(n) = self.get(id).filter(|n| n.kind == NodeKind::Element) else { return false };
            match if n.is_html() { &*n.local_name } else { "" } {
                "optgroup" => return n.plain_attr("disabled").is_some(),
                "select" | "option" | "datalist" | "selectedcontent" => return false,
                _ => at = self.parent_of(id),
            }
        }
        false
    }
    // HTML's selectedness setting algorithm (§4.10.7) for a select that is not `multiple`, `just` the option just
    // selected — inserted selected, or set so — which wins over the others: every option initialised first; then the
    // others cleared where `just` is selected; with none selected, a drop-down box's first option not disabled
    // selected; with more than one, all but the last in tree order cleared. The options whose state it changes, with their new
    // state (`apply_option_states` writes them).
    pub(crate) fn selectedness(&self, select: NodeId, just: Option<NodeId>) -> Vec<(NodeId, u32)> {
        if self.get(select).is_none_or(|n| !n.is_html_named("select") || n.plain_attr("multiple").is_some()) {
            return Vec::new();
        }
        let options = self.list_of_options(select);
        let before: Vec<u32> = options.iter().map(|&o| self.get(o).map_or(0, |n| n.state)).collect();
        let mut state: Vec<u32> = options.iter().map(|&o| self.option_initialised(o)).collect();
        let selected = |s: u32| s & STATE_SELECTED != 0;
        if let Some(at) = just.and_then(|j| options.iter().position(|&o| o == j)).filter(|&at| selected(state[at])) {
            for (i, s) in state.iter_mut().enumerate() {
                if i != at {
                    *s &= !STATE_SELECTED;
                }
            }
        }
        let chosen: Vec<usize> = (0..state.len()).filter(|&i| selected(state[i])).collect();
        if chosen.is_empty() {
            if !self.is_list_box(select) {
                if let Some(i) = (0..options.len()).find(|&i| !self.option_disabled(options[i])) {
                    state[i] |= STATE_SELECTED;
                }
            }
        } else {
            for &i in &chosen[..chosen.len() - 1] {
                state[i] &= !STATE_SELECTED;
            }
        }
        (0..options.len()).filter(|&i| state[i] != before[i]).map(|i| (options[i], state[i])).collect()
    }
    // …and whether `item`'s — an option's, an optgroup's — being disabled or no longer can change what it leaves: where it
    // is in a drop-down box with no option selected. (…a selected one is most often the one found last: `last_selected`,
    // so that a page which enables a select's options one after another doesn't look through them for each: rule 3)
    pub(crate) fn disabling_runs_selectedness(&self, item: NodeId) -> bool {
        let Some(select) = self.element_ancestor(item, &web_atoms::ns!(html), "select", false) else { return false };
        if self.is_list_box(select) {
            return false;
        }
        let listed = |option: NodeId| {
            let parent = self.parent_of(option);
            parent == Some(select) || parent.is_some_and(|p| self.parent_of(p) == Some(select) && self.get(p).is_some_and(|n| n.is_html_named("optgroup")))
        };
        let mut found = self.last_selected.borrow_mut();
        if found.get(&select).is_some_and(|&option| self.is_selected(option) && listed(option)) {
            return false;
        }
        let Some(option) = self.first_selected_option(select) else { return true };
        found.insert(select, option);
        false
    }
    // …and whether `option`'s insertion into `select`'s list of options can change what it leaves (HTML's option
    // insertion steps run it): not where the option is not selected and the select is a list box, or has a selected
    // option already — found without listing the rest, as a `document.write` loop's options each ask (rule 3).
    pub(crate) fn option_insertion_runs_selectedness(&self, select: NodeId, option: NodeId) -> bool {
        if self.option_initialised(option) & STATE_SELECTED != 0 {
            return true;
        }
        !self.is_list_box(select) && !self.find_option(select, false, &mut |o| o != option && self.option_initialised(o) & STATE_SELECTED != 0)
    }
    // What connecting `option` asks of its select, as a connect walk reaches it: the select, and (`OPTION_*`) whether its
    // selectedness setting algorithm runs now — (`parsed`) it was connected by an earlier batch, a drain the parser made
    // among its options, and the option's insertion can change what it leaves (`option_insertion_runs_selectedness`); the
    // select's own batch runs it after the walk, and any other insertion's ran it before — and whether the option's
    // post-connection steps perform a pending update of its `<selectedcontent>` (selected_content.rs `option_performs`).
    // None for neither.
    pub(crate) fn option_connecting(&self, option: NodeId, parsed: bool) -> Option<(NodeId, u32)> {
        if !parsed && self.pending_selected_content.is_empty() {
            return None;
        }
        let select = self.option_select(option)?;
        let flags = self.get(select)?.element_flags;
        let run = parsed && flags & crate::element_flags::EVER_CONNECTED != 0 && self.option_insertion_runs_selectedness(select, option);
        let perform = crate::selected_content::option_performs(self, select);
        (run || perform).then_some((select, if run { OPTION_RUN } else { 0 } | if perform { OPTION_PERFORM } else { 0 }))
    }
    // Whether a change of `nodes` under `parent` touches a select's options — an option or an optgroup among them; or,
    // the parent in a select, an option one of them holds (a customizable select's wrapper of one: its insertion steps
    // run for every inclusive descendant), or a `<selectedcontent>` — so that its select is asked for a reset. A text node
    // or an element holding none, a select's child or not, touches none (a loop appending them ran the algorithm over every option).
    // (…the tags first, as the overwhelming majority of a page's changes are of none, into none: rule 3)
    pub(crate) fn affects_selectedness(&self, parent: NodeId, nodes: &[NodeId]) -> bool {
        let named = |id: NodeId, names: &[&str]| self.get(id).is_some_and(|n| names.iter().any(|&name| n.is_html_named(name)));
        if nodes.iter().any(|&n| named(n, &["option", "optgroup", "selectedcontent"])) {
            return true;
        }
        let holder = |n: &&NodeId| self.get(**n).is_some_and(|d| d.kind == NodeKind::Element && !d.children.is_empty());
        nodes.iter().any(|n| holder(&n))
            && self.element_ancestor(parent, &web_atoms::ns!(html), "select", true).is_some()
            && nodes.iter().filter(holder).any(|&n| self.find_in_tree(n, |_, d| d.is_html_named("option") || d.is_html_named("selectedcontent")).is_some())
    }
    // HTML's "ask for a reset" (§4.10.7) of `nodes`, children of `parent`: inserted into it, moved or removed from it, or an
    // option whose selectedness was set (`Asking`). Where one of them is an option or an optgroup, or holds an option, the
    // select they are (or were) in runs the selectedness setting algorithm — a just-inserted selected option winning over
    // the incumbent: the last of the select's list of options an inserted node holds (or is), each of those initialised
    // from its `selected` attribute first.
    // The select, the options whose selectedness changed and how its `<selectedcontent>` follows (selected_content.rs) — for
    // a tree change, where it is of a selected option, changed the selection, or is of a `multiple` select, by an update it
    // queues; None where no select is affected.
    pub(crate) fn ask_for_reset(&mut self, parent: NodeId, nodes: &[NodeId], asking: Asking) -> Option<crate::selected_content::Reconciled> {
        use crate::selected_content::{content, contents_inserted, queue_update, Reconciled, CONTENT_NONE, CONTENT_UPDATE};
        if !self.affects_selectedness(parent, nodes) {
            return None;
        }
        let (mut at, mut optgroups) = (Some(parent), 0);
        let select = loop {
            let n = self.get(at?)?;
            if n.kind != NodeKind::Element {
                return None;
            }
            match if n.is_html() { &*n.local_name } else { "" } {
                "select" => break at?,
                "option" | "datalist" | "hr" | "selectedcontent" => return None,
                name => {
                    optgroups += usize::from(name == "optgroup");
                    at = n.parent;
                }
            }
        };
        let multiple = self.get(select).is_some_and(|n| n.plain_attr("multiple").is_some());
        let inserted = !matches!(asking, Asking::Removed);
        // (…a `<selectedcontent>` among them is one it has from now, though inserted into no document it updates none)
        let shows = matches!(asking, Asking::Inserted) && contents_inserted(self, select, nodes);
        // (…a moved `<selectedcontent>`'s own update selected_content.rs `select_moved` asks for)
        let follows = |a: &mut Self, touched: bool, optioned: bool| match asking {
            Asking::Set => content(a, select, CONTENT_UPDATE),
            Asking::Moved { within: true } if !multiple => CONTENT_NONE,
            Asking::Inserted if !a.is_connected(select) => CONTENT_NONE,
            _ if touched || shows || multiple && optioned => queue_update(a, select),
            _ => CONTENT_NONE,
        };
        let mut changed = Vec::new();
        let mut just = None;
        // (…one option inserted into its list of options, the overwhelming case — a loop appending them — initialised
        // alone, and the algorithm run only where its insertion can change what it leaves: rule 3)
        if let [option] = *nodes {
            if inserted && self.get(option).is_some_and(|n| n.is_html_named("option")) && self.option_select(option) == Some(select) {
                changed.extend(self.initialise_options(option));
                if !self.option_insertion_runs_selectedness(select, option) {
                    let content = follows(self, false, true);
                    return Some(Reconciled { select, changed, content });
                }
            }
        }
        // (…whether there is an option among them, and a selected one)
        let (mut optioned, mut touched) = (false, false);
        if inserted {
            // (…each listed option held by an inserted node, its ancestors up to the select looked up in them)
            let inserted: rustc_hash::FxHashSet<NodeId> = nodes.iter().copied().collect();
            let held = |a: &Self, o: NodeId| {
                let mut at = Some(o);
                while let Some(n) = at.filter(|&n| n != select) {
                    if inserted.contains(&n) {
                        return true;
                    }
                    at = a.parent_of(n);
                }
                false
            };
            for o in self.list_of_options(select) {
                if !held(self, o) {
                    continue;
                }
                optioned = true;
                changed.extend(self.initialise_options(o));
                if self.is_selected(o) {
                    just = Some(o);
                    touched = true;
                }
            }
        } else {
            // (…of those its list had: none in an optgroup of an optgroup, or in a `<selectedcontent>`)
            for &n in nodes.iter().filter(|_| optgroups < 2) {
                self.find_item_from(n, optgroups > 0, &mut |o, option| {
                    optioned |= option;
                    touched |= option && self.is_selected(o);
                    touched
                });
            }
        }
        let states = self.selectedness(select, just);
        for o in self.apply_option_states(states) {
            if !changed.contains(&o) {
                changed.push(o);
            }
        }
        let content = follows(self, touched || !changed.is_empty(), optioned);
        Some(Reconciled { select, changed, content })
    }
    // Options' new states written; the options whose selectedness they changed.
    pub(crate) fn apply_option_states(&mut self, states: Vec<(NodeId, u32)>) -> Vec<NodeId> {
        let mut changed = Vec::new();
        for (o, next) in states {
            let Some(had) = self.get(o).map(|n| n.state) else { continue };
            if next != had {
                self.set_state(o, next);
            }
            if (next ^ had) & STATE_SELECTED != 0 {
                changed.push(o);
            }
        }
        changed
    }
    // …and every option of `select` (or `select` itself, an option) initialised from its `selected` attribute where
    // nothing has done it yet (`option_initialised`).
    pub(crate) fn initialise_options(&mut self, select: NodeId) -> Vec<NodeId> {
        let options = if self.get(select).is_some_and(|n| n.is_html_named("option")) { vec![select] } else { self.list_of_options(select) };
        let states = options.into_iter().map(|o| (o, self.option_initialised(o))).collect();
        self.apply_option_states(states)
    }
    // An option's value: its `value` attribute, else its text — as the code units the page sees, a lone surrogate
    // included.
    pub(crate) fn option_value(&self, id: NodeId) -> Vec<u16> {
        match self.get(id).and_then(|n| n.plain_attr_units("value")) {
            Some(v) => v,
            None => self.option_text_units(id),
        }
    }
    // …and its `text`: its descendant text but an HTML or SVG script's, ASCII whitespace stripped and collapsed.
    pub(crate) fn option_text_units(&self, id: NodeId) -> Vec<u16> {
        let mut text: Vec<u16> = Vec::new();
        self.collect_text(id, &mut text);
        let words: Vec<&[u16]> = text.split(|&u| is_ascii_ws_unit(u)).filter(|w| !w.is_empty()).collect();
        words.join(&0x20)
    }
    fn option_text(&self, id: NodeId) -> String {
        String::from_utf16_lossy(&self.option_text_units(id))
    }

    // The text a form control SHOWS in its box (walk.rs `control_text`), and whether that is its placeholder: a
    // textarea's value, a text field's as its `value` getter returns it — a password's as as many bullets — or, while
    // either is empty, its `placeholder` (a field's with its line breaks stripped, a textarea's turned into LFs); a
    // button input's label, its `value` or else the one its type names; a drop-down's selected option's label, its
    // `label` unless that is empty, else its text. None for a control that shows no text of its own — a checkbox, a date
    // field, a LIST box, whose options are boxes of their own.
    pub(crate) fn shown_text(&self, id: NodeId) -> Option<(Vec<u16>, bool)> {
        let n = self.get(id).filter(|n| n.is_html())?;
        let (text, field) = match &*n.local_name {
            "textarea" => (self.raw_value(n), true),
            "input" => match n.input_type() {
                ty @ ("text" | "search" | "url" | "tel" | "email" | "password" | "number") => {
                    let value = self.sanitized_value(n, ty);
                    (if ty == "password" { "\u{2022}".repeat(value.chars().count()) } else { value }, true)
                }
                "submit" => (n.plain_attr("value").unwrap_or("Submit").to_string(), false),
                "reset" => (n.plain_attr("value").unwrap_or("Reset").to_string(), false),
                "button" => (n.plain_attr("value").unwrap_or("").to_string(), false),
                _ => return None,
            },
            "select" if !self.is_list_box(id) => {
                let selected = self.list_of_options(id).into_iter().find(|&o| self.is_selected(o));
                let label = selected.and_then(|o| self.get(o)?.plain_attr("label").filter(|l| !l.is_empty()).map(str::to_string));
                (label.or_else(|| selected.map(|o| self.option_text(o))).unwrap_or_default(), false)
            }
            _ => return None,
        };
        if !text.is_empty() || !field {
            return Some((text.encode_utf16().collect(), false));
        }
        let placeholder = n.plain_attr("placeholder")?;
        let placeholder: String = if n.local_name == local_name!("input") {
            placeholder.chars().filter(|&c| c != '\r' && c != '\n').collect()
        } else {
            placeholder.replace("\r\n", "\n").replace('\r', "\n")
        };
        Some((placeholder.encode_utf16().collect(), true))
    }
    fn collect_text(&self, id: NodeId, out: &mut Vec<u16>) {
        let Some(n) = self.get(id) else { return };
        for &c in &n.children {
            match self.get(c) {
                Some(t) if t.kind == NodeKind::Text => out.extend_from_slice(&t.data),
                Some(e) if e.kind == NodeKind::Element && !(e.local_name == local_name!("script") && (e.is_html() || e.ns == web_atoms::ns!(svg))) => {
                    on_deep_stack(|| self.collect_text(c, out))
                }
                _ => {}
            }
        }
    }

    // `:valid` / `:invalid`: a candidate by its own constraints; a `<form>` / `<fieldset>` by whether an invalid
    // candidate sits in it.
    pub(crate) fn is_valid_pseudo(&self, id: NodeId) -> Option<bool> {
        let n = self.get(id)?;
        if n.is_html_named("form") || n.is_html_named("fieldset") {
            return Some(!self.contains_invalid(id));
        }
        self.will_validate(id).then(|| self.validity(id) == 0)
    }
    // `:user-valid` / `:user-invalid`: the same, once the user has interacted with the control — an input, a textarea or
    // a select alone (HTML §4.16.3): a submission's mark on a button or a form-associated custom element matches neither.
    pub(crate) fn is_user_valid_pseudo(&self, id: NodeId) -> Option<bool> {
        let n = self.get(id).filter(|n| n.is_html_named("input") || n.is_html_named("textarea") || n.is_html_named("select"))?;
        if n.state & STATE_USER_INTERACTED == 0 || !self.will_validate(id) {
            return None;
        }
        Some(self.validity(id) == 0)
    }
    // `:in-range` / `:out-of-range`: a candidate whose type has a range and which has a `min` or a `max`, by whether it
    // suffers an underflow or an overflow.
    pub(crate) fn is_in_range(&self, id: NodeId) -> Option<bool> {
        let n = self.get(id).filter(|n| n.is_html_named("input"))?;
        let ty = n.input_type();
        step_scale(ty)?;
        if n.plain_attr("min").is_none() && n.plain_attr("max").is_none() || !self.will_validate(id) {
            return None;
        }
        Some(self.validity(id) & (RANGE_UNDERFLOW | RANGE_OVERFLOW) == 0)
    }
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "validityFlags", validity_flags);
    crate::dom::register(scope, ns, "willValidate", will_validate);
    crate::dom::register(scope, ns, "setCustomValidity", set_custom_validity);
    crate::dom::register(scope, ns, "setChosenFiles", set_chosen_files);
    crate::dom::register(scope, ns, "validationMessage", validation_message);
    crate::dom::register(scope, ns, "actuallyDisabled", actually_disabled);
    crate::dom::register(scope, ns, "listOfOptions", list_of_options);
    crate::dom::register(scope, ns, "selectedOptions", selected_options);
    crate::dom::register(scope, ns, "selectedIndex", selected_index);
    crate::dom::register(scope, ns, "selectIndex", select_index);
    crate::dom::register(scope, ns, "selectValue", select_value);
    crate::dom::register(scope, ns, "checkSubmitter", check_submitter);
    crate::dom::register(scope, ns, "buttonType", button_type);
    crate::dom::register(scope, ns, "optionConnecting", option_connecting);
    crate::dom::register(scope, ns, "askForReset", ask_for_reset);
    crate::dom::register(scope, ns, "optionSelect", option_select);
    crate::dom::register(scope, ns, "elementAncestor", element_ancestor_op);
    crate::dom::register(scope, ns, "initialiseOptions", initialise_options);
    crate::dom::register(scope, ns, "formOwner", form_owner);
    crate::dom::register(scope, ns, "formAttribute", form_attribute);
    crate::dom::register(scope, ns, "listAttribute", list_attribute);
    crate::dom::register(scope, ns, "formListed", form_listed);
    crate::dom::register(scope, ns, "formReset", form_reset);
    crate::dom::register(scope, ns, "optionPick", option_pick);
    crate::dom::register(scope, ns, "arrowDefault", arrow_default);
    crate::dom::register(scope, ns, "optionKey", option_key);
    crate::dom::register(scope, ns, "optionClickTarget", option_click_target);
    crate::dom::register(scope, ns, "fieldsetListed", fieldset_listed);
    crate::dom::register(scope, ns, "formNamed", form_named);
    crate::dom::register(scope, ns, "formNamedItem", form_named_item);
    crate::dom::register(scope, ns, "editingHost", editing_host);
    crate::dom::register(scope, ns, "optionText", option_text_op);
    crate::dom::register(scope, ns, "isLabelable", is_labelable);
    crate::dom::register(scope, ns, "labeledControl", labeled_control);
    crate::dom::register(scope, ns, "labelsOf", labels_of);
    crate::dom::register(scope, ns, "isEditable", is_editable);
    crate::dom::register(scope, ns, "isFormAssociated", is_form_associated);
}

// __dom.isFormAssociated(nid) -> whether the element is a form-associated one (`element_state::is_form_associated`).
fn is_form_associated(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    node_test(scope, &args, rv, |arena, id| arena.get(id).is_some_and(crate::element_state::is_form_associated));
}
// __dom.isEditable(nid) -> what `element_state` answers of the node: whether it is in an editing host.
fn is_editable(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    node_test(scope, &args, rv, RealmArena::is_editable);
}
fn node_test(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
    test: impl FnOnce(&RealmArena, NodeId) -> bool,
) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, args, 0) else { return rv.set_bool(false) };
    rv.set_bool(test(crate::dom::realm(scope, cid), id));
}

// __dom.isLabelable(nid) -> whether the element is labelable (`element_state::is_labelable`).
fn is_labelable(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    rv.set_bool(crate::dom::realm(scope, cid).is_labelable(id));
}

// __dom.labeledControl / labelsOf(nid) -> the node(s) `element_state` answers: a label's labeled control, a control's
// labels.
fn labeled_control(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    nodes_answer(scope, &args, rv, |arena, id| arena.labeled_control(id).into_iter().collect());
}
fn labels_of(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    nodes_answer(scope, &args, rv, |arena, id| arena.labels_of(id));
}
// (…what `answer` gives of a node, as `nodes_value` answers it)
fn nodes_answer(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
    answer: impl FnOnce(&RealmArena, NodeId) -> Vec<NodeId>,
) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, args, 0) else { return };
    let arena = crate::dom::realm(scope, cid);
    let nodes = answer(arena, id);
    rv.set(crate::dom::nodes_value(scope, cid, &nodes));
}

// __dom.optionText(nid) -> an option's `text` (`option_text_units`): its descendant text but an HTML or SVG script's,
// ASCII whitespace stripped and collapsed.
fn option_text_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let cid = crate::dom::realm_id(scope);
    let text = crate::dom::realm(scope, cid).option_text_units(id);
    rv.set(crate::dom::utf16_value(scope, &text));
}

// __dom.editingHost(nid) -> [the node's editing host] or [] (`element_state::editing_host`).
fn editing_host(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    nodes_answer(scope, &args, rv, |arena, id| arena.editing_host(id).into_iter().collect());
}

// __dom.formOwner(nid) -> [the control's form owner] or [] (`element_state::form_owner`).
fn form_owner(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    nodes_answer(scope, &args, rv, |arena, id| arena.form_owner(id).into_iter().collect());
}

// __dom.formAttribute(nid) -> what its `form` answers, a form or null (`element_state::form_attribute`).
fn form_attribute(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    node_answer(scope, &args, rv, RealmArena::form_attribute);
}
// __dom.listAttribute(inputNid) -> what its `list` answers, a datalist or null (`element_state::list_attribute`).
fn list_attribute(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    node_answer(scope, &args, rv, RealmArena::list_attribute);
}
// (…the one node `answer` gives of a node, or null)
fn node_answer(
    scope: &mut v8::PinScope<'_, '_>,
    args: &v8::FunctionCallbackArguments<'_>,
    mut rv: v8::ReturnValue<'_, v8::Value>,
    answer: impl FnOnce(&RealmArena, NodeId) -> Option<NodeId>,
) {
    let cid = crate::dom::realm_id(scope);
    let node = crate::dom::nid_arg(scope, args, 0).and_then(|id| answer(crate::dom::realm(scope, cid), id));
    rv.set(crate::dom::node_value(scope, node));
}

// __dom.formNamed(formNid, name) -> the form's named elements of `name` (`element_state::form_named`), from its tree.
fn form_named(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(form) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let name = crate::dom::utf16_arg(scope, args.get(1));
    let arena = crate::dom::realm(scope, cid);
    let named = arena.form_named(form, &name);
    rv.set(crate::dom::nodes_value(scope, cid, &named));
}
// __dom.formNamedItem(formNid, name) -> what the form's named getter answers for `name` (`form_named_item`): the element,
// true for several (the bindings' RadioNodeList), or undefined.
fn form_named_item(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(form) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let name = crate::dom::utf16_arg(scope, args.get(1));
    match crate::dom::realm(scope, cid).form_named_item(form, &name) {
        crate::element_state::FormNamedItem::One(el) => {
            let value = crate::dom::nodes_value(scope, cid, &[el]);
            let one = v8::Local::<v8::Array>::try_from(value).ok().and_then(|a| a.get_index(scope, 0));
            if let Some(one) = one {
                rv.set(one);
            }
        }
        crate::element_state::FormNamedItem::Several => rv.set_bool(true),
        crate::element_state::FormNamedItem::None => {}
    }
}

// __dom.fieldsetListed(nid) -> a fieldset's listed descendants (`element_state::fieldset_listed`), from the fieldset.
fn fieldset_listed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(fieldset) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let listed = crate::dom::realm(scope, cid).fieldset_listed(fieldset);
    rv.set(crate::dom::nodes_value(scope, cid, &listed));
}

// __dom.formListed(nid) -> the form's listed elements (`element_state::form_listed`), from the form's tree.
fn form_listed(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(form) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let arena = crate::dom::realm(scope, cid);
    let listed = arena.form_listed(form);
    rv.set(crate::dom::nodes_value(scope, cid, &listed));
}

// __dom.formReset(formNid) -> `[elements, files, followers, options]`, as `nodes_value` answers each: HTML "reset"
// of a form (§4.10.21.6), its built-in controls' share — each listed element's reset algorithm: an input's, a textarea's
// and a select's user validity false again; a text control's dirty value and user edit forgotten (its value its default
// again), a checkbox's or a radio's dirty checkedness, a select's options' selectedness their `selected` attributes', not
// dirty, and its selectedness setting algorithm run — and what
// the bindings do after: the form-associated custom elements whose `formResetCallback` is owed, the file inputs whose
// files are emptied, the outputs to reset and the selects whose `<selectedcontent>` follows — in tree order, together —
// and the options whose selectedness changed.
fn form_reset(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(form) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let arena = crate::dom::realm(scope, cid);
    let (mut elements, mut files, mut followers, mut options, mut values) = (vec![], vec![], vec![], vec![], vec![]);
    for id in arena.form_listed(form) {
        let Some(n) = arena.get(id) else { continue };
        if n.state & STATE_FORM_ASSOCIATED != 0 {
            elements.push(id);
        } else if n.is_html_named("input") || n.is_html_named("textarea") {
            let mut state = n.state & !(STATE_DIRTY_BY_USER | STATE_USER_INTERACTED);
            match n.input_type() {
                _ if n.is_html_named("textarea") => values.push(id),
                "checkbox" | "radio" => state &= !(STATE_CHECKED_DIRTY | STATE_CHECKED),
                "file" => files.push(id),
                _ => values.push(id),
            }
            if state != n.state {
                // (…a radio checked again by its `checked` unchecks the rest of its group, as any checking does)
                let was_checked = arena.is_checked(id);
                arena.set_state(id, state);
                if !was_checked && arena.is_checked(id) {
                    arena.radio_steps(id);
                }
            }
        } else if n.is_html_named("select") {
            if n.state & STATE_USER_INTERACTED != 0 {
                arena.set_state(id, n.state & !STATE_USER_INTERACTED);
            }
            let states = arena
                .list_of_options(id)
                .into_iter()
                .filter_map(|o| {
                    let n = arena.get(o)?;
                    let selected = if n.plain_attr("selected").is_some() { STATE_SELECTED } else { 0 };
                    Some((o, (n.state & !(STATE_SELECTED | STATE_SELECTED_DIRTY)) | selected | STATE_SELECTED_INIT))
                })
                .collect();
            options.extend(arena.apply_option_states(states));
            arena.list_boxes.forget(id);
            let states = arena.selectedness(id, None);
            options.extend(arena.apply_option_states(states));
            followers.push(id);
        } else if n.is_html_named("output") {
            followers.push(id);
        }
    }
    for &id in &values {
        if crate::dom::realm(scope, cid).write_live_value(id, None) {
            crate::node_handle::forget_live_value_of(scope, id);
        }
    }
    let home = crate::dom::realm(scope, cid).get(form).map_or(cid, |n| n.realm);
    crate::dom::realm(scope, home).note_state_changed();
    let lists = [elements, files, followers, options].map(|ids| crate::dom::nodes_value(scope, cid, &ids));
    rv.set(v8::Array::new_with_elements(scope, &lists).into());
}

impl RealmArena {
    // A user's pick of `option` (HTML §4.10.7 "the user agent should allow the user to pick an option"), selected or
    // not, dirty — as the user's, not through its `selected` attribute — a single select's other options deselected
    // where it selects one; the options whose selectedness changed.
    fn user_pick(&mut self, select: Option<NodeId>, option: NodeId, on: bool) -> Vec<NodeId> {
        if let Some(single) = select.filter(|&s| on && self.get(s).is_some_and(|n| n.plain_attr("multiple").is_none())) {
            return self.select_option(single, |_, _, o| o == option);
        }
        let Some(had) = self.get(option).map(|n| n.state) else { return Vec::new() };
        let next = (self.option_initialised(option) & !STATE_SELECTED) | STATE_SELECTED_DIRTY | if on { STATE_SELECTED } else { 0 };
        if next != had {
            self.set_state(option, next);
        }
        if (next ^ had) & STATE_SELECTED != 0 { vec![option] } else { Vec::new() }
    }
}

// What is done to an option (`optionPick`'s `how`): picked, besides what else a multiple select has selected, or alone in
// it, as typing at the select picks one — or unpicked.
const PICK: u32 = 0;
const UNPICK: u32 = 1;
const ALONE: u32 = 2;
const TOGGLE: u32 = 3;

// __dom.optionPick(option, how) -> `[select, changed, shown]` (`picked_value`), or undefined where the user picks nothing
// (a disabled option, one in a disabled select): what a pick of an option by no click did — its select (null for none),
// every option whose selectedness changed, for which the bindings fire the select's `input` and `change` — the user's
// interaction with the select (`:user-valid`) noted, but for an unpick that changed nothing.
fn option_pick(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(option) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let how = args.get(1).uint32_value(scope).unwrap_or(PICK);
    let Some(cid) = crate::dom::dom(scope).arena.get(option).filter(|n| n.is_html_named("option")).map(|n| n.realm) else { return };
    let arena = crate::dom::realm(scope, cid);
    let select = arena.option_select(option);
    if select.is_some_and(|s| arena.option_disabled(option) || arena.is_actually_disabled(s)) {
        return;
    }
    // (…with no event of a press before it, a user's press on the option all the same — a mousedown in the select's list
    // — which activates its window as one does: HTML "activation notification")
    arena.activation_notify(cid);
    let changed = arena.picked_by_user(|arena| match select {
        Some(select) if how == ALONE => arena.select_option(select, |_, _, o| o == option),
        Some(select) if how == TOGGLE => arena.press_option(select, option, crate::list_box::Press::Toggle),
        _ => arena.user_pick(select, option, how != UNPICK),
    });
    if let Some(select) = select.filter(|_| how != UNPICK || !changed.is_empty()) {
        arena.note_user_picked(select);
    }
    let shown = select.filter(|&s| how == ALONE && arena.is_list_box(s)).map(|_| option);
    picked_value(scope, cid, select, &changed, shown, rv);
}

// `[select, changed, shown]` of a pick, `shown` the option its list box scrolls to (null for none) — undefined where
// making an object of one threw, its exception pending.
fn picked_value(scope: &mut v8::PinScope<'_, '_>, cid: i32, select: Option<NodeId>, changed: &[NodeId], shown: Option<NodeId>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let changed = crate::dom::nodes_value(scope, cid, changed);
    if crate::dom::factory_threw(scope) {
        return;
    }
    let mut elements = [changed; 2];
    for (element, id) in elements.iter_mut().zip([select, shown]) {
        *element = crate::dom::node_value(scope, id);
        if crate::dom::factory_threw(scope) {
            return;
        }
    }
    rv.set(v8::Array::new_with_elements(scope, &[elements[0], changed, elements[1]]).into());
}

// __dom.arrowDefault(radio, key) -> the radio button an arrow key moves to from the focused `radio`, to focus and click —
// which checks it (Chrome: `focus`, then a trusted `click`, `input`, `change`): the next of its group not disabled
// (`ArrowDown` / `ArrowRight`; the previous for `ArrowUp` / `ArrowLeft`), wrapping — or undefined for none.
fn arrow_default(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(radio) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let key = args.get(1).to_rust_string_lossy(scope);
    let forward = matches!(&*key, "ArrowDown" | "ArrowRight");
    let Some(cid) = crate::dom::dom(scope).arena.get(radio).map(|n| n.realm) else { return };
    let arena = crate::dom::realm(scope, cid);
    if !arena.get(radio).is_some_and(|n| n.is_html_named("input") && n.input_type() == "radio") {
        return;
    }
    let group: Vec<NodeId> = arena.radio_group(radio).into_iter().filter(|&r| !arena.is_actually_disabled(r)).collect();
    let Some(i) = group.iter().position(|&r| r == radio).filter(|_| group.len() >= 2) else { return };
    let len = group.len();
    rv.set(crate::dom::node_value(scope, Some(group[if forward { (i + 1) % len } else { (i + len - 1) % len }])));
}

// __dom.optionClickTarget(option) -> the element an element click of the option is played at (list_box.rs
// `option_click_target`), null for none, the page laid out.
fn option_click_target(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(option) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let Some(cid) = crate::dom::dom(scope).arena.get(option).map(|n| n.realm) else { return };
    if crate::walk_ops::lay_out_realm(scope, cid).is_err() {
        return;
    }
    let target = crate::dom::realm(scope, cid).option_click_target(option);
    rv.set(crate::dom::node_value(scope, target));
}

// __dom.optionKey(select, key, held) -> `[select, changed, shown]` (`picked_value`), or undefined for nothing: what a key pressed at a
// focused select with the modifier keys `held` (keys.rs's bits) does to its options (list_box.rs `option_key`) — the
// options whose selectedness changed, for which the bindings fire its `input` and `change`.
fn option_key(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(select) = crate::node_handle::nid_of(scope, args.get(0)) else { return };
    let key = crate::dom::utf16_arg(scope, args.get(1));
    let held = args.get(2).uint32_value(scope).unwrap_or(0);
    let Some(cid) = crate::dom::dom(scope).arena.get(select).map(|n| n.realm) else { return };
    // (…the options shown, as the page stands)
    if crate::walk_ops::lay_out_realm(scope, cid).is_err() {
        return;
    }
    let arena = crate::dom::realm(scope, cid);
    if !arena.takes_option_key(select, &key, held) {
        return;
    }
    let (changed, shown) = arena.picked_by_user(|arena| arena.option_key(select, &key, held));
    if !changed.is_empty() {
        arena.note_user_picked(select);
    }
    picked_value(scope, cid, Some(select), &changed, shown, rv);
}

// What a select is asked for a reset of (`ask_for_reset`): nodes inserted, moved (`within`: from the same select) or
// removed, or an option's selectedness set.
#[derive(Clone, Copy)]
pub(crate) enum Asking {
    Inserted,
    Moved { within: bool },
    Removed,
    Set,
}

// `option_connecting`'s answer: the select's selectedness setting algorithm runs now; its `<selectedcontent>`'s pending
// update is performed.
const OPTION_RUN: u32 = 1;
const OPTION_PERFORM: u32 = 1 << 1;
// __dom.optionConnecting(optionNid, parsed) -> [select, bits] (`option_connecting`), null for nothing to do.
fn option_connecting(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(option) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_null() };
    let parsed = args.get(1).is_true();
    let Some((select, bits)) = crate::dom::realm(scope, cid).option_connecting(option, parsed) else { return rv.set_null() };
    let select = crate::dom::node_value(scope, Some(select));
    let bits = v8::Integer::new_from_unsigned(scope, bits).into();
    rv.set(v8::Array::new_with_elements(scope, &[select, bits]).into());
}

// __dom.optionSelect(nid) -> the select whose list of options the option is in (`option_select`), as `node_value`
// answers it — null for none.
fn option_select(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let found = crate::dom::nid_arg(scope, &args, 0).and_then(|o| crate::dom::realm(scope, cid).option_select(o));
    rv.set(crate::dom::node_value(scope, found));
}

// __dom.elementAncestor(nid, namespace, name, inclusive) -> the node (`inclusive`) or its nearest ancestor that is an
// element of `namespace` named `name` (`element_ancestor`), as `node_value` answers it — null for none.
fn element_ancestor_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let ns = web_atoms::Namespace::from(args.get(1).to_rust_string_lossy(scope));
    let name = args.get(2).to_rust_string_lossy(scope);
    let inclusive = args.get(3).is_true();
    let found = crate::dom::nid_arg(scope, &args, 0).and_then(|id| crate::dom::realm(scope, cid).element_ancestor(id, &ns, &name, inclusive));
    rv.set(crate::dom::node_value(scope, found));
}

// __dom.askForReset(parentNid, [nid, …], set) -> [select, options, content] (`ask_for_reset`): the select the nodes'
// insertion into the parent (or, `set`, an option's selectedness set) asked for a reset, the options whose selectedness that changed,
// as `nodes_value` answers them, and how its `<selectedcontent>` follows — nothing where no select is affected (nor past
// a node factory that threw: its exception is what the op ends with).
fn ask_for_reset(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(parent) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let nodes = crate::dom::nids_arg(scope, args.get(1));
    let asking = if args.get(2).is_true() { Asking::Set } else { Asking::Inserted };
    let Some(reconciled) = crate::dom::realm(scope, cid).ask_for_reset(parent, &nodes, asking) else { return };
    let mut out = Vec::new();
    if crate::selected_content::reconciled_value(scope, cid, &reconciled, &mut out).is_some() {
        rv.set(v8::Array::new_with_elements(scope, &out).into());
    }
}

// __dom.initialiseOptions(nid) -> the options — of a select, or an option itself — whose selectedness their
// initialisation changed (`initialise_options`), as `nodes_value` answers.
fn initialise_options(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let changed = crate::dom::realm(scope, cid).initialise_options(id);
    rv.set(crate::dom::nodes_value(scope, cid, &changed));
}

// __dom.checkSubmitter(formNid, submitterNid, words): `requestSubmit()`'s and `new FormData()`'s submitter is a submit
// button (element_state.rs `is_submit_button`) — a TypeError for any other element — whose form owner is the form: a
// NotFoundError for another's. `words` begins the message.
fn check_submitter(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let (form, submitter) = (crate::dom::nid_arg(scope, &args, 0), crate::dom::nid_arg(scope, &args, 1));
    let words = args.get(2).to_rust_string_lossy(scope);
    let arena = crate::dom::realm(scope, cid);
    if !submitter.is_some_and(|s| arena.is_submit_button(s)) {
        crate::clone::throw_type_error(scope, &format!("{words}: The specified element is not a submit button."));
    } else if submitter.and_then(|s| arena.form_owner(s)) != form {
        crate::clone::throw_named(scope, "NotFoundError", &format!("{words}: The specified element is not owned by this form element."));
    }
}

// __dom.buttonType(nid) -> what a `<button>`'s `type` IDL attribute answers (element_state.rs `button_type`).
fn button_type(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let Some(state) = crate::dom::realm(scope, cid).button_type(id) else { return };
    if let Some(state) = v8::String::new(scope, state) {
        rv.set(state.into());
    }
}

// __dom.listOfOptions(nid) -> a `<select>`'s list of options (`list_of_options`), as `nodes_value` answers.
fn list_of_options(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(select) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let ids = crate::dom::realm(scope, cid).list_of_options(select);
    rv.set(crate::dom::nodes_value(scope, cid, &ids));
}

// __dom.selectedOptions(selectNid, first) -> its selected options (`selected_options`), as `nodes_value` answers.
fn selected_options(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(select) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let first = args.get(1).is_true();
    let ids: Vec<NodeId> = crate::dom::realm(scope, cid).selected_options(select, first).into_iter().map(|(_, o)| o).collect();
    rv.set(crate::dom::nodes_value(scope, cid, &ids));
}

// __dom.selectedIndex(selectNid) -> the index of its first selected option, -1 with none.
fn selected_index(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(select) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_int32(-1) };
    let first = crate::dom::realm(scope, cid).selected_options(select, true).first().map_or(-1, |&(i, _)| i as i32);
    rv.set_int32(first);
}

// A script's selection of the option `pick` takes: the options whose selectedness that changed.
fn script_selects(arena: &mut RealmArena, select: NodeId, pick: impl Fn(&RealmArena, usize, NodeId) -> bool) -> Vec<NodeId> {
    let changed = arena.select_option(select, pick);
    // (…one selected already shown again too: list_box.rs)
    if arena.is_list_box(select) {
        for (_, option) in arena.selected_options(select, true) {
            arena.reveal_option(option);
        }
    }
    changed
}

// __dom.selectIndex(selectNid, index) / __dom.selectValue(selectNid, value) -> the options whose selectedness changed
// as the index-th option, or the first of that value, is picked (`select_option`), as `nodes_value` answers.
fn select_index(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(select) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let index = args.get(1).integer_value(scope).unwrap_or(-1);
    let changed = script_selects(crate::dom::realm(scope, cid), select, |_, i, _| i as i64 == index);
    rv.set(crate::dom::nodes_value(scope, cid, &changed));
}
fn select_value(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(select) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let value = crate::dom::utf16_arg(scope, args.get(1));
    let changed = script_selects(crate::dom::realm(scope, cid), select, |arena, _, o| arena.option_value(o) == value);
    rv.set(crate::dom::nodes_value(scope, cid, &changed));
}

// __dom.validityFlags(nid) -> the constraints the element suffers from (`validity`), its ValidityState's flags in IDL
// order, bit 0 `valueMissing` to bit 9 `customError`.
fn validity_flags(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_int32(0) };
    rv.set_int32(i32::from(crate::dom::realm(scope, cid).validity(id)));
}

// __dom.willValidate(nid) -> whether the element is a candidate for constraint validation (`will_validate`).
fn will_validate(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    rv.set_bool(crate::dom::realm(scope, cid).will_validate(id));
}

// __dom.setCustomValidity(nid, flags, message) -> whether the element's custom validity changed (`set_custom_validity`).
fn set_custom_validity(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    let flags = args.get(1).uint32_value(scope).unwrap_or(0) as u16;
    let message = crate::dom::utf16_arg(scope, args.get(2));
    rv.set_bool(crate::dom::realm(scope, cid).set_custom_validity(id, flags, &message));
}

// __dom.setChosenFiles(nid, count, name): the file input holds `count` files, the only one called `name`.
fn set_chosen_files(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let shown = match args.get(1).uint32_value(scope).unwrap_or(0) {
        0 => None,
        1 => Some(args.get(2).to_rust_string_lossy(scope)),
        count => Some(format!("{count} files")),
    };
    let chosen = &mut crate::dom::realm(scope, cid).chosen_files;
    match shown {
        Some(shown) => chosen.insert(id, shown),
        None => chosen.remove(&id),
    };
}

// __dom.validationMessage(nid) -> the element's validation message (`validation_message`).
fn validation_message(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let message = crate::dom::realm(scope, cid).validation_message(id);
    rv.set(crate::dom::utf16_value(scope, &message));
}

// __dom.actuallyDisabled(nid) -> whether the element is actually disabled (`element_state::is_actually_disabled`).
fn actually_disabled(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    let Some(id) = crate::dom::nid_arg(scope, &args, 0) else { return rv.set_bool(false) };
    rv.set_bool(crate::dom::realm(scope, cid).is_actually_disabled(id));
}

// HTML "rules for parsing integers", or None.
pub(crate) fn parse_html_integer(s: &str) -> Option<i64> {
    let s = s.trim_start_matches(is_ascii_ws);
    let (neg, s) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let digits = &s[..s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len())];
    if digits.is_empty() {
        return None;
    }
    let v = digits.bytes().fold(0i64, |v, d| v.saturating_mul(10).saturating_add(i64::from(d - b'0')));
    Some(if neg { -v } else { v })
}
// A number field's text as a user may type it (dom-nodes.js `parseNumberFieldValue`): a sign, digits with a point, an
// exponent — or None when it converts to no finite number (badInput).
pub(crate) fn parse_number_field(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let mut i = usize::from(matches!(b.first(), Some(b'-' | b'+')));
    let start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - start;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let f0 = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if int_digits == 0 && i == f0 {
            return None;
        }
    } else if int_digits == 0 {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let e0 = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == e0 {
            return None;
        }
    }
    if i != b.len() {
        return None;
    }
    s.parse::<f64>().ok().filter(|x| x.is_finite())
}

// The compiled form of a `pattern` (by its UTF-16 text): anchored — `^(?:pattern)$` — with the `v` flag, or None when
// the pattern does not compile ON ITS OWN (HTML: a pattern that fails to compile is ignored — and the wrapper must not
// balance an unbalanced one like `a)(b`). A page has a handful of patterns; the cache is dropped whole past a bound.
thread_local! {
    static PATTERNS: RefCell<HashMap<Vec<u16>, Option<Rc<regress::Regex>>>> = RefCell::new(HashMap::new());
    // …and whether a value fails a pattern, by (pattern, value): a style read asks again for an unchanged field, and a
    // backtracking pattern (`(a+)+b`) takes time exponential in the value to answer.
    static PATTERN_RESULTS: RefCell<HashMap<(Vec<u16>, Vec<u16>), bool>> = RefCell::new(HashMap::new());
}
const PATTERN_CACHE_LIMIT: usize = 256;
fn compiled_pattern(pattern: &[u16]) -> Option<Rc<regress::Regex>> {
    if let Some(hit) = PATTERNS.with_borrow(|c| c.get(pattern).cloned()) {
        return hit;
    }
    // Code points, a lone surrogate as itself (regress parses from u32s).
    let points = |u: &[u16]| -> Vec<u32> {
        char::decode_utf16(u.iter().copied()).map(|r| r.map_or_else(|e| u32::from(e.unpaired_surrogate()), u32::from)).collect()
    };
    let alone = points(pattern);
    let compiled = (strict_unicode_syntax(&alone) && regress::Regex::from_unicode(alone.iter().copied(), "v").is_ok()).then(|| {
        let mut anchored: Vec<u32> = "^(?:".chars().map(u32::from).collect();
        anchored.extend(alone.iter().copied());
        anchored.extend(")$".chars().map(u32::from));
        regress::Regex::from_unicode(anchored.iter().copied(), "v").ok().map(Rc::new)
    }).flatten();
    PATTERNS.with_borrow_mut(|c| {
        if c.len() >= PATTERN_CACHE_LIMIT {
            c.clear();
        }
        c.insert(pattern.to_vec(), compiled.clone());
    });
    compiled
}
// The Unicode-mode rules (the `u` / `v` flags) regress lets through and V8 enforces — each a SyntaxError there, so a
// pattern breaking one is ignored (HTML). Outside a character class: an identity escape of anything but a syntax
// character (`\-`, `\a`), a legacy octal escape (`\101`, `\0` then a digit), a backreference past the last group,
// `\k` with no named group of that name, `\q` (a class-only escape), and a `{` / `}` / `]` that is no quantifier or
// class. Classes are left to regress, which checks the `v` class syntax.
fn strict_unicode_syntax(p: &[u32]) -> bool {
    let ch = |i: usize| p.get(i).copied().and_then(char::from_u32);
    // First pass: the capturing groups, and the names of the named ones.
    let (mut groups, mut names) = (0usize, Vec::<Vec<u32>>::new());
    let mut i = 0;
    let mut depth = 0usize; // class nesting (the `v` flag nests classes)
    while i < p.len() {
        match ch(i) {
            Some('\\') => i += 1,
            Some('[') => depth += 1,
            Some(']') if depth > 0 => depth -= 1,
            Some('(') if depth == 0 => {
                if ch(i + 1) != Some('?') {
                    groups += 1;
                } else if ch(i + 2) == Some('<') && !matches!(ch(i + 3), Some('=' | '!')) {
                    groups += 1;
                    let end = p[i + 3..].iter().position(|&c| c == u32::from('>')).map(|e| i + 3 + e);
                    if let Some(end) = end {
                        names.push(p[i + 3..end].to_vec());
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    // Second pass: the escapes and braces outside classes.
    let (mut i, mut depth) = (0usize, 0usize);
    let quantifier_end = |from: usize| -> Option<usize> {
        // `{n}`, `{n,}`, `{n,m}` starting at `from` (the `{`): the index of its `}`.
        let mut j = from + 1;
        let digits = |j: &mut usize| {
            let s = *j;
            while ch(*j).is_some_and(|c| c.is_ascii_digit()) {
                *j += 1;
            }
            *j > s
        };
        if !digits(&mut j) {
            return None;
        }
        if ch(j) == Some(',') {
            j += 1;
            digits(&mut j);
        }
        (ch(j) == Some('}')).then_some(j)
    };
    while i < p.len() {
        let c = ch(i);
        if depth > 0 {
            match c {
                Some('\\') => i += 1,
                Some('[') => depth += 1,
                Some(']') => depth -= 1,
                _ => {}
            }
            i += 1;
            continue;
        }
        match c {
            Some('[') => depth += 1,
            Some(']' | '}') => return false,
            Some('{') => match quantifier_end(i) {
                Some(end) => i = end,
                None => return false,
            },
            Some('\\') => {
                let Some(e) = ch(i + 1) else { return false };
                match e {
                    '1'..='9' => {
                        let mut j = i + 1;
                        let mut n = 0usize;
                        while let Some(d) = ch(j).and_then(|d| d.to_digit(10)) {
                            n = n.saturating_mul(10).saturating_add(d as usize);
                            j += 1;
                        }
                        if n > groups {
                            return false;
                        }
                        i = j - 1;
                    }
                    '0' if ch(i + 2).is_some_and(|d| d.is_ascii_digit()) => return false,
                    'k' => {
                        if ch(i + 2) != Some('<') {
                            return false;
                        }
                        let Some(end) = p[i + 3..].iter().position(|&c| c == u32::from('>')).map(|e| i + 3 + e) else {
                            return false;
                        };
                        if !names.iter().any(|n| n.as_slice() == &p[i + 3..end]) {
                            return false;
                        }
                        i = end;
                    }
                    // (`\\p{…}`, `\\P{…}` and `\\u{…}` carry a braced body — no quantifier.)
                    'p' | 'P' | 'u' if ch(i + 2) == Some('{') => {
                        let Some(end) = p[i + 2..].iter().position(|&c| c == u32::from('}')).map(|e| i + 2 + e) else {
                            return false;
                        };
                        i = end;
                    }
                    'd' | 'D' | 's' | 'S' | 'w' | 'W' | 'b' | 'B' | 'f' | 'n' | 'r' | 't' | 'v' | 'c' | 'p' | 'P'
                    | 'u' | 'x' | '0' => i += 1,
                    '^' | '$' | '\\' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '/' => i += 1,
                    _ => return false,
                }
            }
            _ => {}
        }
        i += 1;
    }
    true
}

// ASCII whitespace (Infra), as a UTF-16 unit.
pub(crate) fn is_ascii_ws_unit(u: u16) -> bool {
    matches!(u, 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}
fn trim_ascii_ws_units(u: &[u16]) -> &[u16] {
    let start = u.iter().position(|&c| !is_ascii_ws_unit(c)).unwrap_or(u.len());
    let end = u.iter().rposition(|&c| !is_ascii_ws_unit(c)).map_or(start, |e| e + 1);
    &u[start..end]
}

impl RealmArena {
    // patternMismatch of a non-empty input of a type `pattern` applies to: its sanitized value — each of a multiple
    // email's non-empty tokens — does not match the whole pattern. Over UTF-16, as the value getter returns it.
    fn pattern_mismatch(&self, n: &NodeData, ty: &str) -> bool {
        let Some(pattern) = n.plain_attr_units("pattern") else { return false };
        let raw: Vec<u16> = match &n.value {
            Some(v) => v.to_vec(),
            None => n.plain_attr_units("value").unwrap_or_default(),
        };
        // (The type decides how the value is cut and trimmed, so it is part of the value's key.)
        let mut key_value = raw.clone();
        key_value.extend(ty.encode_utf16());
        key_value.push(u16::from(n.plain_attr("multiple").is_some()));
        let key = (pattern, key_value);
        if let Some(hit) = PATTERN_RESULTS.with_borrow(|c| c.get(&key).copied()) {
            return hit;
        }
        let answer = self.pattern_mismatch_uncached(n, ty, &key.0, &raw);
        PATTERN_RESULTS.with_borrow_mut(|c| {
            if c.len() >= PATTERN_CACHE_LIMIT {
                c.clear();
            }
            c.insert(key, answer);
        });
        answer
    }
    fn pattern_mismatch_uncached(&self, n: &NodeData, ty: &str, pattern: &[u16], raw: &[u16]) -> bool {
        let Some(re) = compiled_pattern(pattern) else { return false };
        let fails = |s: &[u16]| re.find_from_utf16(s, 0).next().is_none();
        let strip = |u: &[u16]| u.iter().copied().filter(|&c| c != 0x0D && c != 0x0A).collect::<Vec<u16>>();
        match ty {
            "email" if n.plain_attr("multiple").is_some() => raw
                .split(|&c| c == u16::from(b','))
                .map(trim_ascii_ws_units)
                .filter(|t| !t.is_empty())
                .any(fails),
            "url" | "email" => fails(trim_ascii_ws_units(&strip(raw))),
            _ => fails(&strip(raw)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::compiled_pattern;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }
    fn matches(pattern: &str, value: &str) -> Option<bool> {
        compiled_pattern(&units(pattern)).map(|re| re.find_from_utf16(&units(value), 0).next().is_some())
    }

    #[test]
    fn a_pattern_matches_the_whole_value_with_the_v_flag() {
        assert_eq!(matches("[a-z]{3}", "abc"), Some(true));
        assert_eq!(matches("[a-z]{3}", "abcd"), Some(false));
        assert_eq!(matches("a|b", "ab"), Some(false)); // anchored around the whole alternation
        assert_eq!(matches("a.b", "a\u{1D306}b"), Some(true)); // code points, not code units
        assert_eq!(matches(r"\p{RGI_Emoji}+", "\u{1F618}\u{1F48B}"), Some(true));
        assert_eq!(matches(r"[\p{L}--[a-z]]+", "ÄÖ"), Some(true));
    }

    #[test]
    fn a_pattern_that_does_not_compile_alone_is_ignored() {
        assert_eq!(matches("(", "x"), None);
        assert_eq!(matches("a)(b", "a)(b"), None); // the anchoring wrapper would balance it
        assert_eq!(matches("[(]", "("), None); // a reserved class-set character under `v`
    }

    // Each a SyntaxError to V8 under `v` (Chrome ignores the pattern), and each one regress alone accepts.
    #[test]
    fn a_pattern_v8_rejects_is_ignored() {
        for bad in [r"\d{3}\-\d{4}", "a{,3}", r"\101", r"\a", r"\q{a}", r"[a-z]{2}\1", r"\k<x>", "a}", "a]", r"\01"] {
            assert_eq!(matches(bad, "x"), None, "{bad}");
        }
    }

    // …and what V8 accepts stays accepted.
    #[test]
    fn a_pattern_v8_accepts_is_kept() {
        for good in [
            r"\d{3}-\d{4}",
            "a{2,3}",
            "a{2,}",
            r"(a)\1",
            r"(?<y>b)\k<y>",
            r"[\-a]",
            r"[\q{ab|c}]",
            r"\p{L}+",
            r"\u{1F600}",
            r"\x41\cJ\0",
            r"(?:a)(?=b)(?!c)(?<=d)(?<!e)",
            r"\^\$\\\.\*\+\?\(\)\[\]\{\}\|\/",
        ] {
            assert!(compiled_pattern(&units(good)).is_some(), "{good}");
        }
    }

    #[test]
    fn a_lone_surrogate_is_a_character_of_its_own() {
        let value = vec![0x61, 0xD800, 0x62];
        let re = compiled_pattern(&units("a.b")).unwrap();
        assert!(re.find_from_utf16(&value, 0).next().is_some());
    }
}

#[cfg(test)]
mod form_tests {
    use super::*;
    use web_atoms::ns;

    // An HTML element named `name` with `attrs`, a child of `parent`.
    fn html(arena: &mut RealmArena, parent: Option<NodeId>, name: &str, attrs: &[&str]) -> NodeId {
        let mut n = NodeData::of_kind(NodeKind::Element, Vec::new());
        n.local_name = name.into();
        n.ns = ns!(html);
        n.attributes = attrs.iter().map(|a| (a.to_string(), String::new())).collect();
        arena.create(n, parent)
    }
    fn selected(arena: &RealmArena, changes: &[(NodeId, u32)], option: NodeId) -> bool {
        let changed = changes.iter().find(|(o, _)| *o == option);
        let state = changed.map_or_else(|| arena.get(option).unwrap().state, |c| c.1);
        state & STATE_SELECTED != 0
    }

    #[test]
    fn selectedness_setting_algorithm() {
        let mut arena = RealmArena::default();
        // (…a drop-down box with none selected: its first option not disabled — past a disabled one and one in a
        // disabled optgroup)
        let select = html(&mut arena, None, "select", &[]);
        let off = html(&mut arena, Some(select), "option", &["disabled"]);
        let group = html(&mut arena, Some(select), "optgroup", &["disabled"]);
        let grouped = html(&mut arena, Some(group), "option", &[]);
        let first = html(&mut arena, Some(select), "option", &[]);
        let changes = arena.selectedness(select, None);
        assert!(!selected(&arena, &changes, off) && !selected(&arena, &changes, grouped));
        assert!(selected(&arena, &changes, first));
        // (…two selected by their attribute: the last; one just selected: it, whatever its place)
        let two = html(&mut arena, None, "select", &[]);
        let a = html(&mut arena, Some(two), "option", &["selected"]);
        let b = html(&mut arena, Some(two), "option", &["selected"]);
        let changes = arena.selectedness(two, None);
        assert!(!selected(&arena, &changes, a) && selected(&arena, &changes, b));
        let changes = arena.selectedness(two, Some(a));
        assert!(selected(&arena, &changes, a) && !selected(&arena, &changes, b));
        // (…a list box keeps none; a multiple select is left to its options)
        let list = html(&mut arena, None, "select", &["size"]);
        arena.get_mut_quietly(list).unwrap().attributes = vec![("size".into(), "3".into())];
        html(&mut arena, Some(list), "option", &[]);
        assert!(arena.selectedness(list, None).iter().all(|(_, s)| s & STATE_SELECTED == 0));
        let multiple = html(&mut arena, None, "select", &["multiple"]);
        html(&mut arena, Some(multiple), "option", &["selected"]);
        assert!(arena.selectedness(multiple, None).is_empty());
        // (…a dirty option keeps its selectedness over its attribute)
        let dirty = html(&mut arena, None, "option", &["selected"]);
        arena.get_mut_quietly(dirty).unwrap().state = STATE_SELECTED_DIRTY;
        assert_eq!(arena.option_initialised(dirty), STATE_SELECTED_DIRTY | STATE_SELECTED_INIT);
    }

    // The options of two selects disabled in turn: each select's selected one is known from the first time it was found.
    #[test]
    fn the_selected_option_last_found_in_each_select() {
        let mut arena = RealmArena::default();
        let selects: Vec<[NodeId; 3]> = (0..2)
            .map(|_| {
                let select = html(&mut arena, None, "select", &[]);
                let other = html(&mut arena, Some(select), "option", &[]);
                let selected = html(&mut arena, Some(select), "option", &["selected"]);
                arena.set_state(selected, STATE_SELECTED);
                [select, other, selected]
            })
            .collect();
        for &[_, other, _] in &selects {
            assert!(!arena.disabling_runs_selectedness(other));
        }
        for [select, other, selected] in selects {
            assert_eq!(arena.last_selected.borrow().get(&select), Some(&selected));
            arena.set_state(selected, 0);
            assert!(arena.disabling_runs_selectedness(other));
        }
    }

    #[test]
    fn a_custom_validity_and_the_validation_message() {
        let mut arena = RealmArena::default();
        let units = |s: &str| s.encode_utf16().collect::<Vec<_>>();
        let input = html(&mut arena, None, "input", &["required"]);
        assert_eq!(arena.validation_message(input), units("Please fill out this field."));
        // (…a custom message over the user agent's, its newlines normalized; and changed only by another)
        assert!(arena.set_custom_validity(input, CUSTOM_ERROR, &units("a\r\nb\rc")));
        assert!(!arena.set_custom_validity(input, CUSTOM_ERROR, &units("a\nb\nc")));
        assert_eq!(arena.validity(input), CUSTOM_ERROR | VALUE_MISSING);
        assert_eq!(arena.validation_message(input), units("a\nb\nc"));
        assert!(arena.set_custom_validity(input, 0, &units("ignored")));
        assert_eq!(arena.validity(input), VALUE_MISSING);
        // (…none for a control barred from validation)
        let disabled = html(&mut arena, None, "input", &["disabled"]);
        arena.set_custom_validity(disabled, CUSTOM_ERROR, &units("x"));
        assert!(arena.validation_message(disabled).is_empty());
        // (…a form-associated custom element's flags are all its internals', and so is its message)
        let face = html(&mut arena, None, "x-face", &[]);
        arena.get_mut_quietly(face).unwrap().state = STATE_FORM_ASSOCIATED;
        arena.set_custom_validity(face, VALUE_MISSING | TOO_LONG, &units("m"));
        assert_eq!(arena.validity(face), VALUE_MISSING | TOO_LONG);
        assert_eq!(arena.validation_message(face), units("m"));
    }

    #[test]
    fn labels_and_editing_hosts() {
        let mut arena = RealmArena::default();
        let root = html(&mut arena, None, "div", &[]);
        // (…a label without `for`: its first labelable descendant — past a hidden input — in tree order)
        let label = html(&mut arena, Some(root), "label", &[]);
        let wrap = html(&mut arena, Some(label), "span", &[]);
        let hidden = html(&mut arena, Some(wrap), "input", &["type"]);
        arena.get_mut_quietly(hidden).unwrap().attributes = vec![("type".into(), "hidden".into())];
        let input = html(&mut arena, Some(wrap), "input", &[]);
        assert_eq!(arena.labeled_control(label), Some(input));
        assert_eq!(arena.labels_of(input), vec![label]);
        assert!(!arena.is_labelable(hidden) && arena.labels_of(hidden).is_empty());
        // (…a click on the label's text activates it, one on its control the control)
        let text = html(&mut arena, Some(label), "b", &[]);
        assert_eq!(arena.label_to_activate(text), Some(label));
        assert_eq!(arena.label_to_activate(input), None);
        // (…an editing host is the nearest contenteditable that is not false)
        let host = html(&mut arena, Some(root), "div", &["contenteditable"]);
        let off = html(&mut arena, Some(host), "p", &["contenteditable"]);
        arena.get_mut_quietly(off).unwrap().attributes = vec![("contenteditable".into(), "FALSE".into())];
        let inner = html(&mut arena, Some(host), "em", &[]);
        assert_eq!(arena.editing_host(inner), Some(host));
        assert_eq!(arena.editing_host(off), None);
    }
}

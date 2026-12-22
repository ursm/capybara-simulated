// Structured field values (RFC 9651) as a response header carries them: an Item, its bare item's text — the value its
// header names — or a Dictionary, each member's name with its bare item, what parameters follow one parsed and set aside.
// Not a List: no header read here is one. A header of more than one field combines them with ", " first, which no Item
// has — two fields are none — and a Dictionary's members are separated by.

// The bare item a structured header item is (RFC 9651 "get a structured field value", item), as written — none for a
// header that is no item, parameters that do not parse among it: Chrome and Firefox alike take `same-origin;` and a
// repeated header for none (WPT header-parsing-failures, header-parsing-repeated).
pub(crate) fn item(header: &str) -> Option<&str> {
    let item = header.trim_matches(' ');
    let (value, rest) = item_off(item)?;
    rest.is_empty().then_some(value)
}
// …one whose bare item is a token (a cross-origin opener or embedder policy's).
pub(crate) fn token(header: &str) -> Option<&str> {
    item(header).filter(|value| value.starts_with(|c: char| c.is_ascii_alphabetic() || c == '*'))
}
// …one whose bare item is the Boolean true, `?1`.
pub(crate) fn is_true(header: &str) -> bool {
    item(header) == Some("?1")
}

// The members of the dictionary a structured header is ("get a structured field value", dictionary), in order, a name given
// twice at its first place with its last value: each its bare item as written — an inner list's None, and a member of a
// name alone's `?1` — none for a header that is no dictionary.
pub(crate) fn dictionary(header: &str) -> Option<Vec<(&str, Option<&str>)>> {
    const OWS: [char; 2] = [' ', '\t'];
    let mut members: Vec<(&str, Option<&str>)> = Vec::new();
    let mut rest = header.trim_matches(' ');
    while !rest.is_empty() {
        let (name, after) = key(rest)?;
        let value;
        (value, rest) = match after.strip_prefix('=') {
            Some(list) if list.starts_with('(') => (None, inner_list(&list[1..])?),
            Some(item) => item_off(item).map(|(value, rest)| (Some(value), rest))?,
            None => (Some("?1"), parameters(after)?),
        };
        match members.iter_mut().find(|(n, _)| *n == name) {
            Some(member) => member.1 = value,
            None => members.push((name, value)),
        }
        rest = rest.trim_start_matches(OWS);
        if !rest.is_empty() {
            rest = rest.strip_prefix(',')?.trim_start_matches(OWS);
            // (…a trailing comma fails the whole)
            if rest.is_empty() {
                return None;
            }
        }
    }
    Some(members)
}
// The text of a bare item that is a string, its escapes undone; none for one of another type.
pub(crate) fn string_value(item: &str) -> Option<String> {
    let body = item.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' { chars.next()? } else { c });
    }
    Some(out)
}

// An item off `input`, its bare item and what is left past its parameters.
fn item_off(input: &str) -> Option<(&str, &str)> {
    let after = bare_item(input)?;
    Some((&input[..input.len() - after.len()], parameters(after)?))
}
// …an inner list's body, after its opening parenthesis, what is left of `input` past its parameters.
fn inner_list(input: &str) -> Option<&str> {
    let mut rest = input;
    loop {
        rest = rest.trim_start_matches(' ');
        if let Some(after) = rest.strip_prefix(')') {
            return parameters(after);
        }
        rest = item_off(rest)?.1;
        if !rest.starts_with([' ', ')']) {
            return None;
        }
    }
}
// …the parameters `input` begins with, what is left of it: each a key, and a bare item where it has `=`.
fn parameters(input: &str) -> Option<&str> {
    let mut rest = input;
    while let Some(parameter) = rest.strip_prefix(';') {
        let (_, after) = key(parameter.trim_start_matches(' '))?;
        rest = match after.strip_prefix('=') {
            Some(value) => bare_item(value)?,
            None => after,
        };
    }
    Some(rest)
}
// …a key, and what is left of `input` past it.
fn key(input: &str) -> Option<(&str, &str)> {
    if !input.starts_with(|c: char| c.is_ascii_lowercase() || c == '*') {
        return None;
    }
    let end = input.find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || "_-.*".contains(c))).unwrap_or(input.len());
    Some(input.split_at(end))
}

// …a bare item off `input`, what is left of it: a string, a byte sequence, a boolean, a number, a date, a display string or
// a token (RFC 9651 §4.2.3.1).
fn bare_item(input: &str) -> Option<&str> {
    let first = input.chars().next()?;
    match first {
        '"' => string(&input[1..]),
        ':' => byte_sequence(&input[1..]),
        '?' => input[1..].strip_prefix(['0', '1']),
        '-' | '0'..='9' => number(input, true),
        '@' => number(&input[1..], false),
        '%' => display_string(input[1..].strip_prefix('"')?),
        c if c.is_ascii_alphabetic() || c == '*' => {
            let end = input.find(|c: char| !(c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~:/".contains(c))).unwrap_or(input.len());
            Some(&input[end..])
        }
        _ => None,
    }
}

// A string's body, after its opening quote.
fn string(input: &str) -> Option<&str> {
    let mut chars = input.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some(&input[at + 1..]),
            '\\' => {
                chars.next().filter(|(_, c)| matches!(c, '"' | '\\'))?;
            }
            ' '..='~' => {}
            _ => return None,
        }
    }
    None
}

// A byte sequence's body, after its opening colon: base64, padded only at its end, of no more than two, and a length no base64
// can't have. Unpadded is fine: RFC 9651, "parsers SHOULD NOT fail when "=" padding is not present".
fn byte_sequence(input: &str) -> Option<&str> {
    let end = input.find(':')?;
    let body = &input[..end];
    let data = body.trim_end_matches('=');
    let valid = data.len() % 4 != 1 && body.len() - data.len() <= 2 && data.chars().all(|c| c.is_ascii_alphanumeric() || "+/".contains(c));
    valid.then(|| &input[end + 1..])
}

// An integer of at most 15 digits, or, where `decimal` allows, a decimal of at most 12 before its point and 1 to 3 after.
fn number(input: &str, decimal: bool) -> Option<&str> {
    let body = input.strip_prefix('-').unwrap_or(input);
    let digits = |s: &str| s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let whole = digits(body);
    if whole == 0 {
        return None;
    }
    match body[whole..].strip_prefix('.') {
        Some(rest) if decimal => {
            let fraction = digits(rest);
            (whole <= 12 && (1..=3).contains(&fraction)).then(|| &rest[fraction..])
        }
        Some(_) => None,
        None => (whole <= 15).then(|| &body[whole..]),
    }
}

// A display string's body, after its opening `%"`: printable ASCII, a `%` and two lowercase hex digits for a byte of UTF-8.
fn display_string(input: &str) -> Option<&str> {
    let mut bytes = Vec::new();
    let mut chars = input.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return std::str::from_utf8(&bytes).is_ok().then(|| &input[at + 1..]),
            '%' => {
                let hex = |c: char| c.to_digit(16).filter(|_| !c.is_ascii_uppercase());
                let high = hex(chars.next()?.1)?;
                let low = hex(chars.next()?.1)?;
                bytes.push((high * 16 + low) as u8);
            }
            ' '..='~' => bytes.push(c as u8),
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_is_its_bare_item_with_its_parameters_parsed() {
        assert_eq!(item(" ?1 "), Some("?1"));
        assert_eq!(item("?1;a=1;b"), Some("?1"));
        assert_eq!(item("\"a,b\";x"), Some("\"a,b\""));
        assert!(is_true("?1") && is_true("?1;x=\"a,b\""));
        for bad in ["?1;", "?1;X=1", "?1, ?1", "?0", "?10", "?1 ;a", "1", "", "?1;a=", "\t?1"] {
            assert!(!is_true(bad), "{bad:?}");
        }
        assert_eq!(token("same-origin; report-to=\"x\""), Some("same-origin"));
        assert_eq!(token("?1"), None);
    }

    #[test]
    fn a_dictionary_is_its_members_each_its_last_value() {
        let of = |header| dictionary(header).map(|members| members.into_iter().map(|(name, value)| (name, value.unwrap_or("()"))).collect::<Vec<_>>());
        assert_eq!(of(" a=\"/r\", b=\"https://x.test/?a,b=\\\"\";p=1 ,\tc "), Some(vec![("a", "\"/r\""), ("b", "\"https://x.test/?a,b=\\\"\""), ("c", "?1")]));
        assert_eq!(of("a=(\"x\" 1;q);z, b=tok, a=\"/s\""), Some(vec![("a", "\"/s\""), ("b", "tok")]));
        assert_eq!(of("a;p, b=()"), Some(vec![("a", "?1"), ("b", "()")]));
        assert_eq!(of(""), Some(vec![]));
        for bad in ["A=\"/r\"", "a=\"/r\",", "a=\"/r\" b", "a=\"/r", "a=", "a=(1", "a=(1\"x\")", "a=\"/r\",, b", "=1"] {
            assert_eq!(of(bad), None, "{bad:?}");
        }
        assert_eq!(string_value("\"a\\\"b\\\\\"").as_deref(), Some("a\"b\\"));
        assert_eq!(string_value("tok"), None);
    }
}

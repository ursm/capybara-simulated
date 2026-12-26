// The fields a date or time control shows, and its user's editing of them: a row of a month, a day, a year, an hour … each
// typed and stepped on its own, one of them the keys go to, with the button that opens the control's picker after them.
// HTML leaves all of it to the user agent; it is Chrome's and Firefox's (measured 2026-12-26, in 159 and 162), and where
// they part — said where it is — one of them's. (…a month's and a week's Chrome's alone: Firefox takes those for text
// fields.)

use std::borrow::Cow;

use crate::dom::{NodeId, RealmArena, GEN_STYLE_STATE};
use crate::input_value::{allowed_step, number_of, step_base, Attrs};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Field {
    Month,
    Day,
    Year,
    Week,
    // (…of twelve, from 12 on)
    Hour,
    Minute,
    Second,
    Millisecond,
    // AM or PM, 0 or 1.
    Half,
}
impl Field {
    // The least and the greatest number typed in it — whatever `min`, `max` and `step` are, which the value then suffers
    // from, and a day to 31 in every month (Chrome, Firefox) — and how many digits it is of. (A year's digits are its
    // control's: `year_digits`.)
    fn range(self) -> (u32, u32, usize) {
        match self {
            Field::Month | Field::Hour => (1, 12, 2),
            Field::Day => (1, 31, 2),
            Field::Year => (1, 275_760, 6),
            Field::Week => (1, 53, 2),
            Field::Minute | Field::Second => (0, 59, 2),
            Field::Millisecond => (0, 999, 3),
            Field::Half => (0, 1, 1),
        }
    }
}
// What a control's fields hold: a number in each, or none.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Numbers([Option<u32>; 9]);
impl std::ops::Index<Field> for Numbers {
    type Output = Option<u32>;
    fn index(&self, field: Field) -> &Option<u32> {
        &self.0[field as usize]
    }
}
impl std::ops::IndexMut<Field> for Numbers {
    fn index_mut(&mut self, field: Field) -> &mut Option<u32> {
        &mut self.0[field as usize]
    }
}

// Whether a control of type `ty` is a date or time one, shown as fields.
pub(crate) fn is_temporal(ty: &str) -> bool {
    matches!(ty, "date" | "time" | "datetime-local" | "month" | "week")
}

// What such a control of type `ty` holding the value `v` shows, in order, as Chrome lays it out in en-US.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Text(&'static str),
    Field(Field),
}
fn layout(ty: &str, v: &str, a: &Attrs<'_>) -> Vec<Shown> {
    use Shown::Text;
    let field = Shown::Field;
    let date = [field(Field::Month), Text("/"), field(Field::Day), Text("/"), field(Field::Year)];
    // (…its seconds where its step, its step base or its value has any, and their fraction likewise)
    let time = || {
        let step = allowed_step(ty, a).map_or(60_000.0, |(step, _)| step);
        let whole = |unit: f64| [step, step_base(ty, a), number_of(ty, v).unwrap_or(0.0)].iter().all(|n| n % unit == 0.0);
        let mut row = vec![field(Field::Hour), Text(":"), field(Field::Minute)];
        if !whole(60_000.0) {
            row.extend([Text(":"), field(Field::Second)]);
        }
        if !whole(1000.0) {
            row.extend([Text("."), field(Field::Millisecond)]);
        }
        row.extend([Text("\u{202f}"), field(Field::Half)]);
        row
    };
    match ty {
        "date" => date.to_vec(),
        "time" => time(),
        "datetime-local" => date.into_iter().chain([Text(", ")]).chain(time()).collect(),
        "month" => vec![field(Field::Month), Text(" "), field(Field::Year)],
        "week" => vec![Text("Week "), field(Field::Week), Text(", "), field(Field::Year)],
        _ => Vec::new(),
    }
}
fn fields_of(row: &[Shown]) -> Vec<Field> {
    row.iter().filter_map(|shown| if let Shown::Field(field) = shown { Some(*field) } else { None }).collect()
}
// The numbers a step in a field goes through: one after the other of those `step` apart from `base`, from the least to the
// greatest and round; and what an empty field's first one up, and down, goes from.
struct Steps {
    least: i64,
    greatest: i64,
    first: [i64; 2],
    step: i64,
    base: i64,
}
impl Steps {
    fn after(&self, number: u32, up: bool) -> u32 {
        self.from(i64::from(number) + if up { 1 } else { -1 }, up)
    }
    // …from `number` on, that one among them.
    fn from(&self, number: i64, up: bool) -> u32 {
        let on = |number: i64| {
            let past = (number - self.base).rem_euclid(self.step);
            number - past + if up && past != 0 { self.step } else { 0 }
        };
        let (next, range) = (on(number), self.least..=self.greatest);
        let next = if range.contains(&next) { next } else { on(if up { self.least } else { self.greatest }) };
        next.clamp(self.least, self.greatest) as u32
    }
}
// …those of `field` in a control of type `ty`: within its `min` and `max` where the fields above it are the same in both,
// and by its `step` where that is a number of the field's, as HTML has them "indicate the allowed range of values" and
// "the granularity that is expected (and required) of the value … by limiting the allowed values" (Chrome; Firefox steps by
// one through all of a field). An hour's those of the day (Chrome's those of its half of it, which a value before a `min`
// of the afternoon stays before); a half's both, whatever they are (Chrome, Firefox). An empty field's first is the least
// or the last there is, a year's this one, `year`, where no `min` or `max` is that way (Chrome; Firefox's from today, now).
fn steps(ty: &str, a: &Attrs<'_>, field: Field, year: u32) -> Steps {
    const DOWN: [Field; 9] =
        [Field::Year, Field::Month, Field::Week, Field::Day, Field::Half, Field::Hour, Field::Minute, Field::Second, Field::Millisecond];
    let (least, greatest) = if field == Field::Hour { (0, 23) } else { (field.range().0, field.range().1) };
    let [min, max] = [a.min, a.max].map(|v| v.map_or_else(Numbers::default, |v| read(ty, v)));
    let number = |numbers: &Numbers| if field == Field::Hour { numbers.hour_of_day() } else { numbers[field] };
    let alone = field == Field::Year || DOWN.iter().take_while(|&&above| above != field).all(|&above| min[above] == max[above]);
    let (least, greatest) = match (number(&min), number(&max)) {
        // (…not a time's from an evening to a morning)
        (Some(min), Some(max)) if min > max => (least, greatest),
        (min, max) if field == Field::Year => (min.unwrap_or(least), max.unwrap_or(greatest)),
        (Some(min), Some(max)) if alone && field != Field::Half => (min, max),
        _ => (least, greatest),
    };
    let (step, base) = match field {
        Field::Hour => step_in(ty, a, 3_600_000.0, 24.0),
        Field::Minute => step_in(ty, a, 60_000.0, 60.0),
        Field::Second => step_in(ty, a, 1000.0, 60.0),
        Field::Millisecond => step_in(ty, a, 1.0, 1000.0),
        _ => (1, 0),
    };
    let first = if field == Field::Year { [min[field].unwrap_or(year), max[field].unwrap_or(year)] } else { [least, greatest] };
    Steps { least: least.into(), greatest: greatest.into(), first: first.map(i64::from), step, base }
}
// How many of a field's units, `unit` ms each and `whole` of them to the field above it, a control's step is, and the least
// one its step base is a number of steps from: one from 0 where it is no number of them, or no part of the whole.
fn step_in(ty: &str, a: &Attrs<'_>, unit: f64, whole: f64) -> (i64, i64) {
    let Some((step, base)) = allowed_step(ty, a) else { return (1, 0) };
    let size = unit * whole;
    let step = if step % size == 0.0 { size } else { step };
    if step % unit != 0.0 || size % step != 0.0 {
        return (1, 0);
    }
    ((step / unit) as i64, (base / unit).floor().rem_euclid(whole) as i64)
}
// How many digits a year is typed and shown in: as many as the last one the control takes, of `max` or of any.
fn year_digits(ty: &str, a: &Attrs<'_>) -> usize {
    a.max.filter(|max| number_of(ty, max).is_some()).and_then(|max| max.find('-')).unwrap_or(Field::Year.range().2)
}

// The numbers of the value `v` of type `ty`: none of an invalid one.
fn read(ty: &str, v: &str) -> Numbers {
    let mut numbers = Numbers::default();
    if number_of(ty, v).is_none() {
        return numbers;
    }
    let (day, clock) = match ty {
        "time" => ("", v),
        "datetime-local" => v.split_once(['T', ' ']).unwrap_or((v, "")),
        _ => (v, ""),
    };
    let mut places = day.split('-').map(|place| place.trim_start_matches('W').parse().ok());
    numbers[Field::Year] = places.next().flatten();
    numbers[if ty == "week" { Field::Week } else { Field::Month }] = places.next().flatten();
    numbers[Field::Day] = places.next().flatten();
    if !clock.is_empty() {
        let mut places = clock.split([':', '.']);
        let mut next = || places.next().unwrap_or("0");
        let (hour, minute, second, fraction) = (next(), next(), next(), next());
        numbers.set_hour_of_day(hour.parse().unwrap_or(0));
        numbers[Field::Minute] = minute.parse().ok();
        numbers[Field::Second] = second.parse().ok();
        numbers[Field::Millisecond] = format!("{fraction:0<3}").parse().ok();
    }
    numbers
}
impl Numbers {
    fn set_hour_of_day(&mut self, hour: u32) {
        self[Field::Hour] = Some((hour + 11) % 12 + 1);
        self[Field::Half] = Some(hour / 12);
    }
    fn hour_of_day(&self) -> Option<u32> {
        Some(self[Field::Hour]? % 12 + 12 * self[Field::Half]?)
    }
    // The value of type `ty` the `fields` with these numbers make: empty where one has none or they make none — a day its
    // month lacks. (…but a second or a fraction with none is left out: Chrome; Firefox has no value then)
    fn value(&self, ty: &str, fields: &[Field]) -> String {
        let write = || {
            let year = || self[Field::Year].map(|y| format!("{y:04}"));
            let date = || Some(format!("{}-{:02}-{:02}", year()?, self[Field::Month]?, self[Field::Day]?));
            let time = || {
                let mut time = format!("{:02}:{:02}", self.hour_of_day()?, self[Field::Minute]?);
                let shown = |field: Field| self[field].filter(|_| fields.contains(&field));
                if let Some(second) = shown(Field::Second) {
                    time.push_str(&format!(":{second:02}"));
                    if let Some(fraction) = shown(Field::Millisecond) {
                        time.push_str(&format!(".{fraction:03}"));
                    }
                }
                Some(time)
            };
            match ty {
                "date" => date(),
                "time" => time(),
                "datetime-local" => Some(format!("{}T{}", date()?, time()?)),
                "month" => Some(format!("{}-{:02}", year()?, self[Field::Month]?)),
                "week" => Some(format!("{}-W{:02}", year()?, self[Field::Week]?)),
                _ => None,
            }
        };
        write().filter(|value| number_of(ty, value).is_some()).unwrap_or_default()
    }
}

// ── what is drawn ──
// A text between two fields, or a FIELD: what it shows now and all it may show, the widest of which it is as wide as.
pub(crate) enum Part {
    Text(&'static str),
    Field { now: Cow<'static, str>, shown: Vec<Cow<'static, str>> },
}
const MONTHS: [&str; 13] = [
    "---------", "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];
fn parts(row: &[Shown], ty: &str, a: &Attrs<'_>, numbers: &Numbers) -> Vec<Part> {
    let part = |&shown: &Shown| {
        let field = match shown {
            Shown::Text(text) => return Part::Text(text),
            Shown::Field(field) => field,
        };
        let number = numbers[field];
        let of = |shown: &[&'static str], now: Option<Cow<'static, str>>| Part::Field {
            now: now.unwrap_or(shown[0].into()),
            shown: shown.iter().map(|&s| s.into()).collect(),
        };
        let digits = |wide: usize| number.map(|n| Cow::Owned(format!("{n:0wide$}")));
        match field {
            Field::Month if ty == "month" => of(&MONTHS, number.and_then(|m| MONTHS.get(m as usize)).map(|&m| m.into())),
            Field::Month => of(&["mm", "00"], digits(2)),
            Field::Day => of(&["dd", "00"], digits(2)),
            Field::Year => {
                let empty = if matches!(ty, "month" | "week") { "----" } else { "yyyy" };
                Part::Field { now: digits(4).unwrap_or(empty.into()), shown: vec![empty.into(), "0".repeat(year_digits(ty, a)).into()] }
            }
            Field::Week | Field::Hour | Field::Minute | Field::Second => of(&["--", "00"], digits(2)),
            Field::Millisecond => of(&["---", "000"], digits(3)),
            Field::Half => of(&["--", "AM", "PM"], number.map(|half| ["AM", "PM"][half as usize].into())),
        }
    };
    row.iter().map(part).collect()
}

// ── the user's editing ──
// What the keys go to in the control: a field, or the button that opens its picker.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Stop {
    Field(Field),
    Picker,
}
// A control's fields as its user edits them, over the value they made — one a script writes since read anew: `laid`, which
// they are laid out for until then — and where the keys go, the first field until they were moved; and what was typed
// there last, a field's first digits.
#[derive(Default)]
pub(crate) struct Editing {
    value: String,
    laid: String,
    numbers: Numbers,
    at: Option<Stop>,
    typed: String,
    typed_at: f64,
}
// What a key does there.
#[derive(Clone, Copy)]
pub(crate) enum FieldKey {
    Next,
    Previous,
    Step { up: bool },
    Clear,
    Type(char),
}
// How long a field waits for the digit after the last typed (Chrome).
const TYPED_TOGETHER_MS: f64 = 1000.0;

impl Editing {
    fn half_filled(&self) -> bool {
        self.value.is_empty() && self.numbers != Numbers::default()
    }
    // The field the keys go to: none for the picker's button.
    fn field(&self, fields: &[Field]) -> Option<Field> {
        match self.at {
            Some(Stop::Picker) => None,
            Some(Stop::Field(field)) if fields.contains(&field) => Some(field),
            _ => fields.first().copied(),
        }
    }
    // The focus left the control: the keys go to its first field when it is back, what is filled in kept. (…and a 0 left in
    // the last field to fill makes no value: Firefox — Chrome's year is then 1, with an `input`)
    pub(crate) fn leave(&mut self) {
        if let Some(Stop::Field(field)) = self.at.take() {
            self.settle(Some(field));
        }
    }
    // The keys leave the field: what was typed is its number, a lone 0 the least there is.
    fn settle(&mut self, field: Option<Field>) {
        let typed = std::mem::take(&mut self.typed);
        let (Some(field), Ok(number)) = (field, typed.parse::<u32>()) else { return };
        let (least, greatest, _) = field.range();
        match field {
            // (…12, in whichever half of the day)
            Field::Hour if number == 0 => self.numbers[Field::Hour] = Some(greatest),
            Field::Hour => {}
            _ => self.numbers[field] = Some(number.clamp(least, greatest)),
        }
    }
    fn move_to(&mut self, fields: &[Field], by: isize) {
        let from = self.field(fields);
        let Some(next) = from.and_then(|f| fields.iter().position(|&g| g == f)).and_then(|at| fields.get(at.checked_add_signed(by)?)) else { return };
        self.settle(from);
        self.at = Some(Stop::Field(*next));
    }
    // ArrowUp or ArrowDown: the field's next number round, the ones beside it left — but an hour going past noon or
    // midnight, which turns the half of the day over, an empty one to AM (Chrome; Firefox's stays in it: 11 PM, 12 PM) —
    // and an empty one's first or last.
    fn step(&mut self, field: Field, up: bool, steps: Steps) {
        self.typed.clear();
        if let (Field::Hour, Some(hour)) = (field, self.numbers.hour_of_day()) {
            return self.numbers.set_hour_of_day(steps.after(hour, up));
        }
        // (…an hour in neither half of the day one of twelve)
        let steps = if field == Field::Hour { Steps { least: 1, greatest: 12, first: [1, 12], step: 1, base: 0 } } else { steps };
        if field == Field::Hour && matches!((self.numbers[field], up), (Some(11), true) | (Some(12), false)) {
            self.numbers[Field::Half] = Some(0);
        }
        self.numbers[field] = Some(match self.numbers[field] {
            Some(number) => steps.after(number, up),
            None => steps.from(steps.first[usize::from(!up)], up),
        });
    }
    // `c` typed in `field`, `digits` long: its number that of the digits typed so far — at once (Chrome; Firefox waits for
    // the last) — and the next field's turn once no other digit fits. An hour takes one of 24 too, 13 being 1 PM.
    fn type_number(&mut self, field: Field, c: char, digits: usize) -> bool {
        // (…at the last field, which no other follows, the first digit going as one more is typed)
        if self.typed.len() >= digits {
            self.typed.remove(0);
        }
        self.typed.push(c);
        let number: u32 = self.typed.parse().unwrap_or(0);
        let (least, greatest, _) = field.range();
        let last = self.typed.len() >= digits || number * 10 > greatest;
        match field {
            Field::Hour if number > 12 || (number == 0 && last) => self.numbers.set_hour_of_day(number),
            _ => self.numbers[field] = (number >= least).then_some(number.min(greatest)),
        }
        last
    }
    // `c` typed at a month shown by its name: the month its number or its name begins with what was typed, the same letter
    // again the next one of it (Chrome).
    fn type_name(&mut self, c: char) {
        self.typed.extend(c.to_lowercase());
        let typed = &self.typed;
        if let Ok(number) = typed.parse::<usize>() {
            if (1..=12).contains(&number) {
                self.numbers[Field::Month] = Some(number as u32);
            }
            return;
        }
        let now = self.numbers[Field::Month].unwrap_or(1) as usize;
        let again = typed.chars().all(|t| Some(t) == typed.chars().next());
        let (start, from) = if again { (&typed[..typed.chars().next().map_or(0, char::len_utf8)], now + 1) } else { (&typed[..], now) };
        let named = |month: usize| MONTHS[month].get(..start.len()).is_some_and(|name| name.eq_ignore_ascii_case(start));
        if let Some(month) = (from..from + 12).map(|m| (m - 1) % 12 + 1).find(|&m| named(m)) {
            self.numbers[Field::Month] = Some(month as u32);
        }
    }
}

impl RealmArena {
    // The control `id`'s type, its value, and what it shows; none for another.
    fn temporal(&self, id: NodeId) -> Option<(&'static str, String, Vec<Shown>)> {
        let n = self.get(id).filter(|n| n.is_html_named("input"))?;
        let ty = n.input_type();
        if !is_temporal(ty) {
            return None;
        }
        let value = self.sanitized_value(n, ty);
        let laid = self.temporal_edits.get(&id).filter(|e| e.value == value).map_or(&value, |e| &e.laid);
        let row = layout(ty, laid, &Attrs::of(n));
        Some((ty, value, row))
    }
    // …and what is in them, as its user left them.
    fn temporal_numbers(&self, id: NodeId, ty: &str, value: &str) -> Numbers {
        self.temporal_edits.get(&id).filter(|e| e.value == value).map_or_else(|| read(ty, value), |e| e.numbers)
    }
    // What the date or time control `id` draws.
    pub(crate) fn temporal_parts(&self, id: NodeId) -> Vec<Part> {
        let Some((n, (ty, value, row))) = self.get(id).zip(self.temporal(id)) else { return Vec::new() };
        parts(&row, ty, &Attrs::of(n), &self.temporal_numbers(id, ty, &value))
    }
    // Whether some of its fields are filled in, and the control has no value for it (`badInput`: Chrome, Firefox).
    pub(crate) fn is_half_filled(&self, id: NodeId) -> bool {
        self.temporal_edits.get(&id).is_some_and(Editing::half_filled) && self.temporal(id).is_some_and(|(_, value, _)| value.is_empty())
    }

    // What `key` does to the control `id` at the time `now`, in the year `year`: whether its value is another for it.
    pub(crate) fn temporal_key(&mut self, id: NodeId, key: FieldKey, now: f64, year: u32) -> bool {
        self.edit_temporal(id, |ty, a, editable, fields, edit| {
            let Some(field) = edit.field(fields) else { return };
            match key {
                FieldKey::Next => edit.move_to(fields, 1),
                FieldKey::Previous => edit.move_to(fields, -1),
                _ if !editable => {}
                FieldKey::Step { up } => edit.step(field, up, steps(ty, a, field, year)),
                FieldKey::Clear => {
                    edit.typed.clear();
                    edit.numbers[field] = None;
                }
                FieldKey::Type(c) => {
                    if now - edit.typed_at > TYPED_TOGETHER_MS {
                        edit.typed.clear();
                    }
                    edit.typed_at = now;
                    edit.at = Some(Stop::Field(field));
                    let digits = if field == Field::Year { year_digits(ty, a) } else { field.range().2 };
                    match (field, c.to_ascii_lowercase()) {
                        (Field::Half, 'a') => edit.numbers[field] = Some(0),
                        (Field::Half, 'p') => edit.numbers[field] = Some(1),
                        (Field::Half, _) => {}
                        (Field::Month, c) if ty == "month" => {
                            if c.is_alphanumeric() {
                                edit.type_name(c);
                            }
                        }
                        (_, '0'..='9') => {
                            if edit.type_number(field, c, digits) {
                                edit.move_to(fields, 1);
                            }
                        }
                        _ => {}
                    }
                }
            }
        })
    }
    // Where the keys go in it.
    pub(crate) fn temporal_stop(&self, id: NodeId) -> Option<Stop> {
        let fields = fields_of(&self.temporal(id)?.2);
        let first = fields.first().copied().map(Stop::Field);
        self.temporal_edits.get(&id).map_or(first, |e| Some(e.field(&fields).map_or(Stop::Picker, Stop::Field)))
    }
    // Tab, or Shift and Tab (`back`), in it: to the field beside, and after the last to the picker's button, where its
    // user can open it — whether its value is another for that; none out of the control (Chrome, Firefox).
    pub(crate) fn temporal_tab(&mut self, id: NodeId, back: bool) -> Option<bool> {
        let fields = fields_of(&self.temporal(id)?.2);
        let stops = self.temporal_stops(id, &fields);
        let field = |e: &Editing| e.field(&fields).map_or(Stop::Picker, Stop::Field);
        let at = self.temporal_edits.get(&id).map(field).and_then(|at| stops.iter().position(|&stop| stop == at)).unwrap_or(0);
        let next = *stops.get(if back { at.checked_sub(1)? } else { at + 1 })?;
        Some(self.edit_temporal(id, |_, _, _, fields, edit| {
            let from = edit.field(fields);
            edit.settle(from);
            edit.at = Some(next);
        }))
    }
    fn temporal_stops(&self, id: NodeId, fields: &[Field]) -> Vec<Stop> {
        let picker = self.get(id).is_some_and(|n| !n.is_read_only()).then_some(Stop::Picker);
        fields.iter().map(|&f| Stop::Field(f)).chain(picker).collect()
    }
    // Whether `text` is a value of the control `id`'s type: one `send_keys` types whole is its value (geckodriver;
    // ChromeDriver types the year of `2026-03-15` into the month) — its keys pressed as in a text field, and the control
    // left by the next Tab, as by one after its last field (`pass_temporal_fields`).
    pub(crate) fn takes_temporal(&self, id: NodeId, text: &[u16]) -> bool {
        self.temporal(id).is_some_and(|(ty, ..)| number_of(ty, &String::from_utf16_lossy(text)).is_some())
    }
    pub(crate) fn pass_temporal_fields(&mut self, id: NodeId) {
        self.edit_temporal(id, |_, _, _, _, edit| edit.at = Some(Stop::Picker));
    }
    // The focus came to it: the keys go to its first field…
    pub(crate) fn enter_temporal(&mut self, id: NodeId) {
        if let Some(edit) = self.temporal_edits.get_mut(&id) {
            edit.leave();
        }
    }
    // …or, from what is after it, to its last stop.
    pub(crate) fn enter_temporal_from_end(&mut self, id: NodeId) {
        let Some((_, _, row)) = self.temporal(id) else { return };
        let last = self.temporal_stops(id, &fields_of(&row)).pop();
        self.edit_temporal(id, |_, _, _, _, edit| edit.at = last);
    }
    // …or by a press on its part `part` (`temporal_parts`): the field there, else the first.
    pub(crate) fn press_temporal(&mut self, id: NodeId, part: Option<usize>) {
        let Some((_, _, row)) = self.temporal(id) else { return };
        self.edit_temporal(id, |_, _, _, fields, edit| {
            let from = edit.field(fields);
            edit.settle(from);
            edit.at = part.and_then(|part| match row.get(part) {
                Some(Shown::Field(field)) => Some(Stop::Field(*field)),
                _ => None,
            });
        });
    }
    // A script wrote it another value, or none: what is filled in is that one's, the keys where they were (Chrome, Firefox).
    pub(crate) fn forget_temporal_numbers(&mut self, id: NodeId) {
        if let Some(edit) = self.temporal_edits.get_mut(&id) {
            *edit = Editing { at: edit.at, ..Editing::default() };
        }
    }

    // The control `id`'s editing changed by `change` — given its type, its attributes, whether its user can edit it, and its
    // fields — and its value the one its fields then make: whether that is another.
    fn edit_temporal(&mut self, id: NodeId, change: impl FnOnce(&str, &Attrs<'_>, bool, &[Field], &mut Editing)) -> bool {
        let Some((ty, value, row)) = self.temporal(id) else { return false };
        let fields = fields_of(&row);
        let mut edit = self.temporal_edits.remove(&id).unwrap_or_default();
        let had = edit.value == value && edit.half_filled();
        if edit.value != value {
            edit = Editing { numbers: read(ty, &value), value: value.clone(), laid: value.clone(), typed: String::new(), ..edit };
        }
        let before = edit.numbers;
        let Some(n) = self.get(id) else { return false };
        change(ty, &Attrs::of(n), !n.is_read_only(), &fields, &mut edit);
        // (…`11:30` in fields with a second says `11:30:00` only once a field is another: Chrome)
        let changed = edit.numbers != before && {
            edit.value = edit.numbers.value(ty, &fields);
            edit.value != value
        };
        if changed {
            self.write_live_value(id, Some(edit.value.encode_utf16().collect()));
        }
        // (…what `:valid` reads, a value there still is none of)
        if had != edit.half_filled() {
            self.mutations += 1;
            self.state_epoch += 1;
            self.generations.bump(GEN_STYLE_STATE);
        }
        self.temporal_edits.insert(id, edit);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_value::NO_ATTRS;

    #[test]
    fn a_control_shows_its_value_in_its_fields() {
        let shown = |ty: &str, v: &str, a: Attrs<'_>| {
            let part = |part: &Part| match part {
                Part::Text(text) => (*text).to_owned(),
                Part::Field { now, .. } => now.to_string(),
            };
            parts(&layout(ty, v, &a), ty, &a, &read(ty, v)).iter().map(part).collect::<String>()
        };
        assert_eq!(shown("date", "2026-01-02", NO_ATTRS), "01/02/2026");
        assert_eq!(shown("date", "", NO_ATTRS), "mm/dd/yyyy");
        assert_eq!(shown("month", "2026-12", NO_ATTRS), "December 2026");
        assert_eq!(shown("week", "2026-W07", NO_ATTRS), "Week 07, 2026");
        assert_eq!(shown("time", "00:05", NO_ATTRS), "12:05\u{202f}AM");
        assert_eq!(shown("time", "12:34:07.25", NO_ATTRS), "12:34:07.250\u{202f}PM");
        assert_eq!(shown("time", "", Attrs { step: Some("1"), ..NO_ATTRS }), "--:--:--\u{202f}--");
        assert_eq!(shown("time", "13:00", Attrs { step: Some("1"), ..NO_ATTRS }), "01:00:00\u{202f}PM");
        assert_eq!(shown("datetime-local", "2026-12-23T23:59", NO_ATTRS), "12/23/2026, 11:59\u{202f}PM");
    }
    #[test]
    fn a_value_is_written_back_from_its_fields() {
        for (ty, v) in [("date", "0026-01-02"), ("time", "00:05"), ("time", "12:34:07"), ("time", "23:59:07.250"), ("month", "2026-12"), ("week", "2026-W53"), ("datetime-local", "2026-12-23T12:59")] {
            assert_eq!(read(ty, v).value(ty, &fields_of(&layout(ty, v, &NO_ATTRS))), v);
        }
        assert_eq!(read("date", "2026-02-30"), Numbers::default());
    }
}

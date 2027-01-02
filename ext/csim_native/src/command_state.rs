// `document.queryCommandIndeterm`, `queryCommandState` and `queryCommandValue` (the execCommand draft, "Methods to query
// and execute commands" and each command's Indeterminate / State / Value): what the document's active range — its
// selection's — shows of a command. The inline formatting commands are read off the nodes the range effectively
// contains, each one's EFFECTIVE COMMAND VALUE the resolved value of the command's CSS property (or, for the two
// scripts and the two decorations, what its ancestors make of it) — so a `<b>`, a `font-weight: bold` span and a rule of
// a style sheet all read as bold, whichever of them a command made. The alignments are read off the blocks of the
// block-extended range, the two lists off its list state. A command the draft gives none of the three answers false or
// the empty string, as does any with no active range.
//
// Before any of that, what a command with nothing to format left for the typing that follows — the state and value
// OVERRIDES of the selection, for as long as it stays where it is — and the two commands that are a document's settings
// and no edit: `styleWithCSS`, a state, and `defaultParagraphSeparator`, a value (editing_terms.rs `Settings`).

use crate::dom::NodeId;
use crate::editing_terms::{Kept, Range, Settings, Style, Terms};

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "commandQuery", command_query_op);
}

// How a command's three answers are worked out.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Reads {
    // An inline command: with activated values, its state; a standard inline value command, its value; `fontSize`, the
    // legacy font size of its pixels.
    Style(Style),
    // An alignment.
    Align(&'static str),
    // A list: "ol" or "ul".
    List(&'static str),
    // `formatBlock`: the name of the block.
    Block,
    // A setting of the document's.
    StyleWithCss,
    Separator,
}
// (…of the commands `execCommand` carries out alone — editing_commands.rs `command_support` — so that what
// `queryCommandSupported` says of a command and whether it answers here are one table)
fn reads(command: &str) -> Option<Reads> {
    crate::editing_commands::command_support(command)?;
    Some(match command.to_ascii_lowercase().as_str() {
        "bold" => Reads::Style(Style::Bold),
        "italic" => Reads::Style(Style::Italic),
        "strikethrough" => Reads::Style(Style::Strike),
        "underline" => Reads::Style(Style::Underline),
        "subscript" => Reads::Style(Style::Sub),
        "superscript" => Reads::Style(Style::Super),
        "backcolor" | "hilitecolor" => Reads::Style(Style::Background),
        "fontname" => Reads::Style(Style::Font),
        "forecolor" => Reads::Style(Style::Color),
        "fontsize" => Reads::Style(Style::Size),
        "justifycenter" => Reads::Align("center"),
        "justifyfull" => Reads::Align("justify"),
        "justifyleft" => Reads::Align("left"),
        "justifyright" => Reads::Align("right"),
        "insertorderedlist" => Reads::List("ol"),
        "insertunorderedlist" => Reads::List("ul"),
        "formatblock" => Reads::Block,
        "stylewithcss" => Reads::StyleWithCss,
        "defaultparagraphseparator" => Reads::Separator,
        _ => return None,
    })
}

// What is asked of a command.
const INDETERM: u32 = 0;
const STATE: u32 = 1;
const VALUE: u32 = 2;

// "The legacy font size for an integer pixel size": the `<font size>` whose size it is nearest below — 1 to 7, of
// x-small … xxx-large (10, 13, 16, 18, 24, 32, 48 pixels), each taking sizes up to halfway to the next.
fn legacy_font_size(pixels: f64) -> u32 {
    const SIZES: [f64; 7] = [10.0, 13.0, 16.0, 18.0, 24.0, 32.0, 48.0];
    (1..7).find(|&size| pixels < (SIZES[size - 1] + SIZES[size]) / 2.0).unwrap_or(7) as u32
}

// What a query answers: a boolean (indeterminate, state) or a value.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Answer {
    Flag(bool),
    Text(String),
}

// What of `range` a command's state is of: the line breaks only where there is nothing else (Chrome, Firefox: `[x<br>y]`, both
// bold, is bold; the draft asks a `<br>` too).
fn stated_in(t: &mut Terms<'_>, range: Range) -> Vec<NodeId> {
    let mut nodes = t.formattable_in(range);
    let shown = |t: &Terms<'_>, n: NodeId| !t.is_html(n, &["br"]);
    if nodes.iter().any(|&n| shown(t, n)) {
        nodes.retain(|&n| shown(t, n));
    }
    nodes
}
// Whether what a command takes of `range` is what the command makes: its "state".
pub(crate) fn activated(t: &mut Terms<'_>, style: Style, range: Range) -> bool {
    let on = |t: &mut Terms<'_>, n: NodeId| t.effective_value(n, style).is_some_and(|v| style.activated().contains(&v.as_str()));
    let nodes = stated_in(t, range);
    // ("…or if there is no such node, the effective command value of the active range's start node is one of the given
    // values": a selection outside every editing host holds no formattable node, so one in a `<b>` there is bold — the
    // draft's words; Chrome and Firefox answer false where nothing is editable)
    if nodes.is_empty() { on(t, range.0 .0) } else { nodes.iter().all(|&n| on(t, n)) }
}
// What a command's value is of what `range` takes: the effective one of the first node of it, "" for none.
pub(crate) fn style_value(t: &mut Terms<'_>, style: Style, range: Range) -> String {
    let node = t.formattable_in(range).first().copied().unwrap_or(range.0 .0);
    t.effective_value(node, style).unwrap_or_default()
}
// (…the legacy font size of a size in pixels, or of one of the keywords; "" for any other)
fn size_value(value: &str) -> String {
    if let Some(k) = crate::editing_terms::FONT_SIZES.iter().position(|&(keyword, _)| keyword == value) {
        return (k + 1).to_string();
    }
    value.trim_end_matches("px").parse::<f64>().map_or_else(|_| String::new(), |p| legacy_font_size(p.trunc()).to_string())
}

fn query(q: &mut Terms<'_>, reads: Reads, what: u32, range: Range) -> Answer {
    match reads {
        Reads::Style(style) if what == INDETERM => {
            let nodes = q.formattable_in(range);
            let values: Vec<Option<String>> = nodes.iter().map(|&n| q.effective_value(n, style)).collect();
            if style.activated().is_empty() {
                // ("If a command is a standard inline value command, it is indeterminate if among formattable nodes that
                // are effectively contained in the active range, there are two that have distinct effective command
                // values" — `backColor`'s, a node's own background or the nearest ancestor's that has one, among them;
                // Chrome and Firefox call no `backColor` indeterminate, Firefox a `fontSize`)
                return Answer::Flag(values.windows(2).any(|pair| pair[0] != pair[1]));
            }
            // (…a script's is indeterminate too where a node is under both a `sub` and a `sup`: "mixed")
            let on = |v: &Option<String>| v.as_deref().is_some_and(|v| style.activated().contains(&v));
            let mixed = values.iter().any(|v| v.as_deref() == Some("mixed"));
            Answer::Flag(mixed || (values.iter().any(on) && !values.iter().all(on)))
        }
        Reads::Style(style) if what == STATE => Answer::Flag(!style.activated().is_empty() && activated(q, style, range)),
        Reads::Style(style) if !style.activated().is_empty() => Answer::Text(String::new()),
        Reads::Style(Style::Size) => Answer::Text(size_value(&style_value(q, Style::Size, range))),
        Reads::Style(style) => Answer::Text(style_value(q, style, range)),
        Reads::Block if what == STATE => Answer::Flag(false),
        Reads::Block => {
            let nodes = q.aligned(range);
            let names = q.block_names(&nodes);
            if what == INDETERM {
                Answer::Flag(names.windows(2).any(|pair| pair[0] != pair[1]))
            } else {
                // (…of the lines it takes, none where they are in different ones, and not the first's: Chrome and the
                // draft's tests)
                let same = names.windows(2).all(|pair| pair[0] == pair[1]);
                Answer::Text(names.into_iter().next().filter(|_| same).unwrap_or_default())
            }
        }
        Reads::StyleWithCss | Reads::Separator => if what == VALUE { Answer::Text(String::new()) } else { Answer::Flag(false) },
        Reads::Align(alignment) => {
            let nodes = q.aligned(range);
            let values: Vec<&str> = nodes.iter().map(|&n| q.alignment(n)).collect();
            match what {
                INDETERM => Answer::Flag(values.contains(&alignment) && values.iter().any(|&v| v != alignment)),
                // ("Return true if there is at least one visible editable node that is contained in the result and has no
                // children, and all such nodes have alignment value "left"": false, then, where nothing is editable —
                // Chrome and Firefox answer `justifyLeft` true there)
                STATE => Answer::Flag(!values.is_empty() && values.iter().all(|&v| v == alignment)),
                _ => Answer::Text(values.first().copied().unwrap_or("left").to_owned()),
            }
        }
        Reads::List(list) => {
            let state = q.reported_list_state(range);
            match what {
                INDETERM => Answer::Flag(state == "mixed" || (state.starts_with("mixed ") && state.ends_with(list))),
                STATE => Answer::Flag(state == list),
                _ => Answer::Text(String::new()),
            }
        }
    }
}
// What the document's settings answer, whatever its tree says: a setting's own command, and the selection's overrides.
fn set_answer(settings: &mut Settings, reads: Reads, what: u32, range: Option<Range>) -> Option<Answer> {
    match (reads, what) {
        (Reads::StyleWithCss, STATE) => Some(Answer::Flag(settings.css)),
        (Reads::Separator, VALUE) => Some(Answer::Text(settings.separator().to_owned())),
        (Reads::Style(style), STATE) => settings.overrides.of(range?).state(style).map(Answer::Flag),
        (Reads::Style(Style::Size), VALUE) => settings.overrides.of(range?).value(Style::Size).map(|v| Answer::Text(size_value(v))),
        (Reads::Style(style), VALUE) => settings.overrides.of(range?).value(style).map(|v| Answer::Text(v.to_owned())),
        _ => None,
    }
}

// __dom.commandQuery(what, command, selection | null, focused | -1) -> `queryCommandIndeterm` (INDETERM), `queryCommandState` (STATE)
// or `queryCommandValue` (VALUE) of `command`, by the document's selection: a boolean, or the value — false and the empty
// string for a command with none, and with no active range.
fn command_query_op(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let what = args.get(0).uint32_value(scope).unwrap_or(STATE);
    let none = |scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>| {
        if what == VALUE {
            rv.set(v8::String::empty(scope).into());
        } else {
            rv.set_bool(false);
        }
    };
    let command = args.get(1).to_rust_string_lossy(scope);
    let cid = crate::dom::realm_id(scope);
    let range = crate::selection::caret_points(scope, cid, args.get(2)).1.map(|[start, end]| (start, end));
    // (…none while a text control is focused: the document's selection is not what a command there acts on — its own
    // is, which is no range of nodes; Firefox answers so, Chrome reads the control's own style)
    let in_control = crate::dom::nid_arg(scope, &args, 3).is_some_and(|focused| {
        let arena = crate::dom::realm(scope, cid);
        arena.get(focused).is_some_and(|n| n.is_html_named("textarea") || (n.is_html_named("input") && arena.selection_applies(n, false)))
    });
    let Some(reads) = reads(&command) else { return none(scope, &mut rv) };
    let doc = crate::selection::document_of(scope, args.get(2));
    let arena = crate::dom::realm(scope, cid);
    let set = doc.and_then(|doc| arena.document_states.editing_mut(doc)).and_then(|settings| set_answer(settings, reads, what, range.filter(|_| !in_control)));
    if let Some(answer) = set.or_else(|| set_answer(&mut Settings::default(), reads, what, None)) {
        return set_value(scope, &mut rv, answer);
    }
    let (Some(range), false) = (range, in_control) else { return none(scope, &mut rv) };
    let mut kept = Kept::take(arena, range);
    let answer = match kept.answers.get(&(reads, what)) {
        Some(answer) => Some(answer.clone()),
        None => crate::rendered::with_engine_in(scope, cid, |engine, arena, now| {
            let mut q = Terms { engine, arena, now, kept: std::mem::take(&mut kept) };
            let answer = query(&mut q, reads, what, range);
            kept = std::mem::take(&mut q.kept);
            kept.answers.insert((reads, what), answer.clone());
            answer
        }),
    };
    crate::dom::realm(scope, cid).command_reads = kept;
    match answer {
        Some(answer) => set_value(scope, &mut rv, answer),
        None => none(scope, &mut rv),
    }
}
fn set_value(scope: &mut v8::PinScope<'_, '_>, rv: &mut v8::ReturnValue<'_, v8::Value>, answer: Answer) {
    match answer {
        Answer::Flag(flag) => rv.set_bool(flag),
        Answer::Text(text) => rv.set(v8::String::new(scope, &text).map_or_else(|| v8::String::empty(scope).into(), Into::into)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_font_sizes_take_up_to_halfway_to_the_next() {
        assert_eq!([9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 20.0, 21.0, 27.0, 28.0, 39.0, 40.0, 48.0, 100.0].map(legacy_font_size), [
            1, 1, 1, 2, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 7
        ]);
    }

    #[test]
    fn commands_with_no_state_read_nothing() {
        assert!(reads("insertText").is_none() && reads("delete").is_none());
        assert!(reads("BOLD") == Some(Reads::Style(Style::Bold)) && reads("fontSize") == Some(Reads::Style(Style::Size)));
        assert!(reads("formatBlock") == Some(Reads::Block) && reads("styleWithCSS") == Some(Reads::StyleWithCss));
        assert!(reads("useCSS").is_none() && reads("bogus").is_none());
    }
}

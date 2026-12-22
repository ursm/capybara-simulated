// A `<frameset>`'s grid (HTML §15.6 "Frames and framesets"): its `cols` and `rows` as sizes of the surface it splits up,
// and the borders between them.
//
// The section is of an expected rendering, and Chrome and Firefox agree on two points where its algorithm has it
// otherwise — followed here: tracks with no relative one among them fill the surface, the space left shared out among the
// percentages, else among the absolute ones, in proportion (`cols="10%,30%"` is a quarter and three quarters); and the
// borders between the tracks, the `border` attribute's width (6px with none), are taken off the surface first.
use crate::dom::{NodeData, NodeId, RealmArena};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Percentage,
    Relative,
    Absolute,
}

// The rules for parsing a list of dimensions (HTML §2.3.4.7).
fn dimensions(input: &str) -> Vec<(f64, Unit)> {
    input.strip_suffix(',').unwrap_or(input).split(',').map(dimension).collect()
}
fn dimension(token: &str) -> (f64, Unit) {
    let token = token.trim_start_matches(|c: char| c.is_ascii_whitespace());
    if token.is_empty() {
        return (0.0, Unit::Relative);
    }
    let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (whole, rest) = token.split_at(digits(token));
    let mut value: f64 = whole.parse().unwrap_or(0.0);
    let rest = match rest.strip_prefix('.') {
        Some(rest) => {
            let end = rest.find(|c: char| !c.is_ascii_digit() && !c.is_ascii_whitespace()).unwrap_or(rest.len());
            let fraction: String = rest[..end].chars().filter(char::is_ascii_digit).collect();
            value += format!("0.{fraction}").parse().unwrap_or(0.0);
            &rest[end..]
        }
        None => rest,
    };
    // (…no number too large to be shared out)
    value = value.min(1e15);
    let unit = match rest.trim_start_matches(|c: char| c.is_ascii_whitespace()).chars().next() {
        Some('%') => Unit::Percentage,
        Some('*') => Unit::Relative,
        _ => Unit::Absolute,
    };
    (value, unit)
}

// …as sizes of a surface `room` px across: the absolute ones first, then the percentages, each scaled down to the room
// there is where they ask for more, then the relative ones.
fn sizes(list: Option<&str>, room: f64) -> Vec<f64> {
    let mut tracks = list.map(dimensions).unwrap_or_default();
    if tracks.is_empty() {
        tracks.push((1.0, Unit::Relative));
    }
    for (n, unit) in &mut tracks {
        if *n == 0.0 && *unit == Unit::Relative {
            *n = 1.0;
        }
    }
    let total = |of: Unit| tracks.iter().filter(|t| t.1 == of).map(|t| t.0).sum::<f64>();
    let (absolute, percentage, relative) = (total(Unit::Absolute), total(Unit::Percentage), total(Unit::Relative));
    // (…the unit that takes what the others leave)
    let fills = [(relative, Unit::Relative), (percentage, Unit::Percentage), (absolute, Unit::Absolute)].into_iter().find(|t| t.0 > 0.0).map(|t| t.1);
    let share = |of: Unit, asked: f64, left: f64| if fills == Some(of) { left } else { asked.min(left) };
    let absolutes = share(Unit::Absolute, absolute, room);
    let percentages = share(Unit::Percentage, percentage * room / 100.0, room - absolutes);
    let relatives = room - absolutes - percentages;
    let part = |n: f64, total: f64, share: f64| if total > 0.0 { share * n / total } else { 0.0 };
    tracks
        .iter()
        .map(|&(n, unit)| match unit {
            Unit::Absolute => part(n, absolute, absolutes),
            Unit::Percentage => part(n, percentage, percentages),
            Unit::Relative => part(n, relative, relatives),
        })
        .collect()
}

// Where each track of `list` starts in a surface `room` px across, `gap` px of border between one and the next, and how
// far it goes.
fn tracks(list: Option<&str>, room: f64, gap: f64) -> Vec<[f64; 2]> {
    let count = list.map_or(1, |list| dimensions(list).len());
    let mut at = 0.0;
    sizes(list, (room - gap * (count - 1) as f64).max(0.0))
        .into_iter()
        .map(|size| {
            let start = at;
            at += size + gap;
            [start, size]
        })
        .collect()
}

pub(crate) fn is_frameset(arena: &RealmArena, id: NodeId) -> bool {
    arena.get(id).is_some_and(|n| n.is_html_named("frameset"))
}

// A frameset's border, which one in it with no say of its own has too: whether it has one, and how wide it is between its
// tracks.
#[derive(Clone, Copy)]
pub(crate) struct Border {
    shown: bool,
    width: f64,
}
impl Border {
    const OUTERMOST: Border = Border { shown: true, width: 6.0 };
    // …of the frameset `node` in one of border `outer`: shown as its `frameborder` says, as wide as its `border` does.
    // (…an empty `frameborder` says nothing: Chrome and Firefox)
    fn of(node: &NodeData, outer: Border) -> Border {
        Border {
            shown: node.get_attr("frameborder").and_then(|v| v.chars().next()).map_or(outer.shown, |c| matches!(c, '1' | 'y' | 'Y')),
            width: node.get_attr("border").map_or(outer.used(), |width| crate::validity::parse_non_negative(width).unwrap_or(0) as f64),
        }
    }
    // …how far it takes up room.
    fn used(self) -> f64 {
        if self.shown { self.width } else { 0.0 }
    }
}

// The `<frame>`s and `<frameset>`s of the frameset `id`, each with the rectangle of the `[width, height]` surface that is
// its — none, `[0, 0, 0, 0]`, past the last — row by row; and its border, `outer` that of the frameset it is in. Its
// absolute lengths and its border are zoomed by `zoom`.
pub(crate) fn cells(arena: &RealmArena, id: NodeId, [width, height]: [f64; 2], outer: Option<Border>, zoom: f64) -> (Vec<(NodeId, [f64; 4])>, Border) {
    let outer = outer.unwrap_or(Border::OUTERMOST);
    let Some(node) = arena.get(id) else { return (Vec::new(), outer) };
    let border = Border::of(node, outer);
    let tracks = |list: &str, room: f64| tracks(node.get_attr(list), room / zoom, border.used()).into_iter().map(move |t| t.map(|v| v * zoom));
    let cols: Vec<[f64; 2]> = tracks("cols", width).collect();
    let grid = tracks("rows", height).flat_map(|[y, h]| cols.iter().map(move |&[x, w]| [x, y, w, h]));
    let children = node.children.iter().copied().filter(|&c| arena.get(c).is_some_and(|n| n.is_html_named("frame") || n.is_html_named("frameset")));
    (children.zip(grid.chain(std::iter::repeat([0.0; 4]))).collect(), border)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_list_of_dimensions() {
        use Unit::*;
        assert_eq!(dimensions(" 100 , 50 % ,2*,*,"), [(100.0, Absolute), (50.0, Percentage), (2.0, Relative), (0.0, Relative)]);
        assert_eq!(dimensions("1.5*,33.3%,x,,7px"), [(1.5, Relative), (33.3, Percentage), (0.0, Absolute), (0.0, Relative), (7.0, Absolute)]);
        assert_eq!(dimensions(""), [(0.0, Relative)]);
    }

    // Chrome's and Firefox's figures.
    #[test]
    fn sizes_the_tracks() {
        let of = |list: &str, room: f64| sizes(Some(list), room).iter().map(|v| v.round()).collect::<Vec<_>>();
        assert_eq!(of("100,*", 494.0), [100.0, 394.0]);
        assert_eq!(of("25%,*,2*", 488.0), [122.0, 122.0, 244.0]);
        assert_eq!(of("0*,*", 494.0), [247.0, 247.0]);
        assert_eq!(of("300,600", 500.0), [167.0, 333.0]);
        assert_eq!(of("400,50%,*", 500.0), [400.0, 100.0, 0.0]);
        assert_eq!(of("30%,90%,*", 500.0), [125.0, 375.0, 0.0]);
        assert_eq!(of("10%,30%", 500.0), [125.0, 375.0]);
        assert_eq!(of("100,200", 500.0), [167.0, 333.0]);
        assert_eq!(of("100,20%,20%", 488.0), [100.0, 194.0, 194.0]);
        assert_eq!(of("4294967227*,*", 500.0), [500.0, 0.0]);
        assert_eq!(of("0,0", 500.0), [0.0, 0.0]);
        assert_eq!(of(&format!("{0},*,{0}%", "9".repeat(400)), 500.0), [500.0, 0.0, 0.0]);
        assert_eq!(sizes(None, 500.0), [500.0]);
    }
}

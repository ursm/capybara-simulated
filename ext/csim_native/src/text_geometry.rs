// Where the text of the last layout is (walk_ops.rs `lay_out`): each piece a line placed (`layout::TextRow`), the run it draws from, and what each part of that run's text came from (`walk::Source`) —
// what a caret from a point is read off (CSSOM View's `caretPositionFromPoint`, where a press sets the caret, where
// ArrowUp / ArrowDown go) and a range's rects. The runs, their texts and their marks are the pass the walk keeps
// (`walk::Prior`), read through a `TextView`; the rows are the layout's, kept here.

use crate::caret::Step;
use crate::deep_stack::on_deep_stack;
use crate::dom::{NodeData, NodeId, NodeKind, RealmArena};
use crate::layout::{text_row_point, text_row_rect, Run, RunText, TextRow, BESIDE_AFTER, BESIDE_BEFORE, BESIDE_PLAIN, RUN_ATOMIC, RUN_BR, RUN_CLOSE, RUN_FLOAT, RUN_OOF, RUN_OPEN, RUN_TEXT, TEXT_ROW_ROOM, TEXT_ROW_SPACES, TEXT_ROW_SPREAD, TEXT_ROW_WM};
use crate::walk::{PaintMark, Prior, Source, CONTROL_VALUE, STRIPPED_CR_FF, STRIPPED_SHY};
use crate::writing_modes::{logical_rect, physical_vec, wm_of, WM_HORIZONTAL_TB};
use rustc_hash::{FxHashMap, FxHashSet};

pub(crate) struct TextGeometry {
    // The layout it was recorded in (`RealmArena::layout_pass`) and the walk's epoch (`Prior::walked`): another layout
    // has moved the text, another kept pass holds other runs.
    pass: u64,
    walked: u64,
    rows: Vec<TextRow>,
    // …and the white space with no text of its run beside it, by the pieces before it (`layout::Laid::whites`).
    spaces: Vec<(usize, TextRow)>,
    // …and what is asked of them, made the first time: the runs each node's text is in (what a range's rects of a node
    // ask for), the pieces of each run (a run's pieces are its block's, in line order: one range of `rows`), and the
    // lines no piece is on (`Blank`).
    index: std::cell::OnceCell<Index>,
}
// The runs a node's text is in: one, most often.
type NodeRuns = smallvec::SmallVec<[usize; 2]>;
struct Index {
    by_node: FxHashMap<NodeId, NodeRuns>,
    spaces_by_run: FxHashMap<usize, std::ops::Range<usize>>,
    by_run: Vec<std::ops::Range<usize>>,
    // (…these found when first asked for: a caret in a field's text needs none)
    blanks: std::cell::OnceCell<Vec<Blank>>,
    // (…and where the text of each node asked of is: `text_box`)
    boxes: std::cell::RefCell<FxHashMap<NodeId, Option<[f64; 4]>>>,
}
// The text geometry with the kept pass's runs — what the queries read.
#[derive(Clone, Copy)]
pub(crate) struct TextView<'a> {
    arena: &'a RealmArena,
    prior: &'a Prior,
    pub(crate) rows: &'a [TextRow],
    pub(crate) spaces: &'a [(usize, TextRow)],
    spaces_by_run: &'a FxHashMap<usize, std::ops::Range<usize>>,
    runs: &'a [Run],
    texts: &'a [RunText],
    pub(crate) marks: &'a [PaintMark],
    by_node: &'a FxHashMap<NodeId, NodeRuns>,
    by_run: &'a [std::ops::Range<usize>],
    blanks: &'a std::cell::OnceCell<Vec<Blank>>,
    boxes: &'a std::cell::RefCell<FxHashMap<NodeId, Option<[f64; 4]>>>,
}
// An EMPTY line — no piece on it — and the places a caret on it is at, each with its left edge, in the document as the
// line's top and its height `h` are, moving with `owner`'s box: one a `<br>` ends, the place before the `<br>` (its box an
// empty fragment there); one a preserved newline makes, the place after it in its text (Chrome), and those past each
// preserved space on it — two, where one text node ends and the next begins. `left` and `right` its line's
// edges (its caret's place and infinite where none is told of: a column's), `holder` what holds it — the `<br>`, the text.
struct Blank {
    // (…a piece of the lines beside it, whose frame its figures are in: a vertical writing mode's, `text_row_rect`)
    line: TextRow,
    top: f64,
    h: f64,
    // …and the line itself, its top and its height, which a point on it is on, from its `left` edge to its `right`.
    band: (f64, f64),
    left: f64,
    right: f64,
    places: Vec<((NodeId, u32), f64)>,
    holder: NodeId,
    owner: NodeId,
    // The text of other boxes its line is level with, which a point there is on in a box that holds both.
    beside: Vec<NodeId>,
    // The left and the right edge of each atom laid out as a block it is made of, where it is of those (`block_atom`).
    blocks: Vec<[f64; 2]>,
    // …and of each on a line (`atom_line`).
    atoms: Vec<LineAtom>,
}
// What a caret goes beside on a line, never in: its left and its right edge, the places before and past it, and whether it
// is in a non-editable island.
struct LineAtom {
    edges: [f64; 2],
    places: [(NodeId, u32); 2],
    island: bool,
}
// …of none: figures the page's.
const HORIZONTAL: TextRow = [0.0; crate::layout::TEXT_ROW_LEN];
// Below everything a page holds.
const PAST_ALL: f64 = 1e9;
// The line a caret in no text is on: the text's pieces on it, or the atoms laid out as blocks it is beside.
struct OwnLine<'a> {
    // The writing mode of its lines, by which the next is found (`lines_wm`).
    wm: u8,
    pieces: std::ops::Range<usize>,
    row: Option<&'a Blank>,
    top: f64,
    bottom: f64,
    // The flex and grid items it is in (`line_past_item`).
    nest: Option<Nest>,
}
// The flex and grid items and their containers around a caret, and the innermost of them each text asked of is in.
struct Nest {
    around: FxHashSet<NodeId>,
    innermost: std::cell::RefCell<FxHashMap<NodeId, Option<NodeId>>>,
}
impl Nest {
    // Whether the lines of `node` are those of `item` around the caret, and of none in it that is too.
    fn of(&self, arena: &RealmArena, item: NodeId, node: NodeId) -> bool {
        let innermost = || std::iter::successors(Some(node), |&n| crate::geometry::flat_parent(arena, n)).find(|n| self.around.contains(n));
        *self.innermost.borrow_mut().entry(node).or_insert_with(innermost) == Some(item)
    }
}

// Whether the text of `n` starts with white space (or a preserved newline).
fn starts_white(n: &NodeData) -> bool {
    n.data.first().is_some_and(|&u| crate::rendered::is_collapsible_ws(u))
}

// Where `RealmArena::past_atoms` comes to.
struct PastAtoms {
    place: (NodeId, u32),
    hung: bool,
    text: Option<(NodeId, u32)>,
}

impl Blank {
    // Its line.
    fn line_rect(&self) -> [f64; 4] {
        text_row_rect(&self.line, [self.x(), self.band.0, 0.0, self.band.1])
    }
    // The rectangle of a caret at `x` on it.
    fn rect(&self, x: f64) -> [f64; 4] {
        text_row_rect(&self.line, [x, self.top, 0.0, self.h])
    }
    fn x(&self) -> f64 {
        self.places[0].1
    }
    // The left edge of a caret at `place`, where that is on the line…
    fn caret(&self, place: (NodeId, u32)) -> Option<f64> {
        self.places.iter().find(|(p, _)| *p == place).map(|&(_, x)| x)
    }
    // …the place nearest `x` across, and the line's first place or (`end`) its last.
    fn place_at(&self, x: f64) -> (NodeId, u32) {
        self.places.iter().min_by(|(_, a), (_, b)| (a - x).abs().total_cmp(&(b - x).abs())).unwrap_or(&self.places[0]).0
    }
    fn edge(&self, end: bool) -> (NodeId, u32) {
        self.places[if end { self.places.len() - 1 } else { 0 }].0
    }
    // The line going on with the atom `next`, level with it: the place past that one more.
    fn go_on(&mut self, next: Blank) {
        let bottom = (self.top + self.h).max(next.top + next.h);
        self.top = self.top.min(next.top);
        self.h = bottom - self.top;
        self.band = (self.top, self.h);
        self.places.extend(next.places.last());
        self.blocks.extend(next.blocks);
    }
    // Whether it and `row` are rows of one container's items.
    fn beside_row(&self, row: &Blank) -> bool {
        !self.blocks.is_empty() && self.owner == row.owner && (self.blocks.len() > 1 || row.blocks.len() > 1)
    }
    // The place a caret comes to at `x` from below (`up`) or above: of the block atom nearest that the near side; before the
    // atom nearest on a line (Chrome; Firefox before its first), but at the preserved white space nearer.
    fn come_to(&self, arena: &RealmArena, x: f64, up: bool) -> Option<(NodeId, u32)> {
        if let Some(nearest) = (0..self.blocks.len()).min_by(|&a, &b| off_edges(x, self.blocks[a]).total_cmp(&off_edges(x, self.blocks[b]))) {
            return Some(self.places[nearest + usize::from(up)].0);
        }
        let place = before_atom(arena, &self.atoms, x, up)?;
        let spaces = self.places.iter().filter(|(place, _)| !self.atoms.iter().any(|a| a.places.contains(place)));
        let kept = spaces.min_by(|(_, a), (_, b)| (a - x).abs().total_cmp(&(b - x).abs()));
        Some(kept.filter(|(_, at)| (at - x).abs() < place.1).map_or(place.0, |&(space, _)| space))
    }
}

impl TextGeometry {
    pub(crate) fn new(pass: u64, walked: u64, rows: Vec<TextRow>, spaces: Vec<(usize, TextRow)>) -> TextGeometry {
        TextGeometry { pass, walked, rows, spaces, index: std::cell::OnceCell::new() }
    }
}

impl<'a> TextView<'a> {
    // The empty lines (`blanks`, which reads the view without any).
    fn blanks(&self) -> &'a [Blank] {
        self.blanks.get_or_init(|| blanks(self.arena, &TextView { blanks: &std::cell::OnceCell::from(Vec::new()), ..*self }, self.prior))
    }
    fn mark(&self, run: usize) -> Option<&PaintMark> {
        crate::walk::mark_of(self.marks, run)
    }
    // The run of the piece `r`, as its line has it.
    pub(crate) fn run_of(&self, r: &TextRow) -> Option<&Run> {
        crate::walk::run_of(self.marks, self.runs, r)
    }
    // …and that run's text.
    pub(crate) fn text_of(&self, r: &TextRow) -> &[u16] {
        crate::walk::text_of(self.marks, self.texts, r)
    }
    // Whether the white space of the run `run` is kept as it is.
    pub(crate) fn preserves(&self, run: usize) -> bool {
        self.runs.get(run).is_some_and(preserves)
    }
    // The pieces `node`'s text is on, in run and line order, as indices into `rows`.
    fn pieces_of(&self, node: NodeId) -> impl Iterator<Item = usize> + '_ {
        self.by_node.get(&node).into_iter().flatten().flat_map(|&run| self.by_run.get(run).cloned().unwrap_or(0..0))
    }
    // …and the white space of it with no text of its run beside it, as indices into `spaces`.
    fn spaces_of(&self, node: NodeId) -> impl Iterator<Item = usize> + '_ {
        self.by_node.get(&node).into_iter().flatten().flat_map(|run| self.spaces_by_run.get(run).cloned().unwrap_or(0..0))
    }
    // The pieces on the line the piece `i` is on: from the one no piece of the line comes before to the next such
    // (`TextRow`).
    fn line_of(&self, i: usize) -> std::ops::Range<usize> {
        let (mut lo, mut hi) = (i, i + 1);
        while lo > 0 && self.rows[lo][11] > 0.0 {
            lo -= 1;
        }
        while self.rows.get(hi).is_some_and(|r| r[11] > 0.0) {
            hi += 1;
        }
        lo..hi
    }
}

// How far `x` is off what is between a left and a right edge — whose right edge is what is after it's.
fn off_edges(x: f64, [left, right]: [f64; 2]) -> f64 {
    if x < left { left - x } else if x >= right { (x - right).max(f64::MIN_POSITIVE) } else { 0.0 }
}
// The place before the atom of a line nearest `x`, and how far off that is — in none of its islands, but where the line holds
// nothing else: before the first a caret comes to from below (`up`), past the last from above (Chrome; Firefox into them) or
// before the `<br>` that ends it (both).
fn before_atom(arena: &RealmArena, atoms: &[LineAtom], x: f64, up: bool) -> Option<((NodeId, u32), f64)> {
    let nearest = atoms.iter().filter(|a| !a.island).min_by(|a, b| off_edges(x, a.edges).total_cmp(&off_edges(x, b.edges)));
    let broken = |(node, at): (NodeId, u32)| arena.get(node).and_then(|n| arena.get(*n.children.get(at as usize)?)).is_some_and(|n| n.is_html_named("br"));
    let island = || {
        let last = atoms.last()?.places[1];
        Some(if up && !broken(last) { atoms.first()?.places[0] } else { last })
    };
    nearest.map(|a| (a.places[0], off_edges(x, a.edges))).or_else(|| Some((island()?, f64::INFINITY)))
}

// Whether a run is text whose newlines are preserved.
fn preserves(run: &Run) -> bool {
    run.kind == RUN_TEXT && (crate::walk::preserving(run.ws_mode) || run.ws_mode == crate::walk::WS_PRE_LINE)
}

// How far `y` is off the band of a line `h` tall at `top` — whose bottom edge is the next line's.
fn off_band(y: f64, top: f64, h: f64) -> f64 {
    if y < top {
        top - y
    } else if y >= top + h {
        (y - (top + h)).max(f64::MIN_POSITIVE)
    } else {
        0.0
    }
}

// How far from a piece's LEFT edge a place `x` from its start is: as far, or — a piece that reads right to left, its bidi
// level odd (`TextRow`) — that far back from its right edge, short of a ruby's room there.
fn across(r: &TextRow, x: f64) -> f64 {
    if r[13] % 2.0 == 1.0 { r[6] - r[TEXT_ROW_ROOM + 1] - x } else { x }
}

// What the line of the piece `r` added to each space in the stretch of its run's text from `from` on: in the piece, or in the
// white space either side.
fn justify_from(r: &TextRow, from: u32) -> f64 {
    let plain = from >= r[2] as u32 && r[10] as u8 & BESIDE_PLAIN != 0;
    if (r[1] as u32..r[2] as u32).contains(&from) {
        r[7]
    } else if plain {
        0.0
    } else {
        r[TEXT_ROW_SPREAD]
    }
}

// Whether the piece `r` reaches none of its run's places from `from` to `to` (`RealmArena::reach`), nor leaves one hanging: there
// is more than white space between them.
fn out_of_reach(g: &TextView, r: &TextRow, from: u32, to: u32) -> bool {
    let (start, end) = (r[1] as u32, r[2] as u32);
    let text = g.texts.get(r[0] as usize).and_then(|t| t.as_deref()).unwrap_or(&[]);
    let shown = |at: u32| text.get(at as usize).is_some_and(|&u| !crate::rendered::is_collapsible_ws(u));
    from > end && (shown(end) || shown(from - 1)) || to < start && (shown(start - 1) || shown(to))
}

// Where in the piece `r` the place `at` of its reach is, from its left edge (`RealmArena::place_x`), `moved` how far the pen
// moves over the run's text between two places.
fn place_in_piece(r: &TextRow, reach: &Reach, at: u32, moved: impl Fn(u32, u32) -> f64) -> f64 {
    let (start, end) = (r[1] as u32, r[2] as u32);
    let from_start = if at < start {
        if reach.preserve { moved(reach.from, at) - reach.before } else if at == reach.from { -reach.before } else { 0.0 }
    } else if at > end {
        moved(start, end) + if reach.preserve { moved(end, at) } else { reach.after }
    } else {
        moved(start, at)
    };
    across(r, from_start)
}

// Where, across, text of a deeper bidi level than what follows it goes on from past the end of the piece `i` — its line's
// end, or the text beside it: the left edge of all of that text up to there where what follows reads right to left, else
// the right one — which is not where its last character ends (Chrome and Firefox, 2026-12-25: the end of `abc` alone on a
// right-to-left line is at its left). None where what follows is of its level, or deeper.
fn turned_edge(g: &TextView, i: usize) -> Option<f64> {
    let after = g.rows[i][15];
    if after >= g.rows[i][13] {
        return None;
    }
    let mut from = i;
    while from > 0 && g.rows[from][11] > 0.0 && g.rows[from][14] > after && g.rows[from - 1][15] > after {
        from -= 1;
    }
    let turned = g.rows[from..=i].iter();
    Some(if after % 2.0 == 1.0 {
        turned.map(|r| r[3]).fold(f64::INFINITY, f64::min)
    } else {
        turned.map(|r| r[3] + r[6]).fold(f64::NEG_INFINITY, f64::max)
    })
}

// How wide `text`, of the run `ri`, is from the pen at `from`, which a tab's stop is counted from.
fn width_from(ri: &crate::layout::Run, from: f64, text: &[u16]) -> f64 {
    crate::font::with_font(ri.font, |fm| fm.measure_run(text, ri.size, ri.ls, ri.ws, from, ri.tab_px, ri.tab_min)).unwrap_or(0.0)
}

// The left and the right edge of the text of the pieces `line`.
fn line_ends(g: &TextView, line: &std::ops::Range<usize>) -> [f64; 2] {
    let ends = g.rows[line.clone()].iter().map(|r| [r[3], r[3] + r[6]]);
    ends.fold([f64::INFINITY, f64::NEG_INFINITY], |[left, right], [from, to]| [left.min(from), right.max(to)])
}

// The runs each node's text is in, by its marks' sources…
fn by_node(marks: &[PaintMark]) -> FxHashMap<NodeId, NodeRuns> {
    let mut out: FxHashMap<NodeId, NodeRuns> = FxHashMap::with_capacity_and_hasher(marks.len(), Default::default());
    for m in marks {
        for s in m.sources.iter() {
            let list = out.entry(s.node).or_default();
            if list.last() != Some(&m.run) {
                list.push(m.run);
            }
        }
    }
    out
}
// …and each run's pieces, a range of `rows`.
fn by_run(rows: &[TextRow], runs: usize) -> Vec<std::ops::Range<usize>> {
    let mut out = vec![0..0; runs];
    for (i, r) in rows.iter().enumerate() {
        let Some(range) = out.get_mut(r[0] as usize) else { continue };
        if std::ops::Range::is_empty(range) {
            *range = i..i + 1;
        } else {
            range.end = i + 1;
        }
    }
    out
}

// The empty lines (`Blank`): each line atoms are alone on (`atom_lines`), each `<br>` on a line no piece and no such atom is
// on, and each line preserved newlines leave with nothing on it (`block_blanks`). A `<br>`'s box is its font's content box hung
// from the line's baseline, not the line's box, so "on a line" is its middle inside a piece's line in its own box, not the same
// top — nor in another column's, level with it.
fn blanks(arena: &RealmArena, g: &TextView, prior: &Prior) -> Vec<Blank> {
    let mut lines = Lines { arena, g, prior, texts: None, blocks: FxHashMap::default() };
    let mut out = Vec::new();
    for (i, block) in prior.inputs.iter().enumerate() {
        if block.run_count > 0 {
            atom_lines(&mut lines, block, &mut out);
        }
        if let Some(atom) = Some(i + 1).filter(|end| prior.ends.get(i) == Some(end)).and_then(|_| block_atom(&mut lines, block)) {
            match out.last_mut().filter(|row| level_items(arena, row, &atom)) {
                Some(row) => row.go_on(atom),
                None => out.push(atom),
            }
        }
    }
    let mut atoms: FxHashMap<Option<NodeId>, Vec<(f64, f64, f64)>> = FxHashMap::default();
    for b in out.iter().filter(|b| b.blocks.is_empty()) {
        atoms.entry(arena.box_owner(b.owner)).or_default().push((b.band.0, b.band.0 + b.band.1, b.x()));
    }
    let atoms: FxHashMap<_, _> = atoms.into_iter().map(|(owner, lines)| (owner, Levels::new(lines))).collect();
    let mut entries: Option<FxHashMap<NodeId, &crate::layout::InlineBox>> = None;
    for (br, entry) in inline_boxes(prior) {
        let Some(n) = arena.get(br).filter(|n| n.is_html_named("br")) else { continue };
        let (Some(parent), Some(&[x, y, _, h])) = (n.parent, crate::geometry::laid_frags(arena, n).and_then(|f| f.first())) else { continue };
        let (middle, owner) = (y + h / 2.0, arena.box_owner(br));
        if atoms.get(&owner).is_some_and(|lines| lines.at(middle).any(|&left| !parted(arena, br, [left, x], middle))) {
            continue;
        }
        let Some(beside) = lines.beside(br, x, middle) else { continue };
        let entries = entries.get_or_insert_with(|| inline_boxes(prior).collect());
        let around = std::iter::successors(Some(parent), |&p| arena.parent_of(p)).map_while(|p| entries.get(&p).copied());
        let block = lines.block(owner);
        let (band, [left, right]) = br_line(block, entry, around, [x, y, h]);
        let [left, right] = column_at(arena, br, x, middle, [left, right]);
        out.push(Blank { line: HORIZONTAL, top: y, h, band, left, right, places: vec![((parent, arena.child_index(br) as u32), x)], holder: br, owner: br, beside, blocks: Vec::new(), atoms: Vec::new() });
    }
    for block in prior.inputs.iter().filter(|block| block.run_count > 0) {
        block_blanks(arena, g, block, &mut out);
    }
    out
}
// What there is between a top and a bottom, by the tops, each with the lowest bottom of those up to it.
struct Levels<T>(Vec<(f64, f64, f64, T)>);
impl<T> Levels<T> {
    fn new(extents: impl IntoIterator<Item = (f64, f64, T)>) -> Levels<T> {
        let mut by_top: Vec<_> = extents.into_iter().map(|(top, bottom, what)| (top, bottom, bottom, what)).collect();
        by_top.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut lowest = f64::NEG_INFINITY;
        for (.., reached, _) in &mut by_top {
            lowest = lowest.max(*reached);
            *reached = lowest;
        }
        Levels(by_top)
    }
    // What is at the height `y`.
    fn at(&self, y: f64) -> impl Iterator<Item = &T> {
        let above = &self.0[..self.0.partition_point(|&(top, ..)| top <= y)];
        above.iter().rev().take_while(move |&&(_, _, lowest, _)| y < lowest).filter(move |&&(_, bottom, ..)| y < bottom).map(|(.., what)| what)
    }
}
// The lines there are, as an empty one asks of them: a piece's source, the box it is in and its left edge; and each box's
// own (`line_block`).
struct Lines<'a> {
    arena: &'a RealmArena,
    g: &'a TextView<'a>,
    prior: &'a Prior,
    texts: Option<Levels<(NodeId, Option<NodeId>, f64)>>,
    blocks: FxHashMap<NodeId, Option<LineBlock>>,
}
impl Lines<'_> {
    // The text of other boxes that is level with the place at `x`, `middle` of the box `node` is in, in its column: none
    // where text of its own is. (…a marker's no place of a caret)
    fn beside(&mut self, node: NodeId, x: f64, middle: f64) -> Option<Vec<NodeId>> {
        let Lines { arena, g, .. } = *self;
        let texts = self.texts.get_or_insert_with(|| {
            // (…none in an `<input>` or a `<textarea>`: an atom, whose value is its own)
            let source = |r: &TextRow| Some(source_at(&g.mark(r[0] as usize)?.sources, r[1] as u32)?.node).filter(|&n| !arena.get(n).is_some_and(crate::caret::holds_value));
            Levels::new(g.rows.iter().filter(|r| r[1] != r[2]).filter_map(|r| source(r).map(|node| (r[4], r[4] + r[9], (node, arena.box_owner(node), r[3])))))
        });
        let owner = arena.box_owner(node);
        let level = || texts.at(middle).filter(|&&(.., left)| !parted(arena, node, [left, x], middle));
        if level().any(|&(_, of, _)| of == owner) {
            return None;
        }
        Some(level().map(|&(node, ..)| node).filter(|&node| arena.get(node).is_some_and(|n| n.generated_of.is_none())).collect())
    }
    fn block(&mut self, owner: Option<NodeId>) -> Option<&LineBlock> {
        let (arena, prior) = (self.arena, self.prior);
        self.blocks.entry(owner?).or_insert_with_key(|&id| line_block(arena, prior, id)).as_ref()
    }
}
// The gaps between columns `node` is in, at the height `y`: the left and the right edge of each.
fn gaps_at(arena: &RealmArena, node: NodeId, y: f64) -> impl Iterator<Item = [f64; 2]> + '_ {
    let around = Some(node).filter(|_| !arena.column_gaps.is_empty());
    std::iter::successors(around, |&n| crate::geometry::flat_parent(arena, n))
        .filter_map(|n| arena.column_gaps.get(&n))
        .flatten()
        .filter(move |[_, top, _, h]| off_band(y, *top, *h) == 0.0)
        .map(|&[x, _, w, _]| [x, x + w])
}
// Whether one of them is between two places across…
fn parted(arena: &RealmArena, node: NodeId, [a, b]: [f64; 2], y: f64) -> bool {
    let (from, to) = (a.min(b) - 0.5, a.max(b) + 0.5);
    gaps_at(arena, node, y).any(|[left, right]| from <= left && right <= to)
}
// …and the edges of the column the place `x` is in, of a line from `left` to `right`.
fn column_at(arena: &RealmArena, node: NodeId, x: f64, y: f64, line: [f64; 2]) -> [f64; 2] {
    gaps_at(arena, node, y).fold(line, |[from, to], [left, right]| if right <= x + 0.5 { [from.max(right), to] } else if left >= x - 0.5 { [from, to.min(left)] } else { [from, to] })
}
// The lines of the block of lines `block` on which there are atoms a caret goes beside, never in (`CARET_VOID_TAGS`), and no
// text: the places before the first and past each. (Chrome, Firefox: a caret moving a line stops there, a click beside an
// image is at the side it is on.)
fn atom_lines(lines: &mut Lines, block: &crate::layout::Input, out: &mut Vec<Blank>) {
    let Lines { arena, g, prior, .. } = *lines;
    let runs = block.run_start.max(0) as usize..(block.run_start + block.run_count).max(0) as usize;
    let Some(stream) = g.runs.get(runs.clone()).filter(|runs| runs.iter().any(|r| r.kind == RUN_ATOMIC)) else { return };
    let boxed = |run: &Run| {
        let id = NodeId::from_i64(prior.inputs.get(usize::try_from(run.font).ok()?)?.nid as i64)?;
        let node = arena.get(id)?;
        crate::geometry::laid(arena, node).map(|b| (b.line, (id, [b.x, b.y, b.w, b.h])))
    };
    let atoms: Vec<_> = runs.clone().zip(stream).filter(|(_, run)| run.kind == RUN_ATOMIC).filter_map(|(at, run)| Some((at, boxed(run)?))).collect();
    let spaces: Vec<&TextRow> = g.spaces.iter().map(|(_, r)| r).filter(|r| runs.contains(&(r[0] as usize))).collect();
    for line in atoms.chunk_by(|(_, (a, _)), (_, (b, _))| a == b) {
        atom_line(lines, block, line.iter().map(|&(at, (_, atom))| (at, atom)).collect(), &spaces, out);
    }
}
// …one of them, of `atoms`, each by its run — and the places in the preserved white space `spaces` has there (Chrome,
// Firefox).
fn atom_line(lines: &mut Lines, block: &crate::layout::Input, atoms: Vec<(usize, (NodeId, [f64; 4]))>, spaces: &[&TextRow], out: &mut Vec<Blank>) {
    let Lines { arena, g, .. } = *lines;
    let Some(&(_, (first, [x, y, _, h]))) = atoms.first() else { return };
    let alone = |&(_, (n, _)): &(usize, (NodeId, [f64; 4]))| arena.get(n).is_some_and(|d| crate::caret::caret_atom(arena, d));
    if !atoms.iter().all(alone) || crate::geometry::box_style(arena, first).is_none_or(|s| s.writing_mode.is_vertical()) {
        return;
    }
    let middle = y + h / 2.0;
    let Some(owner) = arena.parent_of(first) else { return };
    let Some(beside) = lines.beside(owner, x, middle) else { return };
    let place = |id: NodeId, past: bool| place_beside(arena, id, past);
    let rtl = block.from_right();
    let side = |[x, _, w, _]: [f64; 4], past: bool| if past == rtl { x } else { x + w };
    let top = atoms.iter().map(|(_, (_, b))| b[1]).fold(f64::INFINITY, f64::min);
    let bottom = atoms.iter().map(|(_, (_, b))| b[1] + b[3]).fold(f64::NEG_INFINITY, f64::max);
    let on_line: Vec<&TextRow> = spaces.iter().copied().filter(|r| r[4] < bottom && r[4] + r[9] > top).collect();
    // (…in the order of the line's runs)
    let between = |from: usize, to: usize| on_line.iter().filter(move |r| (from..to).contains(&(r[0] as usize))).flat_map(|r| arena.places_kept(g, r));
    let mut places: Vec<((NodeId, u32), f64)> = between(0, atoms[0].0).collect();
    let mut line = Vec::new();
    let Some(before) = place(first, false) else { return };
    places.push((before, side(atoms[0].1 .1, false)));
    for (k, &(at, (id, b))) in atoms.iter().enumerate() {
        let (Some(before), Some(past)) = (place(id, false), place(id, true)) else { return };
        line.push(LineAtom { edges: [b[0], b[0] + b[2]], places: [before, past], island: past.0 != arena.parent_of(id).unwrap_or(id) });
        places.push((past, side(b, true)));
        places.extend(between(at, atoms.get(k + 1).map_or(usize::MAX, |next| next.0)));
    }
    let [left, right] = lines.block(arena.box_owner(owner)).map_or([f64::NEG_INFINITY, f64::INFINITY], |b| b.edges);
    let [left, right] = column_at(arena, owner, x, middle, [left, right]);
    // (…down to where the strut of their block ends, below the baseline they are on)
    let below = block.strut_lh - block.strut_asc;
    out.push(Blank { line: HORIZONTAL, top, h: bottom - top, band: (top, bottom + below - top), left, right, places, holder: owner, owner, beside, blocks: Vec::new(), atoms: line });
}
// The place before (`past` it) the atom `id` — beside a non-editable island it is in, none in one laid out as a block.
fn place_beside(arena: &RealmArena, id: NodeId, past: bool) -> Option<(NodeId, u32)> {
    let at = |n: NodeId| arena.parent_of(n).map(|p| (p, (arena.child_index(n) + usize::from(past)) as u32));
    let islands = std::iter::successors(Some(id), |&n| arena.parent_of(n)).take_while(|&n| arena.is_element(n) && arena.editing_host(n).is_none());
    match islands.last().filter(|&n| arena.parent_of(n).is_some_and(|p| arena.editing_host(p).is_some())) {
        Some(island) => at(island).filter(|_| island == id || crate::rendered::is_inline_level(arena, island) == Some(true)),
        None => at(id),
    }
}
// …and such an atom laid out as a block, a line of its own: the places before and past it. (Chrome,
// Firefox: a caret moving down stops before it and one moving up past it, wherever across they come from, and a click
// beside it is at the side it is on.)
fn block_atom(lines: &mut Lines, record: &crate::layout::Input) -> Option<Blank> {
    let Lines { arena, prior, .. } = *lines;
    let id = NodeId::from_i64(record.nid as i64)?;
    let node = arena.get(id).filter(|n| crate::caret::caret_atom(arena, n))?;
    let holder = prior.inputs.get(usize::try_from(record.parent).ok()?)?;
    if crate::rendered::is_inline_level(arena, id) != Some(false) || crate::rendered::leaves_flow(arena, id) || crate::geometry::box_style(arena, id)?.writing_mode.is_vertical() {
        return None;
    }
    let &crate::layout::Box { x, y, w, h, .. } = crate::geometry::laid(arena, node)?;
    let owner = arena.parent_of(id)?;
    let beside = lines.beside(owner, x, y + h / 2.0)?;
    let [start, end] = if holder.from_right() { [x + w, x] } else { [x, x + w] };
    let places = vec![(place_beside(arena, id, false)?, start), (place_beside(arena, id, true)?, end)];
    let edges = NodeId::from_i64(holder.nid as i64).and_then(|n| crate::geometry::laid(arena, arena.get(n)?)).map(crate::geometry::content_box);
    let [left, right] = edges.map_or([f64::NEG_INFINITY, f64::INFINITY], |[x, _, w, _]| [x, x + w]);
    let [left, right] = column_at(arena, owner, x, y, [left, right]);
    Some(Blank { line: HORIZONTAL, top: y, h, band: (y, h), left, right, places, holder: owner, owner, beside, blocks: vec![[x, x + w]], atoms: Vec::new() })
}
// Whether `atom` is on the line `row` ends: the next flex or grid item of the box that one is in, level with it.
fn level_items(arena: &RealmArena, row: &Blank, atom: &Blank) -> bool {
    let (top, bottom) = (atom.band.0, atom.band.0 + atom.band.1);
    row.owner == atom.owner && crate::rendered::holds_items(arena, atom.owner) && row.band.0 < bottom && top < row.band.0 + row.band.1
}
fn inline_boxes(prior: &Prior) -> impl Iterator<Item = (NodeId, &crate::layout::InlineBox)> {
    prior.inline_nids.iter().zip(&prior.inlines).filter_map(|(&n, entry)| Some((NodeId::from_i64(n as i64)?, entry)))
}
// What an empty line of a box takes from it: its strut's ascent and height, and the edges of its content box.
struct LineBlock {
    strut: (f64, f64),
    edges: [f64; 2],
}
// …of the box of `id`: none where its lines are vertical. Its lines beside blocks are in anonymous ones, of its strut.
fn line_block(arena: &RealmArena, prior: &Prior, id: NodeId) -> Option<LineBlock> {
    let at = *prior.by_nid.get(&id.to_f64().to_bits())?;
    let children = std::iter::successors(Some(at + 1), |&i| prior.ends.get(i).copied()).take_while(|&i| i < prior.ends[at]);
    let lined = std::iter::once(at).chain(children.filter(|&i| prior.inputs[i].nid < 0.0)).map(|i| &prior.inputs[i]).find(|r| r.strut_lh > 0.0)?;
    if crate::geometry::box_style(arena, id)?.writing_mode.is_vertical() {
        return None;
    }
    let [x, _, w, _] = crate::geometry::content_box(crate::geometry::laid(arena, arena.get(id)?)?);
    Some(LineBlock { strut: (lined.strut_asc, lined.strut_lh), edges: [x, x + w] })
}
// The line the `<br>` of the box `entry` ends, alone on it, its own box at `x`, `y` and `h` tall, `around` the inline boxes it is
// in, the innermost first: the line's top and its height, and its left and right edges. As tall as the strut of `block` and
// theirs, with the relative offset that moves the box alone taken back; the box itself where nothing is told of its block's
// lines.
fn br_line<'a>(block: Option<&LineBlock>, entry: &crate::layout::InlineBox, around: impl Iterator<Item = &'a crate::layout::InlineBox>, [x, y, h]: [f64; 3]) -> ((f64, f64), [f64; 2]) {
    let Some(&LineBlock { strut, edges }) = block else { return ((y, h), [x, f64::INFINITY]) };
    let baseline = y - entry.rel_y + entry.own_asc;
    // (…but for what the quirks-mode line height calculation quirk leaves out: one the `<br>` is not right in)
    let inline = around.enumerate().filter(|(k, b)| b.strut_lh > 0.0 && (*k == 0 || !b.quirky)).map(|(_, b)| (b.strut_asc, b.strut_lh));
    let (above, below) = inline.fold((strut.0, strut.1 - strut.0), |(above, below), (asc, tall)| (above.max(asc), below.max(tall - asc)));
    ((baseline - above, above + below), Some(edges).filter(|[from, to]| (*from..=*to).contains(&x)).unwrap_or([x, f64::INFINITY]))
}
// An empty line of a block of lines: the text on it — what each run holds there, `(run, from, to)`, white space or nothing —
// and which of the block's lines it is.
struct EmptyLine {
    text: Vec<(usize, u32, u32)>,
    line: usize,
}
// …those of the block of lines `block`, whose text its newlines divide through every run of it: a line with no piece and no
// atom on it (one a `<br>` ends is the `<br>`'s, above) — the one after the last newline only where preserved white space is
// on it, but in a form control's value, whose last line is its own (Chrome, Firefox: `abc\n` is one line of a `<pre>` and two
// of a `<textarea>`). Each is as many lines from the piece nearest before it — or after it, or from the top of what the block
// holds — as newlines are between.
fn block_blanks(arena: &RealmArena, g: &TextView, block: &crate::layout::Input, out: &mut Vec<Blank>) {
    let runs = block.run_start.max(0) as usize..(block.run_start + block.run_count).max(0) as usize;
    if !g.runs.get(runs.clone()).is_some_and(|runs| runs.iter().any(preserves)) {
        return;
    }
    let value = runs.clone().filter_map(|run| g.mark(run)).any(|m| m.sources.iter().any(|s| s.flags & CONTROL_VALUE != 0));
    let mut empty: Vec<EmptyLine> = Vec::new();
    // (…the pieces, each with the line it is on: a wrapped line's own no line of these; and the lines an atom alone is on,
    // as tall as it is, which no line is counted across)
    let mut pieces: Vec<(usize, usize)> = Vec::new();
    let mut atoms: Vec<usize> = Vec::new();
    let mut line = 0;
    let (mut held, mut atom, mut open) = (false, false, Vec::new());
    let mut end_line = |line: usize, held: bool, atom: bool, text: Vec<(usize, u32, u32)>, atoms: &mut Vec<usize>| {
        if atom && !held {
            atoms.push(line);
        } else if !held && !text.is_empty() {
            empty.push(EmptyLine { text, line });
        }
    };
    for run in runs {
        match g.runs[run].kind {
            RUN_ATOMIC => atom = true,
            RUN_BR => {
                end_line(line, held, atom, Vec::new(), &mut atoms);
                line += 1;
                (held, atom, open) = (false, false, Vec::new());
            }
            RUN_TEXT => {
                let text = g.texts.get(run).and_then(|t| t.as_deref()).unwrap_or(&[]);
                let mut rows = g.by_run.get(run).cloned().unwrap_or(0..0).filter(|&i| g.rows[i][1] != g.rows[i][2]).peekable();
                // (…a placeholder's text holds no place of the value)
                let placed = preserves(&g.runs[run]) && g.mark(run).is_some_and(|m| !m.placeholder);
                let mut at = 0;
                let newlines = text.iter().enumerate().filter(|&(_, &u)| u == 0x0A && preserves(&g.runs[run])).map(|(i, _)| i as u32);
                for (end, breaks) in newlines.map(|nl| (nl, true)).chain([(text.len() as u32, false)]) {
                    while let Some(i) = rows.next_if(|&i| (g.rows[i][1] as u32) < end) {
                        pieces.push((i, line));
                        held = true;
                    }
                    if placed && (open.is_empty() || at < end) {
                        open.push((run, at, end));
                    }
                    if breaks {
                        end_line(line, held, atom, std::mem::take(&mut open), &mut atoms);
                        line += 1;
                        (held, atom) = (false, false);
                        at = end + 1;
                    }
                }
            }
            _ => {}
        }
    }
    if value || open.iter().any(|&(run, at, end)| at < end && crate::walk::preserving(g.runs[run].ws_mode)) {
        end_line(line, held, atom, open, &mut atoms);
    }
    if empty.is_empty() {
        return;
    }
    let Some(style) = empty[0].text.first().and_then(|&(run, at, _)| owner_at(g.mark(run)?, at)).and_then(|owner| crate::geometry::box_style(arena, owner)) else { return };
    let rtl = !style.writing_mode.is_bidi_ltr();
    let align = crate::walk::line_align(&style).last;
    // (…its block's content box, but where its lines go on in another column: that is no line's width)
    let columns = pieces.windows(2).any(|p| g.rows[p[1].0][4] < g.rows[p[0].0][4]);
    let content = NodeId::from_i64(block.nid as i64)
        .filter(|_| !style.writing_mode.is_vertical())
        .and_then(|el| crate::geometry::laid(arena, arena.get(el)?))
        .map(crate::geometry::content_box);
    let (first, content) = (content.map(|[_, top, ..]| top), content.filter(|_| !columns));
    let right = content.map_or(f64::INFINITY, |[x, _, w, _]| x + w);
    let apart = |a: usize, b: usize| atoms.iter().any(|l| (a.min(b)..a.max(b)).contains(l));
    for EmptyLine { text, line } in empty {
        // (…as wide as its block, or as the line of the piece it is counted from, whose alignment moved that as far as it
        // would one of its width — `[left, width, top]`, in that piece's frame; and as tall as its text's own line)
        let h = text.iter().map(|&(run, ..)| g.runs[run].line_height).fold(block.strut_lh, f64::max);
        let k = pieces.partition_point(|&(_, l)| l < line);
        let before = k.checked_sub(1).map(|k| pieces[k]);
        let after = pieces.get(k).copied();
        // (…from the one after it where that is in a column after the other's, with room above it there)
        let turned = before.zip(after).is_some_and(|((a, _), (b, l))| {
            let top = g.rows[b][4];
            top < g.rows[a][4] && first.is_none_or(|first| top - h * (l - line) as f64 > first - 0.5)
        });
        let near = if turned { [after, before] } else { [before, after] }.into_iter().flatten().find(|&(_, l)| !apart(l, line));
        let (frame, [left, width, top]) = match (near, content) {
            (Some((i, l)), _) => {
                let r = &g.rows[i];
                let on_line = || g.rows[g.line_of(i)].iter();
                let left = on_line().map(|q| if rtl { q[3] } else { q[3] - q[8] }).fold(f64::INFINITY, f64::min);
                let right = on_line().map(|q| q[3] + q[6] + if rtl { q[8] } else { 0.0 }).fold(f64::NEG_INFINITY, f64::max);
                let [left, width] = content.map_or([left, right - left], |[x, _, w, _]| [x, w]);
                let top = if l < line { r[4] + r[9] + h * (line - l - 1) as f64 } else { r[4] - h * (l - line) as f64 };
                (r, [left, width, top])
            }
            (None, Some([left, top, width, _])) if pieces.is_empty() && atoms.is_empty() => (&HORIZONTAL, [left, width, top + h * line as f64]),
            _ => continue
        };
        // (…each run's places: where its text on the line begins and past each of its spaces — a `pre-line`'s collapse, its
        // one place past them)
        let spans: Vec<(&PaintMark, u32, Vec<f64>)> = text
            .iter()
            .filter_map(|&(run, at, end)| {
                let info = &g.runs[run];
                let at = if crate::walk::preserving(info.ws_mode) { at } else { end };
                let spaces = g.texts.get(run).and_then(|t| t.as_deref()).and_then(|text| text.get(at as usize..end as usize)).filter(|spaces| !spaces.is_empty());
                let steps = spaces.and_then(|spaces| crate::font::with_font(info.font, |fm| fm.pen_steps(spaces, info.size, info.ls, info.ws, 0.0, 0.0, info.tab_px, info.tab_min)));
                Some((g.mark(run)?, at, steps.as_deref().unwrap_or(&[]).chunks(3).map(|step| step[1]).collect()))
            })
            .collect();
        let first = spans.first().and_then(|(mark, at, _)| Some((source_at(&mark.sources, *at)?.node, owner_at(mark, *at)?)));
        let Some((holder, owner)) = first else { continue };
        // (…its spaces aligned as the lines beside it are)
        let own: f64 = spans.iter().flat_map(|(.., steps)| steps).sum();
        let mut x = left + crate::layout::align_shift(align, rtl, width - own) + if rtl { own } else { 0.0 };
        let mut places = Vec::new();
        for (mark, at, steps) in spans {
            let place = |s: &Source, to: u32| (s.node, arena.source_offset(s, to - s.offset));
            places.extend(source_at(&mark.sources, at).map(|s| (place(s, at), x)));
            for (to, step) in (at + 1..).zip(steps) {
                x += if rtl { -step } else { step };
                let k = mark.sources.iter().rposition(|s| s.offset <= to);
                let ended = k.filter(|&k| mark.sources[k].offset == to).and_then(|k| k.checked_sub(1));
                places.extend([ended, k].into_iter().flatten().map(|k| (place(&mark.sources[k], to), x)));
            }
        }
        out.push(Blank { line: *frame, top, h, band: (top, h), left: if right.is_finite() { left } else { places[0].1 }, right, places, holder, owner, beside: Vec::new(), blocks: Vec::new(), atoms: Vec::new() });
    }
}

impl RealmArena {
    // The text geometry of the current layout, with the runs of the pass the walk kept for it (`prior`), for `ask` — none
    // where either is another layout's: one the walk declined.
    pub(crate) fn with_text<R>(&self, prior: Option<&Prior>, ask: impl FnOnce(&TextView) -> R) -> Option<R> {
        let geometry = self.text_geometry.borrow();
        let g = geometry.as_ref().filter(|g| g.pass == self.layout_pass)?;
        let prior = prior.filter(|p| p.walked == g.walked)?;
        let index = g.index.get_or_init(|| {
            let (by_node, by_run) = (by_node(&prior.paint), by_run(&g.rows, prior.runs.len()));
            let mut spaces_by_run: FxHashMap<usize, std::ops::Range<usize>> = FxHashMap::default();
            for (k, (_, r)) in g.spaces.iter().enumerate() {
                spaces_by_run.entry(r[0] as usize).or_insert(k..k).end = k + 1;
            }
            Index { by_node, spaces_by_run, by_run, blanks: Default::default(), boxes: Default::default() }
        });
        Some(ask(&TextView {
            arena: self,
            prior,
            rows: &g.rows,
            spaces: &g.spaces,
            spaces_by_run: &index.spaces_by_run,
            runs: &prior.runs,
            texts: &prior.run_texts,
            marks: &prior.paint,
            by_node: &index.by_node,
            by_run: &index.by_run,
            blanks: &index.blanks,
            boxes: &index.boxes
        }))
    }

    // The caret position at the viewport point (`x`, `y`) in `hit`, the element a hit there lands on: of the text pieces
    // in it, the one on the line the point is on — the nearest line, past its lines — and nearest it across, the place
    // between two of its characters nearest the point; `hit` itself at 0 where it holds no text (an image, an `<svg>`
    // shape). As the text node and offset it is in, or the form control and the offset in its value. `pressed`: the point
    // is the pointer's, on what is drawn there, not on a line a caret moves to.
    pub(crate) fn caret_from_point(&self, g: &TextView, x: f64, y: f64, hit: NodeId, pressed: bool) -> (NodeId, u32) {
        // (…an atom that shows no text — an image, a video, a checkbox — the place before it in its parent, wherever over
        // it the point is (Chrome: a replaced box answers its start); a text field's place is in its value, below, or its
        // start (Chrome, Firefox))
        if let Some(n) = self.get(hit).filter(|n| n.kind == NodeKind::Element && crate::caret::CARET_VOID_TAGS.contains(&&*n.local_name) && !(n.is_html_named("input") && n.input_has(crate::input_types::SELECT))) {
            if let Some(parent) = n.parent.filter(|_| !g.by_node.contains_key(&hit)) {
                return (parent, self.child_index(hit) as u32);
            }
        }
        // (…each piece, in the document, against the point taken back through what moves its box there — its scroll
        // shift and its transforms)
        // (…how far off it is: off its line — or off the box between it and `hit` whose overflow clips it, which a point has to be
        // level with to be on a line in it: Chrome, Firefox — then off its line alone, then across)
        type Piece = ([f64; 3], usize, [f64; 2]);
        let mut best: Option<Piece> = None;
        // (…and the one whose glyphs' box, which may be taller than its line, the point is in)
        let mut on: Option<Piece> = None;
        let mut point = RowPoint { arena: self, at: [x, y], last: None };
        for (k, r) in g.rows.iter().enumerate() {
            let (run, start, end) = (r[0] as usize, r[1] as u32, r[2] as u32);
            if start == end {
                continue;
            }
            let Some(mark) = g.mark(run) else { continue };
            let Some(source) = source_at(&mark.sources, start) else { continue };
            if !self.lines_hold(hit, source.node) {
                continue;
            }
            let Some([px, py]) = point.in_row(mark, r) else { continue };
            let (left, top) = (r[3], r[4]);
            let dy = off_band(py, top, r[9]);
            // (…past the white space its line renders beside it)
            let off = |far: f64, side: bool| if dy == 0.0 { (far - self.white_beside(g, k, side)).max(0.0) } else { far };
            let dx = if px < left { off(left - px, false) } else if px > left + r[6] { off(px - (left + r[6]), true) } else { 0.0 };
            // (…a floated `::first-letter` on no line of the text beside it, which has a point off it: Chrome, Firefox)
            let dy = if dy == 0.0 && dx > 0.0 && self.is_floated_letter(mark, start) { f64::MIN_POSITIVE } else { dy };
            let [glyphs, h] = mark.band_of(r);
            let on_glyphs = pressed && dx == 0.0 && (glyphs..glyphs + h).contains(&py) && on.is_none_or(|(d, ..)| [dy, dy, dx] < d);
            if !on_glyphs && best.is_some_and(|(d, ..)| [dy, dy, dx] >= d) {
                continue;
            }
            let clipped = self.off_clips(source.node, hit, [x, y], r[crate::layout::TEXT_ROW_WM] != 0.0);
            let off = [dy.max(clipped), dy, dx];
            if on_glyphs && clipped == 0.0 {
                on = Some((off, k, [px, py]));
            }
            if best.is_none_or(|(d, ..)| off < d) {
                best = Some((off, k, [px, py]));
            }
        }
        // (…an empty line in it the place before the `<br>` ending it, or after the newline opening it — where nothing on
        // a line with a piece is nearer or its text there; of two as near, the inner block's, a float's over the lines beside it)
        let blank = g.blanks().iter().rev().filter(|b| self.holds_blank(hit, b)).filter_map(|b| {
            let [px, py] = self.frame(b.owner).point(x, y).map(|p| text_row_point(&b.line, p))?;
            let dy = off_band(py, b.band.0, b.band.1);
            let clipped = self.off_clips(b.owner, hit, [x, y], b.line[crate::layout::TEXT_ROW_WM] != 0.0);
            Some(([dy.max(clipped), dy, (b.left - px).max(px - b.right).max(0.0)], py < b.band.0, b.place_at(px)))
        }).min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        // (…white space no text of its run is beside, where nothing is nearer on its line)
        let text = best.map_or([f64::INFINITY; 3], |(d, ..)| d);
        let nearer = |far: f64| [0.0, 0.0, far] < text && blank.as_ref().is_none_or(|(d, ..)| [0.0, 0.0, far] <= *d);
        let white = if on.is_none() { self.place_in_white(g, point, hit) } else { None };
        if let Some((_, place)) = white.filter(|&(far, _)| nearer(far)) {
            return place;
        }
        // (…halfway between the two the lower: Chrome, Firefox)
        if let Some((.., place)) = blank.filter(|(d, below, _)| best.is_none_or(|(near, ..)| *d < near || (*below && *d == near))) {
            // (…but on the text of the line above or below it: Chrome, Firefox)
            let Some((_, k, point)) = on else { return place };
            best = Some(([0.0; 3], k, point));
        }
        let Some(([_, dy, _], k, [x, y])) = best else { return (hit, 0) };
        // (…a placeholder no text a place is in: Chrome, Firefox)
        let placeholder = g.mark(g.rows[k][0] as usize).filter(|m| m.placeholder).and_then(|m| source_at(&m.sources, g.rows[k][1] as u32));
        if let Some(control) = placeholder {
            return (control.node, 0);
        }
        let (left, top) = (g.rows[k][3], g.rows[k][4]);
        // (…a point above every line the start of the first, below every line the end of the last — Chrome: of the
        // line's first piece or its last — and one at that line's bottom edge on it still, unless it is left of its
        // text)
        if dy > f64::MIN_POSITIVE || (dy > 0.0 && x < left) {
            let line = g.rows[k][4];
            let above = y < top;
            let held = |r: &TextRow| g.mark(r[0] as usize).and_then(|m| source_at(&m.sources, r[1] as u32)).is_some_and(|s| self.holds(hit, s.node));
            // (…none that scrolling has put at another height of the page)
            let shift = |r: &TextRow| g.mark(r[0] as usize).map(|m| self.row_frame(m, r[1] as u32).shift);
            let own = shift(&g.rows[k]);
            let on_line = || g.rows.iter().filter(|r| r[4] == line && r[1] != r[2] && held(r) && shift(r) == own);
            // (…the leftmost and the rightmost on a line all left to right — whose pieces include those of an
            // inline-block's own lines, listed after its block's — and on a line with right-to-left text the first and
            // the last in LOGICAL order, as a line's boundary is: `line_edge`)
            let edge = if on_line().all(|r| r[13] as u8 % 2 == 0) {
                if above {
                    on_line().min_by(|a, b| a[3].total_cmp(&b[3]))
                } else {
                    on_line().max_by(|a, b| (a[3] + a[6]).total_cmp(&(b[3] + b[6])))
                }
            } else if above {
                on_line().next()
            } else {
                on_line().last()
            };
            // (…before the preserved white space its line starts with, past what it ends with)
            let i = edge.and_then(|r| g.rows.iter().position(|q| std::ptr::eq(q, r))).unwrap_or(k);
            return self.line_side(g, i, !above).unwrap_or((hit, 0));
        }
        let line = g.line_of(k);
        if let Some(place) = self.place_in_spaces(g, &line, x).filter(|&(node, _)| self.holds(hit, node)) {
            return place;
        }
        // (…a point past the end of a line a preserved newline ends, where it holds text of another direction than its own,
        // the place before that newline, not the one its text ends at there; past any other's Chrome has the line's end and
        // Firefox the text's nearest, as here)
        let base = g.rows[line.end - 1][15];
        if g.rows[line.clone()].iter().any(|r| r[13] != base) {
            let [left, right] = line_ends(g, &line);
            let past = if base % 2.0 == 0.0 { x > right } else { x < left };
            let place = past.then(|| self.newline_after(g, line.end - 1)).flatten().and_then(|(run, at)| self.run_place(g, run, at));
            if let Some(place) = place.filter(|&(node, _)| self.holds(hit, node)) {
                return place;
            }
        }
        self.place_in(g, k, x).unwrap_or((hit, 0))
    }
    // How far the viewport point `at` is off what shows of the boxes between `node` and `root`, which holds it, that clip what is
    // in them: up or down — or across, of lines that run down.
    fn off_clips(&self, node: NodeId, root: NodeId, at: [f64; 2], vertical: bool) -> f64 {
        let axis = usize::from(!vertical);
        let clips = |id: NodeId| self.get(id).and_then(|n| crate::geometry::laid(self, n)).is_some_and(|b| b.clip & crate::layout::CLIP_SCROLLS != 0);
        let boxes = std::iter::successors((node != root).then_some(node), |&n| crate::geometry::flat_parent(self, n).filter(|&p| p != root));
        boxes.filter(|&id| clips(id)).filter_map(|id| crate::geometry::laid_out_box(self, id)).map(|r| off_band(at[axis], r[axis], r[axis + 2])).fold(0.0, f64::max)
    }
    // The place nearest the viewport point `point` in the white space alone (`TextGeometry::spaces`) in `hit` whose line the point is
    // on, and how far off that white space is.
    fn place_in_white(&self, g: &TextView, mut point: RowPoint, hit: NodeId) -> Option<(f64, (NodeId, u32))> {
        let mut off = |r: &TextRow| {
            let (mark, start) = (g.mark(r[0] as usize).filter(|_| r[6] > 0.0)?, r[1] as u32);
            let [px, _] = point.in_row(mark, r).filter(|p| off_band(p[1], r[4], r[9]) == 0.0)?;
            let vertical = r[crate::layout::TEXT_ROW_WM] != 0.0;
            source_at(&mark.sources, start).filter(|s| self.lines_hold(hit, s.node) && self.off_clips(s.node, hit, point.at, vertical) == 0.0)?;
            Some(((r[3] - px).max(px - r[3] - r[6]).max(0.0), px))
        };
        let near = g.spaces.iter().filter_map(|(_, r)| Some((off(r)?, r))).min_by(|((a, _), _), ((b, _), _)| a.total_cmp(b));
        let ((far, px), r) = near?;
        let places = (r[1] as u32..=r[2] as u32).map(|at| (at, self.space_x(g, r, at)));
        self.nearest_place(g, r, px, places).map(|place| (far, place))
    }
    // Of the `places` of the run the row `r` is of, in logical order and each where it is along the line, the one nearest `x`: of
    // several in one spot — before and after a zero-width space, or white space collapsed away — the first for an `x` before
    // them and the last for one past, in the text node whose character `x` is on (Chrome, Firefox).
    fn nearest_place(&self, g: &TextView, r: &TextRow, x: f64, places: impl Iterator<Item = (u32, f64)>) -> Option<(NodeId, u32)> {
        let rtl = r[13] % 2.0 == 1.0;
        let mut near: Option<(f64, u32, bool)> = None;
        let (mut first, mut last) = (None, 0);
        for (at, left) in places {
            let off = (left - x).abs();
            let past = if rtl { x <= left } else { x >= left };
            if near.is_none_or(|(d, ..)| off < d || (off == d && past)) {
                near = Some((off, at, past));
            }
            first = first.or(Some(at));
            last = at;
        }
        let (_, at, past) = near?;
        let (run, before) = (r[0] as usize, Some(at) != first && (!past || at == last));
        let s = source_at(&g.mark(run)?.sources, at - u32::from(before))?;
        Some((s.node, self.source_offset(s, at - s.offset)))
    }
    // The place nearest `x` in the reach of the piece `k` — its characters and the white space the line renders beside them —:
    // before the first character whose middle is past it, a grapheme cluster one character.
    fn place_in(&self, g: &TextView, k: usize, x: f64) -> Option<(NodeId, u32)> {
        let r = &g.rows[k];
        let mut reach = self.reach(g, k);
        // (…white space before it that only goes on from what collapsed before it no place of a point's: Chrome, Firefox)
        if reach.before == 0.0 {
            reach.from = r[1] as u32;
        }
        let text = g.texts.get(r[0] as usize).and_then(|t| t.as_deref()).unwrap_or(&[]);
        // (…each way from an end of the piece measured once, a long line's text not again for every place in it)
        let (start, end) = (r[1] as u32, r[2] as u32);
        let ways = [(reach.from, start), (start, end), (end, reach.to)].map(|(from, to)| (from, self.pen_stops(g, r, from, to)));
        let moved = |from: u32, to: u32| ways.iter().find(|w| w.0 == from && ((to - from) as usize) < w.1.len()).map_or(0.0, |w| w.1[(to - from) as usize]);
        let edges = crate::text_selection::cluster_edges(text, reach.from, reach.to);
        self.nearest_place(g, r, x, edges.map(|p| (p, r[3] + place_in_piece(r, &reach, p, moved))))
    }

    // The place nearest `x` among the preserved spaces the line of the pieces `line` starts or ends with, where they are of
    // another direction than the text beside them, and `x` past the text on their side: `<input dir=rtl value="abc  ">` has
    // them left of its text (Chrome, Firefox).
    fn place_in_spaces(&self, g: &TextView, line: &std::ops::Range<usize>, x: f64) -> Option<(NodeId, u32)> {
        let (first, last) = (&g.rows[line.start], &g.rows[line.end - 1]);
        let preserved = |r: &TextRow| crate::walk::preserving(g.runs[r[0] as usize].ws_mode);
        // (…how far `x` is past the text to the left, or to the right)
        let past = |leftward: bool| {
            let [left, right] = line_ends(g, line);
            Some(if leftward { left - x } else { x - right }).filter(|&far| far > 0.0)
        };
        let nearest = |r: &TextRow, places: std::ops::RangeInclusive<u32>, far: f64, width: &dyn Fn(u32) -> f64| {
            let off = |at: u32| (width(at) - far).abs();
            places.min_by(|&a, &b| off(a).total_cmp(&off(b))).and_then(|at| self.run_place(g, r[0] as usize, at))
        };
        let end = last[2] as u32;
        if last[15] != last[13] && preserved(last) {
            let (_, to, _) = self.line_end_place(g, line.end - 1);
            if let Some(far) = past(last[15] % 2.0 == 1.0).filter(|_| to > end) {
                return nearest(last, end..=to, far, &|at| self.advance(g, last, end, at, last[TEXT_ROW_SPREAD]));
            }
        }
        let start = first[1] as u32;
        if first[14] != first[13] && preserved(first) && first[10] as u8 & BESIDE_BEFORE != 0 {
            let text = g.texts.get(first[0] as usize).and_then(|t| t.as_deref()).unwrap_or(&[]);
            let spaces = text[..start as usize].iter().rev().take_while(|&&u| u == 0x20 || u == 0x09).count() as u32;
            if let Some(far) = past(first[14] % 2.0 == 0.0).filter(|_| spaces > 0) {
                return nearest(first, start - spaces..=start, far, &|at| self.advance(g, first, at, start, first[TEXT_ROW_SPREAD]));
            }
        }
        None
    }
    // The preserved newline that ends the line whose last piece is `i`: its run and where it is in it.
    fn newline_after(&self, g: &TextView, i: usize) -> Option<(usize, u32)> {
        let (run, to, _) = self.line_end_place(g, i);
        let text = |run: usize| g.texts.get(run).and_then(|t| t.as_deref()).unwrap_or(&[]);
        let newline = |run: usize, at: usize| preserves(&g.runs[run]) && text(run).get(at) == Some(&0x0A);
        if to as usize != text(run).len() {
            return newline(run, to as usize).then_some((run, to));
        }
        let next = (run + 1..g.runs.len()).find(|&k| !matches!(g.runs[k].kind, RUN_OPEN | RUN_CLOSE))?;
        newline(next, 0).then_some((next, 0))
    }
    // The place the line the piece `i` starts, or (`end`) ends, starts or ends at, the preserved white space there on it.
    fn line_side(&self, g: &TextView, i: usize, end: bool) -> Option<(NodeId, u32)> {
        let r = &g.rows[i];
        let reach = self.reach(g, i);
        let (run, at) = match (end, reach.preserve) {
            (true, true) => {
                let (run, to, _) = self.line_end_place(g, i);
                (run, to)
            }
            (true, false) => (r[0] as usize, r[2] as u32),
            (false, true) => (r[0] as usize, reach.from),
            (false, false) => (r[0] as usize, r[1] as u32)
        };
        self.run_place(g, run, at)
    }

    // Is the viewport point (`x`, `y`) on a piece of the text `root` holds — in the box its characters are drawn in, its
    // font's content box tall? What a press in an editor is taken for (pointer.rs `press_keeps`).
    pub(crate) fn text_at(&self, g: &TextView, x: f64, y: f64, root: NodeId) -> bool {
        g.rows.iter().any(|r| self.row_source(g, r).is_some_and(|node| self.holds(root, node)) && self.row_at(g, r, x, y))
    }
    // The nodes whose text is drawn at the viewport point, in its font's content box, whatever the height of its line: text nodes,
    // and the controls and the generated boxes text is of — each with the box of the piece there, where the flow put it. (…a
    // placeholder's none: it takes no pointer events)
    pub(crate) fn texts_drawn_at(&self, g: &TextView, x: f64, y: f64) -> Vec<(NodeId, [f64; 4])> {
        let mut point = RowPoint { arena: self, at: [x, y], last: None };
        let mut out: Vec<(NodeId, [f64; 4])> = Vec::new();
        let bands = self.text_bands(g);
        for (i, r) in g.rows.iter().enumerate().filter(|&(i, _)| y >= bands[i][0] && y < bands[i][1]) {
            let Some(mark) = g.mark(r[0] as usize).filter(|m| !m.placeholder) else { continue };
            let [top, h] = mark.band_of(r);
            let Some([px, _]) = point.in_row(mark, r).filter(|&[_, py]| py >= top && py < top + h) else { continue };
            for s in mark.sources.iter() {
                // (…a generated box's text no node of the tree)
                let node = self.get(s.node).map(|_| s.node).or_else(|| owner_at(mark, s.offset));
                let Some(node) = node.filter(|&node| !out.iter().any(|&(found, _)| found == node)) else { continue };
                let across = self.run_range(mark, s.node, 0, u32::MAX).and_then(|(a, b)| self.piece_rect(g, i, a, b));
                if across.is_some_and(|[left, right]| px >= left && px < right) {
                    out.push((node, text_row_rect(r, [r[3], top, r[6], h])));
                }
            }
        }
        out
    }
    // From where to where down the viewport each piece of text may be drawn: nowhere for one of no text, and anywhere for one whose
    // line runs down the page or that a transform moves. Kept until what it is made of changes, as a page asks for many points.
    fn text_bands(&self, g: &TextView) -> std::rc::Rc<[[f64; 2]]> {
        if let Some(bands) = crate::geometry::kept_text_bands(self).filter(|bands| bands.len() == g.rows.len()) {
            return bands;
        }
        let band = |r: &TextRow| {
            let Some(mark) = g.mark(r[0] as usize).filter(|_| r[1] != r[2]) else { return [0.0; 2] };
            let frame = self.row_frame(mark, r[1] as u32);
            if frame.chain.is_some() || r[crate::layout::TEXT_ROW_WM] != 0.0 {
                return [f64::NEG_INFINITY, f64::INFINITY];
            }
            let [top, h] = mark.band_of(r);
            [top - frame.shift[1] - 1.0, top + h - frame.shift[1] + 1.0]
        };
        let bands: std::rc::Rc<[[f64; 2]]> = g.rows.iter().map(band).collect();
        crate::geometry::keep_text_bands(self, bands.clone());
        bands
    }
    // The node the piece `r` starts in, but for one of no text.
    fn row_source(&self, g: &TextView, r: &TextRow) -> Option<NodeId> {
        let [start, end] = [r[1] as u32, r[2] as u32];
        source_at(&g.mark(r[0] as usize)?.sources, start).filter(|_| start != end).map(|source| source.node)
    }
    // Whether the viewport point is in the box of the piece `r`.
    fn row_at(&self, g: &TextView, r: &TextRow, x: f64, y: f64) -> bool {
        let Some(mark) = g.mark(r[0] as usize) else { return false };
        self.row_frame(mark, r[1] as u32).point(x, y).map(|p| text_row_point(r, p)).is_some_and(|[px, py]| px >= r[3] && px < r[3] + r[6] && py >= r[4] && py < r[4] + r[9])
    }

    // The text node the run's offset `at` is in: None where that is a generated box's text, or a control's value.
    pub(crate) fn text_of_run(&self, g: &TextView, run: usize, at: u32) -> Option<NodeId> {
        self.run_place(g, run, at).map(|(node, _)| node).filter(|&node| self.get(node).is_some_and(|n| n.kind == crate::dom::NodeKind::Text))
    }
    // The place the run's offset `at` is in its source: a text node and the offset in its data, or a control and the
    // offset in its value.
    fn run_place(&self, g: &TextView, run: usize, at: u32) -> Option<(NodeId, u32)> {
        let s = source_at(&g.mark(run)?.sources, at)?;
        Some((s.node, self.source_offset(s, at - s.offset)))
    }

    // The rects of `node`'s text from `from` to `to` — offsets in a text node's data, or in a control's value — in the
    // viewport, one a piece of it holds: from where the first place is on the piece to where the last is, its font's
    // content box tall (Chrome); zero wide for a collapsed range of it, the caret's — and for what its line removed or ended at:
    // white space at the line's start or its end, a newline. None for text not rendered.
    pub(crate) fn text_rects(&self, g: &TextView, node: NodeId, from: u32, to: u32) -> Vec<[f64; 4]> {
        let rects = self.rendered_rects(g, node, from, to);
        if rects.is_empty() { self.removed_rect(g, node, from).into_iter().collect() } else { rects }
    }
    // …where `at`, a place in `node`'s text no piece holds, is removed to: the end of the piece of it before that on its line, or
    // else the start of the next — its line's end, where the line turns there (`turned_edge`; Chrome and Firefox).
    fn removed_rect(&self, g: &TextView, node: NodeId, at: u32) -> Option<[f64; 4]> {
        let (mut before, mut after) = (None, None);
        for i in g.pieces_of(node).filter(|&i| g.rows[i][1] != g.rows[i][2]) {
            let (run, start, end) = (g.rows[i][0] as usize, g.rows[i][1] as u32, g.rows[i][2] as u32);
            // (…never to a floated `::first-letter`, on no line of the text after it)
            if self.is_floated_letter(g.mark(run)?, start) {
                continue;
            }
            let place = self.run_nearest(g.mark(run)?, node, at)?;
            if end <= place {
                let feeds = preserves(&g.runs[run]) && g.texts[run].as_deref().is_some_and(|text| text[end as usize..place as usize].contains(&0x0A));
                before = Some((i, feeds));
            } else {
                after = (place <= start).then_some(i);
                break;
            }
        }
        let (i, place) = match (before, after) {
            (Some((i, feeds)), after) if !feeds || after.is_none() => (i, self.reach(g, i).to),
            (_, after) => (after?, self.reach(g, after?).from),
        };
        let r = &g.rows[i];
        let turned = turned_edge(g, i).filter(|_| place == r[2] as u32);
        let x = turned.or_else(|| self.piece_rect(g, i, place, place).map(|[x, _]| x))?;
        let mark = g.mark(r[0] as usize)?;
        let [top, h] = mark.band_of(r);
        Some(self.row_frame(mark, r[1] as u32).rect(text_row_rect(r, [x, top, 0.0, h])))
    }
    fn rendered_rects(&self, g: &TextView, node: NodeId, from: u32, to: u32) -> Vec<[f64; 4]> {
        let mut out = Vec::new();
        let mut joined: Option<(usize, u32)> = None;
        let mut spaces = g.spaces_of(node).peekable();
        for i in g.pieces_of(node) {
            let r = &g.rows[i];
            while let Some(k) = spaces.next_if(|&k| from != to && g.spaces[k].0 <= i) {
                out.extend(self.space_rect(g, &g.spaces[k].1, node, from, to));
            }
            let (start, end) = (r[1] as u32, r[2] as u32);
            if start == end {
                continue;
            }
            let Some(mark) = g.mark(r[0] as usize) else { continue };
            let Some((a, b)) = self.run_range(mark, node, from, to) else { continue };
            // (…the white space beside it that did not go with it, a run of its own: `12 34` in right-to-left text)
            let [top, h] = mark.band_of(r);
            let turned = |after: bool| {
                let [left, right] = self.turned_space(g, i, after, a, b)?;
                Some(self.row_frame(mark, start).rect(text_row_rect(r, [left, top, right - left, h])))
            };
            out.extend(turned(false));
            if let Some([left, right]) = self.piece_rect(g, i, a, b) {
                // (…its font's content box on the run's baseline — the line's, less the run's own shift — where its box's
                // scroll shift and transforms put it)
                let rect = self.row_frame(mark, start).rect(text_row_rect(r, [left, top, right - left, h]));
                if a == b {
                    out.push(rect);
                    break;
                }
                // (…the node's pieces on one line one rect, the white space between them in it: Chrome's line fragment — one for each
                // run of one bidi level, that white space of it too (`12 34` in right-to-left text is two), as the line put the runs where
                // they are, in logical order: Firefox's, Chrome's left to right — and a `::first-letter`'s apart from the rest)
                let part = mark.sources.iter().find(|s| s.node == node).map_or(0, |s| s.start);
                let one_run = joined.is_some_and(|(k, of)| of == part && g.rows[k][13] == r[13] && g.rows[k + 1..=i].iter().all(|q| q[13] == r[13] && q[14] == r[13] && q[11] > 0.0));
                let (along, across) = if crate::writing_modes::is_vertical(r[TEXT_ROW_WM] as u8) { (1, 0) } else { (0, 1) };
                match out.last_mut().filter(|last: &&mut [f64; 4]| one_run && last[across] == rect[across] && last[across + 2] == rect[across + 2]) {
                    Some(last) => {
                        let end = (last[along] + last[along + 2]).max(rect[along] + rect[along + 2]);
                        last[along] = last[along].min(rect[along]);
                        last[along + 2] = end - last[along];
                    }
                    None => out.push(rect),
                }
                joined = Some((i, part));
            }
            out.extend(turned(true));
        }
        out.extend(spaces.filter(|_| from != to).filter_map(|k| self.space_rect(g, &g.spaces[k].1, node, from, to)));
        // (…a caret on an empty line where no piece holds it: zero wide, the line's height)
        if out.is_empty() && from == to {
            let blank = blank_at(g, (node, from), false).map(|(b, x)| self.frame(b.owner).rect(b.rect(x)));
            out.extend(blank.or_else(|| g.spaces_of(node).find_map(|k| self.space_rect(g, &g.spaces[k].1, node, from, to))));
        }
        out
    }

    // What `node`'s text takes up on its lines together, `[x, y, w, h]` in the layout's coordinates, each piece its font's content
    // box tall — None for text not rendered.
    pub(crate) fn text_box(&self, g: &TextView, node: NodeId) -> Option<[f64; 4]> {
        *g.boxes.borrow_mut().entry(node).or_insert_with(|| self.pieces_box(g, node))
    }
    fn pieces_box(&self, g: &TextView, node: NodeId) -> Option<[f64; 4]> {
        let rects = g.pieces_of(node).filter_map(|i| {
            let r = &g.rows[i];
            let mark = g.mark(r[0] as usize)?;
            let (a, b) = self.run_range(mark, node, 0, u32::MAX)?;
            // (…a whole piece with nothing beside it where its line has it: of a long text, none is measured)
            let whole = a <= r[1] as u32 && b >= r[2] as u32 && r[10] as u8 & (BESIDE_BEFORE | BESIDE_AFTER) == 0 && r[TEXT_ROW_ROOM] == 0.0 && r[TEXT_ROW_ROOM + 1] == 0.0;
            let [left, right] = if whole { [r[3], r[3] + r[6]] } else { self.piece_rect(g, i, a, b)? };
            let [top, h] = mark.band_of(r);
            Some(text_row_rect(r, [left, top, right - left, h]))
        });
        let [x0, y0, x1, y1] = rects.map(|[x, y, w, h]| [x, y, x + w, y + h]).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])?;
        Some([x0, y0, x1 - x0, y1 - y0])
    }

    // Where along the line what the piece `i` holds of its run's places `a..b` is, or the caret at `a` where `b` is the same.
    fn piece_rect(&self, g: &TextView, i: usize, a: u32, b: u32) -> Option<[f64; 2]> {
        let r = &g.rows[i];
        if out_of_reach(g, r, a, b) {
            return None;
        }
        let reach = self.reach(g, i);
        let (lo, hi) = (a.max(reach.from), b.min(reach.to));
        if lo > hi || (lo == hi && a != b) {
            return None;
        }
        // (…past the room a justified line or a ruby's alignment put round it, at its ends and in the white space beside it: Chrome, Firefox)
        let (start, end) = (r[1] as u32, r[2] as u32);
        let [before, after] = if r[13] % 2.0 == 0.0 { [-r[TEXT_ROW_ROOM], r[TEXT_ROW_ROOM + 1]] } else { [r[TEXT_ROW_ROOM + 1], -r[TEXT_ROW_ROOM]] };
        let [x0, x1] = [lo, hi].map(|at| r[3] + self.place_x(g, r, &reach, at) + if at >= end { after } else if at <= start { before } else { 0.0 });
        Some([x0.min(x1), x0.max(x1)])
    }

    // The rect of what is in a range of `node`'s text of the white space alone `r`, and of the newline after it, of no width; the
    // caret's, where the range is one place.
    fn space_rect(&self, g: &TextView, r: &TextRow, node: NodeId, from: u32, to: u32) -> Option<[f64; 4]> {
        let (run, start, end) = (r[0] as usize, r[1] as u32, r[2] as u32);
        let mark = g.mark(run)?;
        let feed = g.texts.get(run).and_then(|t| t.as_deref()).and_then(|text| text.get(end as usize)) == Some(&0x0A);
        let (lo, hi) = self.run_range(mark, node, from, to)?;
        let (lo, hi) = (lo.max(start), hi.min(end + u32::from(feed)));
        if lo > hi || (lo == hi && from != to) {
            return None;
        }
        let [a, b] = [lo, hi].map(|at| self.space_x(g, r, at.min(end)));
        let [top, h] = mark.band_of(r);
        Some(self.row_frame(mark, lo).rect(text_row_rect(r, [a.min(b), top, (b - a).abs(), h])))
    }

    // Where the place `at` in the white space alone `r` is along the line: all of a collapsible run's past its first character is past
    // its one space.
    fn space_x(&self, g: &TextView, r: &TextRow, at: u32) -> f64 {
        let start = r[1] as u32;
        let preserve = crate::walk::preserving(g.runs[r[0] as usize].ws_mode);
        r[3] + across(r, if preserve { self.advance(g, r, start, at, r[TEXT_ROW_SPREAD]) } else if at > start { r[6] } else { 0.0 })
    }
    // …and the places in it, each with its left edge.
    fn places_in_space(&self, g: &TextView, r: &TextRow) -> Vec<((NodeId, u32), f64)> {
        (r[1] as u32..=r[2] as u32).filter_map(|at| Some((self.run_place(g, r[0] as usize, at)?, self.space_x(g, r, at)))).collect()
    }
    // …none of a collapsible run, where a caret goes from atom to atom.
    fn places_kept(&self, g: &TextView, r: &TextRow) -> Vec<((NodeId, u32), f64)> {
        if crate::walk::preserving(g.runs[r[0] as usize].ws_mode) { self.places_in_space(g, r) } else { Vec::new() }
    }

    // The run's offset of the place `offset` in `node`, through the part of the run that node's data is — none where the
    // run (`mark`'s) holds none of it, or a part that place is not in.
    fn run_offset(&self, mark: &PaintMark, node: NodeId, offset: u32) -> Option<u32> {
        self.run_range(mark, node, offset, offset).map(|(at, _)| at)
    }
    // Whether the place `at` of a run is in a `::first-letter` that floats.
    fn is_floated_letter(&self, mark: &PaintMark, at: u32) -> bool {
        !self.first_letters.borrow().is_empty()
            && owner_at(mark, at).and_then(|owner| self.get(owner)).is_some_and(|n| crate::geometry::is_first_letter(n) && crate::geometry::laid(self, n).is_some())
    }
    // …those of the range `from..to` of it, what the run holds of that; none where it holds nothing of one.
    fn run_range(&self, mark: &PaintMark, node: NodeId, from: u32, to: u32) -> Option<(u32, u32)> {
        let s = mark.sources.iter().find(|s| s.node == node)?;
        let (lo, hi) = (from.max(s.start), to.min(s.end));
        (lo < hi || lo == hi && from == to).then(|| (self.run_nearest(mark, node, lo), self.run_nearest(mark, node, hi))).and_then(|(a, b)| a.zip(b))
    }
    // …of each run that holds some of it, with that.
    pub(crate) fn runs_between(&self, g: &TextView, node: NodeId, from: u32, to: u32) -> Vec<(usize, u32, u32)> {
        let runs = g.by_node.get(&node).into_iter().flatten();
        runs.filter_map(|&run| self.run_range(g.mark(run)?, node, from, to).filter(|(a, b)| a < b).map(|(a, b)| (run, a, b))).collect()
    }
    // …and of the place in the run nearest `offset`, whether or not it holds that.
    fn run_nearest(&self, mark: &PaintMark, node: NodeId, offset: u32) -> Option<u32> {
        let k = mark.sources.iter().position(|s| s.node == node)?;
        let s = &mark.sources[k];
        let past = mark.sources.get(k + 1).map_or(u32::MAX, |n| n.offset);
        Some(s.offset.saturating_add(self.source_local(s, offset.clamp(s.start, s.end))).min(past))
    }

    // The caret's rect at (`node`, `offset`) in the viewport (`text_rects` of the place) — where the place ends a line a
    // wrap breaks and starts the next, at the end of the first with `upstream` (`line_end_place`: where End leaves it).
    // Where the text turns there from a deeper bidi level to a shallower one — the end of left-to-right text a
    // right-to-left line goes on from, or ends with — at the edge that one goes on from (`turned_edge`).
    pub(crate) fn caret_rect(&self, g: &TextView, node: NodeId, offset: u32, upstream: bool) -> Option<[f64; 4]> {
        let (node, offset) = self.on_line(g, node, offset, upstream);
        let at = |i: usize, x: f64| {
            let r = &g.rows[i];
            let mark = g.mark(r[0] as usize)?;
            let [top, h] = mark.band_of(r);
            Some(self.row_frame(mark, r[1] as u32).rect(text_row_rect(r, [x, top, 0.0, h])))
        };
        let piece = self.caret_piece(g, node, offset, upstream);
        if let Some(i) = piece.filter(|&i| self.place_ends(g, i, node, offset)) {
            if let Some(x) = turned_edge(g, i) {
                return at(i, x);
            }
        }
        if let Some((i, x)) = piece.filter(|_| upstream).and_then(|i| self.line_end(g, i, node, offset).map(|x| (i, x))) {
            let r = &g.rows[i];
            return at(i, r[3] + across(r, self.pen_to(g, r, r[2] as u32) + x));
        }
        if upstream && piece.is_none() {
            if let Some((b, x)) = blank_at(g, (node, offset), true) {
                return Some(self.frame(b.owner).rect(b.rect(x)));
            }
        }
        // (…on its line where one that wraps ends there too)
        let own = piece.and_then(|i| {
            let r = &g.rows[i];
            let place = self.run_offset(g.mark(r[0] as usize)?, node, offset)?;
            let reach = self.reach(g, i);
            (reach.from <= place && place <= reach.to).then(|| at(i, r[3] + self.place_x(g, r, &reach, place)))?
        });
        let rect = own.or_else(|| self.rendered_rects(g, node, offset, offset).first().copied());
        // (…in the white space of another direction than the text it ends, which no piece reaches: `place_in_spaces`)
        rect.or_else(|| {
            let i = piece?;
            let r = &g.rows[i];
            let place = self.run_offset(g.mark(r[0] as usize)?, node, offset)?;
            let far = self.advance(g, r, r[2] as u32, place.max(r[2] as u32), r[TEXT_ROW_SPREAD]);
            let [left, right] = line_ends(g, &g.line_of(i));
            at(i, if r[15] % 2.0 == 1.0 { left - far } else { right + far })
        })
    }
    // Is (`node`, `offset`) the end of the piece `i`, past which it has no white space of its level?
    fn place_ends(&self, g: &TextView, i: usize, node: NodeId, offset: u32) -> bool {
        let r = &g.rows[i];
        self.reach(g, i).to == r[2] as u32 && g.mark(r[0] as usize).and_then(|m| self.run_offset(m, node, offset)) == Some(r[2] as u32)
    }
    // The place a caret at (`node`, `offset`) is drawn at: past the newline that ends a block's text, which opens no line of
    // its own (`block_blanks`), the place before it; past an atom laid out as a block, but `upstream`, where the text after it
    // starts.
    fn on_line(&self, g: &TextView, node: NodeId, offset: u32, upstream: bool) -> (NodeId, u32) {
        if let Some(start) = Some((node, offset)).filter(|_| !upstream).and_then(|place| self.text_after_atom(g, place)) {
            return start;
        }
        let past = offset > 0 && self.get(node).is_some_and(|n| n.kind == NodeKind::Text && n.data.len() == offset as usize && n.data.last() == Some(&0x0A));
        if past && self.rendered_rects(g, node, offset, offset).is_empty() { (node, offset - 1) } else { (node, offset) }
    }

    // The start of the text that goes on in the block an atom laid out as a block is in, where `place` is right past that:
    // on the line of that text, as it is at the end of the atom's (Chrome, Firefox: Home and End there), that of a block
    // after it too — or past a line of atoms that wraps before the text, whose first white space would end that line.
    fn text_after_atom(&self, g: &TextView, place: (NodeId, u32)) -> Option<(NodeId, u32)> {
        let mut next = self.get(place.0)?.children.get(place.1 as usize).copied()?;
        let (atoms, _) = blank_at(g, place, false).filter(|(b, _)| b.edge(true) == place)?;
        loop {
            let n = self.get(next)?;
            if atoms.blocks.is_empty() && n.kind == NodeKind::Text && starts_white(n) {
                return None;
            }
            if let Some(i) = g.pieces_of(next).find(|&i| g.rows[i][1] != g.rows[i][2]).filter(|_| n.kind == NodeKind::Text) {
                return self.line_side(g, i, false);
            }
            let goes_on = || if crate::rendered::is_inline_level(self, next) == Some(true) { !crate::rendered::is_atomic_inline(self, next) } else { !atoms.blocks.is_empty() };
            if n.kind == NodeKind::Element && (crate::caret::caret_void(self, n) || n.is_html_named("br") || !goes_on()) {
                return None;
            }
            next = match n.children.first() {
                Some(&first) => first,
                None => std::iter::successors(Some(next), |&n| self.parent_of(n)).take_while(|&n| n != place.0).find_map(|n| self.sibling(n, 1))?,
            };
        }
    }

    // …or whether an inline atom starts the line after one laid out as a block that `atoms` ends with at `place`.
    fn atom_after(&self, atoms: &Blank, place: (NodeId, u32)) -> bool {
        let next = || self.get(place.0)?.children.get(place.1 as usize).copied();
        let laid = |id| self.get(id).is_some_and(|n| crate::geometry::laid(self, n).is_some());
        !atoms.blocks.is_empty() && atoms.edge(true) == place && next().is_some_and(|id| crate::rendered::is_inline_level(self, id) == Some(true) && laid(id))
    }

    // The piece the caret at (`node`, `offset`) is on: the first whose reach holds the place — the line a wrap breaks at
    // it the next, which it starts — or, with `upstream`, the last piece of the line End leaves it at the end of; the last
    // of a line whose hanging white space holds it, where no piece's reach does.
    fn caret_piece(&self, g: &TextView, node: NodeId, offset: u32, upstream: bool) -> Option<usize> {
        let (mut found, mut hanging) = (None, None);
        for i in g.pieces_of(node) {
            let r = &g.rows[i];
            if r[1] == r[2] {
                continue;
            }
            let Some(at) = g.mark(r[0] as usize).and_then(|m| self.run_offset(m, node, offset)) else { continue };
            // (…a line End leaves the caret at the end of: this piece's, or the one's before it, where End's place is past
            // white space in the next node — `aaaa bbbb<b> cccc</b>`'s, past the bold's space)
            if upstream {
                if let Some(j) = [i.checked_sub(1), Some(i)].into_iter().flatten().find(|&j| self.line_end(g, j, node, offset).is_some()) {
                    return Some(j);
                }
            } else if out_of_reach(g, r, at, at) {
                continue;
            }
            let reach = self.reach(g, i);
            let last = g.rows.get(i + 1).is_none_or(|n| n[11] == 0.0);
            // (…where a wrap ends the line, past the white space it leaves hanging, the next one starts, where there is text on
            // it: Chrome, Firefox)
            let past = last && r[12] != 0.0 && at == reach.to;
            if found.is_none() && reach.from <= at && at <= reach.to && !past {
                found = Some(i);
            }
            if hanging.is_none() && last && (past || at > reach.to) {
                let (run, to, _) = self.line_end_place(g, i);
                if run == r[0] as usize && at <= to {
                    hanging = Some(i);
                }
            }
        }
        found.or(hanging)
    }
    // …how far across from piece `i`'s end its line's end is, where End's place on that line (`line_end_place`) is
    // (`node`, `offset`) — none where it is not…
    fn line_end(&self, g: &TextView, i: usize, node: NodeId, offset: u32) -> Option<f64> {
        if g.rows.get(i + 1).is_some_and(|n| n[11] > 0.0) {
            return None;
        }
        let (run, to, x) = self.line_end_place(g, i);
        (self.run_place(g, run, to) == Some((node, offset))).then_some(x)
    }
    // …and that place on the line whose last piece is `i`: past its characters and the white space after them its line
    // renders, and past what a soft wrap leaves hanging there — a preserved run's spaces, every one (those before a
    // newline or its block's end too: they are on the line); of a collapsible one its first character, in whatever node
    // of the run, or of the next text run, it is (Chrome: End on `cccc dddd ` of a wrapped line is past its space, 20,
    // where the next line starts; on `aaaa bbbb<b> cccc</b>` past the bold's space; on `bbbb   \n   cccc` past only the
    // first) — as a run, its offset, and how far past the piece's end it is across.
    fn line_end_place(&self, g: &TextView, i: usize) -> (usize, u32, f64) {
        let r = &g.rows[i];
        let (run, end) = (r[0] as usize, r[2] as u32);
        let reach = self.reach(g, i);
        let text = g.texts.get(run).and_then(|t| t.as_deref()).unwrap_or(&[]);
        // (…none past a `break-spaces` line's own: its spaces wrap, they do not hang)
        let mode = g.runs[run].ws_mode;
        if reach.preserve {
            let mut to = reach.to;
            while mode != crate::walk::WS_BREAK_SPACES && text.get(to as usize).is_some_and(|&u| u == 0x20 || u == 0x09) {
                to += 1;
            }
            // (…those of the line in its reach, those hanging past its end widened by nothing)
            return (run, to, reach.after + self.advance(g, r, reach.to, to, 0.0));
        }
        // (…editable text's: a wrapped line of text no one edits ends before its hanging space — Chrome's
        // `lineboundary` in a page's text, 19 where an editor's End is 20)
        let editable = g.mark(run).and_then(|m| source_at(&m.sources, end.saturating_sub(1))).is_some_and(|s| {
            s.flags & CONTROL_VALUE != 0 || self.parent_of(s.node).is_some_and(|p| self.editing_host(p).is_some())
        });
        if r[12] == 0.0 || reach.to > end || !editable {
            return (run, reach.to, reach.after);
        }
        if let Some(&u) = text.get(end as usize) {
            return if crate::rendered::is_collapsible_ws(u) { (run, end + 1, self.space(g, r, 0.0)) } else { (run, end, 0.0) };
        }
        let next = g.runs.iter().enumerate().skip(run + 1).find(|(_, ri)| ri.kind != RUN_OPEN && ri.kind != RUN_CLOSE);
        match next {
            Some((k, ri)) if ri.kind == RUN_TEXT && g.texts.get(k).and_then(|t| t.as_deref()).and_then(|t| t.first()).is_some_and(|&u| crate::rendered::is_collapsible_ws(u)) => {
                (k, 1, self.space(g, r, 0.0))
            }
            _ => (run, end, 0.0),
        }
    }

    // The run's places a piece holds, in what its line renders around it: its own characters, and the white space either
    // side where the line renders it — after something the line holds before the piece,
    // before something it holds after (`BESIDE_BEFORE`, `BESIDE_AFTER`): a collapsible run as one space, the first of
    // its characters (a space's width, whatever it collapsed from — a tab, a newline; of no width where it only continues a
    // run collapsed before it), a preserved one whole (Chrome). A caret in it, and a range's rect over it, are there.
    // Only white space at the piece's own bidi level, though (`TextRow`): white space the stream resolved to another level
    // went with the run of that level, which is where the line drew it.
    fn reach(&self, g: &TextView, i: usize) -> Reach {
        let r = &g.rows[i];
        let (before, after) = (self.white_before(g, i).filter(|_| r[14] == r[13]), self.white_after(g, i).filter(|_| r[15] == r[13]));
        Reach {
            from: before.map_or(r[1] as u32, |(from, _)| from),
            to: after.map_or(r[2] as u32, |(to, _)| to),
            before: before.map_or(0.0, |(_, width)| width),
            after: after.map_or(0.0, |(_, width)| width),
            preserve: g.runs.get(r[0] as usize).is_some_and(|ri| crate::walk::preserving(ri.ws_mode)),
        }
    }
    // …and how wide the white space is to the left of the piece, or to its `right`.
    fn white_beside(&self, g: &TextView, i: usize, right: bool) -> f64 {
        let reach = self.reach(g, i);
        if right == (g.rows[i][13] % 2.0 == 0.0) { reach.after } else { reach.before }
    }
    // Whether the character at `at` of the text of the run `run` is white space its pieces leave out: a newline none but where white
    // space collapses whole — elsewhere the line break it forces — nor any of a `break-spaces` run's, which are in its pieces.
    fn leaves_out(&self, g: &TextView, run: usize, at: u32) -> bool {
        let mode = g.runs[run].ws_mode;
        let forced = crate::walk::preserving(mode) || mode == crate::walk::WS_PRE_LINE;
        let unit = g.texts[run].as_deref().and_then(|t| t.get(at as usize));
        mode != crate::walk::WS_BREAK_SPACES && unit.is_some_and(|&u| crate::rendered::is_collapsible_ws(u) && !(u == 0x0A && forced))
    }
    // …and whether the white space from `at` on is removed, a newline in it beside a zero-width space.
    fn removes(&self, g: &TextView, run: usize, at: u32) -> bool {
        let mode = g.runs[run].ws_mode;
        let collapses = !crate::walk::preserving(mode) && mode != crate::walk::WS_PRE_LINE;
        collapses && g.texts[run].as_deref().is_some_and(|t| crate::layout::break_removed(t, at as usize))
    }
    // The white space of its run its line renders before the piece `i`: from where, and how wide.
    fn white_before(&self, g: &TextView, i: usize) -> Option<(u32, f64)> {
        let r = &g.rows[i];
        let (run, start) = (r[0] as usize, r[1] as u32);
        if r[10] as u8 & BESIDE_BEFORE == 0 {
            return None;
        }
        let from = (0..start).rev().take_while(|&at| self.leaves_out(g, run, at)).last()?;
        if crate::walk::preserving(g.runs[run].ws_mode) {
            return Some((from, self.advance(g, r, from, start, r[TEXT_ROW_SPREAD])));
        }
        // (…that only goes on from a run collapsed before it of no width: Chrome, Firefox)
        let width = if from == 0 && self.space_went_before(g, run) { 0.0 } else { self.space(g, r, r[TEXT_ROW_SPREAD]) };
        (!self.removes(g, run, from)).then_some((from, width))
    }
    // …and after it: to where, and how wide.
    fn white_after(&self, g: &TextView, i: usize) -> Option<(u32, f64)> {
        let r = &g.rows[i];
        let (run, end, beside) = (r[0] as usize, r[2] as u32, r[10] as u8);
        if beside & BESIDE_AFTER == 0 {
            return None;
        }
        let to = (end..).take_while(|&at| self.leaves_out(g, run, at)).last()? + 1;
        let spread = if beside & BESIDE_PLAIN != 0 { 0.0 } else { r[TEXT_ROW_SPREAD] };
        if crate::walk::preserving(g.runs[run].ws_mode) {
            return Some((to, self.advance(g, r, end, to, spread)));
        }
        (!self.removes(g, run, end)).then(|| (to, self.space(g, r, spread)))
    }
    // What of its run's places `a..b` is in that white space before the piece `i`, or (`after`) after it, where that is of another
    // bidi level than the piece — a run of its own, wherever the line's order put it (`TEXT_ROW_SPACES`): from where to where
    // along the line.
    fn turned_space(&self, g: &TextView, i: usize, after: bool, a: u32, b: u32) -> Option<[f64; 2]> {
        let r = &g.rows[i];
        let level = r[if after { 15 } else { 14 }];
        // (…one between two pieces of a run the second's, but where it went with the first)
        let last = i.checked_sub(1).map(|k| &g.rows[k]).filter(|q| r[11] > 0.0 && q[0] == r[0]);
        let others = if after { g.rows.get(i + 1).is_some_and(|q| q[11] > 0.0 && q[0] == r[0]) } else { last.is_some_and(|q| q[15] == q[13]) };
        if level == r[13] || others {
            return None;
        }
        let (from, to, width) = if after {
            let (to, width) = self.white_after(g, i)?;
            (r[2] as u32, to, width)
        } else {
            let (from, width) = self.white_before(g, i)?;
            (from, r[1] as u32, width)
        };
        // (…a caret at the end the text is at is that text's)
        let caret = a == b && (from..=to).contains(&a) && a != if after { from } else { to };
        let (a, b) = (a.clamp(from, to), b.clamp(from, to));
        if a == b && !caret {
            return None;
        }
        // (…a collapsed run of it one space, its first character)
        let preserve = crate::walk::preserving(g.runs[r[0] as usize].ws_mode);
        let along = |place: u32| if preserve { self.advance(g, r, from, place, r[TEXT_ROW_SPREAD]) } else if place > from { width } else { 0.0 };
        let left = r[3] + r[TEXT_ROW_SPACES + usize::from(after)];
        let [start, end] = [a, b].map(|place| left + if level % 2.0 == 1.0 { width - along(place) } else { along(place) });
        (caret || start != end).then(|| [start.min(end), start.max(end)])
    }
    // The white space the line of the piece `i` renders before it and after it, a row of its run as the piece's — what is between
    // two pieces of a run told of once: the first's, or, where it is of another bidi level than that, the second's.
    pub(crate) fn whites_beside(&self, g: &TextView, i: usize) -> [Option<TextRow>; 2] {
        let r = &g.rows[i];
        if r[1] == r[2] {
            return [None, None];
        }
        let told = r[11] > 0.0 && i.checked_sub(1).is_some_and(|k| g.rows[k][0] == r[0] && g.rows[k][15] == g.rows[k][13]);
        [false, true].map(|after| {
            let (from, to) = if after { self.white_after(g, i).map(|(to, _)| (r[2] as u32, to)) } else { self.white_before(g, i).filter(|_| !told).map(|(from, _)| (from, r[1] as u32)) }?;
            let [left, right] = if r[if after { 15 } else { 14 }] == r[13] { self.piece_rect(g, i, from, to) } else { self.turned_space(g, i, after, from, to) }?;
            let mut white = *r;
            [white[1], white[2], white[3], white[6]] = [f64::from(from), f64::from(to), left, right - left];
            (right > left).then_some(white)
        })
    }
    // …whether white space the run starts with only continues a run collapsed in the text before it, past the edges of the
    // inline boxes and the out-of-flow boxes and floats between them, which it collapses through (CSS Text 3 §4.1.1).
    fn space_went_before(&self, g: &TextView, run: usize) -> bool {
        let before = g.runs[..run].iter().zip(&g.texts[..run]).rev().find(|(r, _)| !matches!(r.kind, RUN_OPEN | RUN_CLOSE | RUN_OOF | RUN_FLOAT));
        before.is_some_and(|(r, text)| {
            // (…or in a ruby's base, whose text the ruby has)
            matches!(r.kind, RUN_TEXT | RUN_ATOMIC) && !crate::walk::preserving(r.ws_mode) && text.as_deref().and_then(|t| t.last()).is_some_and(|&u| crate::rendered::is_collapsible_ws(u))
        })
    }
    // …and where in the piece a place in that reach is, from its left edge (`across`): from its start — in a collapsed run,
    // on its one space's far side but before its first character.
    fn place_x(&self, g: &TextView, r: &TextRow, reach: &Reach, at: u32) -> f64 {
        place_in_piece(r, reach, at, |from, to| self.advance(g, r, from, to, justify_from(r, from)))
    }

    // How far the piece `r` draws from its start to its run's offset `to` — past its end, over the run's text on — at its
    // spacing and from its pen, which a tab's stop is counted from…
    fn pen_to(&self, g: &TextView, r: &TextRow, to: u32) -> f64 {
        self.advance(g, r, r[1] as u32, to, r[7])
    }
    // …the pen at its run's offset `at`, where `text`, the run's from there on, has a tab to ask it — in the piece, in the white
    // space after it, or in that before it, which starts where the row says (of a piece that reads right to left, it doesn't:
    // from its own pen)…
    fn pen_at(&self, g: &TextView, r: &TextRow, at: u32, text: &[u16]) -> f64 {
        let start = r[1] as u32;
        if at == start || !text.contains(&0x09) {
            return r[8];
        }
        let white = (0..start).rev().take_while(|&k| self.leaves_out(g, r[0] as usize, k)).last().filter(|&white| at < start && white <= at);
        let (pen, from) = white.map_or((r[8], start), |white| (r[8] + if r[13] % 2.0 == 0.0 { r[TEXT_ROW_SPACES] } else { 0.0 }, white));
        let before = g.text_of(r).get(from as usize..at as usize).unwrap_or(&[]);
        pen + g.run_of(r).map_or(0.0, |ri| width_from(ri, pen, before))
    }
    // …and how far it moves over the run's text from `from` to `to`, its line adding `justify` to each space there.
    fn advance(&self, g: &TextView, r: &TextRow, from: u32, to: u32, justify: f64) -> f64 {
        let text = g.text_of(r).get(from as usize..to as usize).unwrap_or(&[]);
        let spaces = if justify == 0.0 { 0 } else { text.iter().filter(|&&u| matches!(u, 0x20 | 0xA0 | 0x09)).count() };
        g.run_of(r).map_or(0.0, |ri| width_from(ri, self.pen_at(g, r, from, text), text) + justify * spaces as f64)
    }
    // …and to each unit on the way there, `from` first — a surrogate pair's two moved past together.
    fn pen_stops(&self, g: &TextView, r: &TextRow, from: u32, to: u32) -> Vec<f64> {
        let text = g.text_of(r).get(from as usize..to as usize).unwrap_or(&[]);
        let from_pen = self.pen_at(g, r, from, text);
        let steps = g.run_of(r).and_then(|ri| crate::font::with_font(ri.font, |fm| fm.pen_steps(text, ri.size, ri.ls, ri.ws, justify_from(r, from), from_pen, ri.tab_px, ri.tab_min))).unwrap_or_default();
        let mut pen = 0.0;
        let mut stops = vec![pen];
        for (c, step) in char::decode_utf16(text.iter().copied()).zip(steps.chunks(3)) {
            pen += step[1];
            stops.extend(std::iter::repeat_n(pen, c.map_or(1, char::len_utf16)));
        }
        stops
    }

    // …and how far one space its line adds `justify` to moves it: what a collapsible run of white space renders as.
    fn space(&self, g: &TextView, r: &TextRow, justify: f64) -> f64 {
        g.run_of(r).map_or(0.0, |ri| width_from(ri, r[8], &[0x20]) + justify)
    }

    // The viewport point where what the box `owner` holds is in the document.
    pub(crate) fn point_in(&self, owner: NodeId, x: f64, y: f64) -> Option<[f64; 2]> {
        self.frame_of(Some(owner)).point(x, y)
    }
    // What moves the box a piece starting at the run's offset `start` is in from the document into the viewport…
    fn row_frame(&self, mark: &PaintMark, start: u32) -> Frame {
        self.frame_of(self.row_box(mark, start))
    }
    fn row_box(&self, mark: &PaintMark, start: u32) -> Option<NodeId> {
        mark.owners.iter().rev().find(|&&(o, _)| o <= start).and_then(|&(_, nid)| NodeId::from_i64(nid as i64)).and_then(|owner| self.box_owner(owner))
    }
    // …that of the box `owner`'s text moves with (`box_owner`): the shift of what that box HOLDS — its own scroll too, a
    // textarea's or a scroller's text being its content — then its transforms.
    fn frame(&self, owner: NodeId) -> Frame {
        self.frame_of(self.box_owner(owner))
    }
    fn frame_of(&self, owner: Option<NodeId>) -> Frame {
        match owner {
            Some(o) => Frame { shift: crate::geometry::shift_below(self, o), chain: crate::geometry::transform_chain(self, o) },
            None => Frame { shift: [0.0; 2], chain: None },
        }
    }

    // How much of each text is on a first line a `::first-line` styles.
    pub(crate) fn first_line_ends(&self, g: &TextView) -> FxHashMap<NodeId, usize> {
        let mut ends = FxHashMap::default();
        for r in g.rows.iter().filter(|r| r[10] as u8 & crate::layout::ON_FIRST_LINE != 0) {
            let Some(mark) = g.mark(r[0] as usize) else { continue };
            let [from, to] = [r[1] as u32, r[2] as u32];
            for (k, s) in mark.sources.iter().enumerate() {
                let past = mark.sources.get(k + 1).map_or(to, |next| next.offset.min(to));
                if past > s.offset.max(from) {
                    let end = ends.entry(s.node).or_default();
                    *end = self.source_offset(s, past - s.offset).max(*end as u32) as usize;
                }
            }
        }
        ends
    }

    // The offset in what the run holds of a source's node of its `offset`: past what the walk took out before it.
    fn source_local(&self, source: &Source, offset: u32) -> u32 {
        let start = source.start;
        let taken_from = match self.get(source.node).filter(|n| n.kind == NodeKind::Text && stripping(source.flags)) {
            Some(n) => n.data.iter().take(offset as usize).skip(start as usize).filter(|&&u| !taken(source.flags, u)).count() as u32,
            None => offset - start,
        };
        source.cased_from.as_ref().map_or(taken_from, |from| from.partition_point(|&at| at < taken_from) as u32)
    }

    // The middle of the line next above (below, without `up`) the caret whose middle is at `mid` among the text `root`
    // holds, in the viewport — the nearest line wholly past that, as a caret's box can run past its own line
    // (a 16px font's on a 20px line) — where a caret moving a line from there goes; none past its first (last) line. No
    // piece of the caret's own line, `own`, which may be all past the middle of an image on it, and no other row of the flex
    // or grid container it is in a row of (Chrome, and Firefox in a flex container).
    fn line_over(&self, g: &TextView, root: NodeId, mid: f64, up: bool, own: &OwnLine) -> Option<f64> {
        // (…the nearest that a caret goes on: asked of the nearest alone, then of each where that is none)
        let offers = |node: NodeId| self.lines_offer(root, node);
        let (line, node) = self.nearest_line(g, root, mid, up, own, |_| true)?;
        if offers(node) { Some(line) } else { self.nearest_line(g, root, mid, up, own, offers).map(|(line, _)| line) }
    }
    // …the middle of the nearest that `offers` a caret a place, and the node it is of.
    fn nearest_line(&self, g: &TextView, root: NodeId, mid: f64, up: bool, own: &OwnLine, offers: impl Fn(NodeId) -> bool) -> Option<(f64, NodeId)> {
        let mut best: Option<(f64, (f64, NodeId))> = None;
        let nearer = |best: &Option<(f64, (f64, NodeId))>, gap: f64| gap > 0.0 && best.is_none_or(|(d, _)| gap < d);
        let wm = own.wm;
        let within = |node: NodeId| own.nest.as_ref().is_none_or(|nest| nest.of(self, root, node));
        for (k, r) in g.rows.iter().enumerate() {
            if r[1] == r[2] || own.pieces.contains(&k) {
                continue;
            }
            let Some(mark) = g.mark(r[0] as usize) else { continue };
            let Some(node) = source_at(&mark.sources, r[1] as u32).map(|s| s.node).filter(|&n| within(n) && self.lines_hold(root, n)) else { continue };
            let [_, line_top, _, line_h] = logical_rect(wm, self.row_frame(mark, r[1] as u32).rect(text_row_rect(r, [r[3], r[4], r[6], r[9]])));
            let line_bottom = line_top + line_h;
            let gap = if up { mid - line_bottom } else { line_top - mid };
            if nearer(&best, gap) && offers(node) {
                best = Some((gap, ((line_top + line_bottom) / 2.0, node)));
            }
        }
        // (…an empty line one too)
        for b in g.blanks().iter().filter(|b| within(b.holder) && self.holds_blank(root, b) && !own.row.is_some_and(|row| b.beside_row(row))) {
            let [_, line_top, _, line_h] = logical_rect(wm, self.frame(b.owner).rect(b.line_rect()));
            let gap = if up { mid - (line_top + line_h) } else { line_top - mid };
            // (…not one beside the caret, that starts and ends with it: a small image next to a tall field in a flex row)
            let level = if up { line_top >= own.top } else { line_top + line_h <= own.bottom };
            if nearer(&best, gap) && !level && offers(b.holder) {
                best = Some((gap, (line_top + line_h / 2.0, b.holder)));
            }
        }
        best.map(|(_, line)| line)
    }
    // …and of the last line within `page` of it, the next one at least: none where the text ends a line or more before that.
    fn page_over(&self, g: &TextView, root: NodeId, mid: f64, up: bool, own: &OwnLine, page: f64) -> Option<f64> {
        let (mut from, mut line) = (mid, self.line_over(g, root, mid, up, own)?);
        loop {
            match self.line_over(g, root, line, up, own) {
                Some(next) if (next - mid).abs() <= page => (from, line) = (line, next),
                None if (line - mid).abs() + (line - from).abs() <= page => return None,
                _ => return Some(line),
            }
        }
    }

    // Home / End: the first (last, with `end`) place of the line the caret at (`node`, `offset`) is on — the line a wrap
    // ends there, with `upstream` (`caret_piece`) — among the text `root` holds: its first piece's start (before a
    // preserved run's leading white space); its last's end and the white space a wrap leaves hanging after it
    // (`line_end_place`); then past the atoms beside it on the line (`past_atoms`), and out of what `root`'s editing does
    // not reach (`editable_place`). An empty line's own places; past the atoms beside a caret on no piece. With whether
    // the place is where a wrap ends the line, the next line's start too: the caret is at the end of this one.
    pub(crate) fn line_edge(&self, g: &TextView, root: NodeId, node: NodeId, offset: u32, upstream: bool, end: bool) -> Option<((NodeId, u32), bool)> {
        let (node, offset) = self.on_line(g, node, offset, upstream);
        // (…but past an atom laid out as a block, before one of the line after it, on that)
        if let Some((b, _)) = blank_at(g, (node, offset), upstream).filter(|(b, _)| upstream || !self.atom_after(b, (node, offset))) {
            return Some((b.edge(end), self.ends_blank(g, b, b.edge(end))));
        }
        let Some(i) = self.caret_piece(g, node, offset, upstream) else {
            // (…a caret in text no line holds — white space between blocks — on the next text a line does: Chrome takes
            // a place nothing renders to the next one there is)
            let n = self.get(node)?;
            if n.kind == NodeKind::Text {
                // (…the text before it where none follows: white space ending the host)
                let (text, at) = match self.adjacent_text(g, root, node, true) {
                    Some(next) => {
                        let j = g.pieces_of(next).next()?;
                        self.run_place(g, g.rows[j][0] as usize, g.rows[j][1] as u32)?
                    }
                    None => {
                        let j = g.pieces_of(self.adjacent_text(g, root, node, false)?).last()?;
                        self.run_place(g, g.rows[j][0] as usize, g.rows[j][2] as u32)?
                    }
                };
                return self.line_edge(g, root, text, at, false, end);
            }
            // (…a caret between an element's children: on the line of the text there, or past the atoms beside it)
            if n.kind != NodeKind::Element {
                return None;
            }
            return match self.text_on_line(g, root, (node, offset), upstream, end) {
                Ok((text, at)) => self.line_edge(g, root, text, at, false, end),
                Err(past) => Some((self.editable_place(root, past, end), false)),
            };
        };
        let held = |&j: &usize| {
            let r = &g.rows[j];
            r[1] != r[2] && g.mark(r[0] as usize).and_then(|m| source_at(&m.sources, r[1] as u32)).is_some_and(|s| self.holds(root, s.node))
        };
        // (…the line's first piece or its last in LOGICAL order, its rows' — the start of a line is where its text starts,
        // wherever a reordering put that)
        let (rows, mut line) = (g.rows, g.line_of(i).filter(held));
        let k = if end { line.last() } else { line.next() }?;
        let r = &rows[k];
        let place = if end {
            let (run, to, _) = self.line_end_place(g, k);
            self.run_place(g, run, to)?
        } else {
            let reach = self.reach(g, k);
            self.run_place(g, r[0] as usize, if reach.preserve { reach.from } else { r[1] as u32 })?
        };
        let wrapped = end && r[12] != 0.0;
        let past = self.past_atoms(g, root, place, end, Some((r[4], r[4] + r[9])), wrapped);
        // (…on with the text past those: a line's pieces go on from one of its atoms to the next)
        let on = |text: NodeId, at: u32| self.caret_piece(g, text, at, false).is_some_and(|i| if end { i > k } else { i < k });
        if let Some((text, at)) = past.text.filter(|&(text, at)| !wrapped && self.holds(root, text) && on(text, at)) {
            return on_deep_stack(|| self.line_edge(g, root, text, at, false, end));
        }
        Some((self.editable_place(root, past.place, end), wrapped && (past.place == place || past.hung)))
    }
    // Whether a soft wrap ends the line the caret at (`node`, `offset`) is on — the next line is of its paragraph, which
    // only a `<br>`, a preserved newline or its block's end ends (`Selection.modify` by a paragraph).
    pub(crate) fn line_wraps(&self, g: &TextView, node: NodeId, offset: u32) -> bool {
        self.caret_piece(g, node, offset, false).is_some_and(|i| g.rows[i][12] != 0.0)
    }
    // The place in the text on the line of a caret between an element's children: that either side of it, else past the atoms
    // beside it on their line, on from it (`end`) or back — or the place past those, where no text is on it.
    fn text_on_line(&self, g: &TextView, root: NodeId, (node, offset): (NodeId, u32), upstream: bool, end: bool) -> Result<(NodeId, u32), (NodeId, u32)> {
        let children = self.get(node).map_or(&[][..], |n| &n.children);
        let after = children.get(offset as usize).map(|&c| (c, 0));
        let before = (offset as usize).checked_sub(1).and_then(|k| children.get(k)).map(|&c| (c, self.get(c).map_or(0, |d| d.data.len() as u32)));
        let drawn = |&(text, at): &(NodeId, u32)| self.get(text).is_some_and(|d| d.kind == NodeKind::Text) && self.caret_piece(g, text, at, false).is_some();
        let atom = |&(c, _): &(NodeId, u32)| crate::rendered::is_atomic_inline(self, c) || self.get(c).is_some_and(|n| crate::caret::caret_void(self, n));
        // (…text whose first white space ends the line of the atom before it starts on the next)
        let hung = |&(c, _): &(NodeId, u32)| before.as_ref().is_some_and(atom) && self.get(c).is_some_and(starts_white) && {
            let row = g.pieces_of(c).map(|i| &g.rows[i]).find(|r| r[1] != r[2]);
            let above = before.and_then(|(c, _)| crate::geometry::laid(self, self.get(c)?));
            row.zip(above).is_some_and(|(r, b)| r[4] + r[9] / 2.0 >= b.y + b.h)
        };
        if let Some(text) = [after.filter(|text| !hung(text)), before].into_iter().flatten().find(drawn) {
            return Ok(text);
        }
        // (…a caret where a line of atoms wraps on the later line, but `upstream`; one before text that no line shows there on
        // that of the atom before it)
        let inward = after.is_some_and(|(c, _)| self.is_element(c));
        let band = if upstream || !inward { before } else { after }.filter(atom);
        let band = band.and_then(|(c, _)| crate::geometry::laid(self, self.get(c)?)).map(|b| (b.y, b.y + b.h));
        let past = self.past_atoms(g, root, (node, offset), end, band, false);
        past.text.filter(|text| drawn(text) || blank_at(g, *text, false).is_some()).ok_or(past.place)
    }
    // The first text after `node` in tree order — before it, without `forward` — in `root`, that a line holds.
    fn adjacent_text(&self, g: &TextView, root: NodeId, node: NodeId, forward: bool) -> Option<NodeId> {
        let mut at = node;
        loop {
            let n = self.get(at)?;
            let inward = if forward { n.children.first() } else { n.children.last() };
            at = match inward {
                Some(&c) if at != node => c,
                _ => loop {
                    if at == root {
                        return None;
                    }
                    let parent = self.parent_of(at)?;
                    let k = self.child_index(at);
                    let sibling = if forward { self.get(parent)?.children.get(k + 1) } else { k.checked_sub(1).and_then(|k| self.get(parent)?.children.get(k)) };
                    match sibling {
                        Some(&s) => break s,
                        None => at = parent,
                    }
                },
            };
            if g.by_node.contains_key(&at) {
                return Some(at);
            }
        }
    }
    // …past the atoms beside the place on its line: the images, controls, `<svg>`s the DOM holds going on (back) from it —
    // across inline elements' edges and text that renders nothing — whose boxes are on the line's band `band` (the first
    // one's, where none is given), and into an inline-block there to its own text's end (start); stopping at text that
    // renders, a `<br>`, a block, or `root`'s edge (Chrome: End on `aaa<img>` is after the image, Home on `<img>aaa`
    // before it, End on `aaa <span style="display:inline-block">X Y</span>` after its `Y`). Past an atom a `wrapped` line
    // ends with, the white space the wrap hangs too, its first character — with whether it went there (Chrome: End on
    // `bbbb <img> cccc` wrapped after the image is past the space before `cccc`) — and with the place in the text that stops
    // it, the near side of it, where that is on the band too.
    fn past_atoms(&self, g: &TextView, root: NodeId, place: (NodeId, u32), end: bool, mut band: Option<(f64, f64)>, wrapped: bool) -> PastAtoms {
        let stay = PastAtoms { place, hung: false, text: None };
        let Some(n) = self.get(place.0) else { return stay };
        let (mut parent, mut index) = match n.kind {
            NodeKind::Element => (place.0, place.1 as usize),
            // (…from text only where all of it on that side is white space: nothing but a space between it and an atom)
            _ if !(if end { &n.data[(place.1 as usize).min(n.data.len())..] } else { &n.data[..(place.1 as usize).min(n.data.len())] }).iter().all(|&u| crate::rendered::is_collapsible_ws(u)) => {
                return stay;
            }
            _ => match n.parent {
                Some(p) => (p, self.child_index(place.0) + usize::from(end)),
                None => return stay,
            },
        };
        let (mut out, mut atom, mut text) = (place, false, None);
        loop {
            let Some(p) = self.get(parent) else { break };
            let child = if end { p.children.get(index) } else { index.checked_sub(1).and_then(|k| p.children.get(k)) };
            let Some(&c) = child else {
                // (…out of an inline element's edge)
                match p.parent.filter(|_| parent != root && (crate::rendered::is_inline_level(self, parent) != Some(false) || !crate::rendered::generates_box(self, parent))) {
                    Some(up) => (index, parent) = (self.child_index(parent) + usize::from(end), up),
                    None => break,
                }
                continue;
            };
            let Some(cn) = self.get(c) else { break };
            let step = if end { index + 1 } else { index - 1 };
            match cn.kind {
                NodeKind::Text if g.by_node.contains_key(&c) => {
                    if wrapped && atom && cn.data.first().is_some_and(|&u| crate::rendered::is_collapsible_ws(u)) {
                        return PastAtoms { place: (c, 1), hung: true, text: None };
                    }
                    let mut pieces = g.pieces_of(c).filter(|&i| g.rows[i][1] != g.rows[i][2]);
                    let near = if end { pieces.next() } else { pieces.last() };
                    // (…past white space alone between two atoms, or after the line's last: to the far side of what of it the
                    // text keeps, up to the newline that ends the line)
                    if near.is_none() && !wrapped {
                        let on_band = |r: &&TextRow| band.is_none_or(|(top, bottom)| r[4] < bottom && r[4] + r[9] > top);
                        let mut kept = g.spaces_of(c).map(|i| &g.spaces[i].1);
                        if let Some(r) = if end { kept.next() } else { kept.last() }.filter(on_band) {
                            let places = self.places_kept(g, r);
                            out = if end { places.last() } else { places.first() }.map_or(out, |&(place, _)| place);
                        }
                        if !crate::rendered::collapses_white_space(self, cn.parent) && cn.data.contains(&0x0A) {
                            break;
                        }
                        index = step;
                        continue;
                    }
                    text = match band {
                        Some((top, bottom)) => near.filter(|&i| g.rows[i][4] < bottom && g.rows[i][4] + g.rows[i][9] > top).and_then(|i| self.line_side(g, i, !end)),
                        None => Some((c, if end { 0 } else { cn.data.len() as u32 })),
                    };
                    break;
                }
                // (…and past a float, which is on no line)
                NodeKind::Element if crate::rendered::leaves_flow(self, c) => index = step,
                NodeKind::Element if cn.local_name.as_ref() == "br" || crate::rendered::is_block_level(self, c) => break,
                NodeKind::Element if crate::caret::CARET_VOID_TAGS.contains(&&*cn.local_name) || crate::rendered::is_atomic_inline(self, c) => {
                    // (…one not rendered is passed over; one on another line stops it)
                    if let Some(b) = crate::geometry::laid(self, cn) {
                        let (top, bottom) = *band.get_or_insert((b.y, b.y + b.h));
                        if b.y >= bottom || b.y + b.h <= top {
                            break;
                        }
                        // (…past a replaced element or a control; into an inline-block, to its own text's edge — or its box's)
                        let edge = if crate::caret::CARET_VOID_TAGS.contains(&&*cn.local_name) || matches!(cn.local_name.as_ref(), "select" | "textarea") {
                            Some((parent, step as u32))
                        } else {
                            self.inner_edge(g, c, end).or_else(|| self.box_edge(c, end))
                        };
                        let Some(edge) = edge else { break };
                        out = edge;
                        atom = true;
                    }
                    index = step;
                }
                NodeKind::Element => (parent, index) = (c, if end { 0 } else { cn.children.len() }),
                _ => index = step,
            }
        }
        PastAtoms { place: out, hung: false, text }
    }
    // …an inline-block's own edge where no text of its own has one: inside it, at its end (start) — an inline-block it
    // ends (starts) with its own — and none where a `<br>` ends it, which the caret stays before (Chrome: SPAN@0 in an
    // empty one, SPAN@1 after its only image).
    fn box_edge(&self, block: NodeId, end: bool) -> Option<(NodeId, u32)> {
        let n = self.get(block)?;
        let kid = if end { n.children.last() } else { n.children.first() };
        match kid.and_then(|&k| self.get(k).map(|d| (k, d))) {
            None => Some((block, 0)),
            Some((_, d)) if d.kind == NodeKind::Element && d.local_name.as_ref() == "br" => None,
            Some((k, d)) if d.kind == NodeKind::Element && crate::rendered::is_atomic_inline(self, k) && !crate::caret::CARET_VOID_TAGS.contains(&&*d.local_name) => {
                on_deep_stack(|| self.box_edge(k, end))
            }
            _ => Some((block, if end { n.children.len() as u32 } else { 0 })),
        }
    }
    // …the last (first, without `end`) place of the text an inline-block's own lines hold — none where they hold none.
    fn inner_edge(&self, g: &TextView, block: NodeId, end: bool) -> Option<(NodeId, u32)> {
        let n = self.get(block)?;
        let kids: Box<dyn Iterator<Item = &NodeId>> = if end { Box::new(n.children.iter().rev()) } else { Box::new(n.children.iter()) };
        for &c in kids {
            if g.by_node.contains_key(&c) {
                let pieces: Vec<usize> = g.pieces_of(c).filter(|&j| g.rows[j][1] != g.rows[j][2]).collect();
                let j = if end { pieces.last() } else { pieces.first() };
                if let Some(&j) = j {
                    let r = &g.rows[j];
                    return self.run_place(g, r[0] as usize, if end { r[2] } else { r[1] } as u32);
                }
            }
            if let Some(place) = self.get(c).filter(|d| d.kind == NodeKind::Element).and_then(|_| on_deep_stack(|| self.inner_edge(g, c, end))) {
                return Some(place);
            }
        }
        None
    }
    // …and out of what `root`'s editing does not reach: a place inside an element its editing host's editing stops at
    // (`contenteditable=false`) the place before it — after it, with `end` — in its parent (Chrome: Home on a line a
    // non-editable chip opens is before the chip). Where `root` is not editable, the place.
    fn editable_place(&self, root: NodeId, place: (NodeId, u32), end: bool) -> (NodeId, u32) {
        if self.editing_host(root).is_none() {
            return place;
        }
        let mut out = place;
        let mut at = place.0;
        while at != root {
            let Some(parent) = self.parent_of(at) else { break };
            if self.get(at).is_some_and(|n| n.kind == NodeKind::Element) && self.editing_host(at).is_none() {
                out = (parent, (self.child_index(at) + usize::from(end)) as u32);
            }
            at = parent;
        }
        out
    }

    // Is `node` in `root`'s flat tree, `root` itself included — and in no contents skipped, `root`'s or of what is in it (Chrome
    // and Firefox)?
    fn holds(&self, root: NodeId, node: NodeId) -> bool {
        let skipping = self.content_visibility.may_skip();
        let mut at = Some(node);
        while let Some(n) = at.filter(|&n| n != root) {
            at = crate::geometry::flat_parent(self, n).filter(|&p| !skipping || !crate::rendered::skips(self, p));
        }
        at.is_some()
    }

    // …on a line of its own: no control's in it, whose value is on lines of the control's.
    fn lines_hold(&self, root: NodeId, node: NodeId) -> bool {
        (node == root || !self.get(node).is_some_and(crate::caret::holds_value)) && self.holds(root, node)
    }

    // The non-editable island in the editing host `root` that `id` is, or is in.
    fn island_in(&self, root: NodeId, id: NodeId) -> Option<NodeId> {
        let host = self.editing_host(root)?;
        let holder = if self.is_element(id) { id } else { self.parent_of(id)? };
        if self.editing_host(holder) == Some(host) {
            return None;
        }
        std::iter::successors(Some(holder), |&n| self.parent_of(n)).take_while(|&n| n != root).filter(|&n| self.editing_host(n) != Some(host)).last()
    }
    // Whether a caret in `root` has a place on the lines of `node`: none of a non-editable island's laid out as a block, a flex
    // or grid item (Chrome, Firefox).
    fn lines_offer(&self, root: NodeId, node: NodeId) -> bool {
        self.island_in(root, node).is_none_or(|island| crate::rendered::is_inline_level(self, island) == Some(true) || !crate::rendered::generates_box(self, island))
    }

    // Whether the empty line `b` is one of `root`'s: none a box skips, nor one level with text of another box there, which has
    // the line.
    fn holds_blank(&self, root: NodeId, b: &Blank) -> bool {
        self.lines_hold(root, b.holder) && !crate::rendered::skips(self, b.holder) && !b.beside.iter().any(|&text| self.holds(root, text))
    }

    // The element a run of `owner`'s moves with: `owner`, or the nearest flat-tree ancestor that carries what is in it (a
    // box-less one's text is laid out in its parent's line, and so is an inline box's).
    fn box_owner(&self, owner: NodeId) -> Option<NodeId> {
        let mut at = Some(owner);
        while let Some(n) = at {
            if crate::geometry::carries(self, n) {
                return Some(n);
            }
            at = crate::geometry::flat_parent(self, n);
        }
        None
    }

    // The offset in a source's node of the `local`th unit of what the run holds of it: in a text node's data, past what
    // the walk took out of it before then; in a control's value, the same.
    fn source_offset(&self, source: &Source, local: u32) -> u32 {
        let start = source.start;
        let local = source.cased_from.as_ref().map_or(local, |from| from[from.len().min(local as usize + 1) - 1]);
        let Some(n) = self.get(source.node).filter(|n| n.kind == NodeKind::Text && stripping(source.flags)) else { return start + local };
        let mut kept = 0;
        for (i, &u) in n.data.iter().enumerate().skip(start as usize) {
            if taken(source.flags, u) {
                continue;
            }
            if kept == local {
                return i as u32;
            }
            kept += 1;
        }
        source.end.min(n.data.len() as u32)
    }
}

// Whether the walk took anything out of a source's text node (`walk::Source`)…
fn stripping(flags: u8) -> bool {
    flags & CONTROL_VALUE == 0 && flags & (STRIPPED_CR_FF | STRIPPED_SHY) != 0
}
// …and whether it took the unit `u` out: a preserved CR or FF, or a soft hyphen under `hyphens: none`.
fn taken(flags: u8, u: u16) -> bool {
    (flags & STRIPPED_CR_FF != 0 && (u == 0x0D || u == 0x0C)) || (flags & STRIPPED_SHY != 0 && u == 0xAD)
}

// The places of a run a piece holds (`RealmArena::reach`): from `from` to `to`, the white space `before` and `after` its
// characters as wide as the line renders it.
struct Reach {
    from: u32,
    to: u32,
    before: f64,
    after: f64,
    preserve: bool,
}

// What takes a box from the document into the viewport: its scroll shift, then its transforms (None for none).
struct Frame {
    shift: [f64; 2],
    chain: Option<crate::geometry::M4>,
}
impl Frame {
    // A rect of the document as the viewport sees it — a transformed one as the box its quad occupies.
    fn rect(&self, [x, y, w, h]: [f64; 4]) -> [f64; 4] {
        let shifted = [x - self.shift[0], y - self.shift[1], w, h];
        match &self.chain {
            Some(m) => crate::geometry::transformed_rect(m, shifted),
            None => shifted,
        }
    }
    // …and a point of the viewport where it is in the document: none where a transform flattens the box.
    fn point(&self, x: f64, y: f64) -> Option<[f64; 2]> {
        let [px, py] = match &self.chain {
            Some(m) => crate::geometry::project(&crate::geometry::inverse_homography(m)?, x, y)?,
            None => [x, y],
        };
        Some([px + self.shift[0], py + self.shift[1]])
    }
}

// The writing mode of the lines a caret in `node` moves over, `x` and `y` along and across them, the next one further across
// (`logical_rect`, `physical_vec`): that of the element it is in, whatever its editing host's (Chrome, Firefox).
pub(crate) fn lines_wm(arena: &RealmArena, node: NodeId) -> u8 {
    let element = if arena.is_element(node) { Some(node) } else { arena.parent_of(node) };
    element.and_then(|e| crate::style::primary_style(arena, e)).map_or(WM_HORIZONTAL_TB, |s| wm_of(&s))
}

// A viewport point as the pieces of a text see it (`row_frame`), one after another: taken back once for those in one box.
struct RowPoint<'a> {
    arena: &'a RealmArena,
    at: [f64; 2],
    last: Option<(Option<NodeId>, Option<[f64; 2]>)>,
}
impl RowPoint<'_> {
    fn in_row(&mut self, mark: &PaintMark, r: &TextRow) -> Option<[f64; 2]> {
        let holder = self.arena.row_box(mark, r[1] as u32);
        let point = match self.last {
            Some((last, point)) if last == holder => point,
            _ => self.arena.frame_of(holder).point(self.at[0], self.at[1]),
        };
        self.last = Some((holder, point));
        point.map(|p| text_row_point(r, p))
    }
}

// The source the run's offset `at` is in: the last that starts at or before it.
fn source_at(sources: &[Source], at: u32) -> Option<&Source> {
    sources.iter().rev().find(|s| s.offset <= at)
}
// …and the box the place `at` of a run is written in.
fn owner_at(mark: &PaintMark, at: u32) -> Option<NodeId> {
    mark.owners.iter().rev().find(|&&(o, _)| o <= at).and_then(|&(_, nid)| NodeId::from_i64(nid as i64))
}

pub(crate) fn install(scope: &mut v8::PinScope<'_, '_>, ns: v8::Local<'_, v8::Object>) {
    crate::dom::register(scope, ns, "caretPositionFromPoint", caret_position_from_point);
    crate::dom::register(scope, ns, "caretRect", caret_rect);
    crate::dom::register(scope, ns, "caretMoveKeep", caret_move_keep);
    crate::dom::register(scope, ns, "caretMoveForget", caret_move_forget);
    crate::dom::register(scope, ns, "selectionModifyTarget", selection_modify_target);
}

// What a query of the realm's text asks of its arena and its text geometry (`RealmArena::with_text`), the engine lent to it
// for what a `<use>` shows (svg_geometry.rs `with_instance_styles`).
pub(crate) fn with_text<R>(scope: &mut v8::PinScope<'_, '_>, cid: i32, ask: impl FnOnce(&RealmArena, &TextView) -> R) -> Option<R> {
    let d = crate::dom::dom(scope);
    let prior = d.walk_reuse.get(&cid).and_then(|r| r.last());
    let arena = d.arena.enter_known(cid)?;
    let ask = || arena.with_text(prior, |g| ask(arena, g));
    match d.styles.get(&cid) {
        Some(engine) => crate::svg_geometry::with_instance_styles(engine, ask),
        None => ask(),
    }
}

// The caret position at the viewport point (`x`, `y`) of realm `cid` (`caret_from_point`), in the element a hit there
// lands on — none where it lands on none.
fn caret_at_point(scope: &mut v8::PinScope<'_, '_>, cid: i32, x: f64, y: f64) -> Option<(NodeId, u32)> {
    let hit = crate::hit_test::topmost(scope, cid, x, y)?;
    let n = crate::dom::realm(scope, cid).get(hit)?;
    // (…its start: Chrome, and Firefox where it holds nothing for where it can't be shown)
    if n.is_html_named("canvas") {
        return Some((hit, 0));
    }
    if crate::svg_geometry::is_svg(n) {
        let place = crate::svg_geometry::measured_in(scope, cid, |arena| crate::svg_text::place_at(arena, hit, [x, y]));
        if place.is_some() {
            return place;
        }
    }
    let place = caret_in(scope, cid, x, y, hit);
    let arena = crate::dom::realm(scope, cid);
    // (…of a control that takes no text, the place before it: Chrome — Firefox's in it, at an offset in what it is made of)
    let button = arena.get(place.0).filter(|n| n.is_html_named("select") || n.is_html_named("input") && !n.input_has(crate::input_types::SELECT));
    Some(button.and_then(|n| n.parent).map_or(place, |parent| (parent, arena.child_index(place.0) as u32)))
}
// …in the element `hit` there.
pub(crate) fn caret_in(scope: &mut v8::PinScope<'_, '_>, cid: i32, x: f64, y: f64, hit: NodeId) -> (NodeId, u32) {
    with_text(scope, cid, |arena, g| arena.caret_from_point(g, x, y, hit, true)).unwrap_or((hit, 0))
}
// __dom.caretPositionFromPoint(x, y, shadowRoots) -> [node, offset]: CSSOM View's `caretPositionFromPoint` of the calling
// realm's document — the caret position at the viewport point (`caret_at_point`), out of each shadow tree `shadowRoots`
// does not name: before its host, in the host's parent — undefined for a point outside the viewport, or where it lands on
// nothing.
fn caret_position_from_point(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let [x, y] = [0, 1].map(|k| args.get(k).number_value(scope).unwrap_or(f64::NAN));
    let cid = crate::dom::realm_id(scope);
    if !crate::hit_test::inside_viewport(scope, cid, x, y) {
        return;
    }
    let given = v8::Local::<v8::Array>::try_from(args.get(2)).map_or_else(
        |_| Vec::new(),
        |roots| (0..roots.length()).filter_map(|i| roots.get_index(scope, i).and_then(|r| crate::node_handle::nid_of(scope, r))).collect()
    );
    let Some((mut node, mut offset)) = caret_at_point(scope, cid, x, y) else { return };
    let arena = crate::dom::realm(scope, cid);
    loop {
        let root = arena.root_of(node);
        let Some(host) = arena.get(root).and_then(|r| r.host).filter(|_| !given.contains(&root)) else { break };
        let Some(parent) = arena.get(host).and_then(|h| h.parent) else { return };
        (node, offset) = (parent, arena.child_index(host) as u32);
    }
    let node = crate::dom::node_value(scope, Some(node));
    let offset = v8::Integer::new_from_unsigned(scope, offset).into();
    rv.set(v8::Array::new_with_elements(scope, &[node, offset]).into());
}

// __dom.caretRect(nid, offset, upstream) -> [x, y, width, height]: the caret's rect at the place (`caret_rect`), or
// undefined.
fn caret_rect(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(node) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let offset = args.get(1).uint32_value(scope).unwrap_or(0);
    let cid = crate::dom::realm_id(scope);
    if let Some(rect) = caret_rect_of(scope, cid, node, offset, args.get(2).is_true(), false) {
        rv.set(crate::dom::f64_array(scope, &rect).into());
    }
}
// …of realm `cid`'s text as the last layout placed it — `boxed`, where the text has none there, the box of the
// child there or the element (`box_caret_rect`): a caret revealed (scroll_into_view.rs).
pub(crate) fn caret_rect_of(scope: &mut v8::PinScope<'_, '_>, cid: i32, node: NodeId, offset: u32, upstream: bool, boxed: bool) -> Option<[f64; 4]> {
    with_text(scope, cid, |arena, g| {
        arena.caret_rect(g, node, offset, upstream).or_else(|| boxed.then(|| arena.box_caret_rect(g, node, offset)).flatten())
    })
    .flatten()
}

// The empty line a caret at `place` is on, and its left edge there: of two — where a wrap ends one of atoms, or one atom laid
// out as a block comes after another — the later, but the first with `upstream`.
fn blank_at<'a>(g: &TextView<'a>, place: (NodeId, u32), upstream: bool) -> Option<(&'a Blank, f64)> {
    let mut on = g.blanks().iter().filter_map(|b| Some((b, b.caret(place)?)));
    if upstream { on.next() } else { on.last() }
}

// Where the last line-wise move left the caret, and what its place alone does not say: the x a vertical move set out
// from, kept across consecutive ones (Chrome: from `abcd`'s 3rd place to `ef`'s end, then `ghij`'s 3rd), and whether a
// place a wrap ends one line and starts the next is the end of the first — End's (`upstream`; Chrome: End and then Home
// on the wrapped line it was on, not the next). Its caller keeps it once it has set the selection to it
// (`caretMoveKeep`); anything else that sets the selection ends it — another key, a press, a script's (Chrome).
#[derive(Clone, Copy)]
pub(crate) struct CaretMove {
    node: NodeId,
    offset: u32,
    x: Option<f64>,
    upstream: bool,
}

// The realm's kept move, where it is at (`node`, `offset`): the move a line-wise one goes on from.
fn move_from(scope: &mut v8::PinScope<'_, '_>, cid: i32, node: NodeId, offset: u32) -> Option<CaretMove> {
    crate::dom::dom(scope).caret_moves.get(&cid).copied().filter(|m| m.node == node && m.offset == offset)
}

impl RealmArena {
    // Whether `place` on the empty line `line` is on a later line too.
    fn ends_blank(&self, g: &TextView, line: &Blank, place: (NodeId, u32)) -> bool {
        blank_at(g, place, false).is_some_and(|(b, _)| !std::ptr::eq(b, line)) || self.text_after_atom(g, place).is_some()
    }
    // The place at `x` along and `y` across the lines (`lines_wm`) of `root` that a caret at `from` moves to from below
    // (`up`) or above, and whether it is the end of that line and the start of a later one: of an atom laid out as a block
    // the near side; and in a row of flex or grid items it comes into from outside the last item of it, or from above the
    // first, wherever across `x` is (Chrome, Firefox; from below a flex container's first to Firefox).
    fn caret_on_line(&self, g: &TextView, wm: u8, (x, y): (f64, f64), root: NodeId, from: NodeId, up: bool) -> ((NodeId, u32), bool) {
        let to = self.place_on_line(g, wm, (x, y), root, up);
        let (node, at) = to.0;
        // (…of the items it is between, the one on that line)
        let child = |back: bool| self.get(node)?.children.get((at as usize).checked_sub(usize::from(back))?).copied();
        let there = |&id: &NodeId| self.get(id).and_then(|n| crate::geometry::laid(self, n)).is_some_and(|b| {
            let [_, top, _, h] = logical_rect(wm, [b.x, b.y, b.w, b.h]);
            (top..top + h).contains(&y)
        });
        let holder = child(up).filter(there).or_else(|| child(!up).filter(there)).or_else(|| child(up)).unwrap_or(node);
        let mut around: Vec<NodeId> = std::iter::successors(Some(holder), |&n| self.parent_of(n)).take_while(|&n| n != root).collect();
        around.reverse();
        let entered = around.into_iter().find(|&item| self.parent_of(item).is_some_and(|p| crate::rendered::holds_items(self, p) && !self.holds(p, from)));
        entered.and_then(|item| self.end_of_row(g, wm, x, item, up)).unwrap_or(to)
    }
    // …of the row of items `item` is in, where that is not the one come to.
    fn end_of_row(&self, g: &TextView, wm: u8, x: f64, item: NodeId, up: bool) -> Option<((NodeId, u32), bool)> {
        let parent = self.parent_of(item)?;
        let extent = |id: NodeId| {
            let b = crate::geometry::laid(self, self.get(id)?)?;
            let [_, top, _, h] = logical_rect(wm, [b.x, b.y, b.w, b.h]);
            Some((top, top + h))
        };
        let (top, bottom) = extent(item)?;
        let mut row = self.get(parent)?.children.iter().copied().filter(|&n| !crate::rendered::leaves_flow(self, n) && extent(n).is_some_and(|(from, to)| from < bottom && top < to));
        // (…one that shows nothing a caret goes beside passed over)
        let end = |n: NodeId| self.come_into_item(g, wm, x, n, up);
        if up { row.rev().find_map(end) } else { row.find_map(end) }
    }
    // The place at `x` a caret comes to in the item `n` from below (`up`), on its last line, or from above, on its first.
    fn come_into_item(&self, g: &TextView, wm: u8, x: f64, n: NodeId, up: bool) -> Option<((NodeId, u32), bool)> {
        if self.stops_beside(n) {
            // (…after none that may hold content of its own, a `<canvas>`, a video: Chrome, Firefox)
            let holds = up && self.get(n).is_some_and(|d| matches!(&*d.local_name, "audio" | "canvas" | "svg" | "video"));
            return place_beside(self, n, up).filter(|_| !holds && !self.is_island(n)).map(|place| (place, false));
        }
        // (…nor one of islands alone: Chrome, Firefox)
        if self.shows_islands_alone(n) {
            return None;
        }
        let none = OwnLine { wm, pieces: 0..0, row: None, top: f64::INFINITY, bottom: f64::NEG_INFINITY, nest: None };
        let y = self.line_over(g, n, if up { PAST_ALL } else { -PAST_ALL }, up, &none)?;
        Some(self.place_on_line(g, wm, (x, y), n, up))
    }
    // The place at `x` a line up or down from the caret on the line `own`, in `node`, its middle at `middle`: item by item in
    // the flex and grid containers it is in the items of — the next line of its own, else the last (first) of the item before
    // (after) it in the tree, else a line past the container. (Chrome; Firefox in a grid too, where it leaves a flex container
    // for the line past that)
    fn line_past_item(&self, g: &TextView, root: NodeId, (x, middle): (f64, f64), (node, offset): (NodeId, u32), up: bool, mut own: OwnLine) -> Option<((NodeId, u32), bool)> {
        // (…a textarea the text of its value, whatever its `display`)
        let holds_items = |n: NodeId| crate::rendered::holds_items(self, n) && !self.get(n).is_some_and(|d| d.is_html_named("textarea"));
        let item_of = |id: NodeId| std::iter::successors(Some(id), |&n| self.parent_of(n)).take_while(|&n| n != root).find(|&n| self.parent_of(n).is_some_and(holds_items));
        // (…beside items that are atoms, their run one line)
        let mut beside = Some(node).filter(|&n| holds_items(n)).map(|n| (n, offset as usize..offset as usize));
        let mut within = item_of(node);
        let around = std::iter::successors(within, |&n| self.parent_of(n)).take_while(|&n| n != root).filter(|&n| holds_items(n) || self.parent_of(n).is_some_and(holds_items));
        own.nest = (beside.is_some() || within.is_some()).then(|| Nest { around: around.chain([node].into_iter().filter(|&n| holds_items(n))).chain([root]).collect(), innermost: Default::default() });
        while beside.is_some() || within.is_some() {
            let (container, own_items) = match (beside.take(), within) {
                (Some(beside), _) => beside,
                (None, item) => {
                    let item = item?;
                    if let Some(y) = self.line_over(g, item, middle, up, &own) {
                        return Some(self.caret_on_line(g, own.wm, (x, y), item, node, up));
                    }
                    let container = self.parent_of(item)?;
                    let at = self.child_index(item);
                    (container, at..at + 1)
                }
            };
            let items = &self.get(container)?.children;
            let come = |&n: &NodeId| (!crate::rendered::leaves_flow(self, n)).then(|| self.come_into_item(g, own.wm, x, n, up)).flatten();
            let own_atom = |&&n: &&NodeId| own_items.is_empty() && (self.stops_beside(n) || !self.is_element(n));
            let next = if up { items[..own_items.start].iter().rev().skip_while(own_atom).find_map(come) } else { items[own_items.end..].iter().skip_while(own_atom).find_map(come) };
            if next.is_some() {
                return next;
            }
            // (…its lines none past it)
            if container == root {
                return None;
            }
            within = item_of(container);
        }
        self.line_over(g, root, middle, up, &own).map(|y| self.caret_on_line(g, own.wm, (x, y), root, node, up))
    }
    fn place_on_line(&self, g: &TextView, wm: u8, (x, y): (f64, f64), root: NodeId, up: bool) -> ((NodeId, u32), bool) {
        let [px, py] = physical_vec(wm, [x, y]);
        let place = self.caret_from_point(g, px, py, root, false);
        let there = |b: &&Blank| {
            let [_, top, _, h] = logical_rect(wm, self.frame(b.owner).rect(b.line_rect()));
            b.caret(place).is_some() && off_band(y, top, h) == 0.0
        };
        let Some(line) = g.blanks().iter().find(there) else {
            let place = self.place_among_atoms(g, (px, py), root, place, up).unwrap_or(place);
            return (place, self.ends_wrapped(g, place, y, wm));
        };
        let across = self.frame(line.owner).point(px, py).map_or(x, |p| text_row_point(&line.line, p)[0]);
        let place = line.come_to(self, across, up).unwrap_or(place);
        (place, self.ends_blank(g, line, place))
    }
    // The piece a caret at `place` is on, and the one whose line a wrap ends there where that starts the next.
    fn pieces_at(&self, g: &TextView, (node, at): (NodeId, u32)) -> Option<(usize, Option<usize>)> {
        let i = self.caret_piece(g, node, at, false)?;
        let before = i.checked_sub(1).filter(|&k| g.rows[i][11] == 0.0 && g.rows[k][12] != 0.0 && self.line_end(g, k, node, at).is_some());
        Some((i, before))
    }
    // How far `y` is off the line of the piece `i`, across lines of writing mode `wm`.
    fn off_line(&self, g: &TextView, i: usize, y: f64, wm: u8) -> Option<f64> {
        let r = &g.rows[i];
        let [_, top, _, h] = logical_rect(wm, self.row_frame(g.mark(r[0] as usize)?, r[1] as u32).rect(text_row_rect(r, [r[3], r[4], r[6], r[9]])));
        Some(off_band(y, top, h))
    }
    // Whether `place` is the end of the line at `y`, which a wrap ends, and the start of the next.
    fn ends_wrapped(&self, g: &TextView, place: (NodeId, u32), y: f64, wm: u8) -> bool {
        self.pieces_at(g, place).and_then(|(_, before)| self.off_line(g, before?, y, wm)) == Some(0.0)
    }
    // …of a line of text with atoms or non-editable islands on it, where `place` is the one nearest `x` in its text: the place
    // before the atom that is nearer, or in the text nearest that is no island's.
    fn place_among_atoms(&self, g: &TextView, (x, y): (f64, f64), root: NodeId, place: (NodeId, u32), up: bool) -> Option<(NodeId, u32)> {
        let source = |i: usize| Some(source_at(&g.mark(g.rows[i][0] as usize)?.sources, g.rows[i][1] as u32)?.node);
        // (…its text's piece on the line: the place's own, most often)
        let own = self.pieces_at(g, place).into_iter().flat_map(|(at, before)| [Some(at), before]).flatten();
        let drawn = own.chain(g.pieces_of(place.0).filter(|&i| g.rows[i][1] != g.rows[i][2]));
        let (k, [x, _]) = drawn.filter(|&i| g.rows[i][crate::layout::TEXT_ROW_WM] == 0.0).find_map(|i| {
            let r = &g.rows[i];
            let point = self.row_frame(g.mark(r[0] as usize)?, r[1] as u32).point(x, y)?;
            (off_band(point[1], r[4], r[9]) == 0.0).then_some((i, point))
        })?;
        let boxed = |run: &Run| NodeId::from_i64(g.prior.inputs.get(usize::try_from(run.font).ok()?)?.nid as i64);
        // (…of an island laid out as an atom the line that is on)
        let outer = self.island_in(root, place.0).and_then(|island| g.runs.iter().position(|run| run.kind == RUN_ATOMIC && boxed(run) == Some(island)).map(|at| (at, island)));
        let extent = |id: NodeId| crate::geometry::laid(self, self.get(id)?).map(|b| [b.x, b.y, b.w, b.h]);
        let (run, [top, bottom]) = match outer {
            Some((at, island)) => (at, extent(island).map(|[_, y, _, h]| [y, y + h])?),
            None => (g.rows[k][0] as usize, [g.rows[k][4], g.rows[k][4] + g.rows[k][9]]),
        };
        let block = g.prior.inputs.iter().find(|b| (b.run_start..b.run_start + b.run_count).contains(&(run as i32)))?;
        let runs = block.run_start as usize..(block.run_start + block.run_count) as usize;
        let level = |from: f64, h: f64| from + 1.0 < bottom && top + 1.0 < from + h;
        let mut atoms = Vec::new();
        let mut text: Option<(f64, usize)> = None;
        let mut on_line = Vec::new();
        for run in runs {
            if g.runs[run].kind == RUN_ATOMIC {
                let Some((id, [x, y, w, h])) = boxed(&g.runs[run]).and_then(|id| Some((id, extent(id)?))) else { continue };
                // (…an image an island itself as any other)
                let atom = self.get(id).is_some_and(|n| crate::caret::caret_atom(self, n));
                let island = Some(id).filter(|_| !atom).or_else(|| self.parent_of(id)).and_then(|n| self.island_in(root, n)).is_some();
                if level(y, h) && (island || self.stops_beside(id)) {
                    atoms.push(LineAtom { edges: [x, x + w], places: [place_beside(self, id, false)?, place_beside(self, id, true)?], island });
                }
                continue;
            }
            for i in g.by_run.get(run).cloned().unwrap_or(0..0).filter(|&i| g.rows[i][1] != g.rows[i][2] && level(g.rows[i][4], g.rows[i][9])) {
                let edges = [g.rows[i][3], g.rows[i][3] + g.rows[i][6]];
                let Some(node) = source(i) else { continue };
                on_line.push(i);
                match self.island_in(root, node) {
                    Some(island) => atoms.push(LineAtom { edges, places: [place_beside(self, island, false)?, place_beside(self, island, true)?], island: true }),
                    None if text.is_none_or(|(off, _)| off_edges(x, edges) < off) => text = Some((off_edges(x, edges), i)),
                    None => {}
                }
            }
        }
        let (beside, off) = before_atom(self, &atoms, x, up)?;
        match text {
            // (…in the text it follows on the line, where it does, after the space that shows between: Chrome)
            Some((near, _)) if off < near => {
                let before = self.drawn_from(g, root, beside, false, true).filter(|&(node, _)| g.pieces_of(node).any(|i| on_line.contains(&i)));
                let spaced = |(node, at): (NodeId, u32)| self.get(node).and_then(|n| n.data.get(at as usize)).is_some_and(|&u| crate::rendered::is_collapsible_ws(u));
                Some(before.map_or(beside, |(node, at)| (node, at + u32::from(spaced((node, at))))))
            }
            Some(_) if self.island_in(root, place.0).is_none() => None,
            Some((_, i)) => self.place_in(g, i, x),
            None => Some(beside),
        }
    }
    // The place a caret at `place` in `root` is drawn at. Where nothing is drawn there — in white space a line leaves out, at
    // the edge of a block or of an empty inline — it is, on its line, the end of what is before it, else the start of what is
    // after; and off any line, the start of the next one, or the end of the last where that alone is in its block (Chrome's
    // canonical position, which Firefox's caret is drawn at too). None where `root` shows nothing a caret goes beside.
    fn drawn_place(&self, g: &TextView, root: NodeId, place: (NodeId, u32)) -> Option<(NodeId, u32)> {
        // (…past the newline a text ends with, on the line it opens where something else is on that)
        let (text, at) = place;
        let fed = |n: &NodeData| n.kind == NodeKind::Text && at as usize == n.data.len() && n.data.last() == Some(&0x0A) && !crate::rendered::collapses_white_space(self, n.parent);
        if blank_at(g, place, false).is_none() && self.get(text).is_some_and(fed) {
            let next = (self.parent_of(text)?, self.child_index(text) as u32 + 1);
            if let Some(next) = self.drawn_from(g, root, next, true, true) {
                return Some(next);
            }
        }
        let place = self.on_line(g, place.0, place.1, true);
        let n = self.get(place.0)?;
        let atom = |k: Option<usize>| k.and_then(|k| n.children.get(k)).is_some_and(|&c| self.stops_beside(c));
        let drawn = blank_at(g, place, false).is_some()
            || n.children.is_empty() && self.stands_open(place.0)
            || if n.kind == NodeKind::Text { self.caret_piece(g, place.0, place.1, false).is_some() } else { atom(Some(place.1 as usize)) || atom((place.1 as usize).checked_sub(1)) };
        if drawn {
            return Some(place);
        }
        let (mut before, mut after) = (place, place);
        let mut own = None;
        if n.kind == NodeKind::Text {
            let parent = n.parent?;
            let index = self.child_index(place.0) as u32;
            (before, after) = ((parent, index), (parent, index + 1));
            for i in g.pieces_of(place.0).filter(|&i| g.rows[i][1] != g.rows[i][2]) {
                let r = &g.rows[i];
                let at = self.run_nearest(g.mark(r[0] as usize)?, place.0, place.1)?;
                if r[2] as u32 > at {
                    own = own.or_else(|| self.run_place(g, r[0] as usize, r[1] as u32));
                    break;
                }
                before = self.run_place(g, r[0] as usize, r[2] as u32)?;
            }
            if before.0 == place.0 {
                return Some(before);
            }
        }
        let beside = |from, forward, inline| self.drawn_from(g, root, from, forward, inline);
        if let Some(back) = beside(before, false, true) {
            // (…past a wrap between the two, at the start of the line after it)
            let next = beside(after, true, true).filter(|_| n.kind == NodeKind::Element);
            let piece = |(node, at): (NodeId, u32)| self.caret_piece(g, node, at, false);
            let wraps = next.and_then(piece).zip(piece(back)).is_some_and(|(next, back)| !g.line_of(back).any(|i| i == next));
            return if wraps { next } else { Some(back) };
        }
        if let Some(place) = own.or_else(|| beside(after, true, true)) {
            return Some(place);
        }
        let (next, last) = (beside(after, true, false), beside(before, false, false));
        let block = crate::editing::block_of(self, after.0, root);
        let inside = |place: Option<(NodeId, u32)>| place.is_some_and(|(node, _)| self.holds(block, node));
        if block != root && !inside(next) && !inside(last) && self.stands_open(block) {
            return Some((block, 0));
        }
        if inside(last) && !inside(next) { last } else { next.or(last) }
    }
    // Whether `id` is a block with a height of its own, whatever is in it: a list item's is its marker's.
    fn stands_open(&self, id: NodeId) -> bool {
        self.get(id).and_then(|n| crate::geometry::laid(self, n)).is_some_and(|b| b.h > 0.0) && crate::rendered::is_inline_level(self, id) == Some(false)
    }
    // …and `place` the start of one that shows nothing.
    fn is_open_block(&self, g: &TextView, root: NodeId, place: (NodeId, u32)) -> bool {
        place.1 == 0 && self.stands_open(place.0) && blank_at(g, place, false).is_none() && self.drawn_from(g, root, place, true, false).is_none_or(|(node, _)| !self.holds(place.0, node))
    }
    // Whether `drawn`, where a caret at `place` in `root` is drawn, is in the block that one is in, or none is.
    fn drawn_in_block(&self, root: NodeId, place: (NodeId, u32), drawn: Option<(NodeId, u32)>) -> bool {
        let block = crate::editing::block_of(self, place.0, root);
        drawn.is_none_or(|(node, _)| crate::editing::block_of(self, node, root) == block || !self.holds(block, node))
    }
    // Whether `id` is an island no one edits in what someone does.
    fn is_island(&self, id: NodeId) -> bool {
        self.editing_host(id).is_none() && self.parent_of(id).is_some_and(|p| self.editing_host(p).is_some())
    }
    // Whether all that `id` shows is islands.
    fn shows_islands_alone(&self, id: NodeId) -> bool {
        let mut islands = false;
        let mut stack = vec![id];
        while let Some(at) = stack.pop() {
            let Some(n) = self.get(at) else { continue };
            match n.kind {
                NodeKind::Text if !crate::editing::blank(self, at) => return false,
                NodeKind::Element if self.is_island(at) => islands = true,
                NodeKind::Element if n.is_html_named("br") || self.stops_beside(at) => return false,
                NodeKind::Element => stack.extend(n.children.iter().copied()),
                _ => {}
            }
        }
        islands
    }
    // Whether a caret goes beside `id`, never in it: an atom, or an island no one edits.
    fn stops_beside(&self, id: NodeId) -> bool {
        let Some(n) = self.get(id).filter(|n| n.kind == NodeKind::Element && n.local_name.as_ref() != "br") else { return false };
        let atom = crate::caret::caret_atom(self, n) || self.is_island(id);
        atom && (crate::geometry::laid(self, n).is_some() || crate::geometry::laid_frags(self, n).is_some())
    }
    // …the first drawn place on from `from` in `root` (back, without `forward`): the near end of a text's pieces, of an empty
    // line, of an atom, or an empty block as tall as a line; with `inline` none past a line's end.
    fn drawn_from(&self, g: &TextView, root: NodeId, from: (NodeId, u32), forward: bool, inline: bool) -> Option<(NodeId, u32)> {
        let (mut parent, mut index) = (from.0, from.1 as usize);
        let block = |id: NodeId| crate::rendered::is_inline_level(self, id) == Some(false);
        // (…the elements come into: one it leaves again held nothing drawn)
        let mut entered = Vec::new();
        loop {
            let p = self.get(parent)?;
            let child = if forward { p.children.get(index) } else { index.checked_sub(1).and_then(|k| p.children.get(k)) };
            let Some(&c) = child else {
                if parent == root || inline && block(parent) {
                    return None;
                }
                let tall = || crate::geometry::laid(self, p).is_some_and(|b| b.h > 0.0);
                if entered.pop().is_some() && block(parent) && self.editing_host(parent).is_some() && tall() {
                    return Some((parent, 0));
                }
                (index, parent) = (self.child_index(parent) + usize::from(forward), p.parent?);
                continue;
            };
            let n = self.get(c)?;
            let step = if forward { index + 1 } else { index - 1 };
            match n.kind {
                NodeKind::Text if g.by_node.contains_key(&c) => {
                    let mut pieces = g.pieces_of(c).filter(|&i| g.rows[i][1] != g.rows[i][2]);
                    let near = if forward { pieces.next() } else { pieces.last() }.and_then(|i| self.line_side(g, i, !forward));
                    // (…a line's end, a preserved newline between)
                    let between = match near.filter(|&(node, _)| node == c) {
                        Some((_, at)) if forward => &n.data[..at as usize],
                        Some((_, at)) => &n.data[at as usize..],
                        None => &n.data[..],
                    };
                    if inline && between.contains(&0x0A) && !crate::rendered::collapses_white_space(self, n.parent) {
                        return None;
                    }
                    let empty = g.blanks().iter().flat_map(|b| &b.places).map(|&(place, _)| place).filter(|&(node, _)| node == c);
                    let nearest = near.into_iter().chain(empty);
                    if let Some(place) = if forward { nearest.min_by_key(|p| p.1) } else { nearest.max_by_key(|p| p.1) } {
                        return Some(place);
                    }
                }
                NodeKind::Element if n.local_name.as_ref() == "br" => {
                    let place = (parent, index.min(step) as u32);
                    if inline && !forward {
                        return None;
                    }
                    if forward && crate::geometry::laid_frags(self, n).is_some() || blank_at(g, place, false).is_some() {
                        return Some(place);
                    }
                }
                NodeKind::Element if self.stops_beside(c) => return Some((parent, index as u32)),
                NodeKind::Element if inline && block(c) && !crate::rendered::leaves_flow(self, c) => return None,
                NodeKind::Element if crate::caret::caret_void(self, n) || crate::rendered::is_inline_level(self, c).is_none() || self.editing_host(c).is_none() && self.editing_host(parent).is_some() => {}
                NodeKind::Element => {
                    entered.push(c);
                    (parent, index) = (c, if forward { 0 } else { n.children.len() });
                    continue;
                }
                _ => {}
            }
            index = step;
        }
    }
    // A caret's rect at a place between an element's children where the text has none: beside the atom there; at the element's
    // end, that of the text ending it; else the child's box there, or the element's, zero wide.
    fn box_caret_rect(&self, g: &TextView, node: NodeId, offset: u32) -> Option<[f64; 4]> {
        let n = self.get(node).filter(|n| n.kind == crate::dom::NodeKind::Element)?;
        let atom = |k: Option<usize>| k.and_then(|k| n.children.get(k)).copied().filter(|&c| self.stops_beside(c));
        let beside = atom(Some(offset as usize)).map(|c| (c, false)).or_else(|| Some((atom((offset as usize).checked_sub(1))?, true)));
        if let Some((c, past)) = beside {
            let [x, y, w, h] = *crate::geometry::client_rects(self, c)?.first()?;
            let rtl = crate::geometry::box_style(self, node).is_some_and(|s| !s.writing_mode.is_bidi_ltr());
            return Some([if past != rtl { x + w } else { x }, y, 0.0, h]);
        }
        if offset as usize >= n.children.len() {
            let last = std::iter::successors(n.children.last(), |&&c| self.get(c)?.children.last()).last();
            if let Some(rect) = last.and_then(|&t| self.caret_rect(g, t, self.get(t)?.data.len() as u32, false)) {
                return Some(rect);
            }
        }
        let child = n.children.get(offset as usize).copied().filter(|&c| self.get(c).is_some_and(|c| c.kind == crate::dom::NodeKind::Element));
        let rect = |id: NodeId| crate::geometry::client_rects(self, id)?.first().copied();
        // (…an empty inline on no line has none)
        let [x, y, _, h] = child.and_then(rect).filter(|r| r[3] > 0.0).or_else(|| rect(node))?;
        Some([x, y, 0.0, h])
    }
}

// ArrowUp / ArrowDown (caret_moves.rs): the caret a line up or down from (`node`, `offset`) in `root` — a
// contenteditable's editing host, or a textarea — on the next line of its text above or below the caret's rect, at the x
// the moves set out from (the realm's kept move, where it is there), past the first or last line to `edge` — that x, and whether the place is the end of that line, a later one's start too.
// PageUp / PageDown: as many lines as are `page` (0 for one) tall.
pub(crate) fn line_over(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, node: NodeId, offset: u32, up: bool, page: f64, edge: Option<(NodeId, u32)>) -> Option<((NodeId, u32), Option<f64>, bool)> {
    let from = move_from(scope, cid, node, offset);
    with_text(scope, cid, |arena, g| {
        let upstream = from.is_some_and(|m| m.upstream);
        let set = (node, offset);
        let drawn = arena.drawn_place(g, root, set);
        let (node, offset) = drawn.unwrap_or(set);
        let wm = lines_wm(arena, node);
        let rect = logical_rect(wm, arena.caret_rect(g, node, offset, upstream).or_else(|| arena.box_caret_rect(g, node, offset))?);
        let x = from.and_then(|m| m.x).unwrap_or(rect[0]);
        let middle = rect[1] + rect[3] / 2.0;
        // (…the text on the line of a caret in none, which one beside a tall image may be off the middle of)
        let beside = |place, end| {
            let (text, at) = arena.text_on_line(g, root, place, upstream, end).ok()?;
            let i = arena.caret_piece(g, text, at, false)?;
            let r = &g.rows[i];
            let mark = g.mark(r[0] as usize)?;
            let [top, h] = mark.band_of(r);
            let [_, top, _, h] = logical_rect(wm, arena.row_frame(mark, r[1] as u32).rect(text_row_rect(r, [r[3], top, 0.0, h])));
            (top < rect[1] + rect[3] && rect[1] < top + h).then(|| g.line_of(i))
        };
        let mut between = [(node, offset), set].into_iter().filter(|&(n, _)| arena.is_element(n));
        let pieces = between.find_map(|place| beside(place, false).or_else(|| beside(place, true))).unwrap_or(0..0);
        let own = OwnLine { wm, pieces, row: blank_at(g, (node, offset), upstream).map(|(b, _)| b).filter(|b| !b.blocks.is_empty()), top: rect[1], bottom: rect[1] + rect[3], nest: None };
        // (…with whether a page goes past the text's first or last line from after it or before it)
        let (to, passes) = if page > 0.0 {
            let to = arena.page_over(g, root, middle, up, &own, page).map(|y| arena.caret_on_line(g, wm, (x, y), root, set.0, up));
            let ahead = if up { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater };
            (to, to.is_none() && edge.and_then(|at| crate::ranges::compare_points(arena, at, set)) == Some(ahead))
        } else {
            (arena.line_past_item(g, root, (x, middle), (node, offset), up, own), false)
        };
        let open = drawn.filter(|&at| !passes && arena.is_open_block(g, root, at));
        let at = match to {
            Some(to) => Some(to),
            None if page > 0.0 && open.is_some() => Some((set, false)),
            // (…a page's none where the caret is drawn at the text's edge already, in the block that one is in or in one that
            // shows nothing: Chrome — Firefox sets it at that edge, as both do from between blocks to what is typed next)
            None if page > 0.0 && !arena.get(root).is_some_and(crate::caret::holds_value) && edge.is_some_and(|at| arena.drawn_place(g, root, at) == drawn) && arena.drawn_in_block(root, set, drawn) => Some((set, false)),
            // (…an empty list item's caret, on the first or the last line, there: Chrome, Firefox)
            None => open.or(edge).map(|at| (at, false)),
        };
        // (…the next move setting out from where a page's came to: Chrome, Firefox)
        Some(at.map(|(at, upstream)| (at, (page == 0.0).then_some(x), upstream)))
    })
    .flatten()
    .flatten()
}

// Home / End (caret_moves.rs): the first or last (`end`) place of the line (`node`, `offset`) is on in `root` — the line a
// wrap ends there where the kept move was End's — and whether a soft wrap ends it there.
pub(crate) fn line_edge(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, node: NodeId, offset: u32, end: bool) -> Option<((NodeId, u32), bool)> {
    let upstream = move_from(scope, cid, node, offset).is_some_and(|m| m.upstream);
    with_text(scope, cid, |arena, g| {
        // (…but the end of white space a text keeps, where a line leaves that hanging)
        let kept = end && !arena.is_element(node) && !crate::rendered::collapses_spaces(arena, arena.parent_of(node));
        let drawn = Some((node, offset)).filter(|_| kept).or_else(|| arena.drawn_place(g, root, (node, offset))).unwrap_or((node, offset));
        // (…in an inline-block, whose lines are its own, no further than that: Chrome, Firefox)
        let own = std::iter::successors(Some(node), |&n| arena.parent_of(n)).take_while(|&n| n != root).find(|&n| arena.is_element(n) && crate::rendered::is_atomic_inline(arena, n));
        let edge = arena.line_edge(g, own.unwrap_or(root), drawn.0, drawn.1, upstream, end)?;
        // (…a caret in an empty element, drawn there beside an atom, where it is: Chrome, Firefox)
        let empty = arena.is_element(node) && arena.get(node)?.children.is_empty() && arena.is_element(drawn.0);
        Some(if empty && edge.0 == drawn { ((node, offset), edge.1) } else { edge })
    })
    .flatten()
}

// __dom.caretMoveKeep(nid, offset, x | undefined, upstream): the move the caller set the selection to is the realm's kept
// one (`CaretMove`)…
fn caret_move_keep(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(node) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let offset = args.get(1).uint32_value(scope).unwrap_or(0);
    let x = args.get(2).is_number().then(|| args.get(2).number_value(scope)).flatten();
    let upstream = args.get(3).is_true();
    let cid = crate::dom::realm_id(scope);
    crate::dom::dom(scope).caret_moves.insert(cid, CaretMove { node, offset, x, upstream });
}
// …and `caretMoveForget()`: none any more — something else set the selection.
fn caret_move_forget(scope: &mut v8::PinScope<'_, '_>, _args: v8::FunctionCallbackArguments<'_>, _rv: v8::ReturnValue<'_, v8::Value>) {
    let cid = crate::dom::realm_id(scope);
    crate::dom::dom(scope).caret_moves.remove(&cid);
}

// The strong direction of the character after (`node`, `offset`) in a text node — before it at its end, a surrogate pair
// one character (Adlam's are all past the BMP): right-to-left (true) for a right-to-left script's letter (Hebrew, Arabic,
// Syriac, Thaana, N'Ko, Samaritan, Mandaic, Adlam), left-to-right for any other letter, none for no letter.
fn char_direction_at(arena: &RealmArena, node: NodeId, offset: usize) -> Option<bool> {
    use icu_properties::props::Script;
    let data = arena.get(node).filter(|n| n.kind == crate::dom::NodeKind::Text).map(|n| &n.data)?;
    const RTL: [Script; 8] = [Script::Hebrew, Script::Arabic, Script::Syriac, Script::Thaana, Script::Nko, Script::Samaritan, Script::Mandaic, Script::Adlam];
    let after = char::decode_utf16(data.get(offset..).unwrap_or(&[]).iter().copied()).next();
    let before = char_before(data, offset);
    for cp in [after.and_then(Result::ok), before].into_iter().flatten().map(u32::from) {
        if crate::unicode::script(cp).is_some_and(|s| RTL.contains(&s)) {
            return Some(true);
        }
        if crate::unicode::is_letter(cp) {
            return Some(false);
        }
    }
    None
}

// The character ending at `offset`: a surrogate pair's where a low surrogate there follows a high one, the unit there
// otherwise — none where that is a lone surrogate.
fn char_before(data: &[u16], offset: usize) -> Option<char> {
    let low = *data.get(offset.checked_sub(1)?)?;
    let high = offset.checked_sub(2).and_then(|i| data.get(i).copied());
    match high {
        Some(h) if (0xD800..0xDC00).contains(&h) && (0xDC00..0xE000).contains(&low) => char::decode_utf16([h, low]).next().and_then(Result::ok),
        _ => char::from_u32(u32::from(low)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The character before an offset: a pair whole, a lone surrogate none — a high one not read as the unit before it.
    #[test]
    fn the_character_before_an_offset() {
        let pair: Vec<u16> = "a\u{10900}".encode_utf16().collect();
        assert_eq!(char_before(&pair, 3), Some('\u{10900}'));
        assert_eq!(char_before(&pair, 1), Some('a'));
        assert_eq!(char_before(&[0x61, 0xD802], 2), None);
        assert_eq!(char_before(&[0xDD00], 1), None);
        assert_eq!(char_before(&[0x61, 0xDD00], 2), None);
        assert_eq!(char_before(&[], 0), None);
    }
}

// `Selection.modify(alter, direction, granularity)`'s motion (Selection API): where a focus at (`node`, `offset`) goes
// by `granularity` — a character or a word, the caret steps ArrowLeft / ArrowRight take; a line, the caret a line over in
// its editing host (or the body) at the x the moves set out from, to the host's first or last caret position past its
// first or last line; a paragraph — which a `<br>`, a preserved newline or a block's end ends, a soft wrap not — a line
// at a time until it is on another's; a line's boundary, the start or end of its line; the document's, of its editing
// host (or the body) — forward or not. 'left' and 'right' go by the direction of the place: by a character or a word,
// the strong direction of the character after it (before it, at its text's end) where it has one, else its element's
// `direction` (Firefox: `Hello World` in an rtl paragraph moves right forward); to a line's boundary, the paragraph's
// (Chrome and Firefox: 'right' to the start of an rtl line); by a line or more, none — 'right' is down. Sentences, and
// the boundaries of a sentence or a paragraph, move nothing yet. None for a direction or a granularity the method does
// not know; else whether it goes forward and where to, with the x a line-wise move went at and whether it is upstream.
#[allow(clippy::type_complexity)]
fn modify_target(scope: &mut v8::PinScope<'_, '_>, cid: i32, node: NodeId, offset: u32, by: Step, direction: &str, granularity: &str) -> Option<(bool, Option<((NodeId, u32), Option<f64>, bool)>)> {
    const GRANULARITIES: [&str; 9] =
        ["character", "word", "sentence", "line", "paragraph", "lineboundary", "sentenceboundary", "paragraphboundary", "documentboundary"];
    if !["forward", "backward", "left", "right"].contains(&direction) || !GRANULARITIES.contains(&granularity) {
        return None;
    }
    let forward = match direction {
        "forward" => true,
        "backward" => false,
        visual => (visual == "right") != visual_rtl(scope, cid, node, offset, granularity),
    };
    let arena = crate::dom::realm(scope, cid);
    // (…the root editable element the focus is in (`editing_root`), or the body, or the root of its tree: one
    // through its shadow hosts, as the flat tree a line is laid out in holds no shadow root)
    let root = arena.editing_root(node).unwrap_or_else(|| {
        let top = arena.shadow_including_root(node);
        arena.relative(top, crate::dom::RELATIVE_BODY).filter(|_| arena.is_document(top)).unwrap_or(top)
    });
    let step = |scope: &mut v8::PinScope<'_, '_>, word: bool| {
        crate::rendered::with_engine_in(scope, cid, |engine, arena, now| {
            if word { arena.caret_word_step(engine, now, node, offset, forward, by) } else { arena.caret_step(engine, now, node, offset, forward, by) }
        })
        .flatten()
        .map(|at| (at, None, false))
    };
    let to = match granularity {
        "character" => step(scope, false),
        "word" => step(scope, true),
        "line" => line_step(scope, cid, root, node, offset, forward),
        "paragraph" => {
            let (mut node, mut offset) = (node, offset);
            loop {
                let wraps = forward && with_text(scope, cid, |arena, g| arena.line_wraps(g, node, offset)).unwrap_or(false);
                let at = line_step(scope, cid, root, node, offset, forward);
                let Some(((n, o), x, upstream)) = at else { break None };
                let next_wraps = forward && wraps || !forward && with_text(scope, cid, |arena, g| arena.line_wraps(g, n, o)).unwrap_or(false);
                if (n, o) == (node, offset) || !next_wraps {
                    break at;
                }
                // (…each line at the x the first set out from)
                crate::dom::dom(scope).caret_moves.insert(cid, CaretMove { node: n, offset: o, x, upstream });
                (node, offset) = (n, o);
            }
        }
        "lineboundary" => line_edge(scope, cid, root, node, offset, forward).map(|(at, wrapped)| (at, None, wrapped)),
        "documentboundary" => {
            let end = if forward { crate::range_contents::node_length(crate::dom::realm(scope, cid), root) } else { 0 };
            Some(((root, end), None, false))
        }
        _ => None,
    };
    Some((forward, to))
}
// …a line's: up or down a line, past the first or last to the host's first or last caret position.
#[allow(clippy::type_complexity)]
fn line_step(scope: &mut v8::PinScope<'_, '_>, cid: i32, root: NodeId, node: NodeId, offset: u32, forward: bool) -> Option<((NodeId, u32), Option<f64>, bool)> {
    let edge = crate::rendered::with_engine_in(scope, cid, |engine, arena, now| arena.caret_edge(engine, now, root, forward))?;
    line_over(scope, cid, root, node, offset, !forward, 0.0, Some(edge))
}
// …and whether 'left' and 'right' at (`node`, `offset`) go by right-to-left: the strong direction of the text there (the
// character after it, else the one before) by a character or a word, else (or to a line's boundary) its element's `direction`; by a line or more, never.
fn visual_rtl(scope: &mut v8::PinScope<'_, '_>, cid: i32, node: NodeId, offset: u32, granularity: &str) -> bool {
    let by_character = granularity == "character" || granularity == "word";
    if !by_character && granularity != "lineboundary" {
        return false;
    }
    let arena = crate::dom::realm(scope, cid);
    if by_character {
        if let Some(rtl) = char_direction_at(arena, node, offset as usize) {
            return rtl;
        }
    }
    let element = if arena.is_element(node) { Some(node) } else { arena.parent_of(node).filter(|&p| arena.is_element(p)) };
    let Some(element) = element else { return false };
    crate::rendered::with_engine_in(scope, cid, |engine, arena, now| engine.value(arena, element, "direction", None, now)).flatten().as_deref() == Some("rtl")
}
// __dom.selectionModifyTarget(focusNode, focusOffset, direction, granularity, extends) -> `[forward, node, offset, x,
// upstream]` where `modify` moves the focus (`modify_target`, `direction` and `granularity` ASCII-lowercased), `[forward]`
// where it moves it nowhere; undefined for a direction or a granularity it does not know.
fn selection_modify_target(scope: &mut v8::PinScope<'_, '_>, args: v8::FunctionCallbackArguments<'_>, mut rv: v8::ReturnValue<'_, v8::Value>) {
    let Some(node) = crate::dom::nid_arg(scope, &args, 0) else { return };
    let offset = args.get(1).uint32_value(scope).unwrap_or(0);
    let direction = args.get(2).to_rust_string_lossy(scope).to_ascii_lowercase();
    let granularity = args.get(3).to_rust_string_lossy(scope).to_ascii_lowercase();
    let step = if args.get(4).is_true() { Step::Extend } else { Step::Move };
    let cid = crate::dom::realm_id(scope);
    let Some((forward, to)) = modify_target(scope, cid, node, offset, step, &direction, &granularity) else { return };
    let mut values: Vec<v8::Local<v8::Value>> = vec![v8::Boolean::new(scope, forward).into()];
    if let Some(((node, offset), x, upstream)) = to {
        values.push(crate::dom::nodes_value(scope, cid, &[node]));
        values.push(v8::Integer::new_from_unsigned(scope, offset).into());
        values.push(x.map_or_else(|| v8::undefined(scope).into(), |x| v8::Number::new(scope, x).into()));
        values.push(v8::Boolean::new(scope, upstream).into());
    }
    rv.set(v8::Array::new_with_elements(scope, &values).into());
}

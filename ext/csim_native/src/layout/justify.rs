// CSS Text 3 §7's alignment and justification of a line: the alignment of a block's lines and of the last ones (`LineAlign`), and
// where the room `justify` spreads goes in on one (`LineGaps`): at its white space and, as `text-justify` has it, between its
// characters.
use super::*;

// Alignment codes (`LineAlign`), `START` and `END` through the direction of the line's paragraph.
pub(crate) const ALIGN_LEFT: u8 = 0;
pub(crate) const ALIGN_RIGHT: u8 = 1;
pub(crate) const ALIGN_MIDDLE: u8 = 2;
pub(crate) const ALIGN_JUSTIFY: u8 = 3;
pub(crate) const ALIGN_START: u8 = 4;
pub(crate) const ALIGN_END: u8 = 5;

// How a block's lines are aligned, and those that no soft wrap ends: the last one, and one before a forced break (§7.2,
// `text-align-last`).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct LineAlign {
    pub(crate) all: u8,
    pub(crate) last: u8,
}
impl LineAlign {
    pub(crate) fn every(align: u8) -> LineAlign {
        LineAlign { all: align, last: align }
    }
    pub(crate) fn of(self, wrapped: bool) -> u8 {
        if wrapped { self.all } else { self.last }
    }
    pub(crate) fn justifies(self) -> bool {
        self.all == ALIGN_JUSTIFY || self.last == ALIGN_JUSTIFY
    }
}

// `text-justify` (§7.3), a run's own: it is the characters' property.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Justify {
    // At white space, and beside each ideograph, kana and symbol (`unicode::is_spread`): what Chrome does everywhere, and Firefox in
    // Chinese and Japanese.
    #[default]
    Auto,
    Never,
    Words,
    Characters,
}

// Where on a line some of its free room goes in: `x` as the pen had it, the first place in the line after a gap past it.
#[derive(Clone, Copy, Debug)]
pub(super) struct LineGap {
    pub(super) x: f64,
    pub(super) kind: GapKind,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum GapKind {
    // A space, wider,
    Space,
    // the room of the character that ends at this place in its run's text, after it,
    After(usize),
    // …and of the one that starts there, before it: of one that spreads after one that doesn't.
    Before(usize),
}
// How far within its character a gap is, less than any place on a line is from another.
const WITHIN: f64 = 1.0 / 256.0;
impl LineGap {
    // Whether it is before what starts at `x`: one before a character at the very place it starts at too (a ruby's first, whose box
    // starts past it),
    pub(super) fn is_before(&self, x: f64) -> bool {
        self.x < x || matches!(self.kind, GapKind::Before(_)) && self.x < x + WITHIN / 2.0
    }
    // …and whether it is before the end `x` of something, which such a one is not.
    pub(super) fn is_within(&self, x: f64) -> bool {
        self.x < x && !(matches!(self.kind, GapKind::Before(_)) && self.x > x - WITHIN / 2.0)
    }
    // Whether it is in the text `start..end`, from `x`, `w` wide, of a run one of whose words it is in.
    fn is_in(&self, start: usize, end: usize, x: f64, w: f64) -> bool {
        match self.kind {
            GapKind::Space => self.x >= x && self.x < x + w,
            GapKind::Before(at) => (start..end).contains(&at),
            GapKind::After(at) => start < at && at <= end,
        }
    }
}
// Which of `gaps` the piece of text `start..end`, from `x`, `w` wide, has, of those `among` that its word has.
pub(super) fn gaps_of(gaps: &[LineGap], among: [usize; 2], start: usize, end: usize, x: f64, w: f64) -> &[LineGap] {
    let of_word = &gaps[among[0].min(gaps.len())..among[1].min(gaps.len())];
    let from = of_word.iter().position(|gap| gap.is_in(start, end, x, w)).unwrap_or(of_word.len());
    let count = of_word[from..].iter().take_while(|gap| gap.is_in(start, end, x, w)).count();
    &of_word[from..from + count]
}

// The gaps of the line being laid out, in the order of its content. None of one nothing justifies, which pays nothing for them.
#[derive(Clone, Default)]
pub(super) struct LineGaps {
    on: bool,
    placed: Vec<LineGap>,
    // …what is one only once something follows it on the line: after its last character, and at the spaces a non-wrapping run or a
    // word ends in. (Chrome: a `pre` run's trailing space at a wrap is the line's end and takes no share.)
    held: Vec<LineGap>,
    // Whether what the line ends in is a character with no room after it, or a box, beside which one that spreads has room before it too.
    plain: bool,
    // Whether anything but white space is on it.
    filled: bool,
    // Which of them the piece of text about to go down has: how many come before it, and how many before what follows it.
    pub(super) piece: [usize; 2],
    // …and how many come before the last thing on the line that is no space.
    pub(super) solid: usize,
}
impl LineGaps {
    pub(super) fn new(on: bool) -> LineGaps {
        LineGaps { on, ..LineGaps::default() }
    }
    pub(super) fn is_on(&self) -> bool {
        self.on
    }
    pub(super) fn len(&self) -> usize {
        self.placed.len()
    }
    // (…none on a line of preserved white space alone: Chrome and Firefox)
    pub(super) fn first(&self, count: usize) -> Vec<LineGap> {
        let count = if self.filled { count } else { 0 };
        self.placed[..count.min(self.placed.len())].to_vec()
    }
    pub(super) fn clear(&mut self) {
        self.placed.clear();
        self.held.clear();
        (self.plain, self.filled, self.piece, self.solid) = (false, false, [0; 2], 0);
    }
    // Something is on the line after those held: they are gaps.
    pub(super) fn settle(&mut self) {
        if self.on && !self.held.is_empty() {
            self.placed.append(&mut self.held);
        }
    }
    // …and a space the room after the character it follows, which is a gap no sooner than the space is one.
    fn settle_character(&mut self) {
        if matches!(self.held.last(), Some(LineGap { kind: GapKind::After(_), .. })) {
            self.settle();
        }
    }
    // A space goes down at `x`.
    #[inline]
    pub(super) fn space(&mut self, x: f64, justify: Justify) {
        if self.on {
            self.widen(x, justify);
        }
    }
    fn widen(&mut self, x: f64, justify: Justify) {
        self.settle_character();
        if self.takes_space(justify) {
            if justify == Justify::Characters && self.plain {
                self.placed.push(LineGap { x, kind: GapKind::Space });
            }
            self.placed.push(LineGap { x, kind: GapKind::Space });
            self.plain = false;
        }
    }
    pub(super) fn hold_space(&mut self, x: f64, justify: Justify) {
        if self.takes_space(justify) {
            self.held.push(LineGap { x, kind: GapKind::Space });
            self.plain = false;
        }
    }
    fn takes_space(&mut self, justify: Justify) -> bool {
        let takes = self.on && justify != Justify::Never;
        self.plain |= !takes;
        takes
    }
    // A box goes down.
    pub(super) fn atomic(&mut self) {
        self.settle();
        (self.plain, self.solid) = (true, self.placed.len());
    }
    // The word `text[start..end]` of `run` goes down at `at`, what is held before it settled.
    #[inline]
    pub(super) fn word(&mut self, run: &Run, text: &[u16], start: usize, end: usize, at: f64) -> Option<()> {
        if self.on { self.spread(run, text, start, end, at) } else { Some(()) }
    }
    fn spread(&mut self, run: &Run, text: &[u16], start: usize, end: usize, at: f64) -> Option<()> {
        self.filled = true;
        let before = self.placed.len() + self.held.len();
        let word = &text[start..end];
        // (…from where the pen was last asked for, which is never behind)
        let (mut read, mut pen) = (0, at);
        self.text(word, start, run.justify, |to| {
            pen += measure_at(run, &word[std::mem::replace(&mut read, to)..to], pen)?;
            Some(pen)
        })?;
        self.piece = [before, self.placed.len() + self.held.len()];
        Some(())
    }
    // The space of a `break-spaces` text goes down at `x`, a piece of text of its own.
    pub(super) fn space_piece(&mut self, x: f64, justify: Justify) {
        let before = self.placed.len();
        self.space(x, justify);
        self.piece = [before, self.placed.len()];
    }
    // The box of a ruby goes down from `at` to `to`, its base's text `base` with gaps in it as if it were on the line itself (Chrome and
    // Firefox), or a box with none: how many are before it, and in it.
    pub(super) fn ruby(&mut self, base: Option<&[u16]>, justify: Justify, at: f64, to: f64) -> Option<[usize; 2]> {
        self.filled = true;
        let Some(base) = base.filter(|_| self.on) else {
            self.atomic();
            return Some([self.placed.len(), 0]);
        };
        let before = self.placed.len() + self.held.len();
        // (…a space of it no other gap than one of the line's own)
        let mut from = 0;
        for word in base.chunk_by(|&a, &b| is_ws_u16(a) == is_ws_u16(b)) {
            if is_ws_u16(word[0]) {
                self.space(to - 2.0 * WITHIN, justify);
            } else {
                let start = from;
                self.text(word, 0, justify, |k| Some(if start + k == 0 { at - WITHIN } else { to - 2.0 * WITHIN }))?;
            }
            from += word.len();
        }
        let own = before + self.placed[before..].iter().filter(|gap| gap.is_before(at)).count();
        Some([own, self.placed.len() - own])
    }
    // The gaps of the text `word`, `start` into its run's, whose first `k` characters the pen is past at `pen(k)`: its no-break
    // spaces, as any space is (§7.3), and the place after each of its characters that spreads, and before one that comes after one
    // that doesn't.
    fn text(&mut self, word: &[u16], start: usize, justify: Justify, mut pen: impl FnMut(usize) -> Option<f64>) -> Option<()> {
        let characters = justify == Justify::Characters;
        if justify == Justify::Never || !characters && word.iter().all(|&u| u < 0xA0) {
            self.atomic(); // (…no gap in it, and none beside it of its own)
            return Some(());
        }
        let mut k = 0;
        while k < word.len() {
            let next = cluster_end(word, k, word.len(), true);
            let c = code_point(word, k, next);
            if c == 0xA0 {
                self.settle_character();
                self.hold_space(pen(k)?, justify);
            } else if crate::font::zero_width(c) {
                // (…nothing of the line: a ZERO WIDTH SPACE it ends in leaves what is before it at its end)
            } else if characters && !crate::unicode::is_cursive(c) || justify == Justify::Auto && crate::unicode::is_spread(c) {
                self.settle();
                if self.plain {
                    self.placed.push(LineGap { x: pen(k)? + WITHIN, kind: GapKind::Before(start + k) });
                }
                if c != u32::from(IDEOGRAPHIC_SPACE) {
                    self.solid = self.placed.len();
                }
                self.held.push(LineGap { x: pen(next)? - WITHIN, kind: GapKind::After(start + next) });
                self.plain = false;
            } else {
                self.atomic();
            }
            k = next;
        }
        Some(())
    }
}

// A stretch of a piece of text no room goes in within but at its spaces: its text, where its first glyph's advance starts and how far that
// reaches, from the piece's left edge, each space of it `spaces` wide, and the room it has on its left and on its right, which its
// box covers.
#[derive(Clone, Copy)]
pub(super) struct Stretch {
    pub(super) start: usize,
    pub(super) end: usize,
    // …how far the pen was past the piece's start
    pub(super) pen: f64,
    pub(super) left: f64,
    pub(super) width: f64,
    pub(super) spaces: usize,
    pub(super) room: [f64; 2],
}
// The stretches of the piece `start..end` of a run's text, `w` wide from `x` with no room in it, each of its `gaps` `extra` wide. One that
// reads from the right (`reversed`) has each of its characters' room on the right, as Chrome has — what is past the last of them on the
// left where the next text of its line is (`turned`, a right-to-left one's), and beside the first where the line goes on there.
pub(super) fn stretches(start: usize, end: usize, x: f64, w: f64, gaps: &[LineGap], extra: f64, reversed: bool, turned: bool) -> Vec<Stretch> {
    let mut out: Vec<Stretch> = Vec::new();
    let mut open = Stretch { start, end, pen: 0.0, left: 0.0, width: 0.0, spaces: 0, room: [0.0; 2] };
    // (…how much room is before the stretch that is open)
    let mut past = 0.0;
    let mut close = |open: &mut Stretch, at: usize, pen: f64, after: f64| {
        let width = pen - open.pen + open.spaces as f64 * extra;
        out.push(Stretch { end: at, left: open.pen + past + open.room[0], width, room: [open.room[0], after], ..*open });
        past += open.room[0] + open.spaces as f64 * extra + after;
        *open = Stretch { start: at, pen, spaces: 0, room: [0.0; 2], ..*open };
    };
    for gap in gaps {
        match gap.kind {
            GapKind::Space => open.spaces += 1,
            GapKind::Before(at) => {
                if at > open.start {
                    close(&mut open, at, gap.x - WITHIN - x, 0.0);
                }
                open.room[0] = extra;
            }
            GapKind::After(at) => close(&mut open, at, gap.x + WITHIN - x, extra),
        }
    }
    if open.start < end {
        close(&mut open, end, w, 0.0);
    }
    if reversed {
        let whole = w + gaps.len() as f64 * extra;
        // (…its characters from the right, each stretch's room after it on the left of it: that of the next one's on its right)
        for stretch in &mut out {
            stretch.left = whole - stretch.left - stretch.width;
            stretch.room.reverse();
        }
        let last = out.len() - 1;
        for k in 0..last {
            out[k + 1].room[1] += std::mem::take(&mut out[k].room[0]);
        }
        let end = out[last].room[0];
        if !turned && end > 0.0 {
            out[last].room[0] = 0.0;
            out.iter_mut().for_each(|stretch| stretch.left -= end);
            out[0].room[1] += end;
        }
    }
    out
}

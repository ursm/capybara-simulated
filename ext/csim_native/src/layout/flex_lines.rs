// The lines a flex container breaks its items into: as many as fit on each (CSS Flexbox 1 §9.3), or the items balanced across
// them (`flex-wrap: balance`, CSS Flexbox 2 §9.7).

use super::*;

// How a container breaks: in lines at all, those balanced, and its `flex-line-count`, the least of them where they are and
// the number its cross axis is shared out for where they aren't too, "the only effect flex-line-count has on non-balance
// flexboxes" (§6.1: Chrome 159 has none there) — and of none where it makes one line alone.
#[derive(Clone, Copy)]
pub(super) struct Breaking {
    pub(super) wraps: bool,
    balanced: bool,
    least: u32,
}

impl Breaking {
    pub(super) fn of(n: &Input) -> Breaking {
        Breaking { wraps: n.flex_wrap, balanced: n.flex_balanced, least: if n.flex_wrap { n.flex_line_count.max(1) } else { 1 } }
    }
    // Whether it may make more than one line with nothing to break against.
    pub(super) fn makes_several(self) -> bool {
        self.balanced && self.least > 1
    }
    // What of the cross size `room` an item has available: a line's part, the gaps between them off it.
    pub(super) fn line_room(self, room: f64, cross_gap: f64) -> f64 {
        if self.least == 1 {
            return room;
        }
        ((room - cross_gap * f64::from(self.least - 1)) / f64::from(self.least)).max(0.0)
    }
    // …and the cross size that leaves an item `room`.
    pub(super) fn for_line_room(self, room: f64, cross_gap: f64) -> f64 {
        room * f64::from(self.least) + cross_gap * f64::from(self.least - 1)
    }
    // `flow` in lines, `outer` the whole units of each item's outer hypothetical main size, `gap` between two, in a main size
    // of `room` (NaN: none to break against).
    pub(super) fn lines(self, flow: &[usize], outer: impl Fn(usize) -> f64, gap: f64, room: f64) -> Vec<Vec<usize>> {
        if !self.wraps || flow.len() < 2 || (is_auto(room) && !self.makes_several()) {
            return vec![flow.to_vec()];
        }
        let gap = units(gap);
        // (…floored at nothing where they are balanced, for the number of lines too)
        let sizes: Vec<f64> = flow.iter().map(|&p| if self.balanced { outer(p).max(0.0) } else { outer(p) }).collect();
        let mut starts = vec![0];
        let mut used = sizes[0];
        for (i, &size) in sizes.iter().enumerate().skip(1) {
            if !is_auto(room) && exceeds(used + gap + size, room) {
                starts.push(i);
                used = size;
            } else {
                used += gap + size;
            }
        }
        if self.balanced {
            let count = starts.len().max((self.least as usize).min(flow.len()));
            starts = balanced_starts(&sizes, gap, room, count).unwrap_or(starts);
        }
        let ends = starts.iter().copied().skip(1).chain([flow.len()]);
        starts.iter().zip(ends).map(|(&start, end)| flow[start..end].to_vec()).collect()
    }
    // The size of the longest of the lines that items of the sizes `outer` need where nothing limits them: one line of them
    // all, or as many as it has at least, that one as short as can be.
    pub(super) fn longest_line(self, outer: &[f64], gap: f64) -> f64 {
        let whole = outer.iter().sum::<f64>() + gap * outer.len().saturating_sub(1) as f64;
        if !self.wraps || !self.makes_several() || outer.len() < 2 {
            return whole;
        }
        let counted = |v: f64| (units_up(v.max(0.0)) / LAYOUT_UNIT) as i64;
        let (sizes, gap): (Vec<i64>, i64) = (outer.iter().map(|&v| counted(v)).collect(), counted(gap));
        let fits = |room: i64| {
            let (mut lines, mut used) = (1, sizes[0]);
            for &size in &sizes[1..] {
                if used + gap + size > room {
                    (lines, used) = (lines + 1, size);
                } else {
                    used += gap + size;
                }
            }
            lines <= self.least as usize
        };
        let mut short = sizes.iter().copied().max().unwrap_or(0);
        let mut long = short.max(counted(whole));
        while short < long {
            let middle = (short + long) / 2;
            if fits(middle) { long = middle } else { short = middle + 1 }
        }
        long as f64 * LAYOUT_UNIT
    }
}

// Where each of `count` lines of items of these sizes starts: no line over `room` but of one item, the sum of the squares of
// what each is short of it the least there is, and of equals the one of the most items on the first line, then on the second.
// An item of no size ends the line before it, where that has room for it. (The sum of the lines' sizes being the same however
// they are broken, the least sum of their own squares is the least of those, whatever the room is, and where there is none.)
fn balanced_starts(sizes: &[f64], gap: f64, room: f64, count: usize) -> Option<Vec<usize>> {
    const NONE: i128 = i128::MAX;
    let n = sizes.len();
    let counted = |v: f64| (v / LAYOUT_UNIT).round() as i64;
    let (sizes, gap): (Vec<i64>, i64) = (sizes.iter().map(|&v| counted(v)).collect(), counted(gap));
    let room = if is_auto(room) { i64::MAX } else { counted(room) };
    // The least cost of the items from each on in the lines counted so far, the last of them, and where the line there ends.
    let mut costs = vec![NONE; n + 1];
    costs[n] = 0;
    let mut ends: Vec<Vec<usize>> = Vec::with_capacity(count);
    for lines in 1..=count {
        let mut next = vec![NONE; n + 1];
        let mut end = vec![0; n + 1];
        for start in count - lines..=n - lines {
            let mut line = 0i64;
            for last in start..=n - lines {
                let size = sizes[last] + if last == start { 0 } else { gap };
                if last > start && line.saturating_add(size) > room {
                    break;
                }
                line += size;
                let (after, rest) = (last + 1, costs[last + 1]);
                let pulls = after < n && sizes[after] == 0 && n - after >= lines && line.saturating_add(gap) <= room;
                if rest == NONE || pulls {
                    continue;
                }
                let cost = rest + i128::from(line) * i128::from(line);
                if cost <= next[start] {
                    (next[start], end[start]) = (cost, after);
                }
            }
        }
        costs = next;
        ends.push(end);
    }
    if costs[0] == NONE {
        return None;
    }
    let mut starts = vec![0];
    for end in ends.iter().skip(1).rev() {
        starts.push(end[starts[starts.len() - 1]]);
    }
    Some(starts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(sizes: &[f64], gap: f64, room: f64, least: u32) -> Vec<usize> {
        let flow: Vec<usize> = (0..sizes.len()).collect();
        Breaking { wraps: true, balanced: true, least }.lines(&flow, |p| sizes[p], gap, room).iter().map(Vec::len).collect()
    }

    // (Chrome 159's, each)
    #[test]
    fn balances_the_items_across_the_lines() {
        assert_eq!(counts(&[30.0; 4], 0.0, 100.0, 1), [2, 2]);
        assert_eq!(counts(&[30.0; 5], 0.0, 100.0, 1), [3, 2]);
        assert_eq!(counts(&[90.0, 20.0, 20.0, 20.0], 0.0, 100.0, 1), [1, 3]);
        assert_eq!(counts(&[20.0, 20.0, 20.0, 90.0], 0.0, 100.0, 1), [3, 1]);
        assert_eq!(counts(&[30.0; 4], 10.0, 100.0, 1), [2, 2]);
        assert_eq!(counts(&[60.0, 10.0, 10.0, 10.0, 10.0, 60.0, 10.0], 0.0, 100.0, 1), [4, 3]);
    }

    #[test]
    fn makes_as_many_lines_as_asked_for_and_there_are_items() {
        assert_eq!(counts(&[30.0; 4], 0.0, 100.0, 3), [2, 1, 1]);
        assert_eq!(counts(&[30.0; 2], 0.0, 100.0, 9), [1, 1]);
        assert_eq!(counts(&[50.0; 7], 0.0, 300.0, 3), [3, 2, 2]);
        assert_eq!(counts(&[40.0, 10.0, 10.0, 10.0], 0.0, f64::NAN, 2), [1, 3]);
    }

    #[test]
    fn ends_a_line_with_the_items_of_no_size() {
        assert_eq!(counts(&[150.0, 0.0, 0.0, 50.0, 50.0], 0.0, 100.0, 1), [1, 4]);
        assert_eq!(counts(&[50.0, 0.0, 0.0, 50.0, 50.0, 0.0], 0.0, 100.0, 1), [4, 2]);
        assert_eq!(counts(&[50.0, 50.0, 0.0], 0.0, 100.0, 1), [3]);
        assert_eq!(counts(&[45.0, 45.0, 0.0, 45.0], 10.0, 100.0, 1), [2, 2]);
        assert_eq!(counts(&[-20.0, 60.0, 60.0, -30.0, 40.0], 0.0, 100.0, 1), [2, 3]);
    }

    #[test]
    fn finds_the_shortest_longest_line() {
        let of = |sizes: &[f64], least| Breaking { wraps: true, balanced: true, least }.longest_line(sizes, 20.0);
        assert_eq!(of(&[40.0; 3], 2), 100.0);
        assert_eq!(of(&[100.0, 30.0, 30.0], 2), 100.0);
        assert_eq!(of(&[80.0, 40.0, 40.0], 2), 100.0);
        assert_eq!(of(&[40.0; 3], 1), 160.0);
    }
}

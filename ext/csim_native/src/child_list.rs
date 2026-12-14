use crate::dom::NodeId;

// A list no longer than this is shifted as it is, with no room kept before it.
const SHORT: usize = 32;

// A node's children in order, read as the slice they are. A run of them leaves or enters by moving whichever of the
// children before it and after it are fewer, as into and out of a deque: the list starts `start` slots in, where those
// taken off its front were and the next put there go. So a list emptied from the front, or filled there, one child at a
// time moves each of them a bounded number of times — where a `Vec` moves all the rest every time.
#[derive(Default)]
pub(crate) struct ChildList {
    slots: Vec<NodeId>,
    start: usize,
}

// What a run left or entered beside: the indexes of the children on the one side of it changed, and `moved` is how many
// entries the list moved for it.
pub(crate) struct Shift {
    pub(crate) front: bool,
    pub(crate) moved: usize,
}

impl std::ops::Deref for ChildList {
    type Target = [NodeId];
    fn deref(&self) -> &[NodeId] {
        &self.slots[self.start..]
    }
}

impl<'a> IntoIterator for &'a ChildList {
    type Item = &'a NodeId;
    type IntoIter = std::slice::Iter<'a, NodeId>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl ChildList {
    pub(crate) fn push(&mut self, child: NodeId) {
        self.slots.push(child);
    }

    // The `count` children from index `at` on taken out.
    pub(crate) fn remove(&mut self, at: usize, count: usize) -> Shift {
        let after = self.len() - at - count;
        let front = at < after;
        if front {
            self.slots.copy_within(self.start..self.start + at, self.start + count);
            self.start += count;
        } else {
            self.slots.drain(self.start + at..self.start + at + count);
        }
        let mut moved = at.min(after);
        if self.start > 2 * self.len() + SHORT {
            self.slots.drain(..self.start);
            self.start = 0;
            moved += self.len();
        }
        Shift { front, moved }
    }

    // `nodes` put in at index `at`.
    pub(crate) fn insert(&mut self, at: usize, nodes: &[NodeId]) -> Shift {
        let (len, count) = (self.len(), nodes.len());
        let front = at < len - at;
        if !front || (self.start < count && len < SHORT) {
            self.slots.splice(self.start + at..self.start + at, nodes.iter().copied());
            return Shift { front, moved: len - at };
        }
        let mut moved = at;
        if self.start < count {
            // (…room for as many again, so that the next ones put there find it)
            let room = len + count;
            self.slots.splice(self.start..self.start, std::iter::repeat_n(nodes[0], room));
            self.start += room;
            moved += len;
        }
        let start = self.start - count;
        self.slots.copy_within(self.start..self.start + at, start);
        self.slots[start + at..start + at + count].copy_from_slice(nodes);
        self.start = start;
        Shift { front, moved }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(idx: u32) -> NodeId {
        NodeId { idx, generation: 0 }
    }
    fn filled(n: u32) -> ChildList {
        let mut list = ChildList::default();
        (0..n).for_each(|i| list.push(node(i)));
        list
    }

    // Runs put in and taken out anywhere, against a `Vec`.
    #[test]
    fn agrees_with_a_vec() {
        let (mut list, mut vec) = (ChildList::default(), Vec::new());
        let mut seed = 7u64;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        for i in 0..20_000u32 {
            let at = if random(3) == 0 { 0 } else { random(vec.len() + 1) };
            // (…growing and shrinking by turns)
            let grows = (i / 500) % 2 == 0;
            if random(10) < if grows { 7 } else { 2 } {
                let run: Vec<NodeId> = (0..1 + random(5) as u32).map(|k| node(i * 8 + k)).collect();
                assert_eq!(list.insert(at, &run).front, at < vec.len() - at);
                vec.splice(at..at, run);
            } else if at < vec.len() {
                let count = 1 + random((vec.len() - at).min(5));
                assert_eq!(list.remove(at, count).front, at < vec.len() - at - count);
                vec.drain(at..at + count);
            }
            assert_eq!(*list, *vec);
        }
    }

    #[test]
    fn moves_each_child_a_bounded_number_of_times_at_either_end() {
        const N: u32 = 10_000;
        let bound = 4 * N as usize;
        for at in [0, 1] {
            let mut list = filled(N);
            let moved: usize = (0..N - 1).map(|_| list.remove(at, 1).moved).sum();
            assert!(moved < bound, "taken at {at}: {moved}");
            let mut list = filled(1);
            let moved: usize = (0..N).map(|i| list.insert(at.min(list.len()), &[node(i)]).moved).sum();
            assert!(moved < bound, "put at {at}: {moved}");
        }
        // (…and put in front and taken off the end by turns, which keeps the room it made)
        let mut list = filled(N);
        let moved: usize = (0..N).map(|i| list.insert(0, &[node(i)]).moved + list.remove(list.len() - 1, 1).moved).sum();
        assert!(moved < bound, "by turns: {moved}");
    }
}

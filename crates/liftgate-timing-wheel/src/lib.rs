//! Hierarchical timer index in caller-defined monotonic ticks.
//!
//! The owner assigns dense IDs in 0..len and controls their lifetime. IDs
//! are indices, not capabilities: cancel before assigning a slot to a new
//! owner. There is at most one deadline per ID. No clock, locks or runtime.
#![forbid(unsafe_code)]

/// Physical address: one-based level, zero-based bucket within the level.
pub type Address = [u8; 2];

const END: u32 = u32::MAX;

/// The deadline doubles as the occupancy flag (tick zero cannot be armed).
#[derive(Clone, Copy, Default)]
struct Node {
    tick: u64,
    prev: u32,
    next: u32,
}
#[derive(Clone, Copy)]
struct Bucket {
    head: u32,
    tail: u32,
}
impl Default for Bucket {
    fn default() -> Self {
        Self {
            head: END,
            tail: END,
        }
    }
}

pub struct TimingWheel {
    cursor: u64,
    bits: u32,
    nodes: Vec<Node>,
    buckets: Vec<Bucket>,
}

impl TimingWheel {
    /// The first ring has 32, 64, 128 or 256 slots. Higher rings have 64.
    pub fn new(slots: u64, cursor: u64) -> Option<Self> {
        matches!(slots, 32 | 64 | 128 | 256).then(|| Self {
            cursor,
            bits: slots.trailing_zeros(),
            nodes: Vec::new(),
            buckets: Vec::new(),
        })
    }
    /// Set the valid ID range. Shrinking disarms truncated IDs.
    pub fn resize(&mut self, len: u32) {
        for id in len..self.nodes.len() as u32 {
            self.cancel(id);
        }
        self.nodes.resize(len as usize, Node::default());
        if self.nodes.len() < self.nodes.capacity() / 4 {
            self.nodes.shrink_to_fit();
        }
    }
    pub fn cursor(&self) -> u64 {
        self.cursor
    }
    /// Number of materialized rings, including currently empty ones.
    pub fn levels(&self) -> u8 {
        if self.buckets.is_empty() {
            0
        } else {
            1 + ((self.buckets.len() - (1usize << self.bits)) / 64) as u8
        }
    }
    fn location(&self, tick: u64) -> (usize, usize) {
        let base = 1usize << self.bits;
        let upper = (tick ^ self.cursor) >> self.bits;
        if upper == 0 {
            return (tick as usize & (base - 1), base);
        }
        let level = (63 - upper.leading_zeros()) / 6;
        let start = base + 64 * level as usize;
        (
            start + ((tick >> (self.bits + 6 * level)) as usize & 63),
            start + 64,
        )
    }
    /// Remove an armed timer in constant time, including from the middle of a bucket.
    pub fn cancel(&mut self, id: u32) -> bool {
        let Some(node) = self.nodes.get_mut(id as usize).filter(|n| n.tick != 0) else {
            return false;
        };
        let Node { tick, prev, next } = *node;
        node.tick = 0;
        let (index, _) = self.location(tick);
        if let Some(b) = self.buckets.get_mut(index) {
            if prev == END {
                b.head = next;
            } else if let Some(n) = self.nodes.get_mut(prev as usize) {
                n.next = next;
            }
            if next == END {
                b.tail = prev;
            } else if let Some(n) = self.nodes.get_mut(next as usize) {
                n.prev = prev;
            }
        }
        true
    }
    /// Insert or replace a future deadline. An invalid request leaves the timer intact.
    /// The first use of a higher ring grows the bucket table.
    pub fn arm(&mut self, id: u32, tick: u64) -> bool {
        self.arm_located(id, tick).is_some()
    }
    /// Like arm, returning the address of the bucket receiving the timer.
    pub fn arm_located(&mut self, id: u32, tick: u64) -> Option<Address> {
        if tick <= self.cursor || id as usize >= self.nodes.len() {
            return None;
        }
        self.cancel(id);
        self.link(id, tick)
    }
    fn link(&mut self, id: u32, tick: u64) -> Option<Address> {
        let (index, needed) = self.location(tick);
        if needed > self.buckets.len() {
            self.buckets.resize(needed, Bucket::default());
        }
        let b = self.buckets.get_mut(index)?;
        let prev = b.tail;
        if prev == END {
            b.head = id;
        } else if let Some(t) = self.nodes.get_mut(prev as usize) {
            t.next = id;
        }
        b.tail = id;
        if let Some(n) = self.nodes.get_mut(id as usize) {
            *n = Node {
                tick,
                prev,
                next: END,
            };
        }
        let base = 1usize << self.bits;
        Some(if needed == base {
            [1, index as u8]
        } else {
            [
                1 + ((needed - base) / 64) as u8,
                ((index - base) % 64) as u8,
            ]
        })
    }
    /// Append expired IDs to a reusable buffer. Large jumps visit each
    /// crossed bucket at most once, without replaying elapsed ticks. Order
    /// across distinct missed deadlines is unspecified.
    pub fn advance_to(&mut self, tick: u64, out: &mut Vec<u32>) {
        self.advance_observed(tick, out, |_, _| {});
    }
    /// Report actual cascades as nodes are linked. The synchronous observer
    /// must not panic. Direct expiry after a long jump emits no cascade.
    pub fn advance_observed(
        &mut self,
        tick: u64,
        out: &mut Vec<u32>,
        mut moved: impl FnMut(u32, Address),
    ) {
        if tick <= self.cursor {
            return;
        }
        let old = std::mem::replace(&mut self.cursor, tick);
        let mut offset = 0;
        let mut shift = 0;
        let mut bits = self.bits;
        // Lower rings first: survivors from a crossed upper bucket always
        // move into a lower ring, and must not be visited twice.
        while offset < self.buckets.len() && shift < 64 {
            let from = old >> shift;
            let to = tick >> shift;
            if from == to {
                break;
            }
            let slots = 1u64 << bits;
            for n in 1..=(to - from).min(slots) {
                let index = offset + ((from + n) & (slots - 1)) as usize;
                let Some(b) = self.buckets.get_mut(index) else {
                    continue;
                };
                let mut id = std::mem::take(b).head;
                while id != END {
                    let Some(node) = self.nodes.get_mut(id as usize) else {
                        break;
                    };
                    let next = node.next;
                    let deadline = node.tick;
                    if deadline <= tick {
                        node.tick = 0;
                        out.push(id);
                    } else if let Some(address) = self.link(id, deadline) {
                        moved(id, address);
                    }
                    id = next;
                }
            }
            offset += slots as usize;
            shift += bits;
            bits = 6;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn agrees_with_linear_reference_across_boundaries_and_large_jumps() {
        assert_eq!(size_of::<Node>(), 16);
        for slots in [32, 64, 128, 256] {
            let mut w = TimingWheel::new(slots, 0).unwrap();
            w.resize(128);
            let mut deadlines = [0u64; 128];
            let mut out = Vec::new();
            let mut seed = 99u64;
            for step in 0..30000 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let id = (seed >> 32) as usize % deadlines.len();
                let delta = 1 + ((seed >> 20) % (1 << (seed % 22)));
                match step % 7 {
                    0 => {
                        assert_eq!(w.cancel(id as u32), deadlines[id] != 0);
                        deadlines[id] = 0;
                    }
                    1 => {
                        let now = w.cursor() + delta;
                        out.clear();
                        w.advance_to(now, &mut out);
                        out.sort_unstable();
                        let expected: Vec<_> = deadlines
                            .iter_mut()
                            .enumerate()
                            .filter_map(|(i, d)| {
                                if *d != 0 && *d <= now {
                                    *d = 0;
                                    Some(i as u32)
                                } else {
                                    None
                                }
                            })
                            .collect();
                        assert_eq!(out, expected);
                    }
                    _ => {
                        deadlines[id] = w.cursor() + delta;
                        assert!(w.arm(id as u32, deadlines[id]));
                    }
                }
            }
        }
    }
    #[test]
    fn shrink_reuse_and_maximum_tick() {
        let mut w = TimingWheel::new(32, 0).unwrap();
        w.resize(3);
        for i in 0..3 {
            assert!(w.arm(i, u64::MAX));
        }
        assert!(!w.arm(0, 0));
        assert!(!w.arm(3, 1));
        w.resize(1);
        w.resize(3);
        let mut out = vec![];
        w.advance_to(u64::MAX - 1, &mut out);
        assert!(out.is_empty());
        w.advance_to(u64::MAX, &mut out);
        assert_eq!(out, vec![0]);
    }
}

//! Observed history as half-open ID intervals (lo, hi]. Snowflakes are
//! integers, so (lo, hi] holds every message with lo < id <= hi.

use super::model::{Coverage, CoverageState, IdRange};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub lo: u64,
    pub hi: u64,
    /// The channel's first message is inside: nothing exists at or below `lo`.
    pub terminal: bool,
}

impl Interval {
    /// The range a newest-first page of `ids` establishes. `through` is the
    /// newest ID the request could return: the channel head for a first
    /// page, or one below the cursor's exclusive bound. `exhausted` means
    /// Discord returned fewer than asked with history access confirmed.
    pub fn from_page(ids: &[u64], through: u64, exhausted: bool) -> Option<Self> {
        let oldest = ids.iter().copied().min();
        match (oldest, exhausted) {
            (_, true) => Some(Self {
                lo: 0,
                hi: through,
                terminal: true,
            }),
            (Some(oldest), false) => Some(Self {
                lo: oldest.saturating_sub(1),
                hi: through.max(oldest),
                terminal: false,
            }),
            (None, false) => None,
        }
    }

    pub fn contains(&self, id: u64) -> bool {
        self.lo < id && id <= self.hi
    }
}

/// Adds `new`, merging it with every interval it overlaps or touches.
/// Keeps `intervals` sorted by `lo`.
pub fn merge(intervals: &mut Vec<Interval>, new: Interval) {
    let mut merged = new;
    intervals.retain(|i| {
        let touches = i.lo <= merged.hi && merged.lo <= i.hi;
        if touches {
            merged.lo = merged.lo.min(i.lo);
            merged.hi = merged.hi.max(i.hi);
            merged.terminal |= i.terminal;
        }
        !touches
    });
    if merged.terminal {
        merged.lo = 0;
    }
    let at = intervals.partition_point(|i| i.lo < merged.lo);
    intervals.insert(at, merged);
}

/// The interval holding the message just below `before` (exclusive).
pub fn below(intervals: &[Interval], before: u64) -> Option<Interval> {
    let id = before.checked_sub(1)?;
    intervals.iter().copied().find(|i| i.contains(id))
}

/// Describes `intervals` against the channel's latest message `head`.
pub fn describe(scope: String, intervals: &[Interval], head: u64) -> Coverage {
    if intervals.is_empty() {
        let mut coverage = Coverage::unknown(scope);
        if head > 0 {
            coverage.gaps.push(range(0, head));
        }
        return coverage;
    }
    let mut gaps = Vec::new();
    let mut floor = 0;
    for (n, i) in intervals.iter().enumerate() {
        let starts_at_beginning = n == 0 && i.terminal;
        if !starts_at_beginning && i.lo > floor {
            gaps.push(range(floor, i.lo));
        }
        floor = floor.max(i.hi);
    }
    if head > floor {
        gaps.push(range(floor, head));
    }
    Coverage {
        scope,
        query: None,
        state: if gaps.is_empty() {
            CoverageState::Complete
        } else {
            CoverageState::Partial
        },
        ranges: intervals.iter().map(|i| range(i.lo, i.hi)).collect(),
        gaps,
        required_action: None,
        unavailable_guilds: Vec::new(),
    }
}

fn range(after: u64, through: u64) -> IdRange {
    IdRange {
        after: after.to_string(),
        through: through.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn span(lo: u64, hi: u64) -> Interval {
        Interval {
            lo,
            hi,
            terminal: false,
        }
    }

    #[test]
    fn merges_touching_ranges_and_reports_gaps() {
        let mut all = Vec::new();
        merge(&mut all, span(50, 100));
        merge(&mut all, span(10, 20));
        assert_eq!(all, [span(10, 20), span(50, 100)]);
        // (20, 50] closes the hole between them.
        merge(&mut all, span(20, 50));
        assert_eq!(all, [span(10, 100)]);

        let coverage = describe("channel:1".into(), &all, 120);
        assert_eq!(coverage.state, CoverageState::Partial);
        assert_eq!(coverage.gaps, [range(0, 10), range(100, 120)]);

        merge(&mut all, Interval::from_page(&[], 10, true).unwrap());
        merge(&mut all, span(99, 120));
        let coverage = describe("channel:1".into(), &all, 120);
        assert_eq!(coverage.state, CoverageState::Complete);
        assert_eq!(coverage.ranges, [range(0, 120)]);
        assert_eq!(below(&all, 121), Some(all[0]));
        assert_eq!(below(&all, 1), None);
    }

    #[test]
    fn pages_establish_inclusive_ranges() {
        assert_eq!(
            Interval::from_page(&[30, 20], 40, false),
            Some(span(19, 40))
        );
        assert_eq!(Interval::from_page(&[], 40, false), None);
        assert_eq!(describe("c".into(), &[], 0).state, CoverageState::Unknown);
    }
}

//! Follows a deck's keys after a page switch to tell whether the page opened.

use std::collections::BTreeSet;
use std::time::Duration;

use tokio::time::Instant;

/// How long the keys of a new page have to arrive.
pub const WINDOW: Duration = Duration::from_millis(1500);

/// The longest gap between the old page's last key and the new page's first in one page turn.
const GAP: Duration = Duration::from_millis(300);

/// Who asked for a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The page key with this context.
    Key(String),
    Plugin,
}

/// What a page tracker found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// The page opened, showing these keys.
    Opened(Vec<String>),
    /// These keys show, but the app or the player may have opened another page.
    Doubtful(Vec<String>),
    /// The page that was showing reloaded: it is the requested one, or the app refused the switch.
    Reloaded,
    /// The keys do not tell which page shows.
    Unclear,
}

/// One switch, from when it was sent until its keys have settled.
#[derive(Debug)]
pub struct ProfilePageTracker {
    pub page: u8,
    pub asked: Asked,
    since: Instant,
    /// The keys that showed before the switch.
    recorded: BTreeSet<String>,
    /// Whether `recorded` holds keys from an earlier page tracker that this one interrupted.
    carried: bool,
    away: BTreeSet<String>,
    moved: BTreeSet<String>,
    arrived: BTreeSet<String>,
    emptied: Option<Instant>,
    doubtful: bool,
}

impl ProfilePageTracker {
    pub fn new(
        page: u8,
        asked: Asked,
        showing: impl IntoIterator<Item = String>,
        interrupted: Option<ProfilePageTracker>,
        from_elsewhere: bool,
        now: Instant,
    ) -> Self {
        let carried = interrupted.is_some();
        let mut recorded = interrupted.map(|old| old.recorded).unwrap_or_default();
        let showing: BTreeSet<String> = showing.into_iter().collect();
        let away: BTreeSet<String> = recorded.difference(&showing).cloned().collect(); // clone: two sets own it
        recorded.extend(showing);
        let emptied = (!recorded.is_empty() && away == recorded).then_some(now);
        Self {
            page,
            asked,
            since: now,
            recorded,
            carried,
            away,
            moved: BTreeSet::new(),
            arrived: BTreeSet::new(),
            emptied,
            doubtful: from_elsewhere,
        }
    }

    pub fn appeared(&mut self, context: &str, now: Instant) {
        if self.recorded.contains(context) {
            self.away.remove(context);
            self.emptied = None;
        } else {
            self.doubtful |= self.arrived.is_empty()
                && self
                    .emptied
                    .is_some_and(|at| now.saturating_duration_since(at) > GAP);
            self.arrived.insert(context.to_owned());
        }
    }

    /// Returns whether the deck turned again: a key of the new page went away.
    #[must_use]
    pub fn disappeared(&mut self, context: &str, now: Instant) -> bool {
        if self.recorded.contains(context) {
            self.away.insert(context.to_owned());
            self.moved.insert(context.to_owned());
            if self.away == self.recorded {
                self.emptied = Some(now);
            }
        }
        self.arrived.remove(context)
    }

    /// What the tracker found, or `None` while it runs.
    #[must_use]
    pub fn end(&self, now: Instant) -> Option<End> {
        let reloaded = !self.recorded.is_empty()
            && self.moved == self.recorded
            && self.away.is_empty()
            && self.arrived.is_empty();
        if reloaded && !self.carried {
            return Some(End::Reloaded);
        }
        if now.saturating_duration_since(self.since) < WINDOW {
            return None;
        }
        Some(if self.away == self.recorded {
            let keys = self.arrived.iter().cloned().collect(); // clone: the tracker keeps its set
            if self.doubtful {
                End::Doubtful(keys)
            } else {
                End::Opened(keys)
            }
        } else {
            End::Unclear
        })
    }
}

/// The page a deck's keys name: `requested` if any does, else the most common one, `None` on a tie.
#[must_use]
pub fn identify(requested: Option<u8>, pages: impl IntoIterator<Item = u8>) -> Option<u8> {
    let mut counts = std::collections::BTreeMap::<u8, usize>::new();
    for page in pages {
        *counts.entry(page).or_default() += 1;
    }
    if let Some(page) = requested.filter(|page| counts.contains_key(page)) {
        return Some(page);
    }
    let most = counts.values().copied().max()?;
    let mut top = counts.iter().filter(|(_, count)| **count == most);
    let (page, _) = top.next()?;
    top.next().is_none().then_some(*page)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn tracker(showing: &[&str], old: Option<ProfilePageTracker>) -> (ProfilePageTracker, Instant) {
        let now = Instant::now();
        let tracker = ProfilePageTracker::new(9, Asked::Plugin, keys(showing), old, false, now);
        (tracker, now)
    }

    fn turn(tracker: &mut ProfilePageTracker, from: &[&str], to: &[&str]) {
        for key in from {
            assert!(!tracker.disappeared(key, tracker.since));
        }
        for key in to {
            tracker.appeared(key, tracker.since);
        }
    }

    #[test]
    fn new_keys_are_on_the_page_once_the_window_ends() {
        let (mut tracker, now) = tracker(&["a", "b"], None);
        turn(&mut tracker, &["a", "b"], &["c", "d"]);
        assert_eq!(tracker.end(now), None);
        assert_eq!(
            tracker.end(now + WINDOW),
            Some(End::Opened(keys(&["c", "d"])))
        );
    }

    #[test]
    fn a_page_with_no_keys_counts_as_opened() {
        let (mut tracker, now) = tracker(&["a"], None);
        turn(&mut tracker, &["a"], &[]);
        assert_eq!(tracker.end(now + WINDOW), Some(End::Opened(vec![])));
    }

    #[test]
    fn a_deck_that_showed_no_keys_waits_for_the_window() {
        let (mut tracker, now) = tracker(&[], None);
        assert_eq!(tracker.end(now), None);
        tracker.appeared("c", now);
        assert_eq!(tracker.end(now + WINDOW), Some(End::Opened(keys(&["c"]))));
    }

    #[test]
    fn a_reload_ends_at_once_when_the_last_key_is_back() {
        let (mut tracker, now) = tracker(&["a", "b"], None);
        turn(&mut tracker, &["a", "b"], &["a"]);
        assert_eq!(tracker.end(now), None);
        tracker.appeared("b", now);
        assert_eq!(tracker.end(now), Some(End::Reloaded));
    }

    #[test]
    fn keys_that_never_moved_are_no_refusal() {
        let (tracker, now) = tracker(&["a"], None);
        assert_eq!(tracker.end(now + WINDOW), Some(End::Unclear));
    }

    #[test]
    fn old_and_new_keys_together_are_unclear() {
        let (mut tracker, now) = tracker(&["a"], None);
        tracker.appeared("c", now);
        assert_eq!(tracker.end(now + WINDOW), Some(End::Unclear));
    }

    #[test]
    fn a_new_key_going_away_means_the_deck_turned_again() {
        let (mut tracker, now) = tracker(&["a"], None);
        turn(&mut tracker, &["a"], &["c"]);
        assert!(tracker.disappeared("c", now));
    }

    #[test]
    fn keys_that_come_long_after_the_old_ones_went_are_doubtful() {
        for (gap, doubtful) in [(GAP, false), (GAP * 2, true)] {
            let (mut tracker, now) = tracker(&["a"], None);
            turn(&mut tracker, &["a"], &[]);
            tracker.appeared("c", now + gap);
            tracker.appeared("d", now + gap);
            let keys = keys(&["c", "d"]);
            let expected = if doubtful {
                End::Doubtful(keys)
            } else {
                End::Opened(keys)
            };
            assert_eq!(tracker.end(now + WINDOW), Some(expected));
        }
    }

    #[test]
    fn keys_on_a_deck_that_came_from_another_profile_are_doubtful() {
        let now = Instant::now();
        let mut tracker = ProfilePageTracker::new(9, Asked::Plugin, keys(&[]), None, true, now);
        tracker.appeared("c", now);
        assert_eq!(tracker.end(now + WINDOW), Some(End::Doubtful(keys(&["c"]))));
    }

    #[test]
    fn a_switch_while_tracking_is_never_a_refusal() {
        let (mut first, _) = tracker(&["a"], None);
        turn(&mut first, &["a"], &["b"]);
        let (mut second, now) = tracker(&["b"], Some(first));
        turn(&mut second, &["b"], &["a"]);
        assert_eq!(second.end(now + WINDOW), Some(End::Unclear));
    }

    #[test]
    fn a_switch_while_tracking_still_finds_the_new_page() {
        let (mut first, _) = tracker(&["a"], None);
        turn(&mut first, &["a"], &["b"]);
        let (mut second, now) = tracker(&["b"], Some(first));
        turn(&mut second, &["b"], &["c"]);
        assert_eq!(second.end(now + WINDOW), Some(End::Opened(keys(&["c"]))));
    }

    #[test]
    fn the_requested_page_wins_then_the_most_common() {
        assert_eq!(identify(Some(9), [1, 1, 9]), Some(9));
        assert_eq!(identify(Some(9), [1, 1, 4]), Some(1));
        assert_eq!(identify(None, [1, 4]), None);
        assert_eq!(identify(Some(9), []), None);
    }
}

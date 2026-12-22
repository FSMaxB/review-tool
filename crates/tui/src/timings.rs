//! Latency measurements for the 100 ms budget, printed when `REVIEW_TIMINGS=1`.

use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Timings {
    started: Instant,
    commit_list: Option<Duration>,
    first_diff: Option<Duration>,
    selections: Vec<Duration>,
    /// When the key or mouse event of a selection change arrived, until its diff is drawn.
    pending_selection: Option<Instant>,
}

impl Timings {
    pub fn new(started: Instant) -> Self {
        Self {
            started,
            commit_list: None,
            first_diff: None,
            selections: Vec::new(),
            pending_selection: None,
        }
    }

    pub fn commit_list_drawn(&mut self) {
        self.commit_list
            .get_or_insert_with(|| self.started.elapsed());
    }

    pub fn diff_drawn(&mut self) {
        self.first_diff
            .get_or_insert_with(|| self.started.elapsed());
        if let Some(event_at) = self.pending_selection.take() {
            self.selections.push(event_at.elapsed());
        }
    }

    pub fn selection_requested(&mut self) {
        self.pending_selection.get_or_insert_with(Instant::now);
    }

    pub fn is_waiting_for_diff(&self) -> bool {
        self.first_diff.is_none() || self.pending_selection.is_some()
    }

    pub fn has_commit_list(&self) -> bool {
        self.commit_list.is_some()
    }

    /// `commit_list_ms=<n> first_diff_ms=<n> selection_p50_ms=<n> selection_max_ms=<n>`
    pub fn summary(&self) -> String {
        let millis = |duration: Option<Duration>| {
            duration.map_or_else(
                || "-".to_owned(),
                |duration| duration.as_millis().to_string(),
            )
        };
        let mut sorted = self.selections.clone();
        sorted.sort();
        let median = sorted.get(sorted.len() / 2).copied();
        format!(
            "commit_list_ms={} first_diff_ms={} selection_p50_ms={} selection_max_ms={}",
            millis(self.commit_list),
            millis(self.first_diff),
            millis(median),
            millis(sorted.last().copied()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_reports_dashes_before_anything_was_drawn() {
        // arrange
        let timings = Timings::new(Instant::now());
        let expected = "commit_list_ms=- first_diff_ms=- selection_p50_ms=- selection_max_ms=-";

        // act
        let summary = timings.summary();

        // assert
        assert_eq!(summary, expected);
    }

    #[test]
    fn a_selection_is_measured_until_the_next_diff_is_drawn() {
        // arrange
        let mut timings = Timings::new(Instant::now());
        timings.diff_drawn();

        // act
        timings.selection_requested();
        let waiting_before = timings.is_waiting_for_diff();
        timings.diff_drawn();
        let waiting_after = timings.is_waiting_for_diff();

        // assert
        assert!(waiting_before);
        assert!(!waiting_after);
        assert_eq!(timings.selections.len(), 1);
    }
}

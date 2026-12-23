//! What to do when the client's decoder of the EGFX passthrough stream
//! failed.
//!
//! A failure does not mean that the client cannot play the stream: iPadOS
//! takes the decoder of an app in the background away. So the stream is
//! started again, with a protocol reset that has the server send everything
//! anew, once the page is visible. Only a decoder that keeps failing while
//! somebody looks at it is given up.
//!
//! The client reports such a loss while the page counts as visible more often
//! than not: just before it says that the page is hidden, or with the first
//! frames after it is visible again. Neither counts as a failure in view.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Failures of a visible page within [`WINDOW`] that are answered with a new
/// stream. The next one ends passthrough for this client.
const MAX_RESTARTS: usize = 2;
const WINDOW: Duration = Duration::from_secs(60);
/// How close to the page being hidden or shown a failure is put down to that.
const GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Ask the server for a protocol reset now.
    Restart,
    /// Nothing for now: either the page is hidden, or a restart is under way.
    Wait,
    /// Decode on the server side from now on.
    GiveUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The client plays the stream, as far as is known.
    Playing,
    /// The stream is gone and starts again when the page is visible.
    Lost,
    /// The server was asked for a protocol reset.
    Restarting,
}

#[derive(Debug)]
pub struct Recovery {
    state: State,
    /// The failures that count towards giving up.
    failures: VecDeque<Instant>,
    /// When the page became visible again, until a failure is put down to
    /// that: a decoder that fails again after its restart does count.
    shown_at: Option<Instant>,
}

impl Recovery {
    pub fn new() -> Self {
        Self {
            state: State::Playing,
            failures: VecDeque::new(),
            shown_at: None,
        }
    }

    /// The client's decoder failed.
    pub fn failed(&mut self, now: Instant, visible: bool) -> Action {
        if self.state != State::Playing {
            return Action::Wait;
        }
        if !visible {
            self.state = State::Lost;
            return Action::Wait;
        }
        if self
            .shown_at
            .take()
            .is_some_and(|at| now.saturating_duration_since(at) <= GRACE)
        {
            self.state = State::Restarting;
            return Action::Restart;
        }
        while self
            .failures
            .front()
            .is_some_and(|&at| now.saturating_duration_since(at) > WINDOW)
        {
            self.failures.pop_front();
        }
        if self.failures.len() >= MAX_RESTARTS {
            return Action::GiveUp;
        }
        self.failures.push_back(now);
        self.state = State::Restarting;
        Action::Restart
    }

    /// The page is hidden. A failure just before was the first sign of it.
    pub fn page_hidden(&mut self, now: Instant) {
        self.shown_at = None;
        if self
            .failures
            .back()
            .is_some_and(|&at| now.saturating_duration_since(at) <= GRACE)
        {
            self.failures.pop_back();
        }
    }

    /// The page is visible again.
    pub fn page_shown(&mut self, now: Instant) -> Action {
        if self.state != State::Lost {
            self.shown_at = Some(now);
            return Action::Wait;
        }
        self.state = State::Restarting;
        Action::Restart
    }

    /// Whether the client has no stream to put frames into.
    pub fn is_pending(&self) -> bool {
        self.state != State::Playing
    }

    /// A new stream begins, or passthrough ended.
    pub fn settled(&mut self) {
        self.state = State::Playing;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decoder_lost_in_the_background_starts_again_when_the_page_is_shown() {
        let mut recovery = Recovery::new();
        let now = Instant::now();
        // However often that happens.
        for _ in 0..10 {
            assert_eq!(recovery.failed(now, false), Action::Wait);
            assert!(recovery.is_pending());
            assert_eq!(recovery.page_shown(now), Action::Restart);
            assert!(recovery.is_pending());
            recovery.settled();
            assert!(!recovery.is_pending());
        }
        // Nothing was lost.
        assert_eq!(recovery.page_shown(now), Action::Wait);
    }

    #[test]
    fn a_decoder_that_keeps_failing_in_view_is_given_up() {
        let mut recovery = Recovery::new();
        let now = Instant::now();
        for _ in 0..MAX_RESTARTS {
            assert_eq!(recovery.failed(now, true), Action::Restart);
            recovery.settled();
        }
        assert_eq!(recovery.failed(now, true), Action::GiveUp);
    }

    #[test]
    fn a_failure_right_after_the_page_is_shown_does_not_count() {
        let mut recovery = Recovery::new();
        let mut now = Instant::now();
        for _ in 0..10 {
            recovery.page_hidden(now);
            now += Duration::from_secs(5);
            assert_eq!(recovery.page_shown(now), Action::Wait);
            now += Duration::from_millis(500);
            assert_eq!(recovery.failed(now, true), Action::Restart);
            recovery.settled();
            now += Duration::from_secs(3);
        }
    }

    #[test]
    fn a_failure_just_before_the_page_is_hidden_does_not_count() {
        let mut recovery = Recovery::new();
        let mut now = Instant::now();
        for _ in 0..10 {
            assert_eq!(recovery.failed(now, true), Action::Restart);
            now += Duration::from_millis(400);
            recovery.page_hidden(now);
            recovery.settled();
            now += Duration::from_secs(5);
            assert_eq!(recovery.page_shown(now), Action::Wait);
            now += GRACE + Duration::from_secs(1);
        }
    }

    #[test]
    fn a_decoder_that_goes_on_failing_after_the_page_is_shown_is_given_up() {
        let mut recovery = Recovery::new();
        let now = Instant::now();
        recovery.page_hidden(now);
        assert_eq!(recovery.page_shown(now), Action::Wait);
        // Only the first one is put down to the background.
        for _ in 0..=MAX_RESTARTS {
            assert_eq!(recovery.failed(now, true), Action::Restart);
            recovery.settled();
        }
        assert_eq!(recovery.failed(now, true), Action::GiveUp);
    }

    #[test]
    fn a_failure_long_before_the_page_is_hidden_counts() {
        let mut recovery = Recovery::new();
        let mut now = Instant::now();
        for _ in 0..MAX_RESTARTS {
            assert_eq!(recovery.failed(now, true), Action::Restart);
            recovery.settled();
            now += GRACE + Duration::from_secs(1);
            recovery.page_hidden(now);
            assert_eq!(recovery.page_shown(now), Action::Wait);
            now += GRACE + Duration::from_secs(1);
        }
        assert_eq!(recovery.failed(now, true), Action::GiveUp);
    }

    #[test]
    fn failures_far_apart_do_not_add_up() {
        let mut recovery = Recovery::new();
        let mut now = Instant::now();
        for _ in 0..10 {
            assert_eq!(recovery.failed(now, true), Action::Restart);
            recovery.settled();
            now += WINDOW;
        }
    }

    #[test]
    fn one_restart_at_a_time() {
        let mut recovery = Recovery::new();
        let now = Instant::now();
        assert_eq!(recovery.failed(now, true), Action::Restart);
        assert_eq!(recovery.failed(now, true), Action::Wait);
        assert_eq!(recovery.page_shown(now), Action::Wait);
    }
}

//! Hold-fn timing: a press shorter than `MIN_HOLD` is a tap (e.g. the user meant the
//! Globe key's own action) and is discarded without transcribing.

use std::time::{Duration, Instant};

pub const MIN_HOLD: Duration = Duration::from_millis(250);

#[derive(Debug, PartialEq, Eq)]
pub enum Release {
    /// Held long enough: stop and transcribe.
    Transcribe,
    /// Too short: discard silently.
    Tap,
    /// Up without a matching down (tap started before we were listening).
    Unmatched,
}

#[derive(Default)]
pub struct Press {
    down_at: Option<Instant>,
}

impl Press {
    pub fn down(&mut self, now: Instant) {
        self.down_at = Some(now);
    }

    pub fn up(&mut self, now: Instant) -> Release {
        match self.down_at.take() {
            None => Release::Unmatched,
            Some(at) if now.saturating_duration_since(at) < MIN_HOLD => Release::Tap,
            Some(_) => Release::Transcribe,
        }
    }

    pub fn reset(&mut self) {
        self.down_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_taps_are_ignored_and_holds_transcribe() {
        let t0 = Instant::now();
        let mut p = Press::default();
        assert_eq!(p.up(t0), Release::Unmatched);
        p.down(t0);
        assert_eq!(p.up(t0 + Duration::from_millis(120)), Release::Tap);
        p.down(t0);
        assert_eq!(p.up(t0 + MIN_HOLD), Release::Transcribe);
        assert_eq!(p.up(t0 + MIN_HOLD), Release::Unmatched);
        p.down(t0);
        p.reset();
        assert_eq!(p.up(t0 + Duration::from_secs(2)), Release::Unmatched);
    }
}

//! A call left recording after everybody has gone.
//!
//! A sound, or "Keep recording", moves `last_heard`, and the question goes away by itself. A pause is the
//! person's own and is not counted.

use std::time::{Duration, Instant};

/// Nobody heard for this long: the panel asks.
const QUIET: Duration = Duration::from_secs(10 * 60);
/// The question waits this long for an answer.
const ANSWER: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quiet {
    Fine,
    /// The panel asks; `left` seconds to go.
    Asks {
        left: u32,
    },
    /// The recording stops, and is kept as any other.
    Stop,
}

pub fn quiet(last_heard: Instant, now: Instant) -> Quiet {
    let silence = now.saturating_duration_since(last_heard);
    let Some(asked) = silence.checked_sub(QUIET) else {
        return Quiet::Fine;
    };
    match ANSWER.saturating_sub(asked) {
        Duration::ZERO => Quiet::Stop,
        left => Quiet::Asks {
            left: left.as_secs_f64().ceil() as u32,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn nothing_is_said_while_somebody_was_heard_lately() {
        let heard = Instant::now();
        assert_eq!(quiet(heard, heard), Quiet::Fine);
        assert_eq!(quiet(heard, heard + QUIET - MS), Quiet::Fine);
        // The two are of different threads: a sound may be later than the look.
        assert_eq!(quiet(heard + MS, heard), Quiet::Fine);
    }

    #[test]
    fn it_asks_after_ten_quiet_minutes_and_counts_down() {
        let asks = Instant::now() + QUIET;
        let heard = asks - QUIET;
        assert_eq!(quiet(heard, asks), Quiet::Asks { left: 60 });
        assert_eq!(quiet(heard, asks + 15_400 * MS), Quiet::Asks { left: 45 });
        assert_eq!(quiet(heard, asks + ANSWER - MS), Quiet::Asks { left: 1 });
    }

    #[test]
    fn it_stops_when_the_minute_passes_unanswered() {
        let heard = Instant::now();
        assert_eq!(quiet(heard, heard + QUIET + ANSWER), Quiet::Stop);
        assert_eq!(quiet(heard, heard + 3 * QUIET), Quiet::Stop);
    }

    #[test]
    fn a_sound_or_an_answer_makes_it_fine_again() {
        let asked = Instant::now() + QUIET + 30_000 * MS;
        assert_eq!(quiet(asked, asked + 1000 * MS), Quiet::Fine);
    }
}

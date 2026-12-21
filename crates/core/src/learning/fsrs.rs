//! FSRS-5 inspired spaced-repetition scheduling, implemented directly
//! (no training crate) since all we need is the scheduling formula, not
//! fitting new weights from review logs.
//!
//! Stability is "days until recall probability drops to the desired
//! retention" by definition, so with the default 90% retention target
//! the next interval is simply the (rounded) stability itself. The
//! forgetting curve used to estimate retrievability before a review is
//! the exponential form from the original FSRS paper (`R = 0.9^(t/S)`),
//! which is simpler than the later power-curve variant but keeps the
//! same qualitative behaviour (short lapses shrink stability, repeated
//! good reviews grow it). Time is always passed in, never read from the
//! clock, so scheduling is deterministic and testable.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// Default FSRS-5 parameters (`w0..w18`) published by the Open Spaced
/// Repetition project. `w0..w3` are the initial per-rating stabilities,
/// `w4..w7` and `w11..w14` drive the difficulty/stability updates below.
const W: [f64; 19] = [
    0.4072, 1.1829, 3.1262, 15.4722, 7.2102, 0.5316, 1.0651, 0.0234, 1.616, 0.1544, 1.0824, 1.9813,
    0.0953, 0.2975, 2.2042, 0.2407, 2.9466, 0.5034, 0.6567,
];

const DESIRED_RETENTION: f64 = 0.9;
const MIN_INTERVAL_DAYS: f64 = 1.0 / 1440.0; // one minute, floor so due dates never go backwards

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardLifecycle {
    New,
    Learning,
    Review,
    Relearning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rating {
    Again = 1,
    Hard = 2,
    Good = 3,
    Easy = 4,
}

impl Rating {
    pub fn from_i64(value: i64) -> Option<Rating> {
        match value {
            1 => Some(Rating::Again),
            2 => Some(Rating::Hard),
            3 => Some(Rating::Good),
            4 => Some(Rating::Easy),
            _ => None,
        }
    }

    pub const ALL: [Rating; 4] = [Rating::Again, Rating::Hard, Rating::Good, Rating::Easy];

    fn index(self) -> usize {
        self as usize - 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CardState {
    pub stability: f64,
    pub difficulty: f64,
    pub reps: u32,
    pub lapses: u32,
    pub state: CardLifecycle,
    pub last_review: Option<DateTime<Utc>>,
}

/// The state a freshly created card starts in: no review history yet,
/// due immediately.
pub fn initial_state() -> CardState {
    CardState {
        stability: 0.0,
        difficulty: 0.0,
        reps: 0,
        lapses: 0,
        state: CardLifecycle::New,
        last_review: None,
    }
}

fn clamp_difficulty(d: f64) -> f64 {
    d.clamp(1.0, 10.0)
}

fn initial_difficulty(rating: Rating) -> f64 {
    let g = rating as i32 as f64;
    clamp_difficulty(W[4] - (W[5] * (g - 1.0)).exp() + 1.0)
}

fn initial_stability(rating: Rating) -> f64 {
    W[rating.index()].max(MIN_INTERVAL_DAYS)
}

fn retrievability(elapsed_days: f64, stability: f64) -> f64 {
    if stability <= 0.0 {
        return 1.0;
    }
    DESIRED_RETENTION.powf(elapsed_days / stability)
}

fn next_difficulty(difficulty: f64, rating: Rating) -> f64 {
    let g = rating as i32 as f64;
    let d0_easy = initial_difficulty(Rating::Easy);
    let delta = difficulty - W[6] * (g - 3.0);
    clamp_difficulty(W[7] * d0_easy + (1.0 - W[7]) * delta)
}

fn next_recall_stability(difficulty: f64, stability: f64, r: f64, rating: Rating) -> f64 {
    let hard_penalty = if rating == Rating::Hard { W[15] } else { 1.0 };
    let easy_bonus = if rating == Rating::Easy { W[16] } else { 1.0 };
    let growth = (W[8]).exp()
        * (11.0 - difficulty)
        * stability.powf(-W[9])
        * (((1.0 - r) * W[10]).exp() - 1.0)
        * hard_penalty
        * easy_bonus;
    (stability * (1.0 + growth))
        .max(stability)
        .max(MIN_INTERVAL_DAYS)
}

fn next_lapse_stability(difficulty: f64, stability: f64, r: f64) -> f64 {
    let s = W[11]
        * difficulty.powf(-W[12])
        * (((stability + 1.0).powf(W[13])) - 1.0)
        * ((W[14] * (1.0 - r)).exp());
    s.max(MIN_INTERVAL_DAYS)
        .min(stability.max(MIN_INTERVAL_DAYS))
}

fn due_from_stability(now: DateTime<Utc>, stability_days: f64) -> DateTime<Utc> {
    let days = stability_days.max(MIN_INTERVAL_DAYS);
    now + Duration::milliseconds((days * 86_400_000.0).round() as i64)
}

/// Applies one review to `state`, returning the updated state and the
/// resulting due date. `now` is the moment the review happened.
pub fn review(state: &CardState, rating: Rating, now: DateTime<Utc>) -> (CardState, DateTime<Utc>) {
    let elapsed_days = state
        .last_review
        .map(|last| (now - last).num_milliseconds() as f64 / 86_400_000.0)
        .unwrap_or(0.0)
        .max(0.0);
    let r = retrievability(elapsed_days, state.stability);

    let (difficulty, stability, lapses, lifecycle) = if state.state == CardLifecycle::New {
        let difficulty = initial_difficulty(rating);
        let stability = initial_stability(rating);
        let lifecycle = if rating == Rating::Again {
            CardLifecycle::Learning
        } else {
            CardLifecycle::Review
        };
        (difficulty, stability, state.lapses, lifecycle)
    } else {
        let difficulty = next_difficulty(state.difficulty, rating);
        if rating == Rating::Again {
            let stability = next_lapse_stability(difficulty, state.stability, r);
            (
                difficulty,
                stability,
                state.lapses + 1,
                CardLifecycle::Relearning,
            )
        } else {
            let stability = next_recall_stability(difficulty, state.stability, r, rating);
            (difficulty, stability, state.lapses, CardLifecycle::Review)
        }
    };

    let new_state = CardState {
        stability,
        difficulty,
        reps: state.reps + 1,
        lapses,
        state: lifecycle,
        last_review: Some(now),
    };
    let due = due_from_stability(now, stability);
    (new_state, due)
}

/// The due date each rating would produce right now, without mutating
/// `state`. Ordered `[again, hard, good, easy]`. Clamped to be
/// non-decreasing: the formulas above are faithful to FSRS, but a lapse
/// and a "hard" recall use different equations, so pathological
/// parameter/state combinations could otherwise invert the order the UI
/// relies on.
pub fn preview(state: &CardState, now: DateTime<Utc>) -> [DateTime<Utc>; 4] {
    let mut due: Vec<DateTime<Utc>> = Rating::ALL
        .iter()
        .map(|rating| review(state, *rating, now).1)
        .collect();
    for i in 1..due.len() {
        if due[i] < due[i - 1] {
            due[i] = due[i - 1];
        }
    }
    [due[0], due[1], due[2], due[3]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t(h: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, 0).unwrap() + Duration::hours(h)
    }

    #[test]
    fn good_is_due_later_than_again_for_a_new_card() {
        let now = t(0);
        let (_, due_again) = review(&initial_state(), Rating::Again, now);
        let (_, due_good) = review(&initial_state(), Rating::Good, now);
        assert!(
            due_good > due_again,
            "{due_good} should be after {due_again}"
        );
    }

    #[test]
    fn repeated_good_reviews_grow_the_interval() {
        let now = t(0);
        let (mut state, mut due) = review(&initial_state(), Rating::Good, now);
        let mut prev_interval = due - now;
        for _ in 0..4 {
            let at = due + Duration::hours(1);
            let (next_state, next_due) = review(&state, Rating::Good, at);
            let interval = next_due - at;
            assert!(
                interval > prev_interval,
                "interval {interval} should grow past {prev_interval}"
            );
            state = next_state;
            due = next_due;
            prev_interval = interval;
        }
    }

    #[test]
    fn again_on_a_review_card_adds_a_lapse_and_shortens_the_interval() {
        let now = t(0);
        let (state, due) = review(&initial_state(), Rating::Good, now);
        let review_at = due + Duration::hours(1);
        let good_interval = {
            let (_, good_due) = review(&state, Rating::Good, review_at);
            good_due - review_at
        };
        let (after_lapse, lapse_due) = review(&state, Rating::Again, review_at);
        let lapse_interval = lapse_due - review_at;
        assert_eq!(after_lapse.lapses, state.lapses + 1);
        assert!(
            lapse_interval < good_interval,
            "lapse interval {lapse_interval} should be shorter than the good interval {good_interval}"
        );
    }

    #[test]
    fn preview_is_ordered_again_through_easy() {
        let now = t(0);
        let (state, _) = review(&initial_state(), Rating::Good, now);
        let at = now + Duration::days(2);
        let due = preview(&state, at);
        assert!(due[0] <= due[1]);
        assert!(due[1] <= due[2]);
        assert!(due[2] <= due[3]);
    }

    #[test]
    fn state_json_round_trips() {
        let (state, _) = review(&initial_state(), Rating::Good, t(0));
        let json = serde_json::to_string(&state).unwrap();
        let back: CardState = serde_json::from_str(&json).unwrap();
        assert_eq!(back.stability, state.stability);
        assert_eq!(back.state, state.state);
        assert_eq!(back.last_review, state.last_review);
    }
}

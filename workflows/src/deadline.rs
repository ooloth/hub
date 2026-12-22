use std::time::Duration;

use tokio::time::Instant;

/// When the work a caller started must be done by, so every wait inside it stops in time to report
/// its own cause before the caller gives up.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Deadline(Option<Instant>);

impl Deadline {
    /// A deadline `budget` from now.
    #[must_use]
    pub fn after(budget: Duration) -> Self {
        Self(Some(Instant::now() + budget))
    }

    /// No deadline: each wait keeps only its own limit, as the refresh does.
    #[must_use]
    pub const fn unbounded() -> Self {
        Self(None)
    }

    /// The later of this deadline and `budget` from now, so work that must still run once a caller
    /// is nearly out of time, such as tidying up after a failure, gets at least `budget`. No
    /// deadline stays none.
    #[must_use]
    pub fn at_least(&self, budget: Duration) -> Self {
        match self.0 {
            Some(at) => Self(Some(at.max(Instant::now() + budget))),
            None => Self(None),
        }
    }

    /// How long a wait whose own limit is `own` may take: the shorter of `own` and what is left,
    /// and nothing once the deadline has passed.
    #[must_use]
    pub fn limit(&self, own: Duration) -> Duration {
        match self.0 {
            Some(at) => own.min(at.saturating_duration_since(Instant::now())),
            None => own,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::Deadline;

    #[tokio::test(start_paused = true)]
    async fn a_wait_takes_the_shorter_of_its_own_limit_and_what_is_left() {
        let deadline = Deadline::after(Duration::from_secs(100));
        assert_eq!(
            deadline.limit(Duration::from_secs(60)),
            Duration::from_secs(60)
        );
        tokio::time::advance(Duration::from_secs(70)).await;
        assert_eq!(
            deadline.limit(Duration::from_secs(60)),
            Duration::from_secs(30)
        );
        tokio::time::advance(Duration::from_secs(40)).await;
        assert_eq!(deadline.limit(Duration::from_secs(60)), Duration::ZERO);
    }

    #[test]
    fn without_a_deadline_a_wait_keeps_its_own_limit() {
        assert_eq!(
            Deadline::unbounded().limit(Duration::from_secs(60)),
            Duration::from_secs(60)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn at_least_gives_the_later_of_the_deadline_and_the_budget() {
        let deadline = Deadline::after(Duration::from_secs(100));
        assert_eq!(
            deadline
                .at_least(Duration::from_secs(10))
                .limit(Duration::MAX),
            Duration::from_secs(100)
        );
        tokio::time::advance(Duration::from_secs(95)).await;
        assert_eq!(
            deadline
                .at_least(Duration::from_secs(10))
                .limit(Duration::MAX),
            Duration::from_secs(10)
        );
    }

    #[test]
    fn at_least_leaves_no_deadline_unbounded() {
        assert_eq!(
            Deadline::unbounded().at_least(Duration::from_secs(10)),
            Deadline::unbounded()
        );
    }
}

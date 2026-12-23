use std::time::Duration;

use tokio::time::{Instant, sleep};
use tracing::{debug, error};

const FIRST_DELAY: Duration = Duration::from_secs(5);
const LONGEST_DELAY: Duration = Duration::from_secs(5 * 60);

/// Runs a background worker and starts it again when it panics.
///
/// The process stays up: a panic that one customer's data triggers would come
/// back at every start, and take the API down with the worker. A worker that
/// returns had nothing to do in this installation, or has finished.
pub async fn supervise<F, W>(name: &'static str, start: F)
where
    F: Fn() -> W + Send + 'static,
    W: Future<Output = ()> + Send + 'static,
{
    let mut delay = FIRST_DELAY;

    loop {
        let started = Instant::now();
        let Err(stopped) = tokio::spawn(start()).await else {
            debug!(worker = name, "a background worker ended");
            return;
        };

        if started.elapsed() > LONGEST_DELAY {
            delay = FIRST_DELAY;
        }
        error!(
            worker = name,
            error = %stopped,
            restart_in_seconds = delay.as_secs(),
            "a background worker stopped, it is started again"
        );
        sleep(delay).await;
        delay = (delay * 2).min(LONGEST_DELAY);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_worker_that_panics_is_started_again_until_it_ends() {
        let starts = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&starts);
        let began = Instant::now();

        supervise("test", move || {
            let start = counter.fetch_add(1, Ordering::SeqCst);
            async move { assert!(start >= 2, "a bug") }
        })
        .await;

        assert_eq!(starts.load(Ordering::SeqCst), 3);
        assert!(began.elapsed() >= Duration::from_secs(15));
    }

    #[tokio::test(start_paused = true)]
    async fn the_pause_between_two_starts_stops_growing() {
        let starts = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&starts);
        tokio::spawn(supervise("test", move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { panic!("a bug") }
        }));

        sleep(Duration::from_secs(24 * 60 * 60)).await;

        assert!(starts.load(Ordering::SeqCst) > 24 * 60 / 5 - 5);
    }
}

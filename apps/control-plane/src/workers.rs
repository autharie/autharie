use std::{sync::Arc, time::Duration};

use autharie_api::{args::Args, shutdown::Stopping, state::AppState};
use tokio::{
    task::JoinSet,
    time::{Instant, sleep},
};
use tracing::{debug, error, info, warn};

const FIRST_DELAY: Duration = Duration::from_secs(5);
const LONGEST_DELAY: Duration = Duration::from_secs(5 * 60);

/// The background workers of the process.
pub struct Workers {
    stopping: Stopping,
    running: JoinSet<()>,
}

impl Workers {
    pub fn new(stopping: Stopping) -> Self {
        Self {
            stopping,
            running: JoinSet::new(),
        }
    }

    pub fn on_state<W>(
        &mut self,
        name: &'static str,
        state: &AppState,
        worker: impl Fn(AppState) -> W + Send + 'static,
    ) where
        W: Future<Output = ()> + Send + 'static,
    {
        let state = state.clone();
        self.run(name, move || worker(state.clone()));
    }

    /// For the work done once at start-up. It is safe to cut, so nothing waits
    /// for it when the process stops.
    pub fn on_args<W>(
        &self,
        name: &'static str,
        args: &Arc<Args>,
        worker: impl Fn(Arc<Args>) -> W + Send + 'static,
    ) where
        W: Future<Output = ()> + Send + 'static,
    {
        let args = Arc::clone(args);
        let stopping = self.stopping.clone();
        tokio::spawn(supervise(name, stopping, move || worker(Arc::clone(&args))));
    }

    fn run<F, W>(&mut self, name: &'static str, start: F)
    where
        F: Fn() -> W + Send + 'static,
        W: Future<Output = ()> + Send + 'static,
    {
        self.running
            .spawn(supervise(name, self.stopping.clone(), start));
    }

    /// Once the process has to stop, waits for the passes under way. One that
    /// outlives the deadline is cut, as a crash would cut it.
    pub async fn finish(mut self) {
        self.stopping.wait().await;

        let passes = async { while self.running.join_next().await.is_some() {} };
        tokio::select! {
            () = passes => info!("the background workers are stopped"),
            () = self.stopping.deadline() => {
                warn!("a background worker did not finish in time and is cut");
            }
        }
    }
}

/// Runs a background worker and starts it again when it panics.
///
/// The process stays up: a panic that one customer's data triggers would come
/// back at every start, and take the API down with the worker. A worker that
/// returns had nothing to do in this installation, or has finished.
async fn supervise<F, W>(name: &'static str, stopping: Stopping, start: F)
where
    F: Fn() -> W + Send + 'static,
    W: Future<Output = ()> + Send + 'static,
{
    let mut delay = FIRST_DELAY;

    loop {
        let started = Instant::now();
        let Err(stopped) = tokio::spawn(stopping.clone().stops(start())).await else {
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
        tokio::select! {
            () = stopping.wait() => return,
            () = sleep(delay) => {}
        }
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

        supervise("test", Stopping::channel().1, move || {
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
        tokio::spawn(supervise("test", Stopping::channel().1, move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { panic!("a bug") }
        }));

        sleep(Duration::from_secs(24 * 60 * 60)).await;

        assert!(starts.load(Ordering::SeqCst) > 24 * 60 / 5 - 5);
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_waits_for_the_pass_under_way_but_not_for_ever() {
        for (pass, waited) in [(10, 10), (3600, 25)] {
            let (stop, stopping) = Stopping::channel();
            let mut workers = Workers::new(stopping);
            workers.run("short", || async {});
            workers.run("long", move || sleep(Duration::from_secs(pass)));
            let began = Instant::now();

            stop.send(true).expect("workers to stop");
            workers.finish().await;

            assert_eq!(began.elapsed(), Duration::from_secs(waited));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_worker_that_panicked_is_not_started_again_while_stopping() {
        let (stop, stopping) = Stopping::channel();
        let mut workers = Workers::new(stopping);
        workers.run("test", || async { panic!("a bug") });
        sleep(Duration::from_secs(1)).await;
        let began = Instant::now();

        stop.send(true).expect("workers to stop");
        workers.finish().await;

        assert_eq!(began.elapsed(), Duration::ZERO);
    }
}

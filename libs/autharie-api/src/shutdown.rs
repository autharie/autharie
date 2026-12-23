use std::{io, net::SocketAddr, time::Duration};

use axum::Router;
use axum_server::Handle;
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::watch,
    time::{Interval, sleep},
};
use tracing::info;

/// How long new requests are still accepted once the process has to stop. The
/// addresses of a stopping pod are withdrawn at the same time as it is told to
/// stop, and the proxies take a moment to notice.
const NOTICE: Duration = Duration::from_secs(5);

/// How long the requests and the passes under way have to finish after that.
/// With the notice it stays under the 30 seconds Kubernetes waits before it
/// kills the process.
const DRAIN: Duration = Duration::from_secs(20);

tokio::task_local! {
    static STOPPING: Stopping;
}

/// Tells the server and the background workers that the process has to stop.
#[derive(Clone)]
pub struct Stopping(watch::Receiver<bool>);

impl Stopping {
    pub fn channel() -> (watch::Sender<bool>, Self) {
        let (stop, stopping) = watch::channel(false);
        (stop, Self(stopping))
    }

    pub fn on_sigterm() -> io::Result<Self> {
        let mut sigterm = signal(SignalKind::terminate())?;
        let (stop, stopping) = Self::channel();
        tokio::spawn(async move {
            sigterm.recv().await;
            info!("received SIGTERM, shutting down");
            let _ = stop.send(true);
        });
        Ok(stopping)
    }

    pub async fn wait(&self) {
        if self.0.clone().wait_for(|stop| *stop).await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    /// Ends when everything under way must have finished.
    pub async fn deadline(&self) {
        self.wait().await;
        sleep(NOTICE + DRAIN).await;
    }

    /// Runs a worker whose [`Passes`] end when the process has to stop.
    pub async fn stops<W: Future>(self, worker: W) -> W::Output {
        STOPPING.scope(self, worker).await
    }
}

/// The passes of a background worker. A pass under way is never interrupted,
/// and none starts once the process has to stop.
pub struct Passes {
    ticker: Interval,
    stopping: Option<Stopping>,
}

impl Passes {
    pub fn new(ticker: Interval) -> Self {
        Self {
            ticker,
            stopping: STOPPING.try_with(Clone::clone).ok(),
        }
    }

    pub async fn next(&mut self) -> bool {
        let Some(stopping) = &self.stopping else {
            self.ticker.tick().await;
            return true;
        };

        tokio::select! {
            biased;
            () = stopping.wait() => false,
            _ = self.ticker.tick() => true,
        }
    }
}

pub async fn run_server(addr: SocketAddr, router: Router, stopping: Stopping) {
    info!("listening on {addr}");

    serve(Handle::new(), addr, router, stopping, NOTICE, DRAIN)
        .await
        .expect("error when start server")
}

async fn serve(
    handle: Handle<SocketAddr>,
    addr: SocketAddr,
    router: Router,
    stopping: Stopping,
    notice: Duration,
    drain: Duration,
) -> io::Result<()> {
    let server = axum_server::bind(addr)
        .handle(handle.clone())
        .serve(router.into_make_service());
    let stop = async move {
        stopping.wait().await;
        sleep(notice).await;
        handle.graceful_shutdown(Some(drain));
        std::future::pending::<()>().await;
    };

    tokio::select! {
        served = server => served,
        () = stop => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::routing::get;
    use tokio::{
        task::JoinHandle,
        time::{Instant, interval, timeout},
    };

    use super::*;

    const LONG: Duration = Duration::from_secs(10);

    struct Server {
        url: String,
        stop: watch::Sender<bool>,
        serving: JoinHandle<io::Result<()>>,
    }

    async fn server(answer_after: Duration, notice: Duration, drain: Duration) -> Server {
        let router = Router::new().route("/", get(|| async { "up" })).route(
            "/slow",
            get(move || async move {
                sleep(answer_after).await;
                "done"
            }),
        );
        let (stop, stopping) = Stopping::channel();
        let handle = Handle::new();
        let addr = SocketAddr::from(([127, 0, 0, 1], 0));
        let serving = tokio::spawn(serve(handle.clone(), addr, router, stopping, notice, drain));
        let addr = handle.listening().await.expect("a listening server");

        Server {
            url: format!("http://{addr}"),
            stop,
            serving,
        }
    }

    #[tokio::test]
    async fn a_request_under_way_is_answered_before_the_server_ends() {
        let server = server(Duration::from_millis(400), Duration::ZERO, LONG).await;
        let request = tokio::spawn(reqwest::get(format!("{}/slow", server.url)));
        sleep(Duration::from_millis(100)).await;

        server.stop.send(true).expect("a server to stop");

        let answer = request.await.expect("a request").expect("an answer");
        assert_eq!(answer.text().await.expect("a body"), "done");
        timeout(LONG, server.serving)
            .await
            .expect("the server ends")
            .expect("no panic")
            .expect("no error");
        assert!(reqwest::get(&server.url).await.is_err());
    }

    #[tokio::test]
    async fn requests_are_still_accepted_during_the_notice() {
        let server = server(Duration::ZERO, Duration::from_millis(500), LONG).await;

        server.stop.send(true).expect("a server to stop");
        sleep(Duration::from_millis(100)).await;

        assert!(reqwest::get(&server.url).await.is_ok());
    }

    #[tokio::test]
    async fn a_request_that_never_ends_does_not_hold_the_server() {
        let server = server(
            Duration::from_secs(3600),
            Duration::ZERO,
            Duration::from_millis(200),
        )
        .await;
        let request = tokio::spawn(reqwest::get(format!("{}/slow", server.url)));
        sleep(Duration::from_millis(100)).await;

        server.stop.send(true).expect("a server to stop");

        assert!(timeout(LONG, server.serving).await.is_ok());
        assert!(request.await.expect("a request").is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_pass_under_way_finishes_and_no_other_starts() {
        let (stop, stopping) = Stopping::channel();
        let (started, finished) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (starts, ends) = (Arc::clone(&started), Arc::clone(&finished));
        let worker = tokio::spawn(stopping.stops(async move {
            let mut passes = Passes::new(interval(Duration::from_secs(60)));
            while passes.next().await {
                starts.fetch_add(1, Ordering::SeqCst);
                sleep(Duration::from_secs(10)).await;
                ends.fetch_add(1, Ordering::SeqCst);
            }
        }));
        sleep(Duration::from_secs(65)).await;
        let asked = Instant::now();

        stop.send(true).expect("a worker to stop");
        worker.await.expect("no panic");

        assert_eq!(asked.elapsed(), Duration::from_secs(5));
        assert_eq!(started.load(Ordering::SeqCst), 2);
        assert_eq!(finished.load(Ordering::SeqCst), 2);
    }
}

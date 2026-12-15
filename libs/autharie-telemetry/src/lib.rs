//! Outgoing HTTP calls as client spans.
//!
//! Every call made through [`TracedSend::send_traced`], [`send`] or [`execute`]
//! gets a span named after its
//! method and host. A call to one of our own services also carries the W3C
//! `traceparent` of that span, so the callee's trace continues this one.
//! Third parties (Stripe, OVH, Scaleway, customer endpoints) get no trace
//! headers.

use opentelemetry::{global, propagation::Injector};
use reqwest::{
    Client, Request, RequestBuilder, Response,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use tracing::{Instrument, Span, field::Empty, info_span};
use tracing_opentelemetry::OpenTelemetrySpanExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Peer {
    Internal,
    External,
}

pub trait TracedSend {
    fn send_traced(self, peer: Peer) -> impl Future<Output = reqwest::Result<Response>> + Send;
}

impl TracedSend for RequestBuilder {
    fn send_traced(self, peer: Peer) -> impl Future<Output = reqwest::Result<Response>> + Send {
        send(self, peer)
    }
}

pub async fn send(builder: RequestBuilder, peer: Peer) -> reqwest::Result<Response> {
    let (client, request) = builder.build_split();
    execute(&client, request?, peer).await
}

pub async fn execute(
    client: &Client,
    mut request: Request,
    peer: Peer,
) -> reqwest::Result<Response> {
    let span = client_span(&request);
    if peer == Peer::Internal {
        inject(&span, request.headers_mut());
    }

    let result = client.execute(request).instrument(span.clone()).await;
    record_outcome(&span, &result);
    result
}

fn client_span(request: &Request) -> Span {
    let method = request.method().as_str();
    let url = request.url();
    let host = url.host_str().unwrap_or("unknown");

    info_span!(
        "http_client",
        otel.name = format!("{method} {host}"),
        otel.kind = "client",
        otel.status_code = Empty,
        http.request.method = method,
        server.address = host,
        server.port = url.port_or_known_default(),
        url.path = url.path(),
        http.response.status_code = Empty,
        error.type = Empty,
    )
}

fn record_outcome(span: &Span, result: &reqwest::Result<Response>) {
    match result {
        Ok(response) => {
            let status = response.status();
            span.record("http.response.status_code", status.as_u16());
            if status.is_client_error() || status.is_server_error() {
                span.record("otel.status_code", "ERROR");
                span.record("error.type", status.as_str());
            }
        }
        Err(error) => {
            span.record("otel.status_code", "ERROR");
            span.record("error.type", error_type(error));
        }
    }
}

fn error_type(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else {
        "transport"
    }
}

fn inject(span: &Span, headers: &mut HeaderMap) {
    let context = span.context();
    global::get_text_map_propagator(|propagator| {
        propagator.inject_context(&context, &mut HeaderInjector(headers));
    });
}

struct HeaderInjector<'a>(&'a mut HeaderMap);

impl Injector for HeaderInjector<'_> {
    fn set(&mut self, key: &str, value: String) {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(key.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            self.0.insert(name, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::HeaderMap as AxumHeaders, routing::get};
    use opentelemetry::trace::TracerProvider as _;
    use opentelemetry_sdk::{propagation::TraceContextPropagator, trace::SdkTracerProvider};
    use tokio::net::TcpListener;
    use tracing::instrument::WithSubscriber;
    use tracing_subscriber::layer::SubscriberExt;

    async fn echo_traceparent() -> String {
        let app = Router::new().route(
            "/",
            get(|headers: AxumHeaders| async move {
                headers
                    .get("traceparent")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_string()
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }

    async fn traceparent_seen_by_peer(peer: Peer) -> String {
        global::set_text_map_propagator(TraceContextPropagator::new());
        let provider = SdkTracerProvider::builder().build();
        let subscriber = tracing_subscriber::registry()
            .with(tracing_opentelemetry::layer().with_tracer(provider.tracer("test")));

        let url = echo_traceparent().await;
        async move {
            let response = send(Client::new().get(&url), peer).await.unwrap();
            response.text().await.unwrap()
        }
        .with_subscriber(subscriber)
        .await
    }

    #[tokio::test]
    async fn an_internal_peer_receives_the_trace_context() {
        let traceparent = traceparent_seen_by_peer(Peer::Internal).await;

        assert!(traceparent.starts_with("00-"), "got {traceparent:?}");
    }

    #[tokio::test]
    async fn an_external_peer_receives_no_trace_context() {
        let traceparent = traceparent_seen_by_peer(Peer::External).await;

        assert_eq!(traceparent, "");
    }
}

use opentelemetry::{global, trace::TracerProvider as _};
use opentelemetry_appender_tracing::layer::OpenTelemetryTracingBridge;
use opentelemetry_otlp::{ExporterBuildError, LogExporter, SpanExporter, WithExportConfig};
use opentelemetry_sdk::{
    Resource, logs::SdkLoggerProvider, propagation::TraceContextPropagator,
    trace::SdkTracerProvider,
};
use tracing_subscriber::{
    EnvFilter, Layer, Registry, filter::filter_fn, layer::SubscriberExt, util::SubscriberInitExt,
};

use crate::args::LogArgs;

const EXPORTER_TARGETS: [&str; 5] = ["opentelemetry", "tonic", "h2", "hyper", "tower"];

#[must_use = "dropping the guard stops the export"]
pub struct Telemetry {
    providers: Option<(SdkTracerProvider, SdkLoggerProvider)>,
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        if let Some((tracer_provider, logger_provider)) = self.providers.take() {
            if let Err(err) = tracer_provider.shutdown() {
                eprintln!("failed to flush the trace exporter: {err}");
            }
            if let Err(err) = logger_provider.shutdown() {
                eprintln!("failed to flush the log exporter: {err}");
            }
        }
    }
}

pub fn init_telemetry(
    args: &LogArgs,
    service_name: &'static str,
) -> Result<Telemetry, ExporterBuildError> {
    let filter = EnvFilter::try_new(&args.filter).unwrap_or_else(|err| {
        eprintln!("invalid log filter: {err}");
        eprintln!("using default log filter: info");
        EnvFilter::new("info")
    });

    let fmt_layer = if args.json {
        tracing_subscriber::fmt::layer()
            .with_writer(std::io::stderr)
            .json()
            .boxed()
    } else {
        tracing_subscriber::fmt::layer()
            .with_writer(std::io::stderr)
            .boxed()
    };

    let Some(endpoint) = args.otlp_endpoint.as_deref() else {
        Registry::default().with(fmt_layer).with(filter).init();
        return Ok(Telemetry { providers: None });
    };

    let resource = resource(service_name);

    let tracer_provider = SdkTracerProvider::builder()
        .with_resource(resource.clone())
        .with_batch_exporter(
            SpanExporter::builder()
                .with_tonic()
                .with_endpoint(endpoint)
                .build()?,
        )
        .build();

    let logger_provider = SdkLoggerProvider::builder()
        .with_resource(resource)
        .with_batch_exporter(
            LogExporter::builder()
                .with_tonic()
                .with_endpoint(endpoint)
                .build()?,
        )
        .build();

    global::set_text_map_propagator(TraceContextPropagator::new());

    let trace_layer =
        tracing_opentelemetry::layer().with_tracer(tracer_provider.tracer(service_name));
    let log_layer =
        OpenTelemetryTracingBridge::new(&logger_provider).with_filter(filter_fn(|metadata| {
            !emitted_by_exporter(metadata.target())
        }));

    Registry::default()
        .with(fmt_layer)
        .with(trace_layer)
        .with(log_layer)
        .with(filter)
        .init();

    Ok(Telemetry {
        providers: Some((tracer_provider, logger_provider)),
    })
}

fn resource(service_name: &'static str) -> Resource {
    let builder = Resource::builder();
    if std::env::var_os("OTEL_SERVICE_NAME").is_some() {
        builder.build()
    } else {
        builder.with_service_name(service_name).build()
    }
}

fn emitted_by_exporter(target: &str) -> bool {
    EXPORTER_TARGETS.iter().any(|exporter| {
        target
            .strip_prefix(exporter)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::") || rest.starts_with('_'))
    })
}

#[cfg(test)]
mod tests {
    use super::emitted_by_exporter;

    #[test]
    fn exporter_events_are_not_exported_as_logs() {
        for target in [
            "opentelemetry_sdk",
            "opentelemetry",
            "tonic::transport",
            "h2::codec",
            "hyper_util::client",
            "tower::buffer",
        ] {
            assert!(emitted_by_exporter(target), "{target}");
        }
    }

    #[test]
    fn application_events_are_exported_as_logs() {
        for target in [
            "autharie_api::router",
            "autharie_core",
            "hyperlocal",
            "towers",
        ] {
            assert!(!emitted_by_exporter(target), "{target}");
        }
    }
}

//! Observability shared by `molcajete-gateway` and `molcajeted`.
//!
//! Everything is opt-in and costs nothing when unused:
//!
//! - **logs** go to stdout, as text (default) or one JSON object per line
//!   (`--log-format json`) for collectors such as Grafana Alloy / Loki;
//! - **metrics** are recorded with the [`metrics`] facade; only when
//!   `--telemetry-listen` is set is a Prometheus recorder installed, and
//!   `GET /metrics` on that address renders them;
//! - **CPU profiles** (`--profiling`, needs the `profiling` feature and
//!   Unix) are served in pprof format at `GET /debug/pprof/profile?seconds=N`,
//!   the endpoint Pyroscope / Alloy `pyroscope.scrape` and `go tool pprof`
//!   expect, and as an SVG at `GET /debug/pprof/flamegraph?seconds=N`.
//!
//! The telemetry listener is separate from the service port so that it is
//! never exposed through the public reverse proxy.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context as _;
use axum::Router;
use axum::http::header;
use axum::routing::get;
use metrics_exporter_prometheus::{Matcher, PrometheusBuilder, PrometheusHandle};
use tokio::sync::watch;
use tracing::info;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::fmt::writer::BoxMakeWriter;

/// Buckets for latency histograms (most of them are hot-path timings in the
/// sub-millisecond to second range).
const LATENCY_BUCKETS: &[f64] = &[
    0.000_25, 0.0005, 0.001, 0.002, 0.004, 0.008, 0.016, 0.033, 0.066, 0.1, 0.25, 0.5, 1.0, 2.5,
    5.0, 10.0,
];
/// Buckets for the time between frames (`*_interval_seconds`). Their bounds
/// lie between the intervals of the common frame rates (16.7, 33.3 and
/// 66.7 ms for 60, 30 and 15 frames per second), which the latency buckets
/// have theirs right next to (33 and 66 ms).
const INTERVAL_BUCKETS: &[f64] = &[
    0.005, 0.01, 0.014, 0.02, 0.025, 0.03, 0.04, 0.05, 0.06, 0.075, 0.1, 0.15, 0.25, 0.5, 1.0,
];
/// Buckets for whole-session durations (`*_duration_seconds`).
const DURATION_BUCKETS: &[f64] = &[
    1.0, 10.0, 60.0, 300.0, 900.0, 1800.0, 3600.0, 7200.0, 14400.0, 28800.0,
];
/// Buckets for frame rates (`*_fps`).
const FPS_BUCKETS: &[f64] = &[
    1.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0, 45.0, 60.0, 90.0, 120.0, 144.0,
];
/// Buckets for queue lengths and other small counts (`*_ops`, `*_frames`,
/// `*_images`).
const COUNT_BUCKETS: &[f64] = &[
    0.0, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 128.0, 256.0, 1024.0,
];
/// Buckets for sizes (`*_bytes`).
const SIZE_BUCKETS: &[f64] = &[
    256.0,
    1024.0,
    4096.0,
    16384.0,
    65536.0,
    262_144.0,
    1_048_576.0,
    4_194_304.0,
    16_777_216.0,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    /// Human readable, one line per event.
    #[default]
    Text,
    /// One JSON object per line (fields flattened, current span included).
    Json,
}

/// Command line / environment options shared by both binaries.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct TelemetryArgs {
    /// Log output format (default: `text`). The level filter comes from `RUST_LOG`.
    #[arg(long, env = "MOLCAJETE_LOG_FORMAT", value_enum)]
    pub log_format: Option<LogFormat>,
    /// Address of the telemetry HTTP listener (`/metrics`, `/healthz` and,
    /// with `--profiling`, `/debug/pprof/*`). Disabled when unset.
    #[arg(long, env = "MOLCAJETE_TELEMETRY_LISTEN")]
    pub telemetry_listen: Option<SocketAddr>,
    /// Serve CPU profiles on the telemetry listener (default: `false`).
    #[arg(
        long,
        env = "MOLCAJETE_PROFILING",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "true"
    )]
    pub profiling: Option<bool>,
}

/// Telemetry settings from a configuration file.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelemetryFileConfig {
    #[serde(default)]
    pub log_format: Option<LogFormat>,
    #[serde(default)]
    pub telemetry_listen: Option<SocketAddr>,
    #[serde(default)]
    pub profiling: Option<bool>,
}

/// Effective telemetry settings after merging CLI flags, environment, file
/// values and defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelemetryConfig {
    pub log_format: LogFormat,
    pub telemetry_listen: Option<SocketAddr>,
    pub profiling: bool,
}

impl TelemetryArgs {
    /// Resolves effective telemetry settings with `flag > env > file > default`.
    pub fn resolve(&self, file: &TelemetryFileConfig) -> TelemetryConfig {
        TelemetryConfig {
            log_format: self.log_format.or(file.log_format).unwrap_or_default(),
            telemetry_listen: self.telemetry_listen.or(file.telemetry_listen),
            profiling: self.profiling.or(file.profiling).unwrap_or(false),
        }
    }
}

/// Installs the global tracing subscriber.
///
/// `default_filter` applies when `RUST_LOG` is not set.
pub fn init_logging(format: LogFormat, default_filter: &str) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| default_filter.into());
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    let builder = match LOG_FILES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    {
        Some(files) => builder
            .with_ansi(false)
            .with_writer(BoxMakeWriter::new(files)),
        None => builder.with_writer(BoxMakeWriter::new(std::io::stdout)),
    };
    match format {
        LogFormat::Text => builder.init(),
        LogFormat::Json => builder
            .json()
            .flatten_event(true)
            .with_current_span(true)
            .with_span_list(false)
            .init(),
    }
}

/// Days of logs that [`log_to_files`] keeps.
const LOG_FILES_KEPT: usize = 14;

static LOG_FILES: Mutex<Option<RollingFileAppender>> = Mutex::new(None);

/// Makes [`init_logging`] write to `<dir>/<name>.<date>.log` instead of
/// standard output, one file a day, for a process without a console.
pub fn log_to_files(dir: &Path, name: &str) -> anyhow::Result<()> {
    let files = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(name)
        .filename_suffix("log")
        .max_log_files(LOG_FILES_KEPT)
        .build(dir)
        .with_context(|| format!("opening the log in {}", dir.display()))?;
    *LOG_FILES.lock().unwrap_or_else(PoisonError::into_inner) = Some(files);
    Ok(())
}

/// Installs the default subscriber if there is none yet, to log an error
/// from before the configuration was read.
pub fn ensure_logging() {
    if !tracing::dispatcher::has_been_set() {
        init_logging(LogFormat::default(), "info");
    }
}

/// Handle returned by [`start`] to toggle runtime telemetry features such as
/// CPU profiling without restarting the process.
#[derive(Clone, Debug, Default)]
pub struct TelemetryHandle {
    profiling: Option<Arc<AtomicBool>>,
}

impl TelemetryHandle {
    /// Returns `true` when the telemetry HTTP listener is running.
    pub fn is_active(&self) -> bool {
        self.profiling.is_some()
    }

    /// Returns `true` when CPU profiling endpoints are currently enabled.
    pub fn profiling_enabled(&self) -> bool {
        self.profiling
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    /// Enables or disables CPU profiling endpoints at runtime.
    ///
    /// Returns `Ok(true)` if the effective state changed.
    pub fn set_profiling(&self, enabled: bool) -> anyhow::Result<bool> {
        let Some(flag) = &self.profiling else {
            if enabled {
                tracing::warn!("--profiling has no effect without --telemetry-listen");
            }
            return Ok(false);
        };
        if enabled && !profiling::is_supported() {
            profiling::unsupported_error()?;
        }
        Ok(flag.swap(enabled, Ordering::Relaxed) != enabled)
    }
}

/// Starts the telemetry listener if one is configured. Must be called from
/// within a tokio runtime, before metrics are recorded (metrics recorded
/// without a recorder are discarded).
pub async fn start(
    config: &TelemetryConfig,
    service: &'static str,
) -> anyhow::Result<TelemetryHandle> {
    let Some(listen) = config.telemetry_listen else {
        if config.profiling {
            tracing::warn!("--profiling has no effect without --telemetry-listen");
        }
        return Ok(TelemetryHandle::default());
    };
    let handle = install_recorder()?;
    metrics::gauge!(
        "molcajete_build_info",
        "service" => service,
        "version" => env!("CARGO_PKG_VERSION"),
    )
    .set(1.0);

    let profiling_flag = Arc::new(AtomicBool::new(config.profiling));
    let mut app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route(
            "/metrics",
            get(move || {
                let handle = handle.clone();
                async move {
                    (
                        [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
                        handle.render(),
                    )
                }
            }),
        );
    app = profiling::routes(app, Arc::clone(&profiling_flag), config.profiling)?;

    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("binding telemetry listener {listen}"))?;
    info!(%listen, profiling = config.profiling, "telemetry listening");
    tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, app).await {
            tracing::error!(error = %err, "telemetry listener failed");
        }
    });
    Ok(TelemetryHandle {
        profiling: Some(profiling_flag),
    })
}

/// The exporter with each histogram family's buckets, picked by name suffix;
/// anything else is a latency.
fn builder() -> anyhow::Result<PrometheusBuilder> {
    Ok(PrometheusBuilder::new()
        .set_buckets(LATENCY_BUCKETS)?
        .set_buckets_for_metric(
            Matcher::Suffix("_duration_seconds".into()),
            DURATION_BUCKETS,
        )?
        .set_buckets_for_metric(
            Matcher::Suffix("_interval_seconds".into()),
            INTERVAL_BUCKETS,
        )?
        .set_buckets_for_metric(Matcher::Suffix("_bytes".into()), SIZE_BUCKETS)?
        .set_buckets_for_metric(Matcher::Suffix("_fps".into()), FPS_BUCKETS)?
        .set_buckets_for_metric(Matcher::Suffix("_ops".into()), COUNT_BUCKETS)?
        .set_buckets_for_metric(Matcher::Suffix("_frames".into()), COUNT_BUCKETS)?
        .set_buckets_for_metric(Matcher::Suffix("_images".into()), COUNT_BUCKETS)?)
}

fn install_recorder() -> anyhow::Result<PrometheusHandle> {
    let handle = builder()?.install_recorder()?;
    // Histograms are kept in rolling buckets; drain them regularly so memory
    // stays bounded even when nothing scrapes /metrics.
    let upkeep = handle.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            tick.tick().await;
            upkeep.run_upkeep();
        }
    });
    Ok(handle)
}

#[cfg(all(feature = "profiling", unix))]
mod profiling {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use axum::Router;
    use axum::extract::{Query, State};
    use axum::http::{StatusCode, header};
    use axum::response::{IntoResponse, Response};
    use axum::routing::get;
    use pprof::protos::Message as _;
    use serde::Deserialize;

    /// pprof-rs supports one active profiler per process.
    static ACTIVE: Mutex<()> = Mutex::new(());

    const MAX_SECONDS: u64 = 300;

    #[derive(Deserialize)]
    pub(super) struct ProfileQuery {
        seconds: Option<u64>,
        /// Sampling frequency in Hz.
        frequency: Option<i32>,
    }

    pub(super) fn is_supported() -> bool {
        true
    }

    pub(super) fn unsupported_error() -> anyhow::Result<()> {
        Ok(())
    }

    pub(super) fn routes(
        app: Router,
        enabled: Arc<AtomicBool>,
        _initial_enabled: bool,
    ) -> anyhow::Result<Router> {
        let pprof_router = Router::new()
            .route(
                "/debug/pprof/profile",
                get(|State(enabled): State<Arc<AtomicBool>>, q| serve(enabled, q, Format::Pprof)),
            )
            .route(
                "/debug/pprof/flamegraph",
                get(|State(enabled): State<Arc<AtomicBool>>, q| {
                    serve(enabled, q, Format::Flamegraph)
                }),
            )
            .with_state(enabled);
        Ok(app.merge(pprof_router))
    }

    #[derive(Clone, Copy)]
    enum Format {
        Pprof,
        Flamegraph,
    }

    async fn serve(
        enabled: Arc<AtomicBool>,
        Query(q): Query<ProfileQuery>,
        format: Format,
    ) -> Response {
        if !enabled.load(Ordering::Relaxed) {
            return (StatusCode::NOT_FOUND, "profiling is disabled").into_response();
        }
        let seconds = q.seconds.unwrap_or(10).clamp(1, MAX_SECONDS);
        let frequency = q.frequency.unwrap_or(99).clamp(1, 1000);
        // The profiler guard is not Send; sample on a blocking thread.
        let result = tokio::task::spawn_blocking(move || {
            collect(Duration::from_secs(seconds), frequency, format)
        })
        .await;
        match result {
            Ok(Ok(Some((content_type, body)))) => {
                ([(header::CONTENT_TYPE, content_type)], body).into_response()
            }
            Ok(Ok(None)) => {
                (StatusCode::CONFLICT, "another profile is being collected").into_response()
            }
            Ok(Err(err)) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{err:#}")).into_response(),
            Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
        }
    }

    fn collect(
        duration: Duration,
        frequency: i32,
        format: Format,
    ) -> anyhow::Result<Option<(&'static str, Vec<u8>)>> {
        let Ok(_active) = ACTIVE.try_lock() else {
            return Ok(None);
        };
        let guard = pprof::ProfilerGuardBuilder::default()
            .frequency(frequency)
            .blocklist(&["libc", "libgcc", "pthread", "vdso"])
            .build()?;
        std::thread::sleep(duration);
        let report = guard.report().build()?;
        drop(guard);
        Ok(Some(match format {
            Format::Pprof => ("application/octet-stream", report.pprof()?.encode_to_vec()),
            Format::Flamegraph => {
                let mut svg = Vec::new();
                report.flamegraph(&mut svg)?;
                ("image/svg+xml", svg)
            }
        }))
    }
}

#[cfg(not(all(feature = "profiling", unix)))]
mod profiling {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    pub(super) fn is_supported() -> bool {
        false
    }

    pub(super) fn unsupported_error() -> anyhow::Result<()> {
        if cfg!(unix) {
            anyhow::bail!("--profiling needs a build with the `profiling` feature")
        }
        anyhow::bail!("--profiling is only available on Unix")
    }

    pub(super) fn routes(
        app: axum::Router,
        _enabled: Arc<AtomicBool>,
        initial_enabled: bool,
    ) -> anyhow::Result<axum::Router> {
        if initial_enabled {
            unsupported_error()?;
        }
        Ok(app)
    }
}

/// Set once the process should stop, by [`request_shutdown`].
static SHUTDOWN: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::Sender::new(false));
/// Counts the requests to reload the configuration.
static RELOAD: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::Sender::new(0));

/// Makes [`shutdown_signal`] resolve, now and in later calls. For a Windows
/// service, which is not stopped by a signal.
pub fn request_shutdown() {
    SHUTDOWN.send_replace(true);
}

/// Has the same effect as the signals of [`reload_signal`].
pub fn request_reload() {
    RELOAD.send_modify(|generation| *generation = generation.wrapping_add(1));
}

/// Resolves when the process is asked to stop: Ctrl+C, SIGTERM (what
/// `docker stop` and Kubernetes send; as PID 1 in a container the default
/// action would be ignored), or [`request_shutdown`].
pub async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    let mut requests = SHUTDOWN.subscribe();
    let requested = async {
        // The sender is static, so this only returns once requested.
        let _ = requests.wait_for(|requested| *requested).await;
    };
    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
        () = requested => {}
    }
}

/// Watches for configuration reload requests (`SIGHUP` on Unix, `Ctrl+Break`
/// on Windows, or [`request_reload`]).
///
/// The returned receiver increments its counter on each signal; callers loop on
/// `reload.changed().await.is_ok()`. Must be called from within a tokio runtime.
pub fn reload_signal() -> watch::Receiver<u64> {
    #[cfg(unix)]
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()) {
        Ok(mut sig) => {
            tokio::spawn(async move {
                while sig.recv().await.is_some() {
                    request_reload();
                }
            });
        }
        Err(err) => {
            tracing::warn!(error = %err, "failed to install SIGHUP handler; live reload disabled");
        }
    }
    #[cfg(windows)]
    match tokio::signal::windows::ctrl_break() {
        Ok(mut sig) => {
            tokio::spawn(async move {
                while sig.recv().await.is_some() {
                    request_reload();
                }
            });
        }
        Err(err) => {
            tracing::warn!(error = %err, "failed to install Ctrl+Break handler; live reload disabled");
        }
    }
    RELOAD.subscribe()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;
    use serde::Deserialize as _;
    use serde::de::IntoDeserializer;

    /// Renders one observation of 3 for each histogram through the exporter.
    fn render(names: &[&'static str]) -> String {
        let recorder = builder().unwrap().build_recorder();
        let handle = recorder.handle();
        metrics::with_local_recorder(&recorder, || {
            for name in names {
                metrics::histogram!(*name).record(3.0);
            }
        });
        handle.render()
    }

    #[test]
    fn count_histograms_get_count_buckets() {
        let names = ["molcajeted_frame_images", "molcajeted_unacked_frames"];
        let out = render(&names);
        for name in names {
            assert!(
                out.contains(&format!("{name}_bucket{{le=\"2\"}} 0")),
                "{out}"
            );
            assert!(
                out.contains(&format!("{name}_bucket{{le=\"4\"}} 1")),
                "{out}"
            );
            assert!(
                out.contains(&format!("{name}_bucket{{le=\"1024\"}} 1")),
                "{out}"
            );
            assert!(
                !out.contains(&format!("{name}_bucket{{le=\"0.00025\"}}")),
                "{out}"
            );
        }
    }

    #[test]
    fn frame_intervals_get_buckets_between_the_frame_rates() {
        let name = "molcajeted_frame_interval_seconds";
        let out = render(&[name]);
        for bound in ["0.02", "0.04", "0.075"] {
            assert!(
                out.contains(&format!("{name}_bucket{{le=\"{bound}\"}} 0")),
                "{out}"
            );
        }
        assert!(
            !out.contains(&format!("{name}_bucket{{le=\"0.033\"}}")),
            "{out}"
        );
    }

    #[test]
    fn latency_histograms_keep_latency_buckets() {
        let name = "molcajeted_frame_flush_seconds";
        let out = render(&[name]);
        assert!(
            out.contains(&format!("{name}_bucket{{le=\"0.00025\"}} 0")),
            "{out}"
        );
        assert!(
            out.contains(&format!("{name}_bucket{{le=\"5\"}} 1")),
            "{out}"
        );
        assert!(
            !out.contains(&format!("{name}_bucket{{le=\"1024\"}}")),
            "{out}"
        );
    }

    #[derive(clap::Parser)]
    struct TestCli {
        #[command(flatten)]
        telemetry: TelemetryArgs,
        #[command(subcommand)]
        command: Option<TestCommand>,
    }

    #[derive(clap::Subcommand)]
    enum TestCommand {
        Sub { arg: String },
    }

    #[test]
    fn telemetry_args_resolve_precedence() {
        let addr_file: SocketAddr = "127.0.0.1:9100".parse().unwrap();
        let addr_cli: SocketAddr = "127.0.0.1:9200".parse().unwrap();
        let file = TelemetryFileConfig {
            log_format: Some(LogFormat::Json),
            telemetry_listen: Some(addr_file),
            profiling: Some(true),
        };

        let defaults = TelemetryArgs::default().resolve(&TelemetryFileConfig::default());
        assert_eq!(
            defaults,
            TelemetryConfig {
                log_format: LogFormat::Text,
                telemetry_listen: None,
                profiling: false,
            }
        );

        let from_file = TelemetryArgs::default().resolve(&file);
        assert_eq!(
            from_file,
            TelemetryConfig {
                log_format: LogFormat::Json,
                telemetry_listen: Some(addr_file),
                profiling: true,
            }
        );

        let cli = TelemetryArgs {
            log_format: Some(LogFormat::Text),
            telemetry_listen: Some(addr_cli),
            profiling: Some(false),
        };
        assert_eq!(
            cli.resolve(&file),
            TelemetryConfig {
                log_format: LogFormat::Text,
                telemetry_listen: Some(addr_cli),
                profiling: false,
            }
        );
    }

    #[test]
    fn profiling_flag_preserves_subcommands_and_explicit_booleans() {
        let bare = TestCli::try_parse_from(["bin", "--profiling", "sub", "alice"]).unwrap();
        assert_eq!(bare.telemetry.profiling, Some(true));
        assert!(matches!(bare.command, Some(TestCommand::Sub { arg }) if arg == "alice"));

        let explicit_false = TestCli::try_parse_from(["bin", "--profiling=false"]).unwrap();
        assert_eq!(explicit_false.telemetry.profiling, Some(false));

        let explicit_true = TestCli::try_parse_from(["bin", "--profiling=true"]).unwrap();
        assert_eq!(explicit_true.telemetry.profiling, Some(true));

        let omitted = TestCli::try_parse_from(["bin", "sub", "alice"]).unwrap();
        assert_eq!(omitted.telemetry.profiling, None);
    }

    #[test]
    fn log_format_deserializes_lowercase() {
        let text = LogFormat::deserialize(
            IntoDeserializer::<serde::de::value::Error>::into_deserializer("text"),
        )
        .expect("text format");
        let json = LogFormat::deserialize(
            IntoDeserializer::<serde::de::value::Error>::into_deserializer("json"),
        )
        .expect("json format");
        assert_eq!(text, LogFormat::Text);
        assert_eq!(json, LogFormat::Json);
    }

    #[cfg(all(feature = "profiling", unix))]
    #[tokio::test]
    async fn profiling_gate_toggles_between_404_and_enabled() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt as _;

        let flag = Arc::new(AtomicBool::new(false));
        let app = profiling::routes(Router::new(), Arc::clone(&flag), false).unwrap();

        let resp = app
            .clone()
            .oneshot(
                Request::get("/debug/pprof/profile?seconds=1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        let handle = TelemetryHandle {
            profiling: Some(Arc::clone(&flag)),
        };
        assert!(!handle.profiling_enabled());
        assert!(handle.set_profiling(true).unwrap());
        assert!(handle.profiling_enabled());
        assert!(!handle.set_profiling(true).unwrap());
        assert!(handle.set_profiling(false).unwrap());
        assert!(!handle.profiling_enabled());
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn a_requested_shutdown_resolves_earlier_and_later_waits() {
        runtime().block_on(async {
            let mut waiting = std::pin::pin!(shutdown_signal());
            let early = tokio::time::timeout(Duration::from_millis(20), &mut waiting).await;
            assert!(early.is_err(), "resolved without a request");
            request_shutdown();
            waiting.await;
            shutdown_signal().await;
        });
    }

    #[test]
    fn a_requested_reload_reaches_the_receiver() {
        runtime().block_on(async {
            let mut reload = reload_signal();
            request_reload();
            tokio::time::timeout(Duration::from_secs(5), reload.changed())
                .await
                .expect("no reload")
                .unwrap();
        });
    }

    #[test]
    fn log_files_are_created_in_an_existing_or_new_directory() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        log_to_files(&logs, "molcajeted").unwrap();
        let name = std::fs::read_dir(&logs)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .file_name()
            .into_string()
            .unwrap();
        assert!(name.starts_with("molcajeted.") && name.ends_with(".log"));
        // Not picked up by a subscriber that another test installs.
        LOG_FILES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

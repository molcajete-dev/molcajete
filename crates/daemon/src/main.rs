//! molcajeted: a proxy daemon for the Guacamole protocol, written in Rust.
//!
//! Accepts Guacamole protocol connections (from `molcajete-gateway` or the stock
//! Java web application), performs the handshake and bridges to the remote
//! desktop protocol selected by the client.

use std::path::{Path, PathBuf};

use clap::Parser as _;
use molcajete_daemon::config::{DaemonCli, DaemonConfig, FileConfig};
use molcajete_daemon::{VideoEncoders, handle};
use tokio::net::TcpListener;
use tracing::{error, info, warn};

const DEFAULT_CONFIG_PATH: &str = "molcajeted.toml";

fn load_config(cli: &DaemonCli) -> anyhow::Result<(DaemonConfig, Option<PathBuf>)> {
    let (file, loaded_from) =
        FileConfig::load_optional(cli.config.as_deref(), Path::new(DEFAULT_CONFIG_PATH))?;
    let config = DaemonConfig::resolve(cli, &file)?;
    Ok((config, loaded_from))
}

async fn apply_runtime(config: &DaemonConfig) -> anyhow::Result<()> {
    molcajete_daemon::set_zstd_images(config.image_zstd);
    molcajete_daemon::set_encode_threads(config.encode_threads);
    molcajete_daemon::configure_resume(molcajete_daemon::ResumeConfig {
        desktop: std::time::Duration::from_secs(config.resume_timeout),
        ssh: std::time::Duration::from_secs(config.resume_timeout_ssh),
        max_detached: config.resume_max_detached,
    });
    if config.video.is_empty() {
        molcajete_daemon::clear_video();
    } else {
        let ffmpeg = config.ffmpeg.clone();
        let encoders =
            tokio::task::spawn_blocking(move || VideoEncoders::detect(ffmpeg.as_deref())).await?;
        info!(encoders = %encoders.describe(), "video encoders");
        molcajete_daemon::init_video(encoders, config.video.clone());
    }
    Ok(())
}

#[cfg(windows)]
const SERVICE: molcajete_service::ServiceSpec = molcajete_service::ServiceSpec {
    name: "molcajeted",
    display_name: "molcajete daemon",
    description: "Remote desktop proxy daemon for molcajete-gateway (RDP, VNC, SSH)",
    executable: "molcajeted.exe",
    config_file: "molcajeted.toml",
    default_config: "# Configuration of the molcajeted service; see docs/configuration.md.\n\
                     bind_host = \"127.0.0.1\"\nbind_port = 4822\n",
    configured_ffmpeg: Some(|path| {
        let (file, _) = FileConfig::load_optional(Some(path), path)?;
        Ok(file.ffmpeg)
    }),
};

fn main() -> anyhow::Result<()> {
    let cli = DaemonCli::parse();
    let runtime = || {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
    };
    #[cfg(windows)]
    if let Some(molcajete_daemon::config::Command::Service(args)) = cli.command.clone() {
        return molcajete_service::execute(&SERVICE, &args, move || {
            let runtime = runtime()?;
            let result = runtime.block_on(serve(cli));
            // Blocking tasks must not hold up the stop.
            runtime.shutdown_background();
            result
        });
    }
    runtime()?.block_on(serve(cli))
}

async fn serve(cli: DaemonCli) -> anyhow::Result<()> {
    let (startup_config, loaded_from) = load_config(&cli)?;

    molcajete_telemetry::init_logging(startup_config.telemetry.log_format, "info,pprof=warn");
    match &loaded_from {
        Some(path) => info!(path = %path.display(), "loaded configuration"),
        None => info!("no molcajeted.toml found, using default configuration"),
    }
    let telemetry_handle =
        molcajete_telemetry::start(&startup_config.telemetry, "molcajeted").await?;
    apply_runtime(&startup_config).await?;

    let listener =
        TcpListener::bind((startup_config.bind_host.as_str(), startup_config.bind_port)).await?;
    info!(
        addr = %listener.local_addr()?,
        video = ?startup_config.video,
        image_zstd = startup_config.image_zstd,
        encode_threads = startup_config.encode_threads,
        resume_timeout = startup_config.resume_timeout,
        resume_timeout_ssh = startup_config.resume_timeout_ssh,
        resume_max_detached = startup_config.resume_max_detached,
        "molcajeted listening"
    );
    molcajete_service::ready();

    let mut reload = molcajete_telemetry::reload_signal();
    let reload_cli = cli.clone();
    let reload_startup = startup_config.clone();
    let reload_task = tokio::spawn(async move {
        while reload.changed().await.is_ok() {
            match load_config(&reload_cli) {
                Ok((next, _)) => {
                    let changed = reload_startup.restart_required_changes(&next);
                    if !changed.is_empty() {
                        warn!(
                            settings = ?changed,
                            "some changed settings require a restart to take effect"
                        );
                    }
                    if let Err(err) = apply_runtime(&next).await {
                        error!(error = %err, "configuration reload failed; keeping current settings");
                        continue;
                    }
                    if let Err(err) = telemetry_handle.set_profiling(next.telemetry.profiling) {
                        warn!(error = %err, "failed to toggle profiling on reload");
                    }
                    info!(
                        video = ?next.video,
                        image_zstd = next.image_zstd,
                        encode_threads = next.encode_threads,
                        resume_timeout = next.resume_timeout,
                        resume_timeout_ssh = next.resume_timeout_ssh,
                        resume_max_detached = next.resume_max_detached,
                        profiling = telemetry_handle.profiling_enabled(),
                        "reloaded configuration"
                    );
                }
                Err(err) => {
                    error!(error = %err, "configuration reload failed; keeping current settings");
                }
            }
        }
    });

    let shutdown = molcajete_telemetry::shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = accepted?;
                tokio::spawn(handle(stream, peer));
            }
            () = &mut shutdown => {
                reload_task.abort();
                info!("shutting down");
                return Ok(());
            }
        }
    }
}

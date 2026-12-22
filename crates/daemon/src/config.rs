//! `molcajeted` configuration: CLI flags, environment variables, TOML file,
//! and precedence resolution (`flag > env > file > default`).

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use molcajete_telemetry::{LogFormat, TelemetryArgs, TelemetryConfig, TelemetryFileConfig};
use serde::Deserialize;

use crate::video::VideoCodec;

/// Default Guacamole listen host when unset everywhere.
pub const DEFAULT_BIND_HOST: &str = "127.0.0.1";
/// Default Guacamole listen port when unset everywhere.
pub const DEFAULT_BIND_PORT: u16 = 4822;
/// Default video codec preference order when unset everywhere.
pub const DEFAULT_VIDEO: &[VideoCodec] = &[VideoCodec::Av1, VideoCodec::H265, VideoCodec::H264];
/// Default lossless zstd image setting when unset everywhere.
pub const DEFAULT_IMAGE_ZSTD: bool = true;
/// Default encode thread count (`0` = automatic).
pub const DEFAULT_ENCODE_THREADS: usize = 0;
/// Default RDP/VNC detached resume grace period in seconds.
pub const DEFAULT_RESUME_TIMEOUT: u64 = 120;
/// Default SSH detached resume grace period in seconds.
pub const DEFAULT_RESUME_TIMEOUT_SSH: u64 = 300;
/// Default maximum concurrently held detached sessions.
pub const DEFAULT_RESUME_MAX_DETACHED: usize = 16;

/// Command line and environment options for `molcajeted`.
///
/// Every option except `--config` is optional so `clap` preserves whether it
/// was supplied by flag/env versus left unset to fall back to `molcajeted.toml`
/// and then the built-in default.
#[derive(clap::Parser, Debug, Clone)]
#[command(version, about)]
pub struct DaemonCli {
    /// Path to the TOML configuration file (defaults to `molcajeted.toml` if present).
    #[arg(short, long, env = "MOLCAJETED_CONFIG")]
    pub config: Option<PathBuf>,
    /// Address to listen on (default: `127.0.0.1`).
    #[arg(short = 'b', long, env = "MOLCAJETED_BIND_HOST")]
    pub bind_host: Option<String>,
    /// Port to listen on (default: `4822`).
    #[arg(short = 'l', long, env = "MOLCAJETED_BIND_PORT")]
    pub bind_port: Option<u16>,
    /// ffmpeg binary used for additional video encoders (default: `ffmpeg`
    /// from PATH, if present).
    #[arg(long, env = "MOLCAJETED_FFMPEG")]
    pub ffmpeg: Option<PathBuf>,
    /// Video codecs that may be used for busy screen areas, most preferred
    /// first among those the client supports: any of `av1`, `h265`, `h264`,
    /// or `none` to always send images (default: `av1,h265,h264`).
    #[arg(long, env = "MOLCAJETED_VIDEO", value_delimiter = ',')]
    pub video: Option<Vec<String>>,
    /// Send lossless updates as zstd images to the clients that announce
    /// the type (molcajete's web client); `false` keeps every client on PNG
    /// (default: `true`).
    #[arg(long, env = "MOLCAJETED_IMAGE_ZSTD", action = clap::ArgAction::Set)]
    pub image_zstd: Option<bool>,
    /// Threads that encode the images of a frame and decode RemoteFX
    /// Progressive tiles side by side, shared by all sessions: 0 for half
    /// the available cores (at most 8), 1 to run inline on the session and
    /// `rdp-gfx` threads (default: `0`).
    #[arg(long, env = "MOLCAJETED_ENCODE_THREADS")]
    pub encode_threads: Option<usize>,
    /// Seconds an RDP or VNC session is kept after its connection to the
    /// gateway ended unasked, for the same browser tab to resume it; 0 ends
    /// it at once. A connection's `resume-timeout` parameter overrides it
    /// (default: `120`).
    #[arg(long, env = "MOLCAJETED_RESUME_TIMEOUT")]
    pub resume_timeout: Option<u64>,
    /// The same for SSH sessions (default: `300`).
    #[arg(long, env = "MOLCAJETED_RESUME_TIMEOUT_SSH")]
    pub resume_timeout_ssh: Option<u64>,
    /// Sessions kept without a client at once; a session whose client
    /// leaves while this many are kept ends at once. A held session keeps
    /// about the memory it had while attached (default: `16`).
    #[arg(long, env = "MOLCAJETED_RESUME_MAX_DETACHED")]
    pub resume_max_detached: Option<usize>,
    #[command(flatten)]
    pub telemetry: TelemetryArgs,
    #[cfg(windows)]
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[cfg(windows)]
#[derive(clap::Subcommand, Debug, Clone)]
pub enum Command {
    /// Installs and controls molcajeted as a Windows service.
    Service(molcajete_service::ServiceArgs),
}

/// Video list accepted in `molcajeted.toml`: either `"h265,h264,av1"` or
/// `["h265", "h264", "av1"]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum VideoList {
    CommaSeparated(String),
    List(Vec<String>),
}

impl VideoList {
    fn as_strings(&self) -> Vec<String> {
        match self {
            Self::CommaSeparated(s) => s.split(',').map(|item| item.trim().to_owned()).collect(),
            Self::List(items) => items.clone(),
        }
    }
}

/// Settings loaded from `molcajeted.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    #[serde(default)]
    pub bind_host: Option<String>,
    #[serde(default)]
    pub bind_port: Option<u16>,
    #[serde(default)]
    pub ffmpeg: Option<PathBuf>,
    #[serde(default)]
    pub video: Option<VideoList>,
    #[serde(default)]
    pub image_zstd: Option<bool>,
    #[serde(default)]
    pub encode_threads: Option<usize>,
    #[serde(default)]
    pub resume_timeout: Option<u64>,
    #[serde(default)]
    pub resume_timeout_ssh: Option<u64>,
    #[serde(default)]
    pub resume_max_detached: Option<usize>,
    #[serde(default)]
    pub log_format: Option<LogFormat>,
    #[serde(default)]
    pub telemetry_listen: Option<SocketAddr>,
    #[serde(default)]
    pub profiling: Option<bool>,
}

impl FileConfig {
    /// Reads and validates a `molcajeted.toml` file.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(path, &text)
    }

    /// Loads `explicit` if given (failing if missing), otherwise loads
    /// `default_path` when present or falls back to [`FileConfig::default`].
    pub fn load_optional(
        explicit: Option<&Path>,
        default_path: &Path,
    ) -> anyhow::Result<(Self, Option<PathBuf>)> {
        if let Some(path) = explicit {
            return Ok((Self::load(path)?, Some(path.to_path_buf())));
        }
        match std::fs::read_to_string(default_path) {
            Ok(text) => Ok((
                Self::parse(default_path, &text)?,
                Some(default_path.to_path_buf()),
            )),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok((Self::default(), None)),
            Err(err) => Err(err).with_context(|| format!("reading {}", default_path.display())),
        }
    }

    fn parse(path: &Path, text: &str) -> anyhow::Result<Self> {
        let cfg: Self =
            toml::from_str(text).with_context(|| format!("parsing {}", path.display()))?;
        if let Some(video) = &cfg.video {
            parse_video_codecs(&video.as_strings())
                .with_context(|| format!("parsing video in {}", path.display()))?;
        }
        Ok(cfg)
    }

    fn telemetry(&self) -> TelemetryFileConfig {
        TelemetryFileConfig {
            log_format: self.log_format,
            telemetry_listen: self.telemetry_listen,
            profiling: self.profiling,
        }
    }
}

/// Effective `molcajeted` configuration after merging flags, env, file, and defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonConfig {
    pub bind_host: String,
    pub bind_port: u16,
    pub ffmpeg: Option<PathBuf>,
    pub video: Vec<VideoCodec>,
    pub image_zstd: bool,
    pub encode_threads: usize,
    pub resume_timeout: u64,
    pub resume_timeout_ssh: u64,
    pub resume_max_detached: usize,
    pub telemetry: TelemetryConfig,
}

impl DaemonConfig {
    /// Merges CLI/environment options over file settings and built-in defaults.
    pub fn resolve(cli: &DaemonCli, file: &FileConfig) -> anyhow::Result<Self> {
        let bind_host = cli
            .bind_host
            .as_deref()
            .filter(|h| !h.is_empty())
            .or_else(|| file.bind_host.as_deref().filter(|h| !h.is_empty()))
            .unwrap_or(DEFAULT_BIND_HOST)
            .to_owned();
        let bind_port = cli
            .bind_port
            .or(file.bind_port)
            .unwrap_or(DEFAULT_BIND_PORT);
        let ffmpeg = cli
            .ffmpeg
            .as_deref()
            .or(file.ffmpeg.as_deref())
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf);
        let video = match (&cli.video, &file.video) {
            (Some(list), _) => parse_video_codecs(list)?,
            (None, Some(list)) => parse_video_codecs(&list.as_strings())?,
            (None, None) => DEFAULT_VIDEO.to_vec(),
        };
        let image_zstd = cli
            .image_zstd
            .or(file.image_zstd)
            .unwrap_or(DEFAULT_IMAGE_ZSTD);
        let encode_threads = cli
            .encode_threads
            .or(file.encode_threads)
            .unwrap_or(DEFAULT_ENCODE_THREADS);
        let resume_timeout = cli
            .resume_timeout
            .or(file.resume_timeout)
            .unwrap_or(DEFAULT_RESUME_TIMEOUT);
        let resume_timeout_ssh = cli
            .resume_timeout_ssh
            .or(file.resume_timeout_ssh)
            .unwrap_or(DEFAULT_RESUME_TIMEOUT_SSH);
        let resume_max_detached = cli
            .resume_max_detached
            .or(file.resume_max_detached)
            .unwrap_or(DEFAULT_RESUME_MAX_DETACHED);
        let telemetry = cli.telemetry.resolve(&file.telemetry());

        Ok(Self {
            bind_host,
            bind_port,
            ffmpeg,
            video,
            image_zstd,
            encode_threads,
            resume_timeout,
            resume_timeout_ssh,
            resume_max_detached,
            telemetry,
        })
    }

    /// Names the settings that changed compared to `next` and require a full
    /// process restart to take effect.
    pub fn restart_required_changes(&self, next: &Self) -> Vec<&'static str> {
        let mut changed = Vec::new();
        if self.bind_host != next.bind_host {
            changed.push("bind_host");
        }
        if self.bind_port != next.bind_port {
            changed.push("bind_port");
        }
        if self.telemetry.log_format != next.telemetry.log_format {
            changed.push("log_format");
        }
        if self.telemetry.telemetry_listen != next.telemetry.telemetry_listen {
            changed.push("telemetry_listen");
        }
        if self.telemetry.telemetry_listen.is_none()
            && self.telemetry.profiling != next.telemetry.profiling
        {
            changed.push("profiling");
        }
        changed
    }
}

/// Parses a list of video codec names (`av1`, `h265`/`hevc`, `h264`/`avc`, or `none`).
pub fn parse_video_codecs(names: &[String]) -> anyhow::Result<Vec<VideoCodec>> {
    let mut codecs = Vec::new();
    let mut saw_none = false;
    for raw in names {
        let item = raw.trim();
        if item.is_empty() {
            continue;
        }
        match item.to_ascii_lowercase().as_str() {
            "none" => saw_none = true,
            "av1" => {
                if !codecs.contains(&VideoCodec::Av1) {
                    codecs.push(VideoCodec::Av1);
                }
            }
            "h265" | "hevc" => {
                if !codecs.contains(&VideoCodec::H265) {
                    codecs.push(VideoCodec::H265);
                }
            }
            "h264" | "avc" => {
                if !codecs.contains(&VideoCodec::H264) {
                    codecs.push(VideoCodec::H264);
                }
            }
            other => bail!("unknown video codec {other:?} (expected av1, h265, h264, or none)"),
        }
    }
    if saw_none && !codecs.is_empty() {
        bail!("video codec \"none\" cannot be combined with other codecs");
    }
    Ok(codecs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[test]
    fn resolves_flag_over_file_over_default() {
        let file: FileConfig = toml::from_str(
            r#"
            bind_host = "10.0.0.5"
            bind_port = 4823
            ffmpeg = "/opt/homebrew/bin/ffmpeg"
            video = ["h265", "h264"]
            image_zstd = false
            encode_threads = 4
            resume_timeout = 60
            resume_timeout_ssh = 90
            resume_max_detached = 8
            log_format = "json"
            telemetry_listen = "127.0.0.1:9101"
            profiling = true
            "#,
        )
        .unwrap();

        let empty_cli = DaemonCli::try_parse_from(["molcajeted"]).unwrap();
        let resolved_defaults = DaemonConfig::resolve(&empty_cli, &FileConfig::default()).unwrap();
        assert_eq!(resolved_defaults.bind_host, "127.0.0.1");
        assert_eq!(resolved_defaults.bind_port, 4822);
        assert_eq!(resolved_defaults.ffmpeg, None);
        assert_eq!(
            resolved_defaults.video,
            vec![VideoCodec::Av1, VideoCodec::H265, VideoCodec::H264]
        );
        assert!(resolved_defaults.image_zstd);
        assert_eq!(resolved_defaults.encode_threads, 0);
        assert_eq!(resolved_defaults.resume_timeout, 120);
        assert_eq!(resolved_defaults.resume_timeout_ssh, 300);
        assert_eq!(resolved_defaults.resume_max_detached, 16);
        assert_eq!(resolved_defaults.telemetry.log_format, LogFormat::Text);
        assert_eq!(resolved_defaults.telemetry.telemetry_listen, None);
        assert!(!resolved_defaults.telemetry.profiling);

        let resolved_file = DaemonConfig::resolve(&empty_cli, &file).unwrap();
        assert_eq!(resolved_file.bind_host, "10.0.0.5");
        assert_eq!(resolved_file.bind_port, 4823);
        assert_eq!(
            resolved_file.ffmpeg.as_deref(),
            Some(Path::new("/opt/homebrew/bin/ffmpeg"))
        );
        assert_eq!(
            resolved_file.video,
            vec![VideoCodec::H265, VideoCodec::H264]
        );
        assert!(!resolved_file.image_zstd);
        assert_eq!(resolved_file.encode_threads, 4);
        assert_eq!(resolved_file.resume_timeout, 60);
        assert_eq!(resolved_file.resume_timeout_ssh, 90);
        assert_eq!(resolved_file.resume_max_detached, 8);
        assert_eq!(resolved_file.telemetry.log_format, LogFormat::Json);
        assert_eq!(
            resolved_file.telemetry.telemetry_listen,
            Some("127.0.0.1:9101".parse().unwrap())
        );
        assert!(resolved_file.telemetry.profiling);

        let flag_cli = DaemonCli::try_parse_from([
            "molcajeted",
            "--bind-host",
            "0.0.0.0",
            "--bind-port",
            "4900",
            "--ffmpeg",
            "/usr/bin/ffmpeg",
            "--video",
            "none",
            "--image-zstd",
            "true",
            "--encode-threads",
            "2",
            "--resume-timeout",
            "15",
            "--resume-timeout-ssh",
            "30",
            "--resume-max-detached",
            "3",
            "--log-format",
            "text",
            "--telemetry-listen",
            "127.0.0.1:9200",
            "--profiling=false",
        ])
        .unwrap();
        let resolved_flag = DaemonConfig::resolve(&flag_cli, &file).unwrap();
        assert_eq!(resolved_flag.bind_host, "0.0.0.0");
        assert_eq!(resolved_flag.bind_port, 4900);
        assert_eq!(
            resolved_flag.ffmpeg.as_deref(),
            Some(Path::new("/usr/bin/ffmpeg"))
        );
        assert!(resolved_flag.video.is_empty());
        assert!(resolved_flag.image_zstd);
        assert_eq!(resolved_flag.encode_threads, 2);
        assert_eq!(resolved_flag.resume_timeout, 15);
        assert_eq!(resolved_flag.resume_timeout_ssh, 30);
        assert_eq!(resolved_flag.resume_max_detached, 3);
        assert_eq!(resolved_flag.telemetry.log_format, LogFormat::Text);
        assert_eq!(
            resolved_flag.telemetry.telemetry_listen,
            Some("127.0.0.1:9200".parse().unwrap())
        );
        assert!(!resolved_flag.telemetry.profiling);
    }

    #[test]
    fn parses_example_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("molcajeted.example.toml");
        std::fs::write(&path, include_str!("../../../molcajeted.example.toml")).unwrap();
        let file = FileConfig::load(&path).unwrap();
        let cli = DaemonCli::try_parse_from(["molcajeted"]).unwrap();
        let cfg = DaemonConfig::resolve(&cli, &file).unwrap();
        assert_eq!(cfg.bind_host, "127.0.0.1");
        assert_eq!(cfg.bind_port, 4822);
    }

    #[test]
    fn rejects_unknown_keys_and_invalid_video() {
        let dir = tempfile::tempdir().unwrap();
        let unknown = dir.path().join("unknown.toml");
        std::fs::write(&unknown, "unknown_setting = 1\n").unwrap();
        assert!(FileConfig::load(&unknown).is_err());

        let bad_video = dir.path().join("bad_video.toml");
        std::fs::write(&bad_video, "video = [\"vp9\"]\n").unwrap();
        assert!(FileConfig::load(&bad_video).is_err());

        let mixed_none = dir.path().join("mixed.toml");
        std::fs::write(&mixed_none, "video = [\"h264\", \"none\"]\n").unwrap();
        assert!(FileConfig::load(&mixed_none).is_err());

        let comma_video = dir.path().join("comma.toml");
        std::fs::write(&comma_video, "video = \"hevc, avc\"\n").unwrap();
        let parsed = FileConfig::load(&comma_video).unwrap();
        let cli = DaemonCli::try_parse_from(["molcajeted"]).unwrap();
        let resolved = DaemonConfig::resolve(&cli, &parsed).unwrap();
        assert_eq!(resolved.video, vec![VideoCodec::H265, VideoCodec::H264]);
    }

    #[test]
    fn load_optional_distinguishes_explicit_and_default_paths() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.toml");
        assert!(FileConfig::load_optional(Some(&missing), &missing).is_err());

        let (cfg, src) = FileConfig::load_optional(None, &missing).unwrap();
        assert!(src.is_none());
        assert_eq!(cfg, FileConfig::default());

        let present = dir.path().join("molcajeted.toml");
        std::fs::write(&present, "bind_port = 4825\n").unwrap();
        let (cfg, src) = FileConfig::load_optional(None, &present).unwrap();
        assert_eq!(src.as_deref(), Some(present.as_path()));
        assert_eq!(cfg.bind_port, Some(4825));
    }

    #[test]
    fn reports_restart_required_changes() {
        let cli = DaemonCli::try_parse_from(["molcajeted"]).unwrap();
        let base = DaemonConfig::resolve(&cli, &FileConfig::default()).unwrap();
        let mut next = base.clone();
        next.video = vec![VideoCodec::H264];
        next.resume_timeout = 10;
        assert!(base.restart_required_changes(&next).is_empty());

        next.bind_host = "0.0.0.0".into();
        next.bind_port = 4999;
        next.telemetry.log_format = LogFormat::Json;
        next.telemetry.telemetry_listen = Some("127.0.0.1:9101".parse().unwrap());
        next.telemetry.profiling = true;
        assert_eq!(
            base.restart_required_changes(&next),
            vec![
                "bind_host",
                "bind_port",
                "log_format",
                "telemetry_listen",
                "profiling"
            ]
        );

        let mut listening = base;
        listening.telemetry.telemetry_listen = Some("127.0.0.1:9101".parse().unwrap());
        let mut toggled = listening.clone();
        toggled.telemetry.profiling = true;
        assert!(listening.restart_required_changes(&toggled).is_empty());
    }
}

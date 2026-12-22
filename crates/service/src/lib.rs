//! Runs the gateway and the daemon as Windows services: the `service`
//! subcommand that installs and controls them, and the connection to the
//! service control manager while they run. Empty on other platforms, apart
//! from [`ready`].

#[cfg(windows)]
mod host;
#[cfg(windows)]
mod install;
#[cfg(any(windows, test))]
mod names;
#[cfg(windows)]
mod system;

#[cfg(windows)]
use std::path::{Path, PathBuf};

/// Tells the service control manager that startup is complete. Does nothing
/// outside a Windows service.
pub fn ready() {
    #[cfg(windows)]
    host::ready();
}

/// Reads the `ffmpeg` setting of a configuration file.
#[cfg(windows)]
pub type FfmpegSetting = fn(&Path) -> anyhow::Result<Option<PathBuf>>;

/// What differs between the services of the two binaries.
#[cfg(windows)]
pub struct ServiceSpec {
    /// Service name unless `--name` is given.
    pub name: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    /// File name of the executable in the installation directory.
    pub executable: &'static str,
    /// File name of the configuration in the service's directory.
    pub config_file: &'static str,
    /// Written when the service is installed without a configuration.
    pub default_config: &'static str,
    /// For a binary that runs ffmpeg.
    pub configured_ffmpeg: Option<FfmpegSetting>,
}

#[cfg(windows)]
#[derive(clap::Args, Debug, Clone)]
pub struct ServiceArgs {
    /// Service name, to install more than one instance.
    #[arg(long, value_parser = names::parse_service_name)]
    name: Option<String>,
    #[command(subcommand)]
    action: Action,
}

#[cfg(windows)]
#[derive(clap::Subcommand, Debug, Clone)]
enum Action {
    /// Installs or updates the service from this executable and starts it.
    Install(InstallArgs),
    /// Stops and removes the service. Keeps its configuration, data and logs.
    Uninstall,
    /// Starts the service.
    Start,
    /// Stops the service.
    Stop,
    /// Reloads the runtime settings without ending sessions.
    Reload,
    /// Shows the state of the service and where its files are.
    Status,
    /// Entry point for the service control manager.
    #[command(hide = true)]
    Run,
}

#[cfg(windows)]
#[derive(clap::Args, Debug, Clone)]
struct InstallArgs {
    /// Configuration file to copy into the service's directory. The one
    /// already there is kept as `.bak`; without this option it stays in use.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Service that has to run first, such as `Tailscale` (repeatable). An
    /// update without this option keeps the current ones.
    #[arg(long, value_name = "SERVICE")]
    depends_on: Vec<String>,
    /// ffmpeg.exe to run where it is, instead of a copy of the configured
    /// one or the one in PATH. Only administrators should be able to
    /// change it.
    #[arg(long)]
    ffmpeg: Option<PathBuf>,
}

/// Runs a `service` subcommand. `serve` is the program itself, for the
/// process that the service control manager starts.
#[cfg(windows)]
pub fn execute(
    spec: &ServiceSpec,
    args: &ServiceArgs,
    serve: impl FnOnce() -> anyhow::Result<()> + Send + 'static,
) -> anyhow::Result<()> {
    let name = args.name.as_deref().unwrap_or(spec.name);
    let paths = system::ServicePaths::new(name)?;
    match &args.action {
        Action::Install(options) => install::install(spec, name, &paths, options),
        Action::Uninstall => install::uninstall(name, &paths),
        Action::Start => install::start(name, &paths),
        Action::Stop => install::stop(name),
        Action::Reload => install::reload(name),
        Action::Status => install::status(name, &paths),
        Action::Run => host::run(name, paths, Box::new(serve)),
    }
}

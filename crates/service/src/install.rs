//! `service install` and the other commands that administer the service.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceDependency,
    ServiceErrorControl, ServiceFailureActions, ServiceFailureResetPeriod, ServiceInfo,
    ServiceStartType, ServiceState, ServiceType, UserEventCode,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};

use crate::system::ServicePaths;
use crate::{InstallArgs, ServiceSpec, names};

const START_TIMEOUT: Duration = Duration::from_secs(120);
const STOP_TIMEOUT: Duration = Duration::from_secs(30);
const RELOAD_CODE: u32 = 128;
const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;

fn os_error(err: &windows_service::Error) -> Option<i32> {
    match err {
        windows_service::Error::Winapi(io) => io.raw_os_error(),
        _ => None,
    }
}

fn explain(err: windows_service::Error, name: &str) -> anyhow::Error {
    match os_error(&err) {
        Some(ERROR_ACCESS_DENIED) => {
            anyhow::anyhow!("access denied; run this from an elevated (administrator) terminal")
        }
        Some(ERROR_SERVICE_DOES_NOT_EXIST) => {
            anyhow::anyhow!("the service {name} is not installed")
        }
        _ => anyhow::Error::new(err).context(format!("service {name}")),
    }
}

fn open(name: &str, access: ServiceAccess) -> anyhow::Result<Service> {
    ServiceManager::local_computer(None::<&OsStr>, ServiceManagerAccess::CONNECT)
        .and_then(|manager| manager.open_service(name, access))
        .map_err(|err| explain(err, name))
}

pub fn install(
    spec: &ServiceSpec,
    name: &str,
    paths: &ServicePaths,
    options: &InstallArgs,
) -> anyhow::Result<()> {
    let manager = ServiceManager::local_computer(
        None::<&OsStr>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|err| explain(err, name))?;
    let executable = paths.program.join(spec.executable);
    let installed = match manager.open_service(name, ServiceAccess::ALL_ACCESS) {
        Ok(service) => Some(service),
        Err(err) if os_error(&err) == Some(ERROR_SERVICE_DOES_NOT_EXIST) => None,
        Err(err) => return Err(explain(err, name)),
    };
    let mut dependencies: Vec<_> = options
        .depends_on
        .iter()
        .map(|service| ServiceDependency::Service(service.into()))
        .collect();
    if let Some(service) = &installed {
        let config = service.query_config().map_err(|err| explain(err, name))?;
        let command_line = config.executable_path.to_string_lossy();
        if !names::runs_executable(&command_line, &executable.to_string_lossy()) {
            bail!(
                "the service {name} exists and runs {command_line}; \
                 remove it first with `service uninstall`"
            );
        }
        if dependencies.is_empty() {
            dependencies = config.dependencies;
        }
    }

    // Everything that can fail on a wrong argument comes before the service
    // is stopped.
    let config = paths.home.join(spec.config_file);
    let new_config = match &options.config {
        Some(source) => {
            let source = std::path::absolute(source)?;
            let text =
                std::fs::read(&source).with_context(|| format!("reading {}", source.display()))?;
            (source != config).then_some(text)
        }
        None if !config.exists() => Some(spec.default_config.as_bytes().to_vec()),
        None => None,
    };
    let config_source = options.config.as_deref().unwrap_or(&config);
    let ffmpeg = match (spec.configured_ffmpeg, &options.ffmpeg) {
        (None, None) => None,
        (None, Some(_)) => bail!("{name} does not run ffmpeg"),
        (Some(_), Some(path)) => {
            let path = std::path::absolute(path)?;
            if !path.is_file() {
                bail!("{} does not exist", path.display());
            }
            Some(Ffmpeg::InPlace(path))
        }
        (Some(read), None) => {
            let configured = if config_source.exists() {
                read(config_source)?
            } else {
                None
            };
            find_ffmpeg(configured)?.map(|source| {
                if source.starts_with(&paths.program) {
                    Ffmpeg::InPlace(source)
                } else {
                    Ffmpeg::Copy(source)
                }
            })
        }
    };

    std::fs::create_dir_all(&paths.program)
        .with_context(|| format!("creating {}", paths.program.display()))?;
    let current = std::env::current_exe()?;
    let update_executable = !same_file(&current, &executable);
    let staged_executable = executable.with_extension("exe.new");
    if update_executable {
        copy(&current, &staged_executable)?;
    }
    let ffmpeg_dir = paths.program.join("ffmpeg");
    let staged_ffmpeg = paths.program.join("ffmpeg.new");
    if let Some(Ffmpeg::Copy(source)) = &ffmpeg {
        remove_dir(&staged_ffmpeg)?;
        copy_ffmpeg(source, &staged_ffmpeg)?;
    }

    if let Some(service) = &installed {
        stop_and_wait(service, name)?;
    }
    if update_executable {
        retry(|| std::fs::rename(&staged_executable, &executable))
            .with_context(|| format!("replacing {}", executable.display()))?;
    }
    let ffmpeg_path = match &ffmpeg {
        Some(Ffmpeg::Copy(source)) => {
            retry(|| remove_dir_io(&ffmpeg_dir))
                .and_then(|()| std::fs::rename(&staged_ffmpeg, &ffmpeg_dir))
                .with_context(|| format!("replacing {}", ffmpeg_dir.display()))?;
            println!("Copied ffmpeg from {}", source.display());
            Some(ffmpeg_dir.join("ffmpeg.exe"))
        }
        Some(Ffmpeg::InPlace(path)) => Some(path.clone()),
        None => None,
    };

    let mut launch_arguments: Vec<OsString> = vec!["--config".into(), config.clone().into()];
    if let Some(path) = &ffmpeg_path {
        launch_arguments.extend(["--ffmpeg".into(), path.into()]);
    }
    launch_arguments.extend(["service", "--name", name, "run"].map(OsString::from));
    let display_name = if name == spec.name {
        spec.display_name.to_owned()
    } else {
        format!("{} ({name})", spec.display_name)
    };
    let info = ServiceInfo {
        name: name.into(),
        display_name: display_name.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: executable.clone(),
        launch_arguments,
        dependencies,
        // A virtual account: no password, and no rights beyond its own files.
        account_name: Some(format!("NT SERVICE\\{name}").into()),
        account_password: None,
    };
    let service = match installed {
        Some(service) => {
            service
                .change_config(&info)
                .map_err(|err| explain(err, name))?;
            service
        }
        None => manager
            .create_service(&info, ServiceAccess::ALL_ACCESS)
            .map_err(|err| explain(err, name))?,
    };
    configure(&service, spec).map_err(|err| explain(err, name))?;

    // The service's account exists only once the service does.
    paths.secure(name)?;
    if let Some(text) = new_config {
        if config.exists() {
            let backup = config.with_extension("toml.bak");
            std::fs::rename(&config, &backup)
                .with_context(|| format!("keeping {}", backup.display()))?;
        }
        std::fs::write(&config, text).with_context(|| format!("writing {}", config.display()))?;
    }
    paths.secure_file(&config)?;

    start_and_wait(&service, name, paths)?;
    println!("Installed and started the service {name}.");
    println!("  Executable:    {}", executable.display());
    println!("  Configuration: {}", config.display());
    println!("  Data:          {}", paths.data.display());
    println!("  Logs:          {}", paths.logs.display());
    if spec.configured_ffmpeg.is_some() {
        match ffmpeg_path {
            Some(path) => println!("  ffmpeg:        {}", path.display()),
            None => println!("  ffmpeg:        not found; video mode is off"),
        }
    }
    Ok(())
}

fn configure(service: &Service, spec: &ServiceSpec) -> windows_service::Result<()> {
    service.set_description(spec.description)?;
    service.set_delayed_auto_start(true)?;
    let restart = |seconds| ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(seconds),
    };
    service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(24 * 60 * 60)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![restart(5), restart(30), restart(60)]),
    })?;
    // Also after a startup error, such as an address that is not up yet.
    service.set_failure_actions_on_non_crash_failures(true)
}

pub fn uninstall(name: &str, paths: &ServicePaths) -> anyhow::Result<()> {
    let service = open(name, ServiceAccess::ALL_ACCESS)?;
    stop_and_wait(&service, name)?;
    service.delete().map_err(|err| explain(err, name))?;
    drop(service);
    println!("Removed the service {name}.");
    if paths.program.exists() {
        retry(|| remove_dir_io(&paths.program))
            .with_context(|| format!("removing {}", paths.program.display()))?;
    }
    if paths.home.exists() {
        println!(
            "Its configuration, data and logs are still in {}",
            paths.home.display()
        );
    }
    Ok(())
}

pub fn start(name: &str, paths: &ServicePaths) -> anyhow::Result<()> {
    let service = open(name, ServiceAccess::START | ServiceAccess::QUERY_STATUS)?;
    start_and_wait(&service, name, paths)?;
    println!("Started the service {name}.");
    Ok(())
}

pub fn stop(name: &str) -> anyhow::Result<()> {
    let service = open(name, ServiceAccess::STOP | ServiceAccess::QUERY_STATUS)?;
    stop_and_wait(&service, name)?;
    println!("Stopped the service {name}.");
    Ok(())
}

pub fn reload(name: &str) -> anyhow::Result<()> {
    let service = open(name, ServiceAccess::USER_DEFINED_CONTROL)?;
    let code = UserEventCode::from_raw(RELOAD_CODE).context("reload control code")?;
    service.notify(code).map_err(|err| explain(err, name))?;
    println!("Asked the service {name} to reload; its log has the result.");
    Ok(())
}

pub fn status(name: &str, paths: &ServicePaths) -> anyhow::Result<()> {
    let service = open(
        name,
        ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG,
    )?;
    let status = service.query_status().map_err(|err| explain(err, name))?;
    let config = service.query_config().map_err(|err| explain(err, name))?;
    println!("Service:  {name}");
    println!("State:    {:?}", status.current_state);
    if let Some(id) = status.process_id {
        println!("Process:  {id}");
    }
    if let Some(account) = config.account_name {
        println!("Account:  {}", account.to_string_lossy());
    }
    println!("Command:  {}", config.executable_path.display());
    println!("Logs:     {}", paths.logs.display());
    Ok(())
}

fn start_and_wait(service: &Service, name: &str, paths: &ServicePaths) -> anyhow::Result<()> {
    let state = || {
        service
            .query_status()
            .map(|status| status.current_state)
            .map_err(|err| explain(err, name))
    };
    if state()? == ServiceState::Stopped {
        service
            .start::<&OsStr>(&[])
            .map_err(|err| explain(err, name))?;
    }
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match state()? {
            ServiceState::Running => return Ok(()),
            ServiceState::Stopped => bail!(
                "the service {name} stopped while starting; see the log in {}",
                paths.logs.display()
            ),
            _ if Instant::now() > deadline => bail!(
                "the service {name} is still starting; see the log in {}",
                paths.logs.display()
            ),
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn stop_and_wait(service: &Service, name: &str) -> anyhow::Result<()> {
    let query = || service.query_status().map_err(|err| explain(err, name));
    let mut status = query()?;
    if !matches!(
        status.current_state,
        ServiceState::Stopped | ServiceState::StopPending
    ) {
        service.stop().map_err(|err| explain(err, name))?;
    }
    let deadline = Instant::now() + STOP_TIMEOUT;
    while status.current_state != ServiceState::Stopped {
        if Instant::now() > deadline {
            bail!(
                "the service {name} did not stop within {} s (process {})",
                STOP_TIMEOUT.as_secs(),
                status.process_id.unwrap_or_default()
            );
        }
        std::thread::sleep(Duration::from_millis(200));
        status = query()?;
    }
    Ok(())
}

enum Ffmpeg {
    /// Run from where it is.
    InPlace(PathBuf),
    /// Copy into the installation directory, out of the user's reach.
    Copy(PathBuf),
}

/// The configured ffmpeg or the one in PATH, behind any shim or link.
fn find_ffmpeg(configured: Option<PathBuf>) -> anyhow::Result<Option<PathBuf>> {
    let candidate = match configured {
        Some(path) if path.components().count() > 1 => {
            if !path.is_file() {
                bail!("the configured ffmpeg {} does not exist", path.display());
            }
            Some(path)
        }
        _ => std::env::var_os("PATH").and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join("ffmpeg.exe"))
                .find(|file| file.is_file())
        }),
    };
    let Some(mut path) = candidate else {
        return Ok(None);
    };
    if let Ok(text) = std::fs::read_to_string(path.with_extension("shim")) {
        path = names::shim_target(&text)
            .map(PathBuf::from)
            .with_context(|| format!("reading the shim of {}", path.display()))?;
    }
    // Package managers link to the real directory, which has the libraries.
    let path =
        std::fs::canonicalize(&path).with_context(|| format!("resolving {}", path.display()))?;
    Ok(Some(match path.to_str() {
        Some(text) => names::without_verbatim_prefix(text).into(),
        None => path,
    }))
}

/// Copies ffmpeg with the libraries of a shared build and its license.
fn copy_ffmpeg(source: &Path, target: &Path) -> anyhow::Result<()> {
    std::fs::create_dir(target).with_context(|| format!("creating {}", target.display()))?;
    copy(source, &target.join("ffmpeg.exe"))?;
    let bin = source.parent().context("ffmpeg has no directory")?;
    let is_library = |name: &str| name.ends_with(".dll");
    let is_license = |name: &str| name.starts_with("license") || name.starts_with("copying");
    copy_matching(bin, target, |name| is_library(name) || is_license(name))?;
    if let Some(package) = bin.parent() {
        copy_matching(package, target, is_license)?;
    }
    Ok(())
}

fn copy_matching(from: &Path, to: &Path, matches: impl Fn(&str) -> bool) -> anyhow::Result<()> {
    let entries = std::fs::read_dir(from).with_context(|| format!("reading {}", from.display()))?;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if matches(&name.to_string_lossy().to_lowercase()) && entry.path().is_file() {
            copy(&entry.path(), &to.join(name))?;
        }
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> anyhow::Result<()> {
    std::fs::copy(from, to)
        .map(drop)
        .with_context(|| format!("copying {} to {}", from.display(), to.display()))
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

fn remove_dir_io(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn remove_dir(dir: &Path) -> anyhow::Result<()> {
    remove_dir_io(dir).with_context(|| format!("removing {}", dir.display()))
}

/// Windows keeps an executable locked for a moment after its process ended.
fn retry(mut action: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    for _ in 0..20 {
        if action().is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    action()
}

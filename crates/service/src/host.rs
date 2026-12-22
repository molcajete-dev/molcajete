//! The running service: state reports to, and controls from, the service
//! control manager.

use std::ffi::OsString;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use anyhow::Context as _;
use tracing::{error, info, warn};
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::{define_windows_service, service_dispatcher};

use crate::system::ServicePaths;

/// How long the manager waits for startup, which probes the video encoders
/// or migrates the database.
const START_HINT: Duration = Duration::from_secs(120);
/// How long open connections may delay a stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
const ERROR_FAILED_SERVICE_CONTROLLER_CONNECT: i32 = 1063;

struct Job {
    name: String,
    paths: ServicePaths,
    serve: Box<dyn FnOnce() -> anyhow::Result<()> + Send>,
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);
static HOST: OnceLock<Host> = OnceLock::new();

struct Host {
    handle: ServiceStatusHandle,
    state: Mutex<ServiceState>,
}

impl Host {
    /// Reports `next`, unless the service is already past it.
    fn report(&self, next: ServiceState, exit_code: ServiceExitCode) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let allowed = match *state {
            ServiceState::StartPending => true,
            ServiceState::Running => next != ServiceState::StartPending,
            ServiceState::StopPending => next == ServiceState::Stopped,
            _ => false,
        };
        if !allowed {
            return;
        }
        *state = next;
        let (controls_accepted, wait_hint) = match next {
            ServiceState::StartPending => (
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
                START_HINT,
            ),
            ServiceState::Running => (
                ServiceControlAccept::STOP
                    | ServiceControlAccept::SHUTDOWN
                    | ServiceControlAccept::PARAM_CHANGE,
                Duration::ZERO,
            ),
            ServiceState::StopPending => (
                ServiceControlAccept::empty(),
                STOP_TIMEOUT + Duration::from_secs(5),
            ),
            _ => (ServiceControlAccept::empty(), Duration::ZERO),
        };
        let status = ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: next,
            controls_accepted,
            exit_code,
            checkpoint: 0,
            wait_hint,
            process_id: None,
        };
        if let Err(err) = self.handle.set_service_status(status) {
            error!(error = %err, state = ?next, "failed to report the service state");
        }
    }

    fn stop(&'static self) {
        self.report(ServiceState::StopPending, ServiceExitCode::NO_ERROR);
        molcajete_telemetry::request_shutdown();
        std::thread::spawn(move || {
            std::thread::sleep(STOP_TIMEOUT);
            warn!("still busy after the stop timeout; ending the process");
            self.report(ServiceState::Stopped, ServiceExitCode::NO_ERROR);
            std::process::exit(0);
        });
    }
}

pub fn ready() {
    if let Some(host) = HOST.get() {
        host.report(ServiceState::Running, ServiceExitCode::NO_ERROR);
    }
}

/// Hands the process to the service control manager until the service stops.
pub fn run(
    name: &str,
    paths: ServicePaths,
    serve: Box<dyn FnOnce() -> anyhow::Result<()> + Send>,
) -> anyhow::Result<()> {
    *JOB.lock().unwrap_or_else(PoisonError::into_inner) = Some(Job {
        name: name.to_owned(),
        paths,
        serve,
    });
    service_dispatcher::start(name, ffi_service_main).map_err(|err| match &err {
        windows_service::Error::Winapi(io)
            if io.raw_os_error() == Some(ERROR_FAILED_SERVICE_CONTROLLER_CONNECT) =>
        {
            anyhow::anyhow!("`service run` is for the service control manager; use `service start`")
        }
        _ => anyhow::Error::new(err).context("connecting to the service control manager"),
    })
}

define_windows_service!(ffi_service_main, service_main);

fn service_main(_arguments: Vec<OsString>) {
    let job = JOB.lock().unwrap_or_else(PoisonError::into_inner).take();
    let Some(Job { name, paths, serve }) = job else {
        return;
    };
    let handler = |control| match control {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        ServiceControl::Stop | ServiceControl::Shutdown => {
            if let Some(host) = HOST.get() {
                host.stop();
            }
            ServiceControlHandlerResult::NoError
        }
        // `service reload` sends a user-defined code.
        ServiceControl::ParamChange | ServiceControl::UserEvent(_) => {
            molcajete_telemetry::request_reload();
            ServiceControlHandlerResult::NoError
        }
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    // Without a handle there is nobody to report the failure to.
    let Ok(handle) = service_control_handler::register(&name, handler) else {
        return;
    };
    let host = HOST.get_or_init(|| Host {
        handle,
        state: Mutex::new(ServiceState::StartPending),
    });
    host.report(ServiceState::StartPending, ServiceExitCode::NO_ERROR);

    let result = molcajete_telemetry::log_to_files(&paths.logs, &name)
        .and_then(|()| {
            std::env::set_current_dir(&paths.data)
                .with_context(|| format!("entering {}", paths.data.display()))
        })
        .and_then(|()| serve());
    let exit_code = match result {
        Ok(()) => {
            info!("service stopped");
            ServiceExitCode::NO_ERROR
        }
        Err(err) => {
            molcajete_telemetry::ensure_logging();
            error!(error = format!("{err:#}"), "service failed");
            ServiceExitCode::ServiceSpecific(1)
        }
    };
    host.report(ServiceState::Stopped, exit_code);
}

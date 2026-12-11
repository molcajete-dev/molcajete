//! Connection sequence: TCP (or a channel through SSH jump hosts), security negotiation, TLS upgrade, CredSSP and
//! the rest of the RDP connection sequence, driven by IronRDP's
//! [`ClientConnector`].
//!
//! The sequence is split in two ([`begin`] and [`Negotiated::finish`]) so
//! that missing credentials can be requested from the Guacamole user once it
//! is known that the server selected Network Level Authentication.

use std::io;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use ironrdp_connector::{
    BitmapConfig, ClientConnector, ConnectionOutcome, ConnectionResult, ConnectorError,
    ConnectorErrorKind, Credentials, DesktopSize, ServerName,
};
use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_dvc::DrdynvcClient;
use ironrdp_pdu::gcc::{ConnectionType, KeyboardType};
use ironrdp_pdu::rdp::capability_sets::{
    MajorPlatformType, RailSupportLevel, client_codecs_capabilities,
};
use ironrdp_pdu::rdp::client_info::TimezoneInfo;
use ironrdp_rdpecam::EnumerationClient;
use ironrdp_tokio::{NetworkClient, TokioFramed, Upgraded};
use molcajete_protocol::Status;
use tokio_rustls::client::TlsStream;

use super::audio::SoundSink;
use super::audio_input::AudioInputListener;
use super::clipboard::GuacClipboard;
use super::gfx::GraphicsChannel;
use super::rdpdr_channel::RdpdrChannel;
use super::settings::Settings;
use super::tls;
use crate::jump::{Chain, Upstream, UpstreamError};
use crate::remote::{self, CountingStream};
use crate::video;

/// The upgraded (TLS) transport of an RDP connection.
/// Bytes read from it count towards `molcajeted_remote_received_bytes_total`.
pub type RdpStream = TlsStream<CountingStream<Upstream>>;
pub type RdpFramed = TokioFramed<RdpStream>;

/// Client build number advertised to the server (FreeRDP's). Servers treat
/// very old builds specially: xrdp, for one, never resizes the desktop of a
/// client whose build is 419 or lower.
const CLIENT_BUILD: u32 = 18363;

/// Upper bound for each half of the connection sequence.
const SEQUENCE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("unable to connect to the RDP server: {0}")]
    Upstream(Box<UpstreamError>),
    #[error("timed out while connecting to the RDP server")]
    Timeout,
    #[error("TLS handshake failed: {0}")]
    Tls(io::Error),
    #[error("authentication failed: {0}")]
    Authentication(String),
    #[error("RDP connection failed: {0}")]
    Protocol(String),
    #[error("{0}")]
    Unsupported(&'static str),
}

impl ConnectError {
    /// Guacamole status reported to the client.
    pub fn status(&self) -> Status {
        match self {
            Self::Upstream(err) => err.status(),
            Self::Timeout => Status::UPSTREAM_TIMEOUT,
            Self::Authentication(_) => Status::CLIENT_UNAUTHORIZED,
            Self::Tls(_) | Self::Protocol(_) | Self::Unsupported(_) => Status::UPSTREAM_ERROR,
        }
    }

    fn from_connector(error: ConnectorError) -> Self {
        let message = report(&error);
        match error.kind() {
            ConnectorErrorKind::Credssp(_) | ConnectorErrorKind::AccessDenied => {
                Self::Authentication(message)
            }
            _ => Self::Protocol(message),
        }
    }
}

/// Formats an error with its chain of sources.
pub(super) fn report(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(err) = source {
        let text = err.to_string();
        if !message.contains(&text) {
            message.push_str(": ");
            message.push_str(&text);
        }
        source = err.source();
    }
    message
}

/// Kerberos is not supported, so CredSSP never needs to reach a KDC.
pub(super) struct NoNetwork;

impl NetworkClient for NoNetwork {
    async fn send(
        &mut self,
        _request: &ironrdp_connector::sspi::generator::NetworkRequest,
    ) -> ironrdp_connector::ConnectorResult<Vec<u8>> {
        Err(ironrdp_connector::general_err!(
            "Kerberos is not supported (no KDC access)"
        ))
    }
}

fn connector_config(settings: &Settings) -> ironrdp_connector::Config {
    let codecs = client_codecs_capabilities(&[]).unwrap_or_default();
    ironrdp_connector::Config {
        desktop_size: DesktopSize {
            width: settings.width,
            height: settings.height,
        },
        monitor_layout: None,
        desktop_scale_factor: settings.desktop_scale_factor(),
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: Some(settings.device_scale_factor()),
        monitor_extended_layout: None,
        relative_mouse_input: false,
        enable_tls: settings.security.allows_tls(),
        enable_credssp: settings.security.allows_nla(),
        enable_standard_rdp_security: false,
        credentials: Credentials::UsernamePassword {
            username: settings.username.clone().unwrap_or_default(),
            password: settings.password.clone().unwrap_or_default(),
        },
        domain: settings.domain.clone(),
        client_build: CLIENT_BUILD,
        client_name: settings.client_name.clone(),
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_functional_keys_count: 12,
        keyboard_layout: settings.layout.layout_id(),
        connection_type: ConnectionType::Lan,
        ime_file_name: String::new(),
        bitmap: Some(BitmapConfig {
            lossy_compression: !settings.force_lossless,
            color_depth: settings.color_depth,
            codecs,
        }),
        dig_product_id: String::new(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".to_owned(),
        alternate_shell: settings.initial_program.clone().unwrap_or_default(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
        platform: MajorPlatformType::UNIX,
        hardware_id: None,
        request_data: None,
        // Log on with the given password instead of showing a login screen.
        autologon: settings.password.is_some(),
        // Without this the server mutes the session instead of redirecting
        // its sound.
        enable_audio_playback: settings.audio.is_some(),
        enable_audio_capture: settings.audio_input,
        performance_flags: settings.performance_flags,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        // No bulk compression: IronRDP's reactivation sequence rejects
        // Share Data PDUs flagged as compressed, which xrdp sends after a
        // resize once compression is negotiated. Bitmaps stay compressed by
        // their codecs.
        compression_type: None,
        // Pointer bitmaps are forwarded to the client, not drawn into the image.
        enable_server_pointer: true,
        pointer_software_rendering: false,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: settings.gfx,
    }
}

/// A directory on this host redirected to the server as a drive
/// (`enable-drive`).
pub struct Drive {
    pub name: String,
    pub backend: super::drive::DriveBackend,
}

/// Device ID of the redirected drive.
pub const DRIVE_DEVICE_ID: u32 = 1;

fn build_connector(
    settings: &Settings,
    client_addr: std::net::SocketAddr,
    sound: Option<&SoundSink>,
    audio_input: Option<AudioInputListener>,
    camera_enum: Option<EnumerationClient>,
    drive: Option<Drive>,
    passthrough: Arc<AtomicBool>,
) -> ClientConnector {
    // Display Control is offered even with resize-method=none: the client can
    // turn resizing on during the session and change the scale with it.
    let mut drdynvc =
        DrdynvcClient::new().with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new())));
    if let Some(sound) = sound {
        drdynvc = drdynvc.with_dynamic_channel(sound.dynamic_channel());
    }
    if let Some(audio_input) = audio_input {
        drdynvc = drdynvc.with_listener(audio_input);
    }
    if let Some(camera_enum) = camera_enum {
        drdynvc = drdynvc.with_dynamic_channel(camera_enum);
    }
    if settings.gfx {
        // A server without the graphics pipeline never opens the channel and
        // keeps sending bitmap updates. One that has it may close the
        // channel and open it again, starting over each time, hence the
        // factory instead of a channel that can be opened once.
        drdynvc = drdynvc.with_dynamic_channel_factory(ironrdp_egfx::CHANNEL_NAME, move || {
            GraphicsChannel::new(video::h264_decoder(), Arc::clone(&passthrough))
        });
    }
    let clipboard = GuacClipboard::new(!settings.disable_copy, settings.line_endings);
    let mut connector = ClientConnector::new(connector_config(settings), client_addr)
        .with_static_channel(drdynvc)
        .with_static_channel(ironrdp_cliprdr::Cliprdr::new(Box::new(clipboard)));
    // Device redirection (RDPDR) carries the drive. Windows also only starts
    // RDPSND/AUDIO_INPUT once RDPDR has completed its capability exchange, so
    // sound needs it even with no devices to redirect.
    if let Some(drive) = drive {
        connector = connector.with_static_channel(RdpdrChannel::new(
            ironrdp_rdpdr::Rdpdr::new(Box::new(drive.backend), "molcajete".to_owned())
                .with_drives(Some(vec![(DRIVE_DEVICE_ID, drive.name)])),
        ));
    } else if sound.is_some() || settings.audio_input {
        connector = connector.with_static_channel(RdpdrChannel::new(ironrdp_rdpdr::Rdpdr::new(
            Box::new(ironrdp_rdpdr::NoopRdpdrBackend),
            "molcajete".to_owned(),
        )));
    }
    match sound {
        Some(sound) => connector.with_static_channel(sound.static_channel()),
        None => connector,
    }
}

/// A connection whose security layer is established, before CredSSP and
/// the remaining connection sequence.
pub struct Negotiated {
    connector: ClientConnector,
    framed: RdpFramed,
    upgraded: Upgraded,
    server_public_key: Vec<u8>,
    hostname: String,
}

/// Connects (through the jump hosts, if any), negotiates the security
/// protocol and upgrades to TLS. Sound is redirected to `sound` if given.
#[allow(clippy::too_many_arguments)]
pub async fn begin(
    settings: &Settings,
    jump: &Chain,
    sound: Option<&SoundSink>,
    audio_input: Option<AudioInputListener>,
    camera_enum: Option<EnumerationClient>,
    drive: Option<Drive>,
    passthrough: Arc<AtomicBool>,
) -> Result<Negotiated, ConnectError> {
    let upstream = jump
        .connect(&settings.hostname, settings.port)
        .await
        .map_err(|err| ConnectError::Upstream(Box::new(err)))?;
    let client_addr = upstream.local_addr();
    let tcp = CountingStream::new(upstream, remote::received_bytes("rdp"));

    let mut connector = build_connector(
        settings,
        client_addr,
        sound,
        audio_input,
        camera_enum,
        drive,
        passthrough,
    );
    let mut framed = TokioFramed::new(tcp);
    let should_upgrade = with_timeout(ironrdp_tokio::connect_begin(&mut framed, &mut connector))
        .await?
        .map_err(ConnectError::from_connector)?;

    let (tcp, leftover) = framed.into_inner();
    let (tls_stream, server_public_key) =
        with_timeout(tls::upgrade(tcp, &settings.hostname, settings.ignore_cert))
            .await?
            .map_err(ConnectError::Tls)?;
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);

    Ok(Negotiated {
        connector,
        framed: TokioFramed::new_with_leftover(tls_stream, leftover),
        upgraded,
        server_public_key,
        hostname: settings.hostname.clone(),
    })
}

impl Negotiated {
    /// Credentials CredSSP will need but which are not known yet.
    pub fn missing_credentials(&self) -> Vec<&'static str> {
        missing_credentials(&self.connector)
    }

    /// Supplies a credential requested from the user.
    pub fn set_credential(&mut self, name: &str, value: String) {
        set_credential(&mut self.connector.config, name, value);
    }

    /// Runs CredSSP (if negotiated) and the rest of the connection sequence.
    pub async fn finish(mut self) -> Result<(ConnectionResult, RdpFramed), ConnectError> {
        let server_name = ServerName::new(self.hostname);
        let outcome = with_timeout(ironrdp_tokio::connect_finalize(
            self.upgraded,
            self.connector,
            &mut self.framed,
            &mut NoNetwork,
            server_name,
            self.server_public_key,
            None,
        ))
        .await?
        .map_err(ConnectError::from_connector)?;
        match outcome {
            ConnectionOutcome::Connected(result) => Ok((result, self.framed)),
            ConnectionOutcome::Redirected(_) => Err(ConnectError::Unsupported(
                "the server redirected the connection (load balancing), which is not supported",
            )),
        }
    }
}

/// Credentials a connector still lacks for CredSSP (none unless the server
/// selected NLA).
fn missing_credentials(connector: &ClientConnector) -> Vec<&'static str> {
    if !connector.should_perform_credssp() {
        return Vec::new();
    }
    let Credentials::UsernamePassword { username, password } = &connector.config.credentials else {
        return Vec::new();
    };
    let mut missing = Vec::new();
    if username.is_empty() {
        missing.push("username");
    }
    if password.is_empty() {
        missing.push("password");
    }
    missing
}

fn set_credential(config: &mut ironrdp_connector::Config, name: &str, value: String) {
    match (name, &mut config.credentials) {
        ("domain", _) => config.domain = Some(value),
        ("username", Credentials::UsernamePassword { username, .. }) => *username = value,
        ("password", Credentials::UsernamePassword { password, .. }) => {
            *password = value;
            config.autologon = true;
        }
        _ => {}
    }
}

async fn with_timeout<T>(future: impl Future<Output = T>) -> Result<T, ConnectError> {
    tokio::time::timeout(SEQUENCE_TIMEOUT, future)
        .await
        .map_err(|_| ConnectError::Timeout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handshake::ClientInfo;
    use crate::rdp::audio::AudioEncoding;
    use crate::rdp::settings::ParamSource;

    struct Empty;

    impl ParamSource for Empty {
        fn value(&self, _: &str) -> Option<&str> {
            None
        }
    }

    fn settings() -> Settings {
        Settings::parse(&Empty, &ClientInfo::default()).unwrap()
    }

    #[test]
    fn config_reflects_settings() {
        let mut s = settings();
        s.password = Some("pw".into());
        s.color_depth = 16;
        let config = connector_config(&s);
        assert!(config.enable_tls && config.enable_credssp);
        assert!(!config.enable_standard_rdp_security);
        assert!(config.autologon);
        assert_eq!(config.bitmap.as_ref().map(|b| b.color_depth), Some(16));
        assert_eq!(config.keyboard_layout, 0x409);
        assert!(config.client_build > 419, "xrdp only resizes newer clients");
        assert!(config.enable_server_pointer && !config.pointer_software_rendering);
        assert_eq!(
            (config.desktop_size.width, config.desktop_size.height),
            (1024, 768)
        );
    }

    #[test]
    fn connector_starts_in_initial_state() {
        let connector = build_connector(
            &settings(),
            "127.0.0.1:1".parse().unwrap(),
            None,
            None,
            None,
            None,
            Arc::new(AtomicBool::new(false)),
        );
        assert!(matches!(
            connector.state,
            ironrdp_connector::ClientConnectorState::ConnectionInitiationSendRequest
        ));
        assert!(!connector.config.enable_audio_playback);
        assert!(
            connector
                .static_channels
                .get_by_type::<RdpdrChannel>()
                .is_none()
        );
    }

    #[test]
    fn the_graphics_pipeline_is_offered_unless_disabled() {
        let registered = |settings: &Settings| {
            let connector = build_connector(
                settings,
                "127.0.0.1:1".parse().unwrap(),
                None,
                None,
                None,
                None,
                Arc::new(AtomicBool::new(false)),
            );
            let offered = connector.config.support_dyn_vc_gfx_protocol;
            let channel = connector
                .static_channels
                .get_by_type::<DrdynvcClient>()
                .and_then(|channel| channel.channel_processor_downcast_ref::<DrdynvcClient>())
                .expect("drdynvc")
                .has_registered_dvc::<GraphicsChannel>();
            (offered, channel)
        };
        let mut s = settings();
        assert_eq!(registered(&s), (true, true));
        // Bitmap updates stay available for servers that do not take it up.
        assert!(connector_config(&s).bitmap.is_some());
        s.gfx = false;
        assert_eq!(registered(&s), (false, false));
    }

    #[test]
    fn audio_joins_the_rdpsnd_and_rdpdr_channels() {
        let mut s = settings();
        s.audio = Some(AudioEncoding::L16);
        let (sink, _output) = crate::rdp::audio::output(AudioEncoding::L16);
        let connector = build_connector(
            &s,
            "127.0.0.1:1".parse().unwrap(),
            Some(&sink),
            None,
            None,
            None,
            Arc::new(AtomicBool::new(false)),
        );
        assert!(connector.config.enable_audio_playback);
        assert!(
            connector
                .static_channels
                .get_by_type::<ironrdp_rdpsnd::client::Rdpsnd>()
                .is_some()
        );
        // Without RDPDR, Windows never opens the audio channels.
        assert!(
            connector
                .static_channels
                .get_by_type::<RdpdrChannel>()
                .is_some()
        );
    }

    #[tokio::test]
    async fn a_drive_is_announced_on_rdpdr_without_audio() {
        // Opened as for a session: resolved, and on Windows in plain form.
        let opened = crate::files::Drive::open(crate::files::DriveSettings {
            path: std::env::temp_dir(),
            name: "Files".into(),
            create: false,
            policy: crate::files::Policy {
                download: true,
                upload: true,
                max_size: None,
            },
        })
        .await
        .unwrap();
        let drive = Drive {
            name: "Files".into(),
            backend: crate::rdp::drive::DriveBackend::new(DRIVE_DEVICE_ID, "Files", opened.root())
                .unwrap(),
        };
        let connector = build_connector(
            &settings(),
            "127.0.0.1:1".parse().unwrap(),
            None,
            None,
            None,
            Some(drive),
            Arc::new(AtomicBool::new(false)),
        );
        assert!(!connector.config.enable_audio_playback);
        let rdpdr = connector
            .static_channels
            .get_by_type::<RdpdrChannel>()
            .and_then(|channel| channel.channel_processor_downcast_ref::<RdpdrChannel>())
            .expect("RDPDR")
            .rdpdr();
        assert!(
            rdpdr
                .downcast_backend::<crate::rdp::drive::DriveBackend>()
                .is_some()
        );
    }

    #[test]
    fn audio_input_and_camera_register_drdynvc_and_rdpdr() {
        let mut s = settings();
        s.audio_input = true;
        s.camera = true;
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let (listener, _controller) = crate::rdp::audio_input::AudioInputListener::pair(tx.clone());
        let cam_ctrl = crate::rdp::camera::CameraController::new(tx);
        let connector = build_connector(
            &s,
            "127.0.0.1:1".parse().unwrap(),
            None,
            Some(listener),
            Some(cam_ctrl.enumeration_client()),
            None,
            Arc::new(AtomicBool::new(false)),
        );
        assert!(connector.config.enable_audio_capture);
        assert!(
            connector
                .static_channels
                .get_by_type::<RdpdrChannel>()
                .is_some()
        );
        let drdynvc = connector
            .static_channels
            .get_by_type::<DrdynvcClient>()
            .and_then(|channel| channel.channel_processor_downcast_ref::<DrdynvcClient>())
            .expect("drdynvc");
        assert!(drdynvc.has_channel_name(ironrdp_rdpeai::CHANNEL_NAME));
        assert!(drdynvc.has_registered_dvc::<EnumerationClient>());
    }

    #[test]
    fn credentials_are_requested_only_for_nla() {
        let mut connector = build_connector(
            &settings(),
            "127.0.0.1:1".parse().unwrap(),
            None,
            None,
            None,
            None,
            Arc::new(AtomicBool::new(false)),
        );
        // TLS (or still negotiating): the server authenticates by itself.
        assert!(missing_credentials(&connector).is_empty());
        connector.state = ironrdp_connector::ClientConnectorState::Credssp {
            selected_protocol: ironrdp_pdu::nego::SecurityProtocol::HYBRID,
        };
        assert_eq!(missing_credentials(&connector), ["username", "password"]);
        set_credential(&mut connector.config, "username", "alice".into());
        set_credential(&mut connector.config, "domain", "CORP".into());
        assert_eq!(missing_credentials(&connector), ["password"]);
        assert!(!connector.config.autologon);
        set_credential(&mut connector.config, "password", "secret".into());
        assert!(missing_credentials(&connector).is_empty());
        assert!(connector.config.autologon);
        assert_eq!(connector.config.domain.as_deref(), Some("CORP"));
    }

    #[test]
    fn errors_map_to_guacamole_statuses() {
        let unreachable = ConnectError::Upstream(Box::new(UpstreamError::Unreachable(
            "h:1".into(),
            io::Error::from(io::ErrorKind::ConnectionRefused),
        )));
        assert_eq!(unreachable.status(), Status::UPSTREAM_NOT_FOUND);
        let denied = ConnectError::from_connector(ConnectorError::new(
            "CredSSP",
            ConnectorErrorKind::AccessDenied,
        ));
        assert_eq!(denied.status(), Status::CLIENT_UNAUTHORIZED);
        let general = ConnectError::from_connector(ConnectorError::new(
            "decode",
            ConnectorErrorKind::General,
        ));
        assert_eq!(general.status(), Status::UPSTREAM_ERROR);
        assert_eq!(ConnectError::Timeout.status(), Status::UPSTREAM_TIMEOUT);
    }

    #[tokio::test]
    async fn refused_connections_are_unreachable() {
        // Bind then drop a listener to get a port that refuses connections.
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let mut s = settings();
        s.hostname = "127.0.0.1".into();
        s.port = port;
        let error = begin(
            &s,
            &Chain::default(),
            None,
            None,
            None,
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .err()
        .expect("connection must fail");
        assert_eq!(error.status(), Status::UPSTREAM_NOT_FOUND, "{error}");
    }
}

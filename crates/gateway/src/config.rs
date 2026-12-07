//! Gateway configuration (TOML).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Context, bail};
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub guacd: GuacdConfig,
    /// `[[plugins]]`: external protocol plugins (separate HTTP/WebSocket services).
    #[serde(default)]
    pub plugins: Vec<PluginConfig>,
    #[serde(default)]
    pub database: DatabaseConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    /// Sign-in through an OpenID Connect identity provider.
    #[serde(default)]
    pub oidc: Option<OidcConfig>,
    /// `[ldap]`: password sign-in against an LDAP directory.
    #[serde(default)]
    pub ldap: Option<LdapConfig>,
    /// `[header_auth]`: users named by an authenticating reverse proxy.
    #[serde(default)]
    pub header_auth: Option<HeaderAuthConfig>,
    #[serde(default)]
    pub recordings: RecordingsConfig,
    #[serde(default)]
    pub audit: AuditConfig,
    /// The key stored connection credentials are encrypted with.
    #[serde(default)]
    pub secrets: SecretsConfig,
    #[serde(default)]
    pub history: HistoryConfig,
    #[serde(default)]
    pub api_tokens: ApiTokensConfig,
    #[serde(default)]
    pub sharing: SharingConfig,
    /// `[telemetry]`: log format, Prometheus metrics listener, pprof, and
    /// browser performance reports.
    #[serde(default)]
    pub telemetry: GatewayTelemetryConfig,
    /// Administrators created in the database on startup when no user with
    /// that name exists yet. Existing users and passwords are left alone.
    #[serde(default)]
    pub users: Vec<UserConfig>,
    /// Connections imported into the database on startup when no
    /// connection with that id exists yet.
    #[serde(default)]
    pub connections: Vec<ConnectionConfig>,
}

/// `[telemetry]`: logging, metrics listener, CPU profiling, and client
/// performance reports. CLI flags and `MOLCAJETE_*` environment variables
/// override these keys.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayTelemetryConfig {
    #[serde(default)]
    pub log_format: Option<molcajete_telemetry::LogFormat>,
    #[serde(default)]
    pub telemetry_listen: Option<SocketAddr>,
    #[serde(default)]
    pub profiling: Option<bool>,
    #[serde(default)]
    pub client_reports: Option<bool>,
}

impl GatewayTelemetryConfig {
    pub fn telemetry_file(&self) -> molcajete_telemetry::TelemetryFileConfig {
        molcajete_telemetry::TelemetryFileConfig {
            log_format: self.log_format,
            telemetry_listen: self.telemetry_listen,
            profiling: self.profiling,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseConfig {
    /// `postgres://…`, `mysql://…` (or `mariadb://…`) or `sqlite://…`.
    /// Without one, `<server.data_dir>/molcajete.db` (SQLite) is used.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: None,
            max_connections: default_max_connections(),
        }
    }
}

fn default_max_connections() -> u32 {
    10
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    /// Lifetime of a login session.
    #[serde(default = "default_session_ttl_hours")]
    pub session_ttl_hours: u64,
    /// `[auth.throttle]`: limits on failed password sign-ins.
    #[serde(default)]
    pub throttle: ThrottleConfig,
    /// `[auth.mfa]`: two-step sign-in with TOTP codes.
    #[serde(default)]
    pub mfa: MfaConfig,
    /// `[auth.webauthn]`: passkeys and security keys.
    #[serde(default)]
    pub webauthn: WebauthnConfig,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            session_ttl_hours: default_session_ttl_hours(),
            throttle: ThrottleConfig::default(),
            mfa: MfaConfig::default(),
            webauthn: WebauthnConfig::default(),
        }
    }
}

/// `[auth.mfa]`: two-step sign-in (see `mfa.rs`). Users can turn it on
/// for themselves; `required` (or a group's "require two-step sign-in")
/// makes them set it up at their next password sign-in.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MfaConfig {
    /// Every user must use it for password sign-ins.
    #[serde(default)]
    pub required: bool,
    /// The name authenticator apps show for the account.
    #[serde(default = "default_mfa_issuer")]
    pub issuer: String,
}

/// `[auth.webauthn]`: passkeys and security keys (see `webauthn.rs`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebauthnConfig {
    /// The browser-visible addresses (`https://host[:port]`) where
    /// passkeys can be registered and used; each passkey works only at the
    /// host it was registered at. Without the key, `[server] public_url`;
    /// an empty list turns passkeys off.
    #[serde(default)]
    pub origins: Option<Vec<String>>,
}

impl Default for MfaConfig {
    fn default() -> Self {
        Self {
            required: false,
            issuer: default_mfa_issuer(),
        }
    }
}

fn default_mfa_issuer() -> String {
    "molcajete".into()
}

/// `[auth.throttle]`: how many failed password sign-ins are let through
/// before `429 Too Many Requests` (see `throttle.rs`). A limit of 0 turns
/// it off.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThrottleConfig {
    /// Failed sign-ins from one client address (an IPv6 /64), whatever the
    /// username, within `address_window_secs`.
    #[serde(default = "default_address_failures")]
    pub address_failures: u32,
    #[serde(default = "default_address_window_secs")]
    pub address_window_secs: u64,
    /// Failed sign-ins for one username, from anywhere, within
    /// `username_window_secs`. Not applied to addresses the user signed in
    /// from within `known_address_days`.
    #[serde(default = "default_username_failures")]
    pub username_failures: u32,
    #[serde(default = "default_username_window_secs")]
    pub username_window_secs: u64,
    /// How long an address the user signed in from stays exempt from the
    /// username limit.
    #[serde(default = "default_known_address_days")]
    pub known_address_days: u64,
    /// Password verifications (Argon2) running at once; 0 is the number of
    /// CPUs. Sign-ins beyond that wait up to `verification_wait_secs`, then
    /// get `503 Service Unavailable`.
    #[serde(default)]
    pub max_concurrent_verifications: usize,
    #[serde(default = "default_verification_wait_secs")]
    pub verification_wait_secs: u64,
    /// Where failures, lockouts and the addresses users signed in from are
    /// kept: in this gateway's memory (the default), or in the database,
    /// shared by every replica and kept over restarts.
    #[serde(default)]
    pub store: ThrottleStore,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThrottleStore {
    #[default]
    Memory,
    Database,
}

impl Default for ThrottleConfig {
    fn default() -> Self {
        Self {
            address_failures: default_address_failures(),
            address_window_secs: default_address_window_secs(),
            username_failures: default_username_failures(),
            username_window_secs: default_username_window_secs(),
            known_address_days: default_known_address_days(),
            max_concurrent_verifications: 0,
            verification_wait_secs: default_verification_wait_secs(),
            store: ThrottleStore::default(),
        }
    }
}

fn default_address_failures() -> u32 {
    10
}

fn default_address_window_secs() -> u64 {
    5 * 60
}

fn default_username_failures() -> u32 {
    20
}

fn default_username_window_secs() -> u64 {
    15 * 60
}

fn default_known_address_days() -> u64 {
    30
}

fn default_verification_wait_secs() -> u64 {
    10
}

fn default_session_ttl_hours() -> u64 {
    12
}

/// `[oidc]`: sign-in through an OpenID Connect identity provider
/// (authorization code flow with PKCE).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OidcConfig {
    /// Issuer URL; `<issuer>/.well-known/openid-configuration` is read.
    pub issuer: String,
    pub client_id: String,
    /// The client secret, for confidential clients. `client_secret_file`
    /// or the `MOLCAJETE_OIDC_CLIENT_SECRET` environment variable keep it
    /// out of the file; without any, the gateway is a public client.
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub client_secret_file: Option<PathBuf>,
    /// The browser-visible URL of `/api/auth/oidc/callback`, registered
    /// with the provider.
    pub redirect_url: String,
    /// Scopes besides `openid`.
    #[serde(default = "default_oidc_scopes")]
    pub scopes: Vec<String>,
    /// Claim holding the molcajete username.
    #[serde(default = "default_username_claim")]
    pub username_claim: String,
    /// Claim holding the user's groups (a list of names).
    #[serde(default = "default_groups_claim")]
    pub groups_claim: String,
    /// Shown on the button: "Sign in with <display_name>".
    #[serde(default = "default_oidc_display_name")]
    pub display_name: String,
    /// Members of any of these provider groups get the `admin` role.
    #[serde(default)]
    pub admin_groups: Vec<String>,
    /// Members of any of these provider groups (and none of
    /// `admin_groups`) get the `connection_manager` role.
    #[serde(default)]
    pub connection_manager_groups: Vec<String>,
    /// With `admin_groups` or `connection_manager_groups`, set the user's
    /// own role from them on every sign-in, also lowering it to `user` for
    /// someone who left those groups. `false` only ever raises it.
    #[serde(default = "default_true")]
    pub sync_role: bool,
    /// Make the user a member of exactly the molcajete user groups named in
    /// `groups_claim` on every sign-in (memberships in other groups are
    /// removed).
    #[serde(default)]
    pub sync_groups: bool,
    /// With `sync_groups`, create a molcajete group (role `user`, no
    /// grants) for a provider group that has none; otherwise such names
    /// are skipped.
    #[serde(default)]
    pub create_groups: bool,
    /// With `sync_groups`, only provider groups whose names start with this
    /// are synced (names are kept as they are).
    #[serde(default)]
    pub group_prefix: Option<String>,
    /// Create users that sign in for the first time. `false` only lets in
    /// users an administrator created beforehand (matched by username).
    #[serde(default = "default_true")]
    pub auto_create_users: bool,
    /// Keep the username and password form. `false` hides it and refuses
    /// password sign-in.
    #[serde(default = "default_true")]
    pub password_login: bool,
    /// Where the provider sends the browser after signing out there
    /// (RP-initiated logout); must be registered with the provider.
    #[serde(default)]
    pub post_logout_redirect_url: Option<String>,
}

impl OidcConfig {
    /// What to do with the provider's accounts.
    pub fn mapping(&self) -> crate::directory::Mapping<'_> {
        crate::directory::Mapping {
            auto_create_users: self.auto_create_users,
            admin_groups: &self.admin_groups,
            connection_manager_groups: &self.connection_manager_groups,
            sync_role: self.sync_role,
            sync_groups: self.sync_groups,
            create_groups: self.create_groups,
            group_prefix: self.group_prefix.as_deref(),
        }
    }
}

fn default_oidc_scopes() -> Vec<String> {
    vec!["profile".into(), "email".into()]
}

fn default_username_claim() -> String {
    "preferred_username".into()
}

fn default_groups_claim() -> String {
    "groups".into()
}

fn default_oidc_display_name() -> String {
    "single sign-on".into()
}

pub const OIDC_SECRET_ENV: &str = "MOLCAJETE_OIDC_CLIENT_SECRET";

impl OidcConfig {
    /// The client secret from the environment, `client_secret_file` or
    /// `client_secret`, in that order.
    pub fn resolve_client_secret(&self) -> anyhow::Result<Option<String>> {
        if let Ok(secret) = std::env::var(OIDC_SECRET_ENV)
            && !secret.is_empty()
        {
            return Ok(Some(secret));
        }
        if let Some(path) = &self.client_secret_file {
            let secret = std::fs::read_to_string(path)
                .with_context(|| format!("reading oidc.client_secret_file {}", path.display()))?;
            return Ok(Some(secret.trim().to_owned()));
        }
        Ok(self.client_secret.clone().filter(|s| !s.is_empty()))
    }
}

/// `[ldap]`: users of an LDAP directory (OpenLDAP, Active Directory, …)
/// sign in on the password form (see `ldap.rs`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LdapConfig {
    /// `ldaps://` or `ldap://` URLs, tried in order when one cannot be
    /// reached.
    pub urls: Vec<String>,
    /// Upgrade `ldap://` connections with StartTLS.
    #[serde(default)]
    pub start_tls: bool,
    /// PEM certificates of the CA that signed the directory's certificate,
    /// trusted besides the system's.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
    /// Allow `ldap://` without StartTLS: passwords cross the network in
    /// clear.
    #[serde(default)]
    pub allow_insecure: bool,
    /// Seconds for connecting and for each request.
    #[serde(default = "default_ldap_timeout_secs")]
    pub timeout_secs: u64,
    /// The account the gateway searches with. Without it, entries are
    /// found through `user_dn_template` and read as the user.
    #[serde(default)]
    pub bind_dn: Option<String>,
    #[serde(default)]
    pub bind_password: Option<String>,
    #[serde(default)]
    pub bind_password_file: Option<PathBuf>,
    /// Where users are searched for, with `user_filter`.
    #[serde(default)]
    pub user_base_dn: Option<String>,
    /// `{username}` is replaced with the name typed, escaped.
    #[serde(default = "default_ldap_user_filter")]
    pub user_filter: String,
    /// Instead of a search: the user's DN, `{username}` replaced with the
    /// name typed (escaped), such as `uid={username},ou=people,dc=example,dc=org`.
    #[serde(default)]
    pub user_dn_template: Option<String>,
    /// Attribute holding the molcajete username.
    #[serde(default = "default_ldap_username_attribute")]
    pub username_attribute: String,
    /// Attribute holding an id that does not change when the entry is
    /// renamed or moved.
    #[serde(default = "default_ldap_id_attribute")]
    pub id_attribute: String,
    /// Where groups are searched for; without it, users have no groups.
    #[serde(default)]
    pub group_base_dn: Option<String>,
    /// `{dn}` is replaced with the user's DN, `{username}` with their
    /// username, both escaped.
    #[serde(default = "default_ldap_group_filter")]
    pub group_filter: String,
    /// Attribute holding a group's name.
    #[serde(default = "default_ldap_group_name_attribute")]
    pub group_name_attribute: String,
    /// As in `[oidc]`.
    #[serde(default = "default_true")]
    pub auto_create_users: bool,
    #[serde(default)]
    pub admin_groups: Vec<String>,
    #[serde(default)]
    pub connection_manager_groups: Vec<String>,
    #[serde(default = "default_true")]
    pub sync_role: bool,
    #[serde(default)]
    pub sync_groups: bool,
    #[serde(default)]
    pub create_groups: bool,
    #[serde(default)]
    pub group_prefix: Option<String>,
}

fn default_ldap_timeout_secs() -> u64 {
    10
}

fn default_ldap_user_filter() -> String {
    "(uid={username})".into()
}

fn default_ldap_username_attribute() -> String {
    "uid".into()
}

fn default_ldap_id_attribute() -> String {
    "entryUUID".into()
}

fn default_ldap_group_filter() -> String {
    "(member={dn})".into()
}

fn default_ldap_group_name_attribute() -> String {
    "cn".into()
}

pub const LDAP_BIND_PASSWORD_ENV: &str = "MOLCAJETE_LDAP_BIND_PASSWORD";

impl LdapConfig {
    /// The search account's password from the environment,
    /// `bind_password_file` or `bind_password`, in that order.
    pub fn resolve_bind_password(&self) -> anyhow::Result<Option<String>> {
        if let Ok(password) = std::env::var(LDAP_BIND_PASSWORD_ENV)
            && !password.is_empty()
        {
            return Ok(Some(password));
        }
        if let Some(path) = &self.bind_password_file {
            let password = std::fs::read_to_string(path)
                .with_context(|| format!("reading ldap.bind_password_file {}", path.display()))?;
            return Ok(Some(password.trim_end_matches(['\r', '\n']).to_owned()));
        }
        Ok(self.bind_password.clone())
    }

    /// What to do with the directory's accounts.
    pub fn mapping(&self) -> crate::directory::Mapping<'_> {
        crate::directory::Mapping {
            auto_create_users: self.auto_create_users,
            admin_groups: &self.admin_groups,
            connection_manager_groups: &self.connection_manager_groups,
            sync_role: self.sync_role,
            sync_groups: self.sync_groups,
            create_groups: self.create_groups,
            group_prefix: self.group_prefix.as_deref(),
        }
    }

    fn validate(&self) -> anyhow::Result<()> {
        if self.urls.is_empty() {
            bail!("ldap: urls needs at least one URL");
        }
        for url in &self.urls {
            let scheme = url.split_once("://").map(|(scheme, _)| scheme);
            match scheme {
                Some("ldaps") => {}
                Some("ldap") if self.start_tls || self.allow_insecure => {}
                Some("ldap") => bail!(
                    "ldap: {url} would send passwords in clear; use ldaps://, \
                     start_tls = true, or allow_insecure = true"
                ),
                _ => bail!("ldap: {url} is not an ldap:// or ldaps:// URL"),
            }
        }
        if self.bind_password.is_some() && self.bind_password_file.is_some() {
            bail!("ldap: set bind_password or bind_password_file, not both");
        }
        match (&self.user_dn_template, &self.user_base_dn) {
            (Some(template), _) if !template.contains("{username}") => {
                bail!("ldap: user_dn_template needs {{username}}")
            }
            (Some(_), _) => {}
            (None, Some(_)) if !self.user_filter.contains("{username}") => {
                bail!("ldap: user_filter needs {{username}}")
            }
            (None, Some(_)) => {}
            (None, None) => bail!("ldap: set user_base_dn (to search) or user_dn_template"),
        }
        if self.username_attribute.is_empty() || self.id_attribute.is_empty() {
            bail!("ldap: username_attribute and id_attribute must not be empty");
        }
        if !(1..=300).contains(&self.timeout_secs) {
            bail!("ldap: timeout_secs needs 1–300 seconds");
        }
        Ok(())
    }
}

/// `[header_auth]`: an authenticating reverse proxy in front of the
/// gateway names the user in a header (see `header_auth.rs`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderAuthConfig {
    /// The proxies whose header is believed: the TCP peer of the request
    /// must be one of these. May be empty with `jwt`, whose signature is
    /// the proof.
    #[serde(default, deserialize_with = "ip_networks")]
    pub trusted_proxies: Vec<ipnet::IpNet>,
    /// `[header_auth.jwt]`: take the user from a signed JWT the proxy
    /// sends (Cloudflare Access, Pomerium) instead of `user_header`.
    #[serde(default)]
    pub jwt: Option<HeaderJwtConfig>,
    /// Header holding the username.
    #[serde(default = "default_user_header")]
    pub user_header: String,
    /// Header holding the user's groups.
    #[serde(default)]
    pub groups_header: Option<String>,
    /// What separates groups in `groups_header`.
    #[serde(default = "default_groups_separator")]
    pub groups_separator: String,
    /// Where signing out sends the browser: the proxy's sign-out.
    #[serde(default)]
    pub logout_url: Option<String>,
    /// How often a user's groups and role are applied again.
    #[serde(default = "default_header_sync_interval_secs")]
    pub sync_interval_secs: u64,
    /// As in `[oidc]`.
    #[serde(default = "default_true")]
    pub auto_create_users: bool,
    #[serde(default)]
    pub admin_groups: Vec<String>,
    #[serde(default)]
    pub connection_manager_groups: Vec<String>,
    #[serde(default = "default_true")]
    pub sync_role: bool,
    #[serde(default)]
    pub sync_groups: bool,
    #[serde(default)]
    pub create_groups: bool,
    #[serde(default)]
    pub group_prefix: Option<String>,
}

/// `[header_auth.jwt]`: a JWT the proxy signs, checked against its keys.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderJwtConfig {
    /// Header holding the JWT.
    #[serde(default = "default_jwt_header")]
    pub header: String,
    /// Where the proxy publishes its signing keys (a JWK set).
    pub jwks_url: String,
    /// The `iss` the JWT must have.
    pub issuer: String,
    /// A value the JWT's `aud` must have.
    pub audience: String,
    /// Claim holding the molcajete username; dotted paths reach nested
    /// claims.
    #[serde(default = "default_jwt_username_claim")]
    pub username_claim: String,
    /// Claim holding the user's groups (a list, or one string separated
    /// by `groups_separator`).
    #[serde(default)]
    pub groups_claim: Option<String>,
}

fn default_jwt_header() -> String {
    "Cf-Access-Jwt-Assertion".into()
}

fn default_jwt_username_claim() -> String {
    "email".into()
}

fn default_user_header() -> String {
    "Remote-User".into()
}

fn default_groups_separator() -> String {
    ",".into()
}

fn default_header_sync_interval_secs() -> u64 {
    300
}

impl HeaderAuthConfig {
    /// What to do with the proxy's users.
    pub fn mapping(&self) -> crate::directory::Mapping<'_> {
        crate::directory::Mapping {
            auto_create_users: self.auto_create_users,
            admin_groups: &self.admin_groups,
            connection_manager_groups: &self.connection_manager_groups,
            sync_role: self.sync_role,
            sync_groups: self.sync_groups,
            create_groups: self.create_groups,
            group_prefix: self.group_prefix.as_deref(),
        }
    }

    fn validate(&self) -> anyhow::Result<()> {
        if self.trusted_proxies.is_empty() && self.jwt.is_none() {
            bail!(
                "header_auth: trusted_proxies needs the addresses of the authenticating proxies \
                 (or set [header_auth.jwt] to check a signed JWT instead)"
            );
        }
        if let Some(jwt) = &self.jwt {
            if axum::http::HeaderName::from_bytes(jwt.header.as_bytes()).is_err() {
                bail!("header_auth.jwt: {:?} is not a header name", jwt.header);
            }
            if !jwt.jwks_url.starts_with("https://") && !jwt.jwks_url.starts_with("http://") {
                bail!("header_auth.jwt: jwks_url must be an http(s) URL");
            }
            if jwt.issuer.is_empty() || jwt.audience.is_empty() || jwt.username_claim.is_empty() {
                bail!("header_auth.jwt: issuer, audience and username_claim must not be empty");
            }
        }
        for name in std::iter::once(&self.user_header).chain(&self.groups_header) {
            if axum::http::HeaderName::from_bytes(name.as_bytes()).is_err() {
                bail!("header_auth: {name:?} is not a header name");
            }
        }
        if self.groups_separator.is_empty() {
            bail!("header_auth: groups_separator must not be empty");
        }
        Ok(())
    }
}

/// `[audit]`: the audit log of administrative changes and sign-ins.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditConfig {
    /// Entries older than this many days are deleted; 0 keeps them.
    #[serde(default = "default_audit_retention_days")]
    pub retention_days: u64,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            retention_days: default_audit_retention_days(),
        }
    }
}

fn default_audit_retention_days() -> u64 {
    365
}

/// `[secrets]`: the key stored connection credentials (passwords, private
/// keys, …) are encrypted with; see [`crate::secrets`]. The
/// `MOLCAJETE_SECRET_KEY` environment variable wins over `key_file`, which
/// wins over `key`; without any, `<server.data_dir>/secret.key` is used and
/// generated on first start. Keys are base64 of 32 random bytes
/// (`openssl rand -base64 32`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretsConfig {
    /// File holding the key.
    #[serde(default)]
    pub key_file: Option<PathBuf>,
    /// The key itself.
    #[serde(default)]
    pub key: Option<String>,
    /// Retired keys that still decrypt values `rotate-key` has not
    /// re-encrypted yet.
    #[serde(default)]
    pub previous_key_files: Vec<PathBuf>,
    #[serde(default)]
    pub previous_keys: Vec<String>,
}

/// `[history]`: the connection history (closed remote desktop sessions).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryConfig {
    /// Sessions that ended more than this many days ago are deleted; 0
    /// keeps them.
    #[serde(default = "default_history_retention_days")]
    pub retention_days: u64,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            retention_days: default_history_retention_days(),
        }
    }
}

fn default_history_retention_days() -> u64 {
    365
}

/// `[api_tokens]`: bearer tokens for automation and the one-time session
/// links they hand out.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiTokensConfig {
    /// The longest a token may be valid, in days from its creation.
    #[serde(default = "default_token_lifetime_days")]
    pub max_lifetime_days: u64,
    /// How long a one-time session link stays usable, in seconds.
    #[serde(default = "default_ticket_ttl_seconds")]
    pub ticket_ttl_seconds: u64,
}

impl Default for ApiTokensConfig {
    fn default() -> Self {
        Self {
            max_lifetime_days: default_token_lifetime_days(),
            ticket_ttl_seconds: default_ticket_ttl_seconds(),
        }
    }
}

fn default_token_lifetime_days() -> u64 {
    365
}

fn default_ticket_ttl_seconds() -> u64 {
    60
}

/// `[sharing]`: share links to live sessions, and administrators watching
/// them.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharingConfig {
    /// Users may share their sessions through links.
    #[serde(default = "yes")]
    pub links: bool,
    /// Administrators may watch any live session.
    #[serde(default = "yes")]
    pub shadowing: bool,
    /// The longest a share link may last, in minutes.
    #[serde(default = "default_max_link_minutes")]
    pub max_link_minutes: u64,
}

impl Default for SharingConfig {
    fn default() -> Self {
        Self {
            links: true,
            shadowing: true,
            max_link_minutes: default_max_link_minutes(),
        }
    }
}

fn yes() -> bool {
    true
}

fn default_max_link_minutes() -> u64 {
    24 * 60
}

/// Session recording (connections with *Record sessions* on).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordingsConfig {
    /// `false` records nothing, whatever the connections say.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Where recordings are written. Without one,
    /// `<server.data_dir>/recordings`.
    #[serde(default)]
    pub directory: Option<PathBuf>,
    /// Recordings older than this many days are deleted; 0 keeps them.
    #[serde(default)]
    pub max_age_days: u64,
    /// When all recordings together take more than this, the oldest are
    /// deleted: bytes, or a string such as `"50 GiB"`; 0 sets no limit.
    #[serde(default, deserialize_with = "byte_size")]
    pub max_total_size: u64,
}

impl Default for RecordingsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            directory: None,
            max_age_days: 0,
            max_total_size: 0,
        }
    }
}

impl RecordingsConfig {
    pub fn directory(&self, server: &ServerConfig) -> PathBuf {
        self.directory
            .clone()
            .unwrap_or_else(|| server.data_dir.join("recordings"))
    }
}

/// Parses `"1.5 GiB"`, `"500MB"`, `"1024"` or a plain integer into bytes.
pub fn parse_byte_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: f64 = number.parse().ok()?;
    let factor: u64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1_000,
        "kib" => 1 << 10,
        "m" | "mb" => 1_000_000,
        "mib" => 1 << 20,
        "g" | "gb" => 1_000_000_000,
        "gib" => 1 << 30,
        "t" | "tb" => 1_000_000_000_000,
        "tib" => 1 << 40,
        _ => return None,
    };
    (number >= 0.0).then_some((number * factor as f64) as u64)
}

fn byte_size<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Size {
        Bytes(u64),
        Text(String),
    }
    match Size::deserialize(deserializer)? {
        Size::Bytes(bytes) => Ok(bytes),
        Size::Text(text) => parse_byte_size(&text).ok_or_else(|| {
            serde::de::Error::custom(format!("{text:?} is not a size such as \"50 GiB\""))
        }),
    }
}

/// `"10.0.0.0/8"` or a single address such as `"192.0.2.1"`.
pub fn parse_ip_network(text: &str) -> Option<ipnet::IpNet> {
    let text = text.trim();
    text.parse()
        .ok()
        .or_else(|| text.parse::<std::net::IpAddr>().ok().map(Into::into))
}

fn ip_networks<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ipnet::IpNet>, D::Error> {
    Vec::<String>::deserialize(deserializer)?
        .iter()
        .map(|text| {
            parse_ip_network(text).ok_or_else(|| {
                serde::de::Error::custom(format!(
                    "{text:?} is not an address or a CIDR range such as \"10.0.0.0/8\""
                ))
            })
        })
        .collect()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// Directory holding the built web client (`index.html`, wasm package).
    #[serde(default)]
    pub static_dir: Option<PathBuf>,
    /// Where the default SQLite database lives.
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    /// Offer the `molcajete-binary-v1` WebSocket subprotocol (stream data
    /// as raw bytes) to clients that ask for it. `false` keeps every
    /// tunnel on the Guacamole text protocol.
    #[serde(default = "default_true")]
    pub binary_tunnel: bool,
    /// Reverse proxies (addresses or CIDR ranges) whose `X-Real-IP` and
    /// `X-Forwarded-For` headers name the client. Requests from any other
    /// peer are attributed to the peer itself.
    #[serde(default, deserialize_with = "ip_networks")]
    pub trusted_proxies: Vec<ipnet::IpNet>,
    /// The browser-visible base URL of the gateway (`https://rdp.example`),
    /// for links it hands out such as one-time session links. Without it,
    /// the request's `X-Forwarded-Proto`, `X-Forwarded-Host` and `Host`
    /// are used.
    #[serde(default)]
    pub public_url: Option<String>,
}

impl ServerConfig {
    /// Directory to serve web UI files from on disk, or `None` when the
    /// embedded bundle (`embed-web` feature) should be used.
    pub fn disk_static_dir(&self) -> Option<&std::path::Path> {
        if let Some(dir) = &self.static_dir {
            Some(dir.as_path())
        } else if cfg!(feature = "embed-web") {
            None
        } else {
            Some(std::path::Path::new("web/dist"))
        }
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: default_listen(),
            static_dir: None,
            data_dir: default_data_dir(),
            binary_tunnel: true,
            trusted_proxies: Vec::new(),
            public_url: None,
        }
    }
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8080))
}

fn default_true() -> bool {
    true
}

fn default_data_dir() -> PathBuf {
    PathBuf::from(".")
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuacdConfig {
    #[serde(default = "default_guacd_host")]
    pub host: String,
    #[serde(default = "default_guacd_port")]
    pub port: u16,
    /// Seconds to wait for the guacd handshake to complete.
    #[serde(default = "default_handshake_timeout")]
    pub handshake_timeout: u64,
}

impl Default for GuacdConfig {
    fn default() -> Self {
        Self {
            host: default_guacd_host(),
            port: default_guacd_port(),
            handshake_timeout: default_handshake_timeout(),
        }
    }
}

/// A connection's own `guacd`: where to connect, and how long to wait for
/// the handshake instead of `[guacd] handshake_timeout`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionGuacdConfig {
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub handshake_timeout: Option<u64>,
}

impl ConnectionGuacdConfig {
    /// The daemon to use instead of `[guacd]`: given a host or a port, the
    /// other defaults to `127.0.0.1` or `4822`; given only a timeout, none.
    pub fn address(&self) -> Option<(String, u16)> {
        if self.host.is_none() && self.port.is_none() {
            return None;
        }
        Some((
            self.host.clone().unwrap_or_else(default_guacd_host),
            self.port.unwrap_or_else(default_guacd_port),
        ))
    }
}

fn default_guacd_host() -> String {
    "127.0.0.1".into()
}

fn default_guacd_port() -> u16 {
    4822
}

fn default_handshake_timeout() -> u64 {
    15
}

/// `[[plugins]]`: an external out-of-process protocol plugin.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginConfig {
    /// Unique identifier for the plugin (also used in `/plugins/<id>/...`).
    pub id: String,
    /// Base URL of the plugin's HTTP/WebSocket server (`http://...` or `https://...`).
    pub url: String,
    /// Shared secret sent as `Authorization: Bearer <secret>` on internal API requests.
    #[serde(default)]
    pub shared_secret: Option<String>,
    /// Path to a file containing the shared secret.
    #[serde(default)]
    pub shared_secret_file: Option<PathBuf>,
    /// Timeout for manifest and internal API requests, in seconds.
    #[serde(default = "default_plugin_timeout_secs")]
    pub timeout_secs: u64,
}

fn default_plugin_timeout_secs() -> u64 {
    10
}

impl PluginConfig {
    /// Returns the plugin base URL without a trailing slash.
    pub fn normalized_url(&self) -> String {
        self.url.trim().trim_end_matches('/').to_owned()
    }

    /// The environment variables that may hold this plugin's shared secret
    /// (a file's path, then the secret itself): the id in upper case with
    /// `-` as `_`, as in `MOLCAJETE_PLUGIN_SUNSHINE_SHARED_SECRET_FILE`.
    pub fn secret_env_names(&self) -> (String, String) {
        let id = self.id.to_ascii_uppercase().replace('-', "_");
        (
            format!("MOLCAJETE_PLUGIN_{id}_SHARED_SECRET_FILE"),
            format!("MOLCAJETE_PLUGIN_{id}_SHARED_SECRET"),
        )
    }

    /// The shared secret, which every plugin needs: it is all that keeps
    /// whoever can reach the plugin from its `/internal/*` endpoints, which
    /// take decrypted credentials and start sessions.
    ///
    /// Read from `shared_secret_file` or `shared_secret`, else from the
    /// environment ([`Self::secret_env_names`]), so that a plugin named
    /// with `--plugin` alone can have one too.
    pub fn resolve_secret(&self) -> anyhow::Result<String> {
        self.resolve_secret_from(|name| std::env::var(name).ok())
    }

    fn resolve_secret_from(&self, env: impl Fn(&str) -> Option<String>) -> anyhow::Result<String> {
        let (file_var, secret_var) = self.secret_env_names();
        let read = |path: &std::path::Path, source: &str| {
            std::fs::read_to_string(path).with_context(|| {
                format!("plugin {:?}: reading {source} {}", self.id, path.display())
            })
        };
        let secret = if let Some(path) = &self.shared_secret_file {
            Some(read(path, "shared_secret_file")?)
        } else if let Some(secret) = &self.shared_secret {
            Some(secret.clone())
        } else if let Some(path) = env(&file_var).filter(|p| !p.trim().is_empty()) {
            Some(read(std::path::Path::new(path.trim()), &file_var)?)
        } else {
            env(&secret_var)
        };
        match secret.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(secret) => Ok(secret.to_owned()),
            None => bail!(
                "plugin {:?}: a shared secret is required; set shared_secret or \
                 shared_secret_file in [[plugins]], or {secret_var} or {file_var} \
                 in the environment, and give the plugin the same secret",
                self.id
            ),
        }
    }

    pub fn validate(&self) -> anyhow::Result<()> {
        if !is_valid_plugin_id(&self.id) {
            bail!(
                "plugin {:?}: id must be 1–64 lowercase ASCII letters, digits, '-' or '_' starting with a letter or digit",
                self.id
            );
        }
        let parsed = url::Url::parse(self.url.trim())
            .with_context(|| format!("plugin {:?}: invalid url {:?}", self.id, self.url))?;
        if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
            bail!(
                "plugin {:?}: url must be an http(s) URL with a host",
                self.id
            );
        }
        if self.shared_secret.is_some() && self.shared_secret_file.is_some() {
            bail!(
                "plugin {:?}: set shared_secret or shared_secret_file, not both",
                self.id
            );
        }
        if self.timeout_secs == 0 {
            bail!("plugin {:?}: timeout_secs must be at least 1", self.id);
        }
        Ok(())
    }
}

pub fn is_valid_plugin_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && !bytes[0].is_ascii_uppercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}

/// Parses comma-separated `id=url` plugin definitions (as in `MOLCAJETE_PLUGINS`).
pub fn parse_plugins_env(raw: &str) -> anyhow::Result<Vec<PluginConfig>> {
    let mut out = Vec::new();
    for item in raw.split(',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let Some((id, url)) = item.split_once('=') else {
            bail!("invalid plugin specification {item:?}: expected id=url");
        };
        out.push(PluginConfig {
            id: id.trim().to_owned(),
            url: url.trim().to_owned(),
            shared_secret: None,
            shared_secret_file: None,
            timeout_secs: default_plugin_timeout_secs(),
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserConfig {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionConfig {
    pub id: String,
    /// Human readable name shown in the connection list.
    #[serde(default)]
    pub name: Option<String>,
    /// guacd protocol plugin: `vnc`, `rdp`, `ssh`, `telnet`, `kubernetes`.
    pub protocol: String,
    /// Optional guacd override for this connection.
    #[serde(default)]
    pub guacd: Option<ConnectionGuacdConfig>,
    /// Protocol parameters sent in the `connect` instruction.
    #[serde(default)]
    pub parameters: BTreeMap<String, String>,
    /// molcajete's own settings, such as `record-sessions = "true"`.
    #[serde(default)]
    pub attributes: BTreeMap<String, String>,
}

impl ConnectionConfig {
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

impl Config {
    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::parse(path, &text)
    }

    /// Loads `explicit` if given (failing if missing), otherwise loads
    /// `default_path` when present or falls back to [`Config::default`].
    pub fn load_optional(
        explicit: Option<&std::path::Path>,
        default_path: &std::path::Path,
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

    fn parse(path: &std::path::Path, text: &str) -> anyhow::Result<Self> {
        let config: Config =
            toml::from_str(text).with_context(|| format!("parsing {}", path.display()))?;
        config.validate()?;
        Ok(config)
    }

    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        let mut seen = std::collections::HashSet::new();
        for c in &self.connections {
            if !seen.insert(c.id.as_str()) {
                bail!("duplicate connection id {:?}", c.id);
            }
            let timeout = c.guacd.as_ref().and_then(|g| g.handshake_timeout);
            if timeout.is_some_and(|t| !(1..=3600).contains(&t)) {
                bail!(
                    "connection {:?}: guacd handshake_timeout needs 1–3600 seconds",
                    c.id
                );
            }
        }
        let mut seen_plugins = std::collections::HashSet::new();
        for plugin in &self.plugins {
            plugin.validate()?;
            if !seen_plugins.insert(plugin.id.as_str()) {
                bail!("duplicate plugin id {:?}", plugin.id);
            }
        }
        if self.secrets.key.is_some() && self.secrets.key_file.is_some() {
            bail!("secrets: set key or key_file, not both");
        }
        if let Some(oidc) = &self.oidc {
            if oidc.client_secret.is_some() && oidc.client_secret_file.is_some() {
                bail!("oidc: set client_secret or client_secret_file, not both");
            }
            if oidc.username_claim.is_empty() {
                bail!("oidc: username_claim must not be empty");
            }
        }
        if let Some(ldap) = &self.ldap {
            ldap.validate()?;
        }
        if let Some(header_auth) = &self.header_auth {
            header_auth.validate()?;
        }
        Ok(())
    }

    /// Names the settings that changed compared to `next` and require a full
    /// process restart to take effect.
    pub fn restart_required_changes(
        &self,
        next: &Self,
        startup_telemetry: &molcajete_telemetry::TelemetryConfig,
        next_telemetry: &molcajete_telemetry::TelemetryConfig,
    ) -> Vec<&'static str> {
        let mut changed = Vec::new();
        if self.server.listen != next.server.listen {
            changed.push("server.listen");
        }
        if self.server.static_dir != next.server.static_dir {
            changed.push("server.static_dir");
        }
        if self.server.data_dir != next.server.data_dir {
            changed.push("server.data_dir");
        }
        if self.database != next.database {
            changed.push("database");
        }
        if self.secrets != next.secrets {
            changed.push("secrets");
        }
        if self.auth.throttle != next.auth.throttle {
            changed.push("auth.throttle");
        }
        if self.plugins != next.plugins {
            changed.push("plugins");
        }
        if startup_telemetry.log_format != next_telemetry.log_format {
            changed.push("telemetry.log_format");
        }
        if startup_telemetry.telemetry_listen != next_telemetry.telemetry_listen {
            changed.push("telemetry.telemetry_listen");
        }
        if startup_telemetry.telemetry_listen.is_none()
            && startup_telemetry.profiling != next_telemetry.profiling
        {
            changed.push("telemetry.profiling");
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_example_config() {
        let config: Config = toml::from_str(
            r#"
            [server]
            listen = "0.0.0.0:9000"

            [[users]]
            username = "admin"
            password = "secret"

            [[connections]]
            id = "desktop"
            name = "Desktop"
            protocol = "vnc"
            [connections.parameters]
            hostname = "10.0.0.5"
            port = "5900"
            "#,
        )
        .unwrap();
        config.validate().unwrap();
        assert_eq!(config.server.listen.port(), 9000);
        assert_eq!(config.guacd.port, 4822);
        assert_eq!(config.connections[0].parameters["hostname"], "10.0.0.5");
        assert_eq!(config.server.static_dir, None);
        if cfg!(feature = "embed-web") {
            assert_eq!(config.server.disk_static_dir(), None);
        } else {
            assert_eq!(
                config.server.disk_static_dir(),
                Some(std::path::Path::new("web/dist"))
            );
        }
        assert_eq!(config.database.url, None);
        assert_eq!(config.auth.session_ttl_hours, 12);
        assert!(config.oidc.is_none());
        assert!(config.recordings.enabled);
        assert_eq!(
            config.recordings.directory(&config.server),
            PathBuf::from("./recordings")
        );
        assert_eq!(config.recordings.max_total_size, 0);
        assert_eq!(config.audit.retention_days, 365);
        assert!(config.server.trusted_proxies.is_empty());
        assert_eq!(config.auth.throttle.address_failures, 10);
        assert_eq!(config.auth.throttle.username_window_secs, 900);
        assert_eq!(config.api_tokens.max_lifetime_days, 365);
        assert_eq!(config.api_tokens.ticket_ttl_seconds, 60);
        assert_eq!(config.server.public_url, None);
        let config: Config = toml::from_str("[audit]\nretention_days = 0\n").unwrap();
        assert_eq!(config.audit.retention_days, 0);
        assert_eq!(config.history.retention_days, 365);
        let config: Config = toml::from_str("[history]\nretention_days = 30\n").unwrap();
        assert_eq!(config.history.retention_days, 30);
        let config: Config = toml::from_str("").unwrap();
        assert!(config.sharing.links && config.sharing.shadowing);
        assert_eq!(config.sharing.max_link_minutes, 1440);
        let config: Config =
            toml::from_str("[sharing]\nlinks = false\nmax_link_minutes = 60\n").unwrap();
        assert!(!config.sharing.links && config.sharing.shadowing);
        assert_eq!(config.sharing.max_link_minutes, 60);
    }

    #[test]
    fn a_connection_may_set_its_own_handshake_timeout() {
        let parse = |guacd: &str| {
            let config: Config = toml::from_str(&format!(
                "[[connections]]\nid = \"d\"\nprotocol = \"vnc\"\nguacd = {guacd}\n"
            ))
            .unwrap();
            config.validate().map(|()| config)
        };
        // A timeout alone keeps `[guacd]` as the daemon.
        let own = parse("{ handshake_timeout = 60 }").unwrap();
        let guacd = own.connections[0].guacd.as_ref().unwrap();
        assert_eq!(guacd.handshake_timeout, Some(60));
        assert_eq!(guacd.address(), None);
        let without = parse("{ port = 4823 }").unwrap();
        let guacd = without.connections[0].guacd.as_ref().unwrap();
        assert_eq!(guacd.handshake_timeout, None);
        assert_eq!(guacd.address(), Some(("127.0.0.1".into(), 4823)));
        assert!(parse("{ handshake_timeout = 0 }").is_err());
        assert!(parse("{ handshake_timeout = 3601 }").is_err());
    }

    #[test]
    fn parses_recording_limits() {
        let config: Config = toml::from_str(
            "[recordings]\ndirectory = \"/srv/rec\"\nmax_age_days = 30\nmax_total_size = \"1.5 GiB\"\n",
        )
        .unwrap();
        assert_eq!(config.recordings.max_age_days, 30);
        assert_eq!(config.recordings.max_total_size, 3 << 29);
        assert_eq!(
            config.recordings.directory(&config.server),
            PathBuf::from("/srv/rec")
        );
        let config: Config = toml::from_str("[recordings]\nmax_total_size = 4096\n").unwrap();
        assert_eq!(config.recordings.max_total_size, 4096);
        assert!(toml::from_str::<Config>("[recordings]\nmax_total_size = \"lots\"\n").is_err());

        assert_eq!(parse_byte_size("500MB"), Some(500_000_000));
        assert_eq!(parse_byte_size(" 2 tib "), Some(2 << 40));
        assert_eq!(parse_byte_size("10 KiB"), Some(10_240));
        assert_eq!(parse_byte_size("-1"), None);
        assert_eq!(parse_byte_size("1 parsec"), None);
    }

    #[test]
    fn parses_trusted_proxies_and_throttle() {
        let config: Config = toml::from_str(
            "[server]\ntrusted_proxies = [\"10.0.0.0/8\", \"192.0.2.1\", \"fd00::/8\"]\n\
             [auth.throttle]\naddress_failures = 3\nmax_concurrent_verifications = 2\n",
        )
        .unwrap();
        let proxies: Vec<String> = config
            .server
            .trusted_proxies
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(proxies, ["10.0.0.0/8", "192.0.2.1/32", "fd00::/8"]);
        assert_eq!(config.auth.throttle.address_failures, 3);
        assert_eq!(config.auth.throttle.username_failures, 20);
        assert_eq!(config.auth.throttle.max_concurrent_verifications, 2);
        assert!(toml::from_str::<Config>("[server]\ntrusted_proxies = [\"nginx\"]\n").is_err());
        assert!(toml::from_str::<Config>("[auth.throttle]\nlimit = 1\n").is_err());
    }

    #[test]
    fn parses_oidc_with_defaults() {
        let config: Config = toml::from_str(
            r#"
            [oidc]
            issuer = "https://idp.example/realms/x"
            client_id = "molcajete"
            redirect_url = "https://gw.example/api/auth/oidc/callback"
            admin_groups = ["molcajete-admins"]
            "#,
        )
        .unwrap();
        config.validate().unwrap();
        let oidc = config.oidc.unwrap();
        assert_eq!(oidc.username_claim, "preferred_username");
        assert_eq!(oidc.groups_claim, "groups");
        assert_eq!(oidc.scopes, ["profile", "email"]);
        assert!(oidc.password_login && oidc.auto_create_users && oidc.sync_role);
        assert!(!oidc.sync_groups && !oidc.create_groups && oidc.group_prefix.is_none());

        let both: Config = toml::from_str(
            r#"
            [oidc]
            issuer = "https://idp.example"
            client_id = "c"
            client_secret = "s"
            client_secret_file = "/run/secret"
            redirect_url = "https://gw.example/api/auth/oidc/callback"
            "#,
        )
        .unwrap();
        assert!(both.validate().is_err());
    }

    #[test]
    fn ldap_needs_tls_and_a_way_to_find_users() {
        let parse = |toml: &str| -> anyhow::Result<Config> {
            let config: Config = toml::from_str(toml)?;
            config.validate()?;
            Ok(config)
        };
        let ok = parse(
            r#"
            [ldap]
            urls = ["ldaps://dc1.example"]
            bind_dn = "cn=molcajete"
            bind_password = "x"
            user_base_dn = "dc=example"
            "#,
        )
        .unwrap();
        let ldap = ok.ldap.unwrap();
        assert_eq!(ldap.user_filter, "(uid={username})");
        assert_eq!(ldap.id_attribute, "entryUUID");
        assert!(ldap.auto_create_users && ldap.sync_role && !ldap.sync_groups);

        for (toml, error) in [
            (
                r#"urls = ["ldap://dc1"]
                user_dn_template = "uid={username}""#,
                "in clear",
            ),
            (
                r#"urls = ["http://dc1"]
                user_dn_template = "uid={username}""#,
                "not an ldap",
            ),
            (
                r#"urls = []
                user_dn_template = "uid={username}""#,
                "at least one",
            ),
            (r#"urls = ["ldaps://dc1"]"#, "user_base_dn"),
            (
                r#"urls = ["ldaps://dc1"]
                user_dn_template = "uid=alice""#,
                "{username}",
            ),
            (
                r#"urls = ["ldaps://dc1"]
                user_base_dn = "dc=x"
                user_filter = "(uid=alice)""#,
                "{username}",
            ),
            (
                r#"urls = ["ldaps://dc1"]
                user_dn_template = "uid={username}"
                bind_password = "a"
                bind_password_file = "/b""#,
                "not both",
            ),
        ] {
            let err = parse(&format!("[ldap]\n{toml}")).unwrap_err();
            assert!(err.to_string().contains(error), "{toml}: {err}");
        }
        for toml in [
            "urls = [\"ldap://dc1\"]\nstart_tls = true\nuser_dn_template = \"uid={username}\"",
            "urls = [\"ldap://dc1\"]\nallow_insecure = true\nuser_dn_template = \"uid={username}\"",
        ] {
            parse(&format!("[ldap]\n{toml}")).unwrap();
        }
    }

    #[test]
    fn header_auth_needs_its_proxies() {
        let parse = |toml: &str| -> anyhow::Result<Config> {
            let config: Config = toml::from_str(toml)?;
            config.validate()?;
            Ok(config)
        };
        let config =
            parse("[header_auth]\ntrusted_proxies = [\"10.0.0.0/8\", \"192.0.2.1\"]\n").unwrap();
        let header_auth = config.header_auth.unwrap();
        assert_eq!(header_auth.user_header, "Remote-User");
        assert_eq!(header_auth.groups_separator, ",");
        assert_eq!(header_auth.sync_interval_secs, 300);
        assert!(
            header_auth.trusted_proxies[1]
                .contains(&"192.0.2.1".parse::<std::net::IpAddr>().unwrap())
        );
        for (toml, error) in [
            ("trusted_proxies = []", "trusted_proxies"),
            (
                "trusted_proxies = [\"10.0.0.1\"]\nuser_header = \"Remote User\"",
                "not a header",
            ),
            (
                "trusted_proxies = [\"10.0.0.1\"]\ngroups_separator = \"\"",
                "separator",
            ),
        ] {
            let err = parse(&format!("[header_auth]\n{toml}")).unwrap_err();
            assert!(err.to_string().contains(error), "{toml}: {err}");
        }
        assert!(parse("[header_auth]\ntrusted_proxies = [\"proxy\"]").is_err());
        // A signed JWT needs no proxy list.
        let jwt = parse(
            "[header_auth]\n[header_auth.jwt]\njwks_url = \"https://t.cloudflareaccess.com/cdn-cgi/access/certs\"\n\
             issuer = \"https://t.cloudflareaccess.com\"\naudience = \"aud\"\n",
        )
        .unwrap();
        let jwt = jwt.header_auth.unwrap().jwt.unwrap();
        assert_eq!(jwt.header, "Cf-Access-Jwt-Assertion");
        assert_eq!(jwt.username_claim, "email");
        let err = parse(
            "[header_auth]\n[header_auth.jwt]\njwks_url = \"file:///keys\"\nissuer = \"i\"\naudience = \"a\"\n",
        )
        .unwrap_err();
        assert!(err.to_string().contains("http(s)"), "{err}");
    }

    #[test]
    fn load_optional_falls_back_only_when_no_explicit_path() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.toml");
        assert!(Config::load_optional(Some(&missing), &missing).is_err());

        let (cfg, source) = Config::load_optional(None, &missing).unwrap();
        assert!(source.is_none());
        assert_eq!(cfg.guacd.host, "127.0.0.1");
        assert_eq!(cfg.guacd.port, 4822);

        let present = dir.path().join("gateway.toml");
        std::fs::write(&present, "[guacd]\nhost = \"molcajeted\"\nport = 4823\n").unwrap();
        let (cfg, source) = Config::load_optional(None, &present).unwrap();
        assert_eq!(source.as_deref(), Some(present.as_path()));
        assert_eq!(cfg.guacd.host, "molcajeted");
        assert_eq!(cfg.guacd.port, 4823);

        let invalid = dir.path().join("invalid.toml");
        std::fs::write(&invalid, "unknown_key = true\n").unwrap();
        assert!(Config::load_optional(None, &invalid).is_err());
    }

    #[test]
    fn validates_plugins_and_parses_env() {
        let parse = |toml: &str| -> anyhow::Result<Config> {
            let config: Config = toml::from_str(toml)?;
            config.validate()?;
            Ok(config)
        };
        let ok = parse(
            r#"
            [[plugins]]
            id = "sunshine"
            url = "http://molcajete-sunshine:4830/"
            shared_secret = "dev-secret"
            timeout_secs = 15
            "#,
        )
        .unwrap();
        assert_eq!(ok.plugins.len(), 1);
        assert_eq!(
            ok.plugins[0].normalized_url(),
            "http://molcajete-sunshine:4830"
        );
        let no_env = |_: &str| None;
        assert_eq!(
            ok.plugins[0].resolve_secret_from(no_env).unwrap(),
            "dev-secret"
        );

        // A plugin without a secret in the file takes it from the
        // environment, and does not start without one.
        let bare = &parse_plugins_env("my-plugin=http://localhost:4830").unwrap()[0];
        let error = bare.resolve_secret_from(no_env).unwrap_err().to_string();
        assert!(
            error.contains("MOLCAJETE_PLUGIN_MY_PLUGIN_SHARED_SECRET"),
            "{error}"
        );
        let from_env = |name: &str| {
            (name == "MOLCAJETE_PLUGIN_MY_PLUGIN_SHARED_SECRET").then(|| " env-secret\n".to_owned())
        };
        assert_eq!(bare.resolve_secret_from(from_env).unwrap(), "env-secret");
        let blank = |_: &str| Some("  ".to_owned());
        assert!(bare.resolve_secret_from(blank).is_err());

        for bad in [
            "[[plugins]]\nid = \"Bad\"\nurl = \"http://localhost:4830\"",
            "[[plugins]]\nid = \"-bad\"\nurl = \"http://localhost:4830\"",
            "[[plugins]]\nid = \"sunshine\"\nurl = \"ftp://localhost:4830\"",
            "[[plugins]]\nid = \"sunshine\"\nurl = \"http://localhost:4830\"\nshared_secret = \"a\"\nshared_secret_file = \"/b\"",
            "[[plugins]]\nid = \"sunshine\"\nurl = \"http://localhost:4830\"\ntimeout_secs = 0",
            "[[plugins]]\nid = \"sunshine\"\nurl = \"http://a:1\"\n[[plugins]]\nid = \"sunshine\"\nurl = \"http://b:2\"",
        ] {
            assert!(parse(bad).is_err(), "expected error for:\n{bad}");
        }

        let parsed =
            parse_plugins_env("sunshine=http://sunshine:4830, , other=https://127.0.0.1:9000/")
                .unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "sunshine");
        assert_eq!(parsed[1].id, "other");
        assert!(parse_plugins_env("missing-equals").is_err());
    }
}

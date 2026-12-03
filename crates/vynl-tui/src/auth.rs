//! Live interactive `vynl auth` OAuth 2.0 PKCE authentication flow for both
//! Spotify Web API tokens and integrated `librespot` streaming credentials.

use std::fs;
use std::io::{self, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(all(
    not(target_os = "freebsd"),
    any(feature = "rodio-backend", feature = "subprocess-backend")
))]
use vynl_player::{
    IntegratedPlayerConfig, IntegratedPlayerHandle, LIBRESPOT_CLIENT_ID,
    LIBRESPOT_DEFAULT_REDIRECT_PATH, LIBRESPOT_DEFAULT_REDIRECT_PORT, LIBRESPOT_STREAMING_SCOPES,
};
use vynl_spotify::api::SpotifyApiClient;
#[cfg(all(
    not(target_os = "freebsd"),
    any(feature = "rodio-backend", feature = "subprocess-backend")
))]
use vynl_spotify::pkce::build_authorize_url_with_scopes;
use vynl_spotify::pkce::{
    CallbackServer, PkceChallenge, build_authorize_url, current_epoch_secs,
    parse_loopback_redirect_uri,
};
use vynl_system::paths::AppPaths;

use crate::storage;

/// Default localhost port for the Spotify OAuth 2.0 PKCE redirect callback server.
pub const DEFAULT_AUTH_PORT: u16 = 8888;

/// Maximum time to wait for the browser OAuth callback before timing out.
pub const DEFAULT_AUTH_TIMEOUT: Duration = Duration::from_secs(180);

/// Parsed options for the `vynl auth` CLI subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthOptions {
    /// Optional Spotify Developer Client ID override (saved to `config.toml`).
    pub client_id: Option<String>,
    /// Localhost TCP port for `http://127.0.0.1:<port>/callback` when no custom redirect URI is set.
    pub port: u16,
    /// Optional custom loopback redirect URI (e.g. `http://127.0.0.1:8989/login`, saved to `config.toml`).
    pub redirect_uri: Option<String>,
    /// When `true`, skips the integrated `librespot` streaming credential step (remote-only setup).
    pub skip_streaming: bool,
    /// When `true`, only runs the integrated `librespot` streaming credential flow.
    pub streaming_only: bool,
    /// When `true`, clears stored Web API tokens and `librespot` streaming credentials.
    pub logout: bool,
}

impl Default for AuthOptions {
    fn default() -> Self {
        Self {
            client_id: None,
            port: DEFAULT_AUTH_PORT,
            redirect_uri: None,
            skip_streaming: false,
            streaming_only: false,
            logout: false,
        }
    }
}

/// Runs the live `vynl auth` OAuth 2.0 PKCE workflow (or `vynl auth logout`).
///
/// 1. Resolves `AppPaths` and loads `~/.config/vynl/config.toml`.
/// 2. Persists supplied or interactively entered Spotify Developer `client_id` and
///    optional `redirect_uri` into `config.toml`.
/// 3. Authenticates the Spotify Web API via PKCE (`S256`) and stores the resulting
///    [`vynl_spotify::pkce::TokenBundle`] in the OS keyring (`0600` file fallback).
/// 4. When compiled with integrated audio playback (and not skipped with `--no-streaming`),
///    authenticates `librespot` streaming credentials and persists reusable
///    `credentials.json` (`0600`) under `~/.local/state/vynl/librespot/`.
///
/// # Errors
/// Returns a clear English error message if configuration, binding, callback validation,
/// token exchange, or credential storage fails.
pub fn run_auth_command(options: &AuthOptions) -> Result<String, String> {
    let paths = AppPaths::resolve();
    paths
        .ensure_dirs()
        .map_err(|err| format!("failed to create application directories: {err}"))?;

    if options.logout {
        storage::clear_tokens(&paths)?;
        let cred_file = paths.librespot_credentials_file();
        if cred_file.exists() {
            let _ = fs::remove_file(&cred_file);
        }
        return Ok(String::from(
            "Cleared stored Spotify Web API tokens and integrated streaming credentials.",
        ));
    }

    let mut config = storage::load_config(&paths)?;
    let mut summary_lines = Vec::new();

    if !options.streaming_only {
        let web_msg = run_web_api_auth(options, &mut config, &paths)?;
        summary_lines.push(web_msg);
    }

    if !options.skip_streaming {
        if let Some(stream_msg) = run_streaming_auth(options, &config, &paths)? {
            summary_lines.push(stream_msg);
        }
    } else if options.streaming_only {
        return Err(String::from(
            "`--streaming-only` cannot be combined with `--no-streaming`",
        ));
    }

    Ok(summary_lines.join("\n"))
}

fn run_web_api_auth(
    options: &AuthOptions,
    config: &mut vynl_core::config::AppConfig,
    paths: &AppPaths,
) -> Result<String, String> {
    let client_id = resolve_or_prompt_client_id(options.client_id.as_deref(), config, paths)?;
    let (bind_port, callback_path) = resolve_callback_binding(options, config, paths)?;

    let server = CallbackServer::bind_with_path(bind_port, &callback_path).map_err(|err| {
        if err.contains("Address already in use") || err.contains("os error 98") {
            format!(
                "{err}\nHint: port {bind_port} is busy — pass `--port <PORT>` or `--redirect-uri http://127.0.0.1:<PORT>/login` matching your Spotify Developer Dashboard."
            )
        } else {
            err
        }
    })?;
    let redirect_uri = server.redirect_uri()?;
    let challenge = PkceChallenge::generate()?;
    let authorize_url = build_authorize_url(&client_id, &redirect_uri, &challenge);

    println!("Spotify Web API OAuth 2.0 PKCE Login");
    println!("------------------------------------");
    println!("Redirect URI: {redirect_uri}");
    println!("Opening your browser to authorize vynl...");
    println!("If your browser does not open automatically, visit:\n\n  {authorize_url}\n");
    println!(
        "Waiting up to {} seconds for Spotify callback...",
        DEFAULT_AUTH_TIMEOUT.as_secs()
    );

    let _ = try_open_browser(&authorize_url);

    let callback = server.wait_for_callback(&challenge.state, DEFAULT_AUTH_TIMEOUT)?;

    let mut client = SpotifyApiClient::new_reqwest("")
        .map_err(|err| format!("failed to initialize HTTPS client: {err}"))?;
    let bundle = client
        .exchange_pkce_code(
            &client_id,
            &callback.code,
            &redirect_uri,
            &challenge.verifier,
            current_epoch_secs(),
        )
        .map_err(|err| format!("Spotify OAuth token exchange failed: {err}"))?;

    storage::save_tokens(paths, &bundle)?;

    client.set_access_token(bundle.access_token.clone());
    match client.me() {
        Ok(profile) => Ok(format!(
            "Web API: authenticated as {} ({}) — tokens stored securely.",
            profile.display_name, profile.id
        )),
        Err(_) => Ok(String::from(
            "Web API: Spotify OAuth tokens stored securely.",
        )),
    }
}

#[cfg(all(
    not(target_os = "freebsd"),
    any(feature = "rodio-backend", feature = "subprocess-backend")
))]
fn run_streaming_auth(
    options: &AuthOptions,
    config: &vynl_core::config::AppConfig,
    paths: &AppPaths,
) -> Result<Option<String>, String> {
    let cred_dir = paths.librespot_credentials_dir();
    if !options.streaming_only && IntegratedPlayerHandle::has_saved_credentials(&cred_dir) {
        return Ok(Some(format!(
            "Integrated audio: saved streaming credentials already present at {} (run `vynl auth --streaming-only` to refresh).",
            paths.librespot_credentials_file().display()
        )));
    }

    let server = CallbackServer::bind_with_path(
        LIBRESPOT_DEFAULT_REDIRECT_PORT,
        LIBRESPOT_DEFAULT_REDIRECT_PATH,
    )
    .or_else(|_| CallbackServer::bind_with_path(0, LIBRESPOT_DEFAULT_REDIRECT_PATH))?;

    let redirect_uri = server.redirect_uri()?;
    let challenge = PkceChallenge::generate()?;
    let authorize_url = build_authorize_url_with_scopes(
        LIBRESPOT_CLIENT_ID,
        &redirect_uri,
        &challenge,
        LIBRESPOT_STREAMING_SCOPES,
    );

    println!();
    println!("Integrated Audio Playback Login (librespot)");
    println!("-------------------------------------------");
    println!("One-time authorization so vynl can stream audio directly through your speakers.");
    println!("Redirect URI: {redirect_uri}");
    println!("Opening your browser...");
    println!("If your browser does not open automatically, visit:\n\n  {authorize_url}\n");
    println!(
        "Waiting up to {} seconds for Spotify callback...",
        DEFAULT_AUTH_TIMEOUT.as_secs()
    );

    let _ = try_open_browser(&authorize_url);

    let callback = server.wait_for_callback(&challenge.state, DEFAULT_AUTH_TIMEOUT)?;
    let client = SpotifyApiClient::new_reqwest("")
        .map_err(|err| format!("failed to initialize HTTPS client: {err}"))?;
    let streaming_bundle = client
        .exchange_pkce_code(
            LIBRESPOT_CLIENT_ID,
            &callback.code,
            &redirect_uri,
            &challenge.verifier,
            current_epoch_secs(),
        )
        .map_err(|err| format!("Spotify streaming OAuth token exchange failed: {err}"))?;

    let player_cfg =
        IntegratedPlayerConfig::from_spotify_config(&config.spotify, paths.audio_cache_dir.clone())
            .with_credentials_dir(&cred_dir);
    let username = IntegratedPlayerHandle::authenticate_and_save_credentials(
        &player_cfg,
        streaming_bundle.access_token,
    )
    .map_err(|err| format!("failed to store integrated audio credentials: {err}"))?;

    Ok(Some(format!(
        "Integrated audio: authenticated `{username}` — streaming credentials saved to {}.",
        paths.librespot_credentials_file().display()
    )))
}

#[cfg(not(all(
    not(target_os = "freebsd"),
    any(feature = "rodio-backend", feature = "subprocess-backend")
)))]
fn run_streaming_auth(
    options: &AuthOptions,
    _config: &vynl_core::config::AppConfig,
    _paths: &AppPaths,
) -> Result<Option<String>, String> {
    if options.streaming_only {
        return Err(String::from(
            "this build was compiled without integrated audio playback (`remote-only`)",
        ));
    }
    Ok(None)
}

fn resolve_callback_binding(
    options: &AuthOptions,
    config: &mut vynl_core::config::AppConfig,
    paths: &AppPaths,
) -> Result<(u16, String), String> {
    if let Some(ref uri) = options.redirect_uri {
        let parsed = parse_loopback_redirect_uri(uri)?;
        let canonical = format!("http://127.0.0.1:{}{}", parsed.0, parsed.1);
        if config.spotify.redirect_uri.as_deref() != Some(canonical.as_str()) {
            config.spotify.redirect_uri = Some(canonical);
            storage::save_config(paths, config)?;
        }
        return Ok(parsed);
    }

    if options.port != DEFAULT_AUTH_PORT {
        return Ok((options.port, String::from("/callback")));
    }

    if let Some(ref saved_uri) = config.spotify.redirect_uri {
        return parse_loopback_redirect_uri(saved_uri);
    }

    Ok((options.port, String::from("/callback")))
}

fn resolve_or_prompt_client_id(
    cli_override: Option<&str>,
    config: &mut vynl_core::config::AppConfig,
    paths: &AppPaths,
) -> Result<String, String> {
    if let Some(id) = cli_override {
        let trimmed = id.trim();
        if trimmed.is_empty() {
            return Err(String::from("--client-id cannot be empty"));
        }
        config.spotify.client_id = Some(trimmed.to_owned());
        storage::save_config(paths, config)?;
        return Ok(trimmed.to_owned());
    }

    if let Some(ref existing) = config.spotify.client_id {
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_owned());
        }
    }

    println!("No Spotify Developer Client ID is configured yet.");
    println!("1. Create an app at https://developer.spotify.com/dashboard");
    println!("2. Add Redirect URI: http://127.0.0.1:8888/callback (or pass --redirect-uri)");
    print!("Enter your Spotify Client ID: ");
    io::stdout()
        .flush()
        .map_err(|err| format!("failed to flush stdout: {err}"))?;

    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|err| format!("failed to read Client ID from stdin: {err}"))?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err(String::from(
            "aborted: a Spotify Developer Client ID is required (pass --client-id <ID>)",
        ));
    }

    config.spotify.client_id = Some(trimmed.to_owned());
    storage::save_config(paths, config)?;
    Ok(trimmed.to_owned())
}

fn try_open_browser(url: &str) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(url);
        c
    };

    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    };

    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{AuthOptions, DEFAULT_AUTH_PORT};

    #[test]
    fn auth_options_default_uses_standard_pkce_port() {
        let opts = AuthOptions::default();
        assert_eq!(opts.client_id, None);
        assert_eq!(opts.port, DEFAULT_AUTH_PORT);
        assert_eq!(opts.redirect_uri, None);
        assert!(!opts.skip_streaming);
        assert!(!opts.streaming_only);
        assert!(!opts.logout);
    }
}

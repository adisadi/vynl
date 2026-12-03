# Changelog

All notable changes to `vynl` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.2] - 2026-12-03

### Fixed
- Fixed `Integrated player: track unavailable` on Spotify tracks by updating `librespot` to include upstream PR #1722 (CDN URL failover when the first edge returns HTTP `500`/`530` instead of `206 Partial Content`).
- Wired a zero-unsafe `log` crate bridge forwarding `librespot` and `vynl` `INFO`/`WARN`/`ERROR` diagnostics into `~/.local/state/vynl/vynl.log` and surfacing the underlying `librespot` error cause on `track unavailable` toasts.
- Enabled `subprocess-backend` alongside default `rodio-backend` on `x86_64-unknown-linux-gnu` release builds so Linux systems automatically fall back to PipeWire (`pw-play`) / PulseAudio (`paplay`) / ALSA (`aplay`) if `rodio` fails to open the hardware output, and logged the active audio backend on startup.

## [0.1.1] - 2026-12-03

### Added
- Dedicated `librespot` streaming credential authentication during `vynl auth` (`--streaming-only` / `--no-streaming`), persisting reusable `credentials.json` (`0600`) under `~/.local/state/vynl/librespot/` alongside OS-keyring Web API tokens and saved `config.toml` settings.
- Custom loopback `--redirect-uri` flag for `vynl auth` (e.g. `http://127.0.0.1:8989/login`), persisted as `[spotify].redirect_uri` in `config.toml`, with clearer `Address already in use` diagnostics and `vynl doctor` visibility.
- Onboarding empty-state panel on `Home` when unauthenticated, and pressing `Esc` in the Setup Wizard now loads the offline Demo catalog as advertised.

### Fixed
- Integrated `librespot` audio playback now authenticates using persistent `credentials.json` with initial mixer volume, `Spirc::activate()` on track load, real-time queue backpressure in `RodioWorker`, and PipeWire/PulseAudio subprocess fallback when compiled.
- Playback commands (`Enter`, `Space`, seek, volume) now automatically fall back to Spotify Connect remote control (`SpotifyWorkerHandle`) whenever integrated playback is not signed in or disconnects, instead of being dropped.
- Updated Spotify Web API client for February 2026 Development Mode changes (`GET /search` `limit=10`, `/playlists/{id}/items` + `item` wrapper fallback, and `/me/library` fallback for track likes) and wired structured API/player error logging to `~/.local/state/vynl/vynl.log`.

## [0.1.0] - 2026-12-02

### Added
- Full 6-crate Rust workspace (`vynl-core`, `vynl-spotify`, `vynl-player`, `vynl-images`, `vynl-system`, `vynl-tui`) enforcing `#[forbid(unsafe_code)]`, strict `clippy::pedantic`, zero `openssl-sys`, and zero `libsqlite3-sys`.
- Live Spotify Web API client (`reqwest` + `rustls-tls`), OAuth 2.0 PKCE CLI login (`vynl auth` / `vynl auth logout`), OS keyring storage (`keyring` with `0600` file fallback), `redb` ACID metadata cache, and `nucleo` local fuzzy search.
- Integrated `librespot` Spotify Connect playback (`rodio-backend` default, pure-Rust `subprocess-backend` for static `musl`/FreeBSD, `--no-default-features` remote-only) with optional real-time radix-2 FFT visualizer (`--features visualizer`).
- Asynchronous cover art pipeline (`image` JPEG/PNG/WebP decoding + `HttpImageSource`), Kitty/iTerm2/Sixel/Halfblocks encoders, L1/L2 caching, PNG cover export for desktop notifications, and **Modal-Aware Image Occlusion**.
- Native `crossterm` cross-platform raw mode & input loop with panic-safe terminal restoration, disk `config.toml` & custom `~/.config/vynl/themes/*.toml` discovery, WCAG-AA adaptive cover accents, interactive `LibraryFilter` sidebar navigation, full `vynl open spotify:<type>:<id>` local IPC routing, and structured file logging (`~/.local/state/vynl/vynl.log`).
- Local OS integrations: pure-Rust `zbus` MPRIS2 / macOS MediaRemote / Windows SMTC (`souvlaki`) and pure-Rust `zbus` Linux desktop notifications (`notify-rust`).
- Deterministic `insta` UI layout snapshot test suite (9 snapshots across all 4 responsive breakpoints, Zen mode, and floating modals), full mdBook user documentation, and auditable SLSA release workflow.

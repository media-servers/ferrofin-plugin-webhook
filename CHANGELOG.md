# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [v0.3.1] - 2026-12-15

### Security
- Updated `serde_json` (`1.0.154` -> `1.0.157`) to resolve:
  - `RUSTSEC-2026-0649`: Deserializing `RawValue` from `Map` skips JSON validation
  - `RUSTSEC-2026-0650`: Parsing `Value` from untrusted input can overflow stack
  - `RUSTSEC-2026-0659`: Deserialization of `bool` in a map key can produce non-UTF-8 error message
- Added daily automated vulnerability check, dependency update, changelog update, and release workflow (`.github/workflows/security-update.yml` and `scripts/security-update.sh`).

## [v0.3.0] - 2026-12-01

### Added
- Added `README.md` with installation, configuration, Handlebars reference, build/release, and security documentation.
- Added host unit test execution (`cargo test`) to CI workflow.

### Changed
- Transferred repository ownership metadata to `media-servers/ferrofin-plugin-webhook`.

## [v0.2.9] - 2026-12-01

### Added
- Added `Local URL` configuration (`LocalUrl` / `LinkUrl`) separate from `Server URL`.
- Added Slack, ntfy, Gotify, Pushover, and Pushbullet destination support with live previews.
- Added Markdown rendering in Discord preview and sanitized HTML rendering in Telegram preview.
- Added automatic episode/season path parsing and public TVMaze/Wikipedia `Overview` metadata enrichment without requiring an API key.

### Fixed
- Fixed dashboard grid alignment and control heights in settings UI.

### Removed
- Removed unused Ferrofin API key field from plugin configuration.

## [v0.2.8] - 2026-11-28

### Fixed
- Used `MediaBrowser` auth header for `Overview` API lookup.

## [v0.2.7] - 2026-11-28

### Changed
- Refined multi-event settings editor with live preview and per-event colors.

## [v0.2.6] - 2026-11-28

### Added
- Added `Overview` and episode number lookup support.

## [v0.2.5] - 2026-11-28

### Added
- Restored multi-event UI with per-notification-type colors.

## [v0.2.4] - 2026-11-28

### Changed
- Simplified webhook configuration page layout.

## [v0.2.3] - 2026-11-28

### Fixed
- Persisted config in plugin state for `OnEvent` playback notifications.

## [v0.2.2] - 2026-11-28

### Added
- Improved Handlebars rendering, webhook UI, and manifest release script.

## [v0.2.1] - 2026-11-28

### Changed
- Initial tagged Ferrofin plugin release (`ferrofin:plugin@0.5.0`, `wit-bindgen` 0.63, Rust 1.100.0).

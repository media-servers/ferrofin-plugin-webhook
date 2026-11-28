# Ferrofin Webhook

A sandboxed WASM replacement for `jellyfin-plugin-webhook`, for the Ferrofin media server.

**Status: written but never compiled or run.** The environment it was written in had no Rust toolchain
or network. Expect a few compile errors to fix (see "If it doesn't compile") and verify the event
payloads against your server (see "First run").

## Build

```sh
git clone https://github.com/mangoleaf/ferrofin-plugin-template ferrofin-webhook
cd ferrofin-webhook

# Keep the template's Cargo.toml, build.rs, build.sh, rust-toolchain.toml and wit/.
# Replace/add only these:
cp /path/to/this/src/lib.rs            src/lib.rs
cp /path/to/this/src/template.rs       src/template.rs
cp /path/to/this/src/config_page.html  src/config_page.html

# wit/ferrofin-plugin.wit must match your SERVER's version (the template README says 0.3.0,
# its main branch says 0.5.0; the server refuses a mismatch). Copy it from the Ferrofin
# release you run.
```

Edit `Cargo.toml`:

```toml
[package.metadata.ferrofin]
guid = "228e29dd-d211-401c-ab76-372c81280e25"   # MUST equal PLUGIN_ID in src/lib.rs
name = "Webhook"
description = "Notifications to Discord, Slack, Telegram, Gotify, Pushover, Pushbullet, ntfy and generic webhooks"

[dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"

[features]
strict-egress = []
```

```sh
cargo test --lib template     # unit tests for the template engine (runs on your host target)
./build.sh
cp dist/*.wasm {ferrofin_data_dir}/plugins/   # then restart Ferrofin; enable under Dashboard -> Plugins
```

(`cargo test` on the host target may need `--target <your host triple>` because the template pins wasm32-wasip2.)

## Configuration (Dashboard -> Plugins -> Webhook -> Settings)

Each destination has: type, enabled, notification types, item-type filter, user filter, template,
throttle, and type-specific fields. Stored as JSON, e.g.:

```json
{
  "server_name": "Home",
  "server_url": "https://media.example.com",
  "destinations": [{
    "name": "Family Discord", "kind": "discord", "enabled": true,
    "url": "https://discord.com/api/webhooks/...",
    "notification_types": ["PlaybackStart", "ItemAdded"],
    "item_types": ["Movie", "Episode"],
    "template": "{{{Username}}} {{{Verb}}} {{{Name}}}"
  }]
}
```

Types: `generic discord slack telegram gotify pushbullet pushover ntfy`.
Templates are Handlebars-style (`{{Var}}` HTML-escaped, `{{{Var}}}` raw) with `if_equals`, `if_exist`,
`if`, `unless`, `link_to`, `url_encode`, `json_encode`. Variables use the same names as the Jellyfin plugin
(`Username`, `Name`, `ItemType`, `SeriesName`, `PlaybackPosition`, `RunTime`, `Timestamp`, ...).

## Parity with jellyfin-plugin-webhook

| Jellyfin plugin | Here |
|---|---|
| Discord, Slack, Gotify, Pushover, Pushbullet, Generic | Yes |
| SMTP | **No.** Plugins have no sockets. Use a mail HTTP API through `generic`. |
| Telegram, ntfy | Added |
| Handlebars + helpers | Own implementation of the documented subset (no `#each`, partials, nested paths) |
| `json_encode` | Escapes for use inside a string; adds **no** surrounding quotes (unverified against upstream) |
| Notification type filter, user filter, item-type filter | Yes |
| Existing Jellyfin plugin settings | **Not importable** (different config format) |
| Headers, send-all-properties, trim whitespace, skip empty body | Yes (generic) |
| Variables from the event payload | Yes, flattened; Jellyfin names are aliased from likely Ferrofin keys |
| Item variables (name, type, year, genres, runtime, series/season/album names) | Via the host's `query-items` |
| `Overview`, `Tagline`, `Provider_*`, `Audio_0_*`, `Video_0_*`, `Subtitle_0_*`, `AspectRatio` | **Only if present in the event payload.** The plugin API's item projection doesn't expose them. |
| `ServerId`, `ServerVersion` | Not available; `ServerName`/`ServerUrl` come from settings |
| `Timestamp` | UTC only (no timezone access) |

## First run (do this before trusting it)

1. Set server log level to debug, add one destination, tick `PlaybackStart`, play something.
2. Read the `webhook: event ...` line in the log. That is the real payload shape.
3. Fix the `ALIASES` table in `src/lib.rs` for any variable that came out empty.
4. Event names: only `PlaybackStart` and `LibraryChanged` are confirmed by the WIT. The others
   (`PlaybackStopped`, `SessionStarted`, auth/user/plugin events) are guesses from Ferrofin PRs;
   `normalize()` maps likely names to the Jellyfin ones and passes unknown names through.
   `ItemAdded`/`ItemDeleted` are derived from `LibraryChanged` payload keys `ItemsAdded`/`ItemsRemoved`
   (Jellyfin's shape; unverified).

## Security notes

* `declared_egress` returns `*` (user-configured URLs), so the host logs a warning at load. Build with
  `--features strict-egress` to pin Discord/Slack/Telegram/Pushover/Pushbullet/ntfy.sh only
  (then `generic`, `gotify` and self-hosted `ntfy` won't work).
* LAN targets (local Gotify/ntfy/Home Assistant) need `FERROFIN_WASM_PRIVATE_HTTP_ALLOW` on the server.
* Tokens live in the plugin config (visible to admins). Telegram's token is part of the request URL;
  the host debug-logs destinations, so don't leave debug logging on.
* The test endpoint (`POST /Plugins/{id}/web/test`) is in the anonymous-reachable URL space and
  checks `is_admin` itself.
* No web transforms: nothing is injected into users' browsers.

## If it doesn't compile

* Host calls take/return different ownership than assumed (`&HttpRequest` vs `HttpRequest`, etc.):
  change only the wrappers at the top of `lib.rs`.
* `generate!`/`export!` header differs from your template: keep the template's header.
* Struct field names come from the WIT (kebab-case -> snake_case). Check them against your WIT version.
* The WIT is GPL-3.0-only; consider that when licensing a distributed build.

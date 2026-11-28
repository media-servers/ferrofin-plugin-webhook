//! Ferrofin Webhook — a sandboxed WASM replacement for jellyfin-plugin-webhook.
//!
//! Destinations: generic, discord, slack, telegram, gotify, pushbullet, pushover, ntfy.
//! (SMTP is impossible in the sandbox: plugins have no sockets. Use an HTTP mail
//! API through the `generic` destination instead.)
//!
//! COMPILE NOTES (I could not build this; see README):
//!  * If the template's `src/lib.rs` has a different `wit_bindgen::generate!` /
//!    `export!` header than below, keep the template's header.
//!  * Calls into `host::*` are wrapped in the small functions right below the
//!    imports. If rustc says "expected `&X`, found `X`" (or the reverse), change
//!    only those wrappers.

mod template;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use template::{format_utc, pad_num, render, ticks_to_hms, Vars};

wit_bindgen::generate!({
    path: "wit",
    world: "plugin",
});

use ferrofin::plugin::host;
// `generate!` already defines the types the world itself `use`s (ConfigPage, ImageCandidate,
// ItemSummary, MetadataResult, PluginDescriptor, PluginRequest, PluginResponse,
// ProviderDescriptor, TaskDescriptor, WebTransform) at the crate root, so only import the rest.
use ferrofin::plugin::types::{HttpRequest, HttpResponse, ItemQuery, LogLevel};

/// MUST equal `guid` under [package.metadata.ferrofin] in Cargo.toml.
const PLUGIN_ID: &str = "228e29dd-d211-401c-ab76-372c81280e25";
const MAX_LIBRARY_ITEMS_PER_EVENT: usize = 25;

// ------------------------------------------------------- host wrappers

fn log(level: LogLevel, msg: &str) {
    host::log(level, msg);
}
fn fetch(req: HttpRequest) -> Result<HttpResponse, String> {
    host::http_fetch(&req)
}
fn query(q: ItemQuery) -> Result<Vec<ItemSummary>, String> {
    host::query_items(&q)
}
fn state_get(key: &str) -> Option<Vec<u8>> {
    host::get_state(key)
}
fn state_set(key: &str, val: Option<&[u8]>) {
    let _ = host::set_state(key, val);
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ------------------------------------------------------------- config

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Config {
    server_name: String,
    server_url: String,
    destinations: Vec<Destination>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct Header {
    key: String,
    value: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
struct Destination {
    name: String,
    enabled: bool,
    /// generic | discord | slack | telegram | gotify | pushbullet | pushover | ntfy
    kind: String,
    /// Webhook URL (generic/discord/slack) or server base URL (gotify/ntfy).
    url: String,
    /// Bot token (telegram), app token (gotify/pushover), access token (pushbullet), bearer (ntfy).
    token: String,
    /// Chat id (telegram) or topic (ntfy).
    target: String,
    /// Handlebars template; empty = built-in default for the notification type.
    template: String,
    /// Jellyfin-style type names: PlaybackStart, ItemAdded, UserCreated, ...
    notification_types: Vec<String>,
    /// Empty = all item types. e.g. Movie, Episode, Season, Series, Audio, MusicAlbum.
    item_types: Vec<String>,
    /// User names or ids. Empty = everyone.
    user_filter: Vec<String>,
    headers: Vec<Header>,
    send_all_properties: bool,
    trim_whitespace: bool,
    skip_empty_message_body: bool,
    /// Min seconds between notifications of the same type for the same user (0 = off).
    throttle_seconds: u64,
    // Discord / Slack
    bot_username: String,
    avatar_url: String,
    embed_color: String,
    mention_type: String,
    // Gotify / Pushover / ntfy
    priority: Option<i64>,
    // Gotify / Pushbullet / Pushover / ntfy
    title: String,
    // Pushover
    user_token: String,
    device: String,
    message_url: String,
    message_url_title: String,
    notification_sound: String,
}

impl Default for Destination {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            kind: "generic".into(),
            url: String::new(),
            token: String::new(),
            target: String::new(),
            template: String::new(),
            notification_types: vec![],
            item_types: vec![],
            user_filter: vec![],
            headers: vec![],
            send_all_properties: false,
            trim_whitespace: true,
            skip_empty_message_body: true,
            throttle_seconds: 0,
            bot_username: String::new(),
            avatar_url: String::new(),
            embed_color: String::new(),
            mention_type: String::new(),
            priority: None,
            title: String::new(),
            user_token: String::new(),
            device: String::new(),
            message_url: String::new(),
            message_url_title: String::new(),
            notification_sound: String::new(),
        }
    }
}

fn load_config() -> Config {
    match serde_json::from_str::<Config>(&host::get_config()) {
        Ok(c) => c,
        Err(e) => {
            log(LogLevel::Warn, &format!("webhook: config is not valid JSON for this plugin: {e}"));
            Config::default()
        }
    }
}

// ------------------------------------------------- event -> variables

/// Ferrofin event name -> Jellyfin NotificationType name. Unknown names pass through.
fn normalize(event: &str) -> String {
    match event {
        "PlaybackStopped" | "PlaybackStop" => "PlaybackStop",
        "SessionStarted" | "SessionStart" => "SessionStart",
        "AuthenticationSucceeded" | "AuthenticationSuccess" => "AuthenticationSuccess",
        "AuthenticationFailed" | "AuthenticationFailure" => "AuthenticationFailure",
        "SubtitleDownloadFailed" | "SubtitleDownloadFailure" => "SubtitleDownloadFailure",
        other => other,
    }
    .to_string()
}

/// jellyfin-variable <- candidate payload keys (first non-empty wins).
/// Payload keys are flattened as `Parent_Child`, and every leaf is also exposed by its own name.
const ALIASES: &[(&str, &[&str])] = &[
    ("Username", &["UserName", "User_Name", "User_Username", "Username", "User"]),
    ("UserId", &["UserId", "User_Id", "User_ID"]),
    ("DeviceName", &["DeviceName", "Session_DeviceName"]),
    ("DeviceId", &["DeviceId", "Session_DeviceId"]),
    ("ClientName", &["ClientName", "Client", "Session_Client"]),
    ("RemoteEndPoint", &["RemoteEndPoint", "RemoteEndpoint", "RemoteIp", "Session_RemoteEndPoint"]),
    ("ItemId", &["ItemId", "Item_Id", "NowPlayingItem_Id", "ItemID"]),
    ("Name", &["ItemName", "Item_Name", "NowPlayingItem_Name", "Name"]),
    ("ItemType", &["ItemType", "Item_Type", "NowPlayingItem_Type"]),
    ("RunTimeTicks", &["RunTimeTicks", "Item_RunTimeTicks", "NowPlayingItem_RunTimeTicks"]),
    ("PlaybackPositionTicks", &["PlaybackPositionTicks", "PositionTicks", "PlayState_PositionTicks"]),
    ("PlayMethod", &["PlayMethod", "PlayState_PlayMethod", "PlaybackInfo_PlayMethod"]),
    ("PlayedToCompletion", &["PlayedToCompletion"]),
    ("IsPaused", &["IsPaused", "PlayState_IsPaused"]),
    ("IsAutomated", &["IsAutomated"]),
    ("MediaSourceId", &["MediaSourceId", "PlayState_MediaSourceId"]),
    ("Overview", &["Overview", "Item_Overview"]),
    ("Tagline", &["Tagline", "Item_Tagline"]),
    ("Year", &["ProductionYear", "Item_ProductionYear"]),
    ("SeriesName", &["SeriesName", "Item_SeriesName"]),
    ("SeriesId", &["SeriesId", "Item_SeriesId"]),
    ("SeasonNumber", &["ParentIndexNumber", "Item_ParentIndexNumber"]),
    ("EpisodeNumber", &["IndexNumber", "Item_IndexNumber"]),
    ("EpisodeNumberEnd", &["IndexNumberEnd", "Item_IndexNumberEnd"]),
    ("Album", &["Album", "Item_Album"]),
    ("Artist", &["Artists", "AlbumArtist", "Item_AlbumArtist"]),
    ("PluginId", &["Id", "Plugin_Id"]),
    ("PluginName", &["Name", "Plugin_Name"]),
    ("PluginVersion", &["Version", "Plugin_Version"]),
];

fn flatten(v: &Value, prefix: &str, out: &mut Vars) {
    match v {
        Value::Object(m) => {
            for (k, val) in m {
                let full = if prefix.is_empty() { k.clone() } else { format!("{prefix}_{k}") };
                flatten(val, &full, out);
                // Also expose the bare leaf name; top-level keys always win.
                if !prefix.is_empty() && !matches!(val, Value::Object(_) | Value::Array(_)) {
                    out.entry(k.clone()).or_insert_with(|| scalar(val));
                }
            }
        }
        Value::Array(a) => {
            let joined: Vec<String> =
                a.iter().filter(|x| !matches!(x, Value::Object(_) | Value::Array(_))).map(scalar).collect();
            if !joined.is_empty() {
                out.insert(prefix.to_string(), joined.join(", "));
            }
        }
        Value::Null => {}
        other => {
            if !prefix.is_empty() {
                out.insert(prefix.to_string(), scalar(other));
            }
        }
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn set_default(v: &mut Vars, key: &str, val: String) {
    if !val.is_empty() && v.get(key).map_or(true, |s| s.is_empty()) {
        v.insert(key.to_string(), val);
    }
}

fn norm_id(s: &str) -> String {
    s.replace('-', "").to_ascii_lowercase()
}

/// Fills missing variables from the library (the plugin API exposes a small projection:
/// no overview/tagline/provider ids/stream info/season+episode numbers).
fn enrich(v: &mut Vars, item_id: &str, user_id: Option<&str>) {
    let q = ItemQuery {
        kinds: vec![],
        parent_id: None,
        search_term: None,
        limit: Some(1),
        user_id: user_id.map(|s| s.to_string()),
        is_played: None,
        is_favorite: None,
        is_resumable: None,
        genres: vec![],
        sort_by: None,
        sort_descending: false,
        ids: vec![item_id.to_string()],
    };
    let items = match query(q) {
        Ok(i) => i,
        Err(e) => {
            log(LogLevel::Debug, &format!("webhook: item lookup failed: {e}"));
            return;
        }
    };
    let Some(it) = items.into_iter().next() else { return };
    set_default(v, "Name", it.name.clone());
    set_default(v, "ItemType", it.kind.clone());
    if let Some(y) = it.production_year {
        set_default(v, "Year", y.to_string());
    }
    if !it.genres.is_empty() {
        set_default(v, "Genres", it.genres.join(", "));
    }
    if let Some(t) = it.run_time_ticks {
        set_default(v, "RunTimeTicks", t.to_string());
    }
    if let Some(d) = it.premiere_date.clone() {
        set_default(v, "PremiereDate", d);
    }
    if let Some(r) = it.community_rating {
        set_default(v, "Rating", r.to_string());
    }
    if let Some(p) = it.played {
        set_default(v, "Played", p.to_string());
    }
    if let Some(f) = it.is_favorite {
        set_default(v, "Favorite", f.to_string());
    }
    // Walk up the parent chain (Episode -> Season -> Series, Audio -> Album).
    let mut parent = it.parent_id.clone();
    for _ in 0..3 {
        let Some(pid) = parent.take() else { break };
        let q = ItemQuery {
            kinds: vec![],
            parent_id: None,
            search_term: None,
            limit: Some(1),
            user_id: None,
            is_played: None,
            is_favorite: None,
            is_resumable: None,
            genres: vec![],
            sort_by: None,
            sort_descending: false,
            ids: vec![pid],
        };
        let Some(p) = query(q).ok().and_then(|l| l.into_iter().next()) else { break };
        match p.kind.as_str() {
            "Season" => set_default(v, "SeasonName", p.name.clone()),
            "Series" => {
                set_default(v, "SeriesName", p.name.clone());
                set_default(v, "SeriesId", p.id.clone());
                if let Some(d) = p.premiere_date.clone() {
                    set_default(v, "SeriesPremiereDate", d);
                }
            }
            "MusicAlbum" => set_default(v, "Album", p.name.clone()),
            "MusicArtist" => set_default(v, "Artist", p.name.clone()),
            _ => {}
        }
        parent = p.parent_id.clone();
    }
}

fn verb(nt: &str) -> &'static str {
    match nt {
        "PlaybackStart" => "started playing",
        "PlaybackProgress" => "is playing",
        "PlaybackStop" => "stopped playing",
        "ItemAdded" => "added",
        "ItemDeleted" => "removed",
        _ => "triggered",
    }
}

fn build_vars(cfg: &Config, nt: &str, event_name: &str, payload: &Value) -> Vars {
    let mut v = Vars::new();
    flatten(payload, "", &mut v);
    for (alias, cands) in ALIASES {
        if v.get(*alias).map_or(true, |s| s.is_empty()) {
            let found: Option<String> =
                cands.iter().filter_map(|c| v.get(*c)).find(|s| !s.is_empty()).cloned();
            if let Some(val) = found {
                v.insert(alias.to_string(), val);
            }
        }
    }
    // Plugin events: "Name"/"Id" are the plugin's, not an item's.
    if nt.starts_with("Plugin") {
        let pn = v.get("PluginName").cloned().unwrap_or_default();
        v.insert("Name".into(), pn);
    }

    let item_id = v.get("ItemId").cloned().unwrap_or_default();
    let user_id = v.get("UserId").cloned();
    if !item_id.is_empty() {
        enrich(&mut v, &item_id, user_id.as_deref());
    }

    let ts = format_utc(now_secs());
    v.insert("NotificationType".into(), nt.to_string());
    v.insert("EventName".into(), event_name.to_string());
    v.insert("Verb".into(), verb(nt).to_string());
    v.insert("Timestamp".into(), ts.clone());
    v.insert("UtcTimestamp".into(), ts);
    v.insert("ServerName".into(), cfg.server_name.clone());
    v.insert("ServerUrl".into(), cfg.server_url.clone());
    let un = v.get("Username").cloned().unwrap_or_default();
    v.insert("NotificationUsername".into(), un);
    let cn = v.get("ClientName").cloned().unwrap_or_default();
    v.insert("Client".into(), cn);
    if let Some(t) = v.get("RunTimeTicks").and_then(|s| s.parse::<i64>().ok()) {
        v.insert("RunTime".into(), ticks_to_hms(t));
    }
    if let Some(t) = v.get("PlaybackPositionTicks").and_then(|s| s.parse::<i64>().ok()) {
        v.insert("PlaybackPosition".into(), ticks_to_hms(t));
    }
    for base in ["SeasonNumber", "EpisodeNumber", "EpisodeNumberEnd"] {
        pad_num(&mut v, base);
    }
    // ProviderIds_Tmdb -> Provider_tmdb
    let providers: Vec<(String, String)> = v
        .iter()
        .filter_map(|(k, val)| {
            k.rsplit_once("ProviderIds_")
                .map(|(_, name)| (format!("Provider_{}", name.to_ascii_lowercase()), val.clone()))
        })
        .collect();
    for (k, val) in providers {
        v.insert(k, val);
    }
    v
}

// --------------------------------------------------- default templates

fn default_template(nt: &str) -> &'static str {
    match nt {
        "PlaybackStart" | "PlaybackProgress" | "PlaybackStop" => {
            "{{{Username}}} {{{Verb}}} {{#if_exist SeriesName}}{{{SeriesName}}} - {{/if_exist}}{{{Name}}}{{#if_exist DeviceName}} on {{{DeviceName}}}{{/if_exist}}"
        }
        "ItemAdded" => {
            "{{#if_exist SeriesName}}{{{SeriesName}}} - {{/if_exist}}{{{Name}}} ({{{ItemType}}}) was added to the library"
        }
        "ItemDeleted" => "An item was removed from the library ({{{ItemId}}})",
        "AuthenticationSuccess" => {
            "{{{Username}}} signed in{{#if_exist RemoteEndPoint}} from {{{RemoteEndPoint}}}{{/if_exist}}"
        }
        "AuthenticationFailure" => {
            "Failed sign-in for {{{Username}}}{{#if_exist RemoteEndPoint}} from {{{RemoteEndPoint}}}{{/if_exist}}"
        }
        "SessionStart" => "{{{Username}}} started a session on {{{DeviceName}}} ({{{ClientName}}})",
        "UserCreated" | "UserDeleted" | "UserLockedOut" | "UserPasswordChanged" | "UserUpdated" => {
            "{{{NotificationType}}}: {{{Username}}}"
        }
        "PluginInstalled" | "PluginInstalling" | "PluginUninstalled" | "PluginUpdated"
        | "PluginInstallationFailed" | "PluginInstallationCancelled" => {
            "{{{NotificationType}}}: {{{PluginName}}} {{{PluginVersion}}}"
        }
        _ => "{{{NotificationType}}}{{#if_exist Name}}: {{{Name}}}{{/if_exist}}",
    }
}

// ----------------------------------------------- destination requests

struct Out {
    url: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn truncate(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn parse_color(s: &str) -> u32 {
    let t = s.trim().trim_start_matches('#');
    if t.len() == 6 {
        if let Ok(c) = u32::from_str_radix(t, 16) {
            return c;
        }
    }
    t.parse::<u32>().unwrap_or(0x00A4DC)
}

fn json_out(url: String, mut headers: Vec<(String, String)>, body: Value) -> Out {
    headers.push(("Content-Type".into(), "application/json".into()));
    Out { url, headers, body: serde_json::to_vec(&body).unwrap_or_default() }
}

fn build_request(d: &Destination, nt: &str, vars: &Vars) -> Result<Option<Out>, String> {
    let tpl = if d.template.trim().is_empty() { default_template(nt) } else { d.template.as_str() };
    let mut text = render(tpl, vars);
    if d.trim_whitespace {
        text = text.trim().to_string();
    }
    let title = if d.title.is_empty() { nt.to_string() } else { render(&d.title, vars) };
    let base = d.url.trim_end_matches('/').to_string();
    let need = |v: &str, what: &str| -> Result<(), String> {
        if v.is_empty() {
            Err(format!("{} destination needs {what}", d.kind))
        } else {
            Ok(())
        }
    };

    if d.kind != "generic" && text.is_empty() {
        return Ok(None);
    }

    match d.kind.as_str() {
        "generic" => {
            need(&d.url, "a URL")?;
            let body: Vec<u8> = if d.send_all_properties {
                serde_json::to_vec(vars).unwrap_or_default()
            } else {
                text.into_bytes()
            };
            if d.skip_empty_message_body && body.is_empty() {
                return Ok(None);
            }
            let mut headers: Vec<(String, String)> = d
                .headers
                .iter()
                .filter(|h| !h.key.trim().is_empty())
                .map(|h| (h.key.trim().to_string(), h.value.clone()))
                .collect();
            if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            Ok(Some(Out { url: d.url.clone(), headers, body }))
        }
        "discord" => {
            need(&d.url, "a webhook URL")?;
            let mut body = json!({ "embeds": [{
                "description": truncate(&text, 4000),
                "color": parse_color(&d.embed_color),
            }]});
            if !d.bot_username.is_empty() {
                body["username"] = json!(d.bot_username);
            }
            if !d.avatar_url.is_empty() {
                body["avatar_url"] = json!(d.avatar_url);
            }
            match d.mention_type.to_ascii_lowercase().as_str() {
                "everyone" => body["content"] = json!("@everyone"),
                "here" => body["content"] = json!("@here"),
                _ => {}
            }
            Ok(Some(json_out(d.url.clone(), vec![], body)))
        }
        "slack" => {
            need(&d.url, "a webhook URL")?;
            let mut body = json!({ "text": text });
            if !d.bot_username.is_empty() {
                body["username"] = json!(d.bot_username);
            }
            if !d.avatar_url.is_empty() {
                body["icon_url"] = json!(d.avatar_url);
            }
            Ok(Some(json_out(d.url.clone(), vec![], body)))
        }
        "telegram" => {
            need(&d.token, "a bot token")?;
            need(&d.target, "a chat id")?;
            Ok(Some(json_out(
                format!("https://api.telegram.org/bot{}/sendMessage", d.token),
                vec![],
                json!({ "chat_id": d.target, "text": truncate(&text, 4096) }),
            )))
        }
        "gotify" => {
            need(&d.url, "a server URL")?;
            need(&d.token, "an app token")?;
            Ok(Some(json_out(
                format!("{base}/message"),
                vec![("X-Gotify-Key".into(), d.token.clone())],
                json!({ "title": title, "message": text, "priority": d.priority.unwrap_or(5) }),
            )))
        }
        "pushbullet" => {
            need(&d.token, "an access token")?;
            Ok(Some(json_out(
                "https://api.pushbullet.com/v2/pushes".into(),
                vec![("Access-Token".into(), d.token.clone())],
                json!({ "type": "note", "title": title, "body": text }),
            )))
        }
        "pushover" => {
            need(&d.token, "an app token")?;
            need(&d.user_token, "a user key")?;
            let mut body = json!({ "token": d.token, "user": d.user_token, "message": text, "title": title });
            if !d.device.is_empty() {
                body["device"] = json!(d.device);
            }
            if !d.message_url.is_empty() {
                body["url"] = json!(render(&d.message_url, vars));
            }
            if !d.message_url_title.is_empty() {
                body["url_title"] = json!(render(&d.message_url_title, vars));
            }
            if let Some(p) = d.priority {
                body["priority"] = json!(p);
            }
            if !d.notification_sound.is_empty() {
                body["sound"] = json!(d.notification_sound);
            }
            Ok(Some(json_out("https://api.pushover.net/1/messages.json".into(), vec![], body)))
        }
        "ntfy" => {
            need(&d.target, "a topic")?;
            let server = if base.is_empty() { "https://ntfy.sh".to_string() } else { base };
            let mut headers = vec![
                ("Content-Type".to_string(), "text/plain".to_string()),
                ("Title".to_string(), title),
            ];
            if let Some(p) = d.priority {
                headers.push(("Priority".into(), p.to_string()));
            }
            if !d.token.is_empty() {
                headers.push(("Authorization".into(), format!("Bearer {}", d.token)));
            }
            Ok(Some(Out { url: format!("{server}/{}", d.target), headers, body: text.into_bytes() }))
        }
        "smtp" => Err("SMTP is not possible in the WASM sandbox (no sockets); use a mail HTTP API via a generic destination".into()),
        other => Err(format!("unknown destination kind '{other}'")),
    }
}

fn deliver(d: &Destination, nt: &str, vars: &Vars) -> Result<bool, String> {
    let Some(out) = build_request(d, nt, vars)? else { return Ok(false) };
    let resp = fetch(HttpRequest {
        method: "POST".into(),
        url: out.url,
        headers: out.headers,
        body: Some(out.body),
    })?;
    if resp.status >= 400 {
        return Err(format!("HTTP {}", resp.status));
    }
    Ok(true)
}

// ---------------------------------------------------------- dispatch

fn passes_filters(d: &Destination, nt: &str, vars: &Vars) -> bool {
    if !d.enabled || !d.notification_types.iter().any(|t| t.eq_ignore_ascii_case(nt)) {
        return false;
    }
    if !d.item_types.is_empty() {
        let it = vars.get("ItemType").map(String::as_str).unwrap_or("");
        if !it.is_empty() && !d.item_types.iter().any(|t| t.eq_ignore_ascii_case(it)) {
            return false;
        }
    }
    if !d.user_filter.is_empty() {
        let uid = norm_id(vars.get("UserId").map(String::as_str).unwrap_or(""));
        let un = vars.get("Username").map(String::as_str).unwrap_or("");
        if (!uid.is_empty() || !un.is_empty())
            && !d.user_filter.iter().any(|f| norm_id(f) == uid || f.eq_ignore_ascii_case(un))
        {
            return false;
        }
    }
    true
}

fn throttled(d: &Destination, idx: usize, nt: &str, vars: &Vars) -> bool {
    if d.throttle_seconds == 0 {
        return false;
    }
    let key = truncate(
        &format!("thr:{idx}:{nt}:{}", vars.get("UserId").map(String::as_str).unwrap_or("")),
        200,
    );
    let now = now_secs();
    if let Some(bytes) = state_get(&key) {
        let last = std::str::from_utf8(&bytes).ok().and_then(|s| s.parse::<i64>().ok());
        if let Some(last) = last {
            if now - last < d.throttle_seconds as i64 {
                return true;
            }
        }
    }
    state_set(&key, Some(now.to_string().as_bytes()));
    false
}

struct Notification {
    nt: String,
    payload: Value,
}

fn expand(event_name: &str, raw: Value) -> Vec<Notification> {
    if event_name == "LibraryChanged" || event_name == "ItemsChanged" {
        let mut out = Vec::new();
        for (key, nt) in [("ItemsAdded", "ItemAdded"), ("ItemsRemoved", "ItemDeleted")] {
            if let Some(ids) = raw.get(key).and_then(|v| v.as_array()) {
                for id in ids.iter().take(MAX_LIBRARY_ITEMS_PER_EVENT) {
                    out.push(Notification { nt: nt.into(), payload: json!({ "ItemId": scalar(id) }) });
                }
            }
        }
        return out;
    }
    vec![Notification { nt: normalize(event_name), payload: raw }]
}

fn dispatch(event_name: &str, event_json: &str) {
    let cfg = load_config();
    if !cfg.destinations.iter().any(|d| d.enabled) {
        return;
    }
    let raw: Value = serde_json::from_str(event_json).unwrap_or(Value::Null);
    log(LogLevel::Debug, &format!("webhook: event {event_name}: {event_json}"));

    for n in expand(event_name, raw) {
        // Skip the work (and library lookups) when no destination wants this type.
        if !cfg.destinations.iter().any(|d| d.enabled && d.notification_types.iter().any(|t| t.eq_ignore_ascii_case(&n.nt))) {
            continue;
        }
        let vars = build_vars(&cfg, &n.nt, event_name, &n.payload);
        for (idx, d) in cfg.destinations.iter().enumerate() {
            if !passes_filters(d, &n.nt, &vars) || throttled(d, idx, &n.nt, &vars) {
                continue;
            }
            let label = if d.name.is_empty() { format!("#{idx} ({})", d.kind) } else { d.name.clone() };
            match deliver(d, &n.nt, &vars) {
                Ok(true) => log(LogLevel::Debug, &format!("webhook: sent {} to {label}", n.nt)),
                Ok(false) => log(LogLevel::Debug, &format!("webhook: empty message for {label}, skipped")),
                Err(e) => log(LogLevel::Warn, &format!("webhook: {label} failed: {e}")),
            }
        }
    }
}

// ------------------------------------------------------ admin routes

fn json_response(status: u16, body: Value) -> PluginResponse {
    PluginResponse {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: serde_json::to_vec(&body).unwrap_or_default(),
    }
}

/// POST /Plugins/{id}/web/test  (admin only). Body = a destination as JSON (unsaved is fine).
fn handle_test(req: &PluginRequest) -> PluginResponse {
    if !req.is_admin {
        return json_response(403, json!({ "ok": false, "error": "administrator required" }));
    }
    let bytes: &[u8] = req.body.as_deref().unwrap_or(&b"{}"[..]);
    let d: Destination = match serde_json::from_slice(bytes) {
        Ok(d) => d,
        Err(e) => return json_response(400, json!({ "ok": false, "error": format!("bad destination JSON: {e}") })),
    };
    let cfg = load_config();
    let payload = json!({
        "UserName": "TestUser",
        "DeviceName": "Test Device",
        "ClientName": "Ferrofin Webhook",
        "ItemName": "Test Movie",
        "ItemType": "Movie",
        "RunTimeTicks": 72_000_000_000i64,
        "PlaybackPositionTicks": 18_000_000_000i64,
    });
    let vars = build_vars(&cfg, "PlaybackStart", "Test", &payload);
    match deliver(&d, "PlaybackStart", &vars) {
        Ok(true) => json_response(200, json!({ "ok": true })),
        Ok(false) => json_response(200, json!({ "ok": false, "error": "message was empty, nothing sent" })),
        Err(e) => json_response(200, json!({ "ok": false, "error": e })),
    }
}

// ------------------------------------------------------- WIT exports

struct Component;

impl Guest for Component {
    fn descriptor() -> PluginDescriptor {
        PluginDescriptor {
            id: PLUGIN_ID.into(),
            name: "Webhook".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Send playback, library, user and server notifications to Discord, Slack, Telegram, Gotify, Pushover, Pushbullet, ntfy or any webhook.".into(),
        }
    }

    fn default_config() -> String {
        serde_json::to_string(&Config::default()).unwrap_or_else(|_| "{}".into())
    }

    fn config_pages() -> Vec<ConfigPage> {
        vec![ConfigPage {
            name: "ferrofin-webhook".into(),
            content: include_str!("config_page.html").replace("__PLUGIN_ID__", PLUGIN_ID).into_bytes(),
            enable_in_main_menu: false,
        }]
    }

    /// Destinations are user-configured, so "*" is required for arbitrary webhook URLs
    /// (the host logs a warning for it). Build with `--features strict-egress` to pin
    /// the hosted services only (no generic/self-hosted destinations then).
    fn declared_egress() -> Vec<String> {
        if cfg!(feature = "strict-egress") {
            [
                "discord.com",
                "discordapp.com",
                "hooks.slack.com",
                "api.telegram.org",
                "api.pushover.net",
                "api.pushbullet.com",
                "ntfy.sh",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect()
        } else {
            vec!["*".into()]
        }
    }

    // No JS injection into users' browsers.
    fn web_transforms() -> Vec<WebTransform> {
        vec![]
    }

    fn handle_request(request: PluginRequest) -> PluginResponse {
        let path = request.path.trim_end_matches('/');
        match (request.method.to_ascii_uppercase().as_str(), path) {
            ("POST", "/test") => handle_test(&request),
            _ => json_response(404, json!({ "error": "not found" })),
        }
    }

    fn provider_info() -> Option<ProviderDescriptor> {
        None
    }
    fn remote_images(_item: ItemSummary) -> Result<Vec<ImageCandidate>, String> {
        Ok(vec![])
    }
    fn scan_targets() -> Vec<String> {
        vec![]
    }
    fn scan_media(_item: ItemSummary) -> Result<(), String> {
        Ok(())
    }
    fn tasks() -> Vec<TaskDescriptor> {
        vec![]
    }
    fn run_task(task_id: String) -> Result<(), String> {
        Err(format!("unknown task '{task_id}'"))
    }

    fn on_event(event_name: String, event_json: String) {
        dispatch(&event_name, &event_json);
    }

    fn metadata_lookup(
        _item: ItemSummary,
        _provider_ids: Vec<(String, String)>,
    ) -> Result<Option<MetadataResult>, String> {
        Ok(None)
    }
}

export!(Component);
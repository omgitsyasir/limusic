//! Navidrome (Subsonic API) override: play a YouTube Music track from the user's own server.
//!
//! Everything Navidrome lives here; upstream files only carry `// navidrome:` hooks that call in.
//!
//! **How a track gets overridden.** [`resolve_override`] runs inside `AppState::resolve`, after the
//! local-file shortcut and before the stream URL cache:
//!
//! 1. A link the user made by hand (`navidrome_links`) wins. One `getSong` confirms the song is
//!    still there and the server answers, so a dead server falls back to YouTube instead of
//!    handing mpv a URL that can only fail.
//! 2. Otherwise, with `navidrome_enabled`, a `search3` for the track's title and artist, filtered
//!    by the match mode and the duration tolerance ([`is_match`]) and ranked lossless first,
//!    then by bitrate ([`rank`]). With `prompt_user` and more than one match, the UI is asked to
//!    pick (`navidrome-candidates`) and this play stays on YouTube; the pick becomes a link.
//!
//! Any error is `None`, which is the normal YouTube path (graceful degradation). A network error
//! also parks the server for [`BACKOFF`], so a server that went away costs one timeout, not one
//! per track.
//!
//! **Credentials.** The password lives in the `navidrome_password` settings row and nowhere else:
//! it is not in `UI_SETTINGS`, the UI only learns whether one is set ([`navidrome_status`]), and
//! stream URLs (which carry the salted token) are built here and handed to mpv, never to the
//! webview. Nothing in this file logs a URL, and reqwest errors are stripped of theirs.
//!
//! **mpv.** A Navidrome URL is not a googlevideo one, so `audioproxy::register` declines it and
//! `mpv_stream_url` passes it to mpv as is. Overridden streams set `stream_client: "navidrome"`,
//! which `resolve` returns before the stream URL cache is read or written.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use md5::{Digest, Md5};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, State};

use crate::db::Db;
use crate::orchestrator::PlaybackData;
use crate::state::AppState;

const API_VERSION: &str = "1.16.1";
const CLIENT_NAME: &str = "limusic";
/// Per request. Long enough for a NAS waking its disks, short enough that a track start that
/// falls back to YouTube is not noticeably late.
const TIMEOUT: Duration = Duration::from_secs(4);
/// How long a server that failed at the network level is left alone.
const BACKOFF: Duration = Duration::from_secs(60);
/// How long a manual link's `getSong` check is trusted before the next play asks again.
const LINK_CHECK_TTL: Duration = Duration::from_secs(10 * 60);
/// The event the UI's candidate picker listens for.
pub const CANDIDATES_EVENT: &str = "navidrome-candidates";

pub const K_ENABLED: &str = "navidrome_enabled";
pub const K_URL: &str = "navidrome_url";
pub const K_USERNAME: &str = "navidrome_username";
/// Never in `UI_SETTINGS`.
const K_PASSWORD: &str = "navidrome_password";
pub const K_MATCH_MODE: &str = "navidrome_match_mode";
pub const K_TOLERANCE: &str = "navidrome_duration_tolerance_sec";
pub const K_MULTI: &str = "navidrome_multi_match_behavior";
pub const K_SCROBBLE: &str = "navidrome_scrobble";

// --- config ------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMode {
    /// Same title, artist, and a known duration within tolerance.
    Strict,
    /// Title equal or contained either way, artist overlaps; a missing duration is no veto.
    Lenient,
    /// Same title, duration within tolerance when both are known. Artist ignored.
    TitleOnly,
}

impl MatchMode {
    fn parse(s: Option<&str>) -> Self {
        match s {
            Some("strict") => Self::Strict,
            Some("title_only") => Self::TitleOnly,
            _ => Self::Lenient,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Multi {
    AutoBest,
    PromptUser,
}

/// Where to reach the server. Separate from [`Config`] so "Test connection" can try what the form
/// holds before it is saved.
#[derive(Debug, Clone)]
struct Server {
    url: String,
    username: String,
    password: String,
}

#[derive(Debug, Clone)]
struct Config {
    server: Option<Server>,
    enabled: bool,
    mode: MatchMode,
    tolerance: i64,
    multi: Multi,
    scrobble: bool,
}

impl Config {
    fn load(db: &Db) -> Self {
        let get =
            |k: &str| db.get_setting(k).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let server = match (get(K_URL), get(K_USERNAME), db.get_setting(K_PASSWORD)) {
            (Some(url), Some(username), Some(password)) if !password.is_empty() => {
                Some(Server { url: normalize_base(&url), username, password })
            }
            _ => None,
        };
        Config {
            server,
            enabled: get(K_ENABLED).as_deref() == Some("true"),
            mode: MatchMode::parse(get(K_MATCH_MODE).as_deref()),
            tolerance: get(K_TOLERANCE).and_then(|v| v.parse().ok()).unwrap_or(4).clamp(0, 60),
            multi: match get(K_MULTI).as_deref() {
                Some("prompt_user") => Multi::PromptUser,
                _ => Multi::AutoBest,
            },
            scrobble: get(K_SCROBBLE).as_deref() != Some("false"),
        }
    }

    /// Changes whenever a setting that decides an automatic match changes, so a cached match from
    /// another configuration is never reused.
    fn fingerprint(&self) -> String {
        let url = self.server.as_ref().map_or("", |s| s.url.as_str());
        format!("{url}|{:?}|{}|{:?}", self.mode, self.tolerance, self.multi)
    }
}

/// `https://music.example.com/` and `music.example.com/rest` both become
/// `https://music.example.com`.
fn normalize_base(url: &str) -> String {
    let mut u = url.trim().trim_end_matches('/').to_owned();
    if let Some(stripped) = u.strip_suffix("/rest") {
        u = stripped.to_owned();
    }
    if !u.starts_with("http://") && !u.starts_with("https://") {
        u = format!("https://{u}");
    }
    u
}

// --- Subsonic auth + URLs -----------------------------------------------------------------------

/// Subsonic token auth: `t = md5(password + salt)`, lowercase hex.
fn token(password: &str, salt: &str) -> String {
    let mut h = Md5::new();
    h.update(password.as_bytes());
    h.update(salt.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn new_salt() -> String {
    format!("{:012x}", rand::random::<u64>() & 0xffff_ffff_ffff)
}

/// `<base>/rest/<endpoint>.view?u=…&t=…&s=…&v=…&c=…&f=json&<extra>`. Carries the token: never log
/// it, never send it to the webview.
fn api_url(server: &Server, endpoint: &str, salt: &str, extra: &[(&str, &str)]) -> String {
    let mut url = format!(
        "{}/rest/{endpoint}.view?u={}&t={}&s={}&v={API_VERSION}&c={CLIENT_NAME}&f=json",
        server.url,
        urlencoding::encode(&server.username),
        token(&server.password, salt),
        urlencoding::encode(salt),
    );
    for (k, v) in extra {
        url.push('&');
        url.push_str(k);
        url.push('=');
        url.push_str(&urlencoding::encode(v));
    }
    url
}

/// What mpv opens. `format=raw` asks for the original file, so a FLAC stays a FLAC.
fn stream_url(server: &Server, song_id: &str) -> String {
    api_url(server, "stream", &new_salt(), &[("id", song_id), ("format", "raw")])
}

// --- HTTP ---------------------------------------------------------------------------------------

#[derive(Debug)]
enum CallError {
    /// Could not reach the server, or it answered garbage. Parks the server ([`BACKOFF`]).
    Network(String),
    /// The server answered `status: failed` (bad credentials, unknown id, ...).
    Api(String),
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Network(m) | CallError::Api(m) => f.write_str(m),
        }
    }
}

async fn call(
    server: &Server,
    endpoint: &str,
    extra: &[(&str, &str)],
) -> Result<serde_json::Value, CallError> {
    let url = api_url(server, endpoint, &new_salt(), extra);
    // `without_url`: reqwest puts the request URL in its error text, and ours carries the token.
    let net = |e: reqwest::Error| CallError::Network(e.without_url().to_string());
    let resp = crate::http::client()
        .get(url)
        .header("User-Agent", concat!("limusic/", env!("CARGO_PKG_VERSION")))
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(net)?;
    let status = resp.status();
    let text = resp.text().await.map_err(net)?;
    parse_response(&text).map_err(|e| match e {
        CallError::Network(_) if !status.is_success() => {
            CallError::Network(format!("the server answered HTTP {}", status.as_u16()))
        }
        e => e,
    })
}

/// The `subsonic-response` body of an answer, or why there is none.
fn parse_response(text: &str) -> Result<serde_json::Value, CallError> {
    let v: serde_json::Value = serde_json::from_str(text)
        .map_err(|_| CallError::Network("not a Subsonic server (no JSON answer)".into()))?;
    let r = v
        .get("subsonic-response")
        .cloned()
        .ok_or_else(|| CallError::Network("not a Subsonic server".into()))?;
    if r.get("status").and_then(|s| s.as_str()) == Some("ok") {
        Ok(r)
    } else {
        let msg = r
            .pointer("/error/message")
            .and_then(|m| m.as_str())
            .unwrap_or("the server refused the request");
        Err(CallError::Api(msg.to_owned()))
    }
}

// --- songs + matching ---------------------------------------------------------------------------

/// One Navidrome song, as the UI sees it. No URL in here, only ids and metadata.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Song {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub artist: Option<String>,
    #[serde(default)]
    pub album: Option<String>,
    /// Seconds.
    #[serde(default)]
    pub duration: Option<i64>,
    #[serde(default)]
    pub suffix: Option<String>,
    /// kbps.
    #[serde(default)]
    pub bit_rate: Option<i64>,
    #[serde(default)]
    pub content_type: Option<String>,
}

impl Song {
    fn from_json(v: &serde_json::Value) -> Option<Song> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_owned);
        Some(Song {
            id: s("id")?,
            title: s("title").unwrap_or_default(),
            artist: s("artist"),
            album: s("album"),
            duration: v.get("duration").and_then(|x| x.as_i64()),
            suffix: s("suffix").map(|x| x.to_lowercase()),
            bit_rate: v.get("bitRate").and_then(|x| x.as_i64()),
            content_type: s("contentType"),
        })
    }

    pub fn lossless(&self) -> bool {
        const LOSSLESS: [&str; 9] =
            ["flac", "alac", "wav", "aiff", "aif", "ape", "wv", "dsf", "dff"];
        if self.suffix.as_deref().is_some_and(|s| LOSSLESS.contains(&s)) {
            return true;
        }
        self.content_type.as_deref().is_some_and(|c| {
            let c = c.to_lowercase();
            c.contains("flac") || c.contains("wav") || c.contains("aiff") || c.contains("alac")
        })
    }
}

/// `searchResult3.song`, which a single hit may send as an object instead of an array.
fn parse_songs(resp: &serde_json::Value) -> Vec<Song> {
    match resp.pointer("/searchResult3/song") {
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(Song::from_json).collect(),
        Some(o @ serde_json::Value::Object(_)) => Song::from_json(o).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The YouTube side of a match.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub title: String,
    #[serde(default)]
    pub artist: String,
    /// Seconds; `None` or 0 for unknown.
    #[serde(default)]
    pub duration: Option<i64>,
}

/// Lowercase words only: bracketed asides (`(feat. X)`, `[Remastered 2011]`) and a trailing
/// `feat.`/`ft.` clause dropped, punctuation turned to spaces.
fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0u32;
    for c in s.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            c if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ => out.push(' '),
        }
    }
    let words: Vec<&str> = out.split_whitespace().collect();
    let cut = words.iter().position(|w| matches!(*w, "feat" | "ft" | "featuring"));
    words[..cut.unwrap_or(words.len())].join(" ")
}

/// The first credited artist of `A, B & C` / `A feat. B` / `A x B`.
fn primary_artist(artists: &str) -> String {
    let lower = artists.to_lowercase();
    let mut end = artists.len();
    for sep in [",", " & ", " feat", " ft.", " x ", " and ", " with "] {
        if let Some(i) = lower.find(sep) {
            end = end.min(i);
        }
    }
    normalize(&artists[..end])
}

fn duration_ok(yt: Option<i64>, nd: Option<i64>, tolerance: i64, missing_ok: bool) -> bool {
    match (yt.filter(|d| *d > 0), nd.filter(|d| *d > 0)) {
        (Some(a), Some(b)) => (a - b).abs() <= tolerance,
        _ => missing_ok,
    }
}

pub fn is_match(yt: &Track, s: &Song, mode: MatchMode, tolerance: i64) -> bool {
    let (yt_title, nd_title) = (normalize(&yt.title), normalize(&s.title));
    if yt_title.is_empty() || nd_title.is_empty() {
        return false;
    }
    let title_eq = yt_title == nd_title;
    let artist_ok = || {
        let (a, b) = (primary_artist(&yt.artist), normalize(s.artist.as_deref().unwrap_or("")));
        !a.is_empty() && !b.is_empty() && (b.contains(&a) || a.contains(&b))
    };
    match mode {
        MatchMode::Strict => {
            title_eq && artist_ok() && duration_ok(yt.duration, s.duration, tolerance, false)
        }
        MatchMode::Lenient => {
            let title_ok = title_eq
                || (yt_title.len().min(nd_title.len()) >= 4
                    && (yt_title.contains(&nd_title) || nd_title.contains(&yt_title)));
            title_ok && artist_ok() && duration_ok(yt.duration, s.duration, tolerance, true)
        }
        MatchMode::TitleOnly => title_eq && duration_ok(yt.duration, s.duration, tolerance, true),
    }
}

/// Best first: lossless, then highest bitrate, then closest duration.
pub fn rank(songs: &mut [Song], yt_duration: Option<i64>) {
    let dist = |s: &Song| match (yt_duration.filter(|d| *d > 0), s.duration) {
        (Some(a), Some(b)) => (a - b).abs(),
        _ => i64::MAX,
    };
    songs.sort_by(|a, b| {
        b.lossless()
            .cmp(&a.lossless())
            .then(b.bit_rate.unwrap_or(0).cmp(&a.bit_rate.unwrap_or(0)))
            .then(dist(a).cmp(&dist(b)))
    });
}

/// The search terms for a track: its title (asides dropped) and first artist.
fn query_for(t: &Track, with_artist: bool) -> String {
    let title = normalize(&t.title);
    if with_artist {
        let artist = primary_artist(&t.artist);
        if !artist.is_empty() {
            return format!("{title} {artist}");
        }
    }
    title
}

async fn search(server: &Server, query: &str, count: u32) -> Result<Vec<Song>, CallError> {
    let count = count.to_string();
    let r = call(
        server,
        "search3",
        &[("query", query), ("songCount", &count), ("artistCount", "0"), ("albumCount", "0")],
    )
    .await?;
    Ok(parse_songs(&r))
}

/// Every song on the server that matches `t` under `cfg`, best first. Searches with the artist
/// first, then (for the modes that allow a looser artist) the title alone.
async fn matches_for(server: &Server, cfg: &Config, t: &Track) -> Result<Vec<Song>, CallError> {
    let mut found = search(server, &query_for(t, true), 20).await?;
    if found.is_empty() && cfg.mode != MatchMode::Strict {
        found = search(server, &query_for(t, false), 30).await?;
    }
    let mut out: Vec<Song> =
        found.into_iter().filter(|s| is_match(t, s, cfg.mode, cfg.tolerance)).collect();
    rank(&mut out, t.duration);
    Ok(out)
}

// --- links table --------------------------------------------------------------------------------

/// A YouTube video id linked to a Navidrome song by the user.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub video_id: String,
    pub song: Song,
    pub created_at: i64,
}

/// Called once from `Db::open`, after the main schema.
pub fn ensure_schema(conn: &Connection) {
    let _ = conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS navidrome_links (
            youtube_video_id TEXT PRIMARY KEY,
            subsonic_song_id TEXT NOT NULL,
            title            TEXT,
            artist           TEXT,
            album            TEXT,
            suffix           TEXT,
            bit_rate         INTEGER,
            duration         INTEGER,
            created_at       INTEGER
        );",
    );
}

const LINK_COLS: &str =
    "youtube_video_id, subsonic_song_id, title, artist, album, suffix, bit_rate, duration, created_at";

fn link_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Link> {
    Ok(Link {
        video_id: r.get(0)?,
        song: Song {
            id: r.get(1)?,
            title: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            artist: r.get(3)?,
            album: r.get(4)?,
            suffix: r.get(5)?,
            bit_rate: r.get(6)?,
            duration: r.get(7)?,
            content_type: None,
        },
        created_at: r.get::<_, Option<i64>>(8)?.unwrap_or(0),
    })
}

fn get_link(conn: &Connection, video_id: &str) -> rusqlite::Result<Option<Link>> {
    conn.query_row(
        &format!("SELECT {LINK_COLS} FROM navidrome_links WHERE youtube_video_id = ?1"),
        [video_id],
        link_row,
    )
    .optional()
}

fn list_links(conn: &Connection) -> rusqlite::Result<Vec<Link>> {
    let mut stmt =
        conn.prepare(&format!("SELECT {LINK_COLS} FROM navidrome_links ORDER BY created_at DESC"))?;
    let rows = stmt.query_map([], link_row)?;
    rows.collect()
}

fn put_link(conn: &Connection, video_id: &str, s: &Song) -> rusqlite::Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO navidrome_links({LINK_COLS}) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(youtube_video_id) DO UPDATE SET
                subsonic_song_id = excluded.subsonic_song_id, title = excluded.title,
                artist = excluded.artist, album = excluded.album, suffix = excluded.suffix,
                bit_rate = excluded.bit_rate, duration = excluded.duration,
                created_at = excluded.created_at"
        ),
        params![
            video_id,
            s.id,
            s.title,
            s.artist,
            s.album,
            s.suffix,
            s.bit_rate,
            s.duration,
            now_secs()
        ],
    )?;
    Ok(())
}

fn delete_link(conn: &Connection, video_id: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM navidrome_links WHERE youtube_video_id = ?1", [video_id])?;
    Ok(())
}

// --- in-memory state ----------------------------------------------------------------------------

/// A resolve that was overridden: what the player bar badge and the scrobbler need.
#[derive(Debug, Clone)]
struct Active {
    song: Song,
}

#[derive(Default)]
struct Memory {
    /// Video ids whose last resolve came from Navidrome. Prefetches land here too; every resolve
    /// rewrites its own entry, so an id that went back to YouTube drops out.
    active: HashMap<String, Active>,
    /// Automatic matches (or the lack of one) per video id, under the config fingerprint they
    /// were made with.
    matches: HashMap<String, (String, Option<Song>)>,
    /// Manual links whose `getSong` check passed, and when.
    checked: HashMap<String, Instant>,
    /// Video ids the picker was already offered for this session.
    prompted: HashSet<String>,
    /// The server failed at the network level; leave it alone until then.
    down_until: Option<Instant>,
    /// The track playing now, for scrobbling.
    now: Option<NowPlaying>,
}

struct NowPlaying {
    song_id: String,
    duration: f64,
    started_ms: u64,
    scrobbled: bool,
}

fn memory() -> std::sync::MutexGuard<'static, Memory> {
    static MEM: std::sync::OnceLock<Mutex<Memory>> = std::sync::OnceLock::new();
    MEM.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn forget(video_id: &str) {
    let mut m = memory();
    m.active.remove(video_id);
    m.matches.remove(video_id);
    m.checked.remove(video_id);
}

fn note_network_error(e: &CallError) {
    if let CallError::Network(msg) = e {
        tracing::info!(error = %msg, "navidrome unreachable, using YouTube for {}s", BACKOFF.as_secs());
        memory().down_until = Some(Instant::now() + BACKOFF);
    }
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

// --- playback hook ------------------------------------------------------------------------------

/// The `AppState::resolve` hook. `Some` = play this instead of YouTube; `None` = carry on as if
/// Navidrome did not exist. Never fails playback.
pub async fn resolve_override(
    state: &AppState,
    video_id: &str,
    duration_secs: i64,
) -> Option<PlaybackData> {
    let picked = pick(state, video_id, duration_secs).await;
    let mut m = memory();
    match picked {
        Some((server, song)) => {
            if m.active.len() > 256 {
                m.active.clear();
            }
            m.active.insert(video_id.to_owned(), Active { song: song.clone() });
            drop(m);
            tracing::info!(video_id, song_id = %song.id, suffix = ?song.suffix, "navidrome override");
            Some(playback_data(video_id, &server, &song))
        }
        None => {
            m.active.remove(video_id);
            None
        }
    }
}

async fn pick(state: &AppState, video_id: &str, duration_secs: i64) -> Option<(Server, Song)> {
    let cfg = Config::load(&state.db);
    let server = cfg.server.clone()?;
    if memory().down_until.is_some_and(|t| Instant::now() < t) {
        return None;
    }
    if let Some(link) = state.db.with_conn(|c| get_link(c, video_id)).ok().flatten() {
        return checked_link(&server, video_id, link.song).await.map(|s| (server, s));
    }
    if !cfg.enabled {
        return None;
    }
    let fp = cfg.fingerprint();
    if let Some((f, cached)) = memory().matches.get(video_id) {
        if *f == fp {
            return cached.clone().map(|s| (server, s));
        }
    }
    let track = track_meta(state, video_id, duration_secs).await?;
    let found = match matches_for(&server, &cfg, &track).await {
        Ok(f) => f,
        Err(e) => {
            note_network_error(&e);
            tracing::debug!(video_id, error = %e, "navidrome search failed");
            return None;
        }
    };
    let chosen = match (cfg.multi, found.len()) {
        (_, 0) => None,
        (Multi::PromptUser, n) if n > 1 => {
            if memory().prompted.insert(video_id.to_owned()) {
                let _ = state.app.emit(
                    CANDIDATES_EVENT,
                    serde_json::json!({
                        "videoId": video_id,
                        "title": track.title,
                        "artist": track.artist,
                        "duration": track.duration,
                        "candidates": found,
                    }),
                );
            }
            // Cached as "no match" so prefetches and replays don't search again: once the user
            // picks, the link answers first; until then YouTube plays.
            None
        }
        _ => found.into_iter().next(),
    };
    memory().matches.insert(video_id.to_owned(), (fp, chosen.clone()));
    chosen.map(|s| (server, s))
}

/// A manual link, confirmed with `getSong` at most every [`LINK_CHECK_TTL`]. The answer also
/// refreshes the codec and bitrate, which change when the user replaces the file.
async fn checked_link(server: &Server, video_id: &str, linked: Song) -> Option<Song> {
    if memory().checked.get(video_id).is_some_and(|t| t.elapsed() < LINK_CHECK_TTL) {
        return Some(linked);
    }
    match call(server, "getSong", &[("id", &linked.id)]).await {
        Ok(r) => {
            memory().checked.insert(video_id.to_owned(), Instant::now());
            Some(r.get("song").and_then(Song::from_json).unwrap_or(linked))
        }
        Err(e) => {
            note_network_error(&e);
            tracing::info!(video_id, error = %e, "navidrome link unavailable, using YouTube");
            None
        }
    }
}

/// Title and artist of `video_id`, off the queue row the resolve is for.
async fn track_meta(state: &AppState, video_id: &str, duration_secs: i64) -> Option<Track> {
    let snap = state.queue_snapshot().await;
    let items: Vec<innertube::SongItem> =
        serde_json::from_value(snap.get("items")?.clone()).ok()?;
    let item = items.into_iter().find(|i| i.video_id == video_id)?;
    Some(Track {
        title: item.title,
        artist: item.artists,
        duration: (duration_secs > 0).then_some(duration_secs),
    })
}

fn playback_data(video_id: &str, server: &Server, song: &Song) -> PlaybackData {
    PlaybackData {
        video_id: video_id.to_owned(),
        stream_url: stream_url(server, &song.id),
        itag: 0,
        headers: Default::default(),
        // The token in the URL does not expire; this only bounds how long a prefetch is trusted.
        expires_in_seconds: 6 * 3600,
        loudness_db: None,
        playback_ping: None,
        title: None,
        artists: None,
        duration: None,
        thumbnail: None,
        // Audio from the server: there is no video to attach to it.
        is_video: Some(false),
        is_episode: None,
        live: false,
        stream_client: "navidrome".to_owned(),
    }
}

/// The `source` key of `now_playing_json`.
pub fn source_json(video_id: &str, stream_client: &str) -> serde_json::Value {
    if stream_client == "remote" {
        return serde_json::Value::Null;
    }
    if let Some(a) = memory().active.get(video_id) {
        return serde_json::json!({
            "provider": "navidrome",
            "suffix": a.song.suffix,
            "bitRate": a.song.bit_rate,
            "lossless": a.song.lossless(),
        });
    }
    let provider = if crate::local::song_path(video_id).is_some() { "local" } else { "youtube" };
    serde_json::json!({ "provider": provider })
}

// --- scrobbling ---------------------------------------------------------------------------------

/// Hooked where the Last.fm scrobbler is told about a new track. Sends Navidrome's "now playing"
/// (`submission=false`) when the track is one of ours.
pub fn on_track(db: &Arc<Db>, video_id: &str) {
    let song = {
        let mut m = memory();
        let song = m.active.get(video_id).map(|a| a.song.clone());
        m.now = song.as_ref().map(|s| NowPlaying {
            song_id: s.id.clone(),
            duration: s.duration.unwrap_or(0) as f64,
            started_ms: now_secs() as u64 * 1000,
            scrobbled: false,
        });
        song
    };
    if let Some(s) = song {
        scrobble(db.clone(), s.id, false, None);
    }
}

/// Hooked next to the Last.fm position feed (about once a second). Scrobbles once half the track
/// or four minutes have played, whichever is first; tracks under 30s never count.
pub fn on_position(db: &Arc<Db>, pos: f64) {
    let fire = {
        let mut m = memory();
        let Some(n) = m.now.as_mut() else { return };
        if n.scrobbled || n.duration < 30.0 || pos < (n.duration / 2.0).min(240.0) {
            return;
        }
        n.scrobbled = true;
        (n.song_id.clone(), n.started_ms)
    };
    scrobble(db.clone(), fire.0, true, Some(fire.1));
}

fn scrobble(db: Arc<Db>, song_id: String, submission: bool, time_ms: Option<u64>) {
    tauri::async_runtime::spawn(async move {
        let cfg = Config::load(&db);
        let Some(server) = cfg.server.filter(|_| cfg.scrobble) else { return };
        let sub = submission.to_string();
        let time = time_ms.map(|t| t.to_string());
        let mut extra = vec![("id", song_id.as_str()), ("submission", sub.as_str())];
        if let Some(t) = time.as_deref() {
            extra.push(("time", t));
        }
        if let Err(e) = call(&server, "scrobble", &extra).await {
            tracing::debug!(error = %e, submission, "navidrome scrobble failed");
        }
    });
}

// --- commands -----------------------------------------------------------------------------------

type St<'a> = State<'a, Arc<AppState>>;

/// What the settings tab may know about the credentials: whether a password is stored.
#[tauri::command]
pub async fn navidrome_status(state: St<'_>) -> Result<serde_json::Value, String> {
    let has_password = state.db.get_setting(K_PASSWORD).is_some_and(|p| !p.is_empty());
    let configured = Config::load(&state.db).server.is_some();
    Ok(serde_json::json!({ "hasPassword": has_password, "configured": configured }))
}

/// Stores the server URL and username, and the password when one is given (`None` keeps the
/// stored one, `Some("")` clears it).
#[tauri::command]
pub async fn navidrome_save_credentials(
    state: St<'_>,
    url: String,
    username: String,
    password: Option<String>,
) -> Result<(), String> {
    state.db.set_setting(K_URL, url.trim());
    state.db.set_setting(K_USERNAME, username.trim());
    if let Some(p) = password {
        state.db.set_setting(K_PASSWORD, &p);
    }
    let mut m = memory();
    m.down_until = None;
    m.matches.clear();
    m.checked.clear();
    Ok(())
}

/// `ping.view` against the form's values. `password: None` uses the stored one.
#[tauri::command]
pub async fn navidrome_test_connection(
    state: St<'_>,
    url: String,
    username: String,
    password: Option<String>,
) -> Result<serde_json::Value, String> {
    let password = password
        .filter(|p| !p.is_empty())
        .or_else(|| state.db.get_setting(K_PASSWORD))
        .filter(|p| !p.is_empty())
        .ok_or("no password")?;
    if url.trim().is_empty() || username.trim().is_empty() {
        return Err("server URL and username are required".into());
    }
    let server =
        Server { url: normalize_base(&url), username: username.trim().to_owned(), password };
    let r = call(&server, "ping", &[]).await.map_err(|e| e.to_string())?;
    memory().down_until = None;
    Ok(serde_json::json!({
        "type": r.get("type"),
        "serverVersion": r.get("serverVersion"),
        "version": r.get("version"),
    }))
}

/// A candidate in the picker: the song, and whether the configured match rules accept it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    #[serde(flatten)]
    song: Song,
    matched: bool,
}

/// Songs for the picker. `query` is the user's own search; without one the track's title and
/// artist are searched, falling back to the title alone. Matching songs come first.
#[tauri::command]
pub async fn navidrome_search_candidates(
    state: St<'_>,
    track: Track,
    query: Option<String>,
) -> Result<Vec<Candidate>, String> {
    let cfg = Config::load(&state.db);
    let server = cfg.server.clone().ok_or("Navidrome is not set up")?;
    let custom = query.map(|q| q.trim().to_owned()).filter(|q| !q.is_empty());
    let mut songs = match &custom {
        Some(q) => search(&server, q, 50).await,
        None => match search(&server, &query_for(&track, true), 30).await {
            Ok(s) if s.is_empty() => search(&server, &query_for(&track, false), 30).await,
            r => r,
        },
    }
    .map_err(|e| e.to_string())?;
    rank(&mut songs, track.duration);
    let mut out: Vec<Candidate> = songs
        .into_iter()
        .map(|s| Candidate { matched: is_match(&track, &s, cfg.mode, cfg.tolerance), song: s })
        .collect();
    // Stable: the ranking holds within each group.
    out.sort_by_key(|c| !c.matched);
    Ok(out)
}

#[tauri::command]
pub async fn navidrome_set_link(state: St<'_>, video_id: String, song: Song) -> Result<(), String> {
    state.db.with_conn(|c| put_link(c, &video_id, &song)).map_err(|e| e.to_string())?;
    forget(&video_id);
    memory().checked.insert(video_id, Instant::now());
    Ok(())
}

#[tauri::command]
pub async fn navidrome_clear_link(state: St<'_>, video_id: String) -> Result<(), String> {
    state.db.with_conn(|c| delete_link(c, &video_id)).map_err(|e| e.to_string())?;
    forget(&video_id);
    Ok(())
}

#[tauri::command]
pub async fn navidrome_get_link(state: St<'_>, video_id: String) -> Result<Option<Link>, String> {
    state.db.with_conn(|c| get_link(c, &video_id)).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn navidrome_list_links(state: St<'_>) -> Result<Vec<Link>, String> {
    state.db.with_conn(list_links).map_err(|e| e.to_string())
}

// --- tests --------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, title: &str, artist: &str, dur: i64, suffix: &str, kbps: i64) -> Song {
        Song {
            id: id.into(),
            title: title.into(),
            artist: Some(artist.into()),
            album: None,
            duration: Some(dur),
            suffix: Some(suffix.into()),
            bit_rate: Some(kbps),
            content_type: None,
        }
    }

    fn yt(title: &str, artist: &str, dur: i64) -> Track {
        Track { title: title.into(), artist: artist.into(), duration: Some(dur) }
    }

    fn server() -> Server {
        Server {
            url: "https://music.example.com".into(),
            username: "me & you".into(),
            password: "sesame".into(),
        }
    }

    #[test]
    fn token_is_md5_of_password_and_salt() {
        // The Subsonic API docs' own example.
        assert_eq!(token("sesame", "c19b2d"), "26719a1196d2a940705a59634eb18eab");
    }

    #[test]
    fn api_url_carries_auth_and_encodes() {
        let u = api_url(&server(), "search3", "abc", &[("query", "a b&c")]);
        assert!(u.starts_with("https://music.example.com/rest/search3.view?u=me%20%26%20you&"));
        assert!(u.contains(&format!("&t={}&s=abc&", token("sesame", "abc"))));
        assert!(u.contains("&v=1.16.1&c=limusic&f=json"));
        assert!(u.ends_with("&query=a%20b%26c"));
        assert!(!u.contains("sesame"), "the password itself never goes on the wire");
    }

    #[test]
    fn stream_url_asks_for_the_raw_file() {
        let u = stream_url(&server(), "so-1");
        assert!(u.contains("/rest/stream.view?"));
        assert!(u.ends_with("&id=so-1&format=raw"));
        assert!(!crate::orchestrator::is_youtube_stream(&u), "must bypass the audio proxy");
    }

    #[test]
    fn salts_differ() {
        assert_ne!(new_salt(), new_salt());
        assert_eq!(new_salt().len(), 12);
    }

    #[test]
    fn base_url_is_normalized() {
        assert_eq!(normalize_base("music.example.com/"), "https://music.example.com");
        assert_eq!(normalize_base(" http://nas:4533/rest/ "), "http://nas:4533");
        assert_eq!(normalize_base("https://x.y/navidrome"), "https://x.y/navidrome");
    }

    #[test]
    fn responses_parse() {
        let ok = r#"{"subsonic-response":{"status":"ok","version":"1.16.1","type":"navidrome",
            "searchResult3":{"song":[{"id":"1","title":"A","artist":"B","duration":200,
            "suffix":"FLAC","bitRate":1000}]}}}"#;
        let r = parse_response(ok).unwrap();
        let songs = parse_songs(&r);
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].suffix.as_deref(), Some("flac"));
        assert!(songs[0].lossless());

        let single = r#"{"subsonic-response":{"status":"ok","searchResult3":{"song":{"id":"9","title":"X"}}}}"#;
        assert_eq!(parse_songs(&parse_response(single).unwrap())[0].id, "9");

        let failed = r#"{"subsonic-response":{"status":"failed","error":{"code":40,"message":"Wrong username or password"}}}"#;
        assert!(
            matches!(parse_response(failed), Err(CallError::Api(m)) if m == "Wrong username or password")
        );
        assert!(matches!(parse_response("<html>"), Err(CallError::Network(_))));
    }

    #[test]
    fn normalize_drops_asides_and_features() {
        assert_eq!(normalize("Hello (feat. Someone) [Remastered 2011]"), "hello");
        assert_eq!(normalize("Don't Stop Me Now - Live"), "don t stop me now live");
        assert_eq!(normalize("Song ft. Guest"), "song");
        assert_eq!(primary_artist("Daft Punk, Pharrell Williams & Nile Rodgers"), "daft punk");
        assert_eq!(primary_artist("Calvin Harris feat. Rihanna"), "calvin harris");
    }

    #[test]
    fn match_modes() {
        let t = yt("Get Lucky (feat. Pharrell Williams)", "Daft Punk, Pharrell Williams", 248);
        let exact = song("1", "Get Lucky", "Daft Punk", 250, "flac", 900);
        let far = song("2", "Get Lucky", "Daft Punk", 369, "flac", 900);
        let edit = song("3", "Get Lucky (Radio Edit)", "Daft Punk", 248, "mp3", 320);
        let other = song("4", "Get Lucky", "Someone Else", 248, "mp3", 320);
        let no_dur = Song { duration: None, ..exact.clone() };

        assert!(is_match(&t, &exact, MatchMode::Strict, 4));
        assert!(!is_match(&t, &far, MatchMode::Strict, 4));
        assert!(!is_match(&t, &no_dur, MatchMode::Strict, 4), "strict needs a known duration");
        assert!(is_match(&t, &no_dur, MatchMode::Lenient, 4));
        assert!(is_match(&t, &edit, MatchMode::Strict, 4), "asides are dropped before comparing");
        assert!(!is_match(&t, &other, MatchMode::Lenient, 4));
        assert!(is_match(&t, &other, MatchMode::TitleOnly, 4));
        assert!(!is_match(&t, &far, MatchMode::TitleOnly, 4));

        let longer = song("5", "Get Lucky Extended Mix", "Daft Punk", 248, "mp3", 320);
        assert!(is_match(&t, &longer, MatchMode::Lenient, 4));
        assert!(!is_match(&t, &longer, MatchMode::Strict, 4));
    }

    #[test]
    fn ranking_prefers_lossless_then_bitrate_then_duration() {
        let mut s = vec![
            song("mp3", "T", "A", 200, "mp3", 320),
            song("flac-lo", "T", "A", 200, "flac", 800),
            song("flac-hi-far", "T", "A", 210, "flac", 1000),
            song("flac-hi", "T", "A", 200, "flac", 1000),
        ];
        rank(&mut s, Some(200));
        let ids: Vec<&str> = s.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["flac-hi", "flac-hi-far", "flac-lo", "mp3"]);
    }

    #[test]
    fn links_round_trip() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn);
        ensure_schema(&conn); // idempotent
        let s = song("so-1", "T", "A", 200, "flac", 1000);
        put_link(&conn, "vid", &s).unwrap();
        let l = get_link(&conn, "vid").unwrap().unwrap();
        assert_eq!(l.song, s);
        let s2 = song("so-2", "T2", "A", 201, "mp3", 320);
        put_link(&conn, "vid", &s2).unwrap();
        assert_eq!(get_link(&conn, "vid").unwrap().unwrap().song.id, "so-2");
        assert_eq!(list_links(&conn).unwrap().len(), 1);
        delete_link(&conn, "vid").unwrap();
        assert!(get_link(&conn, "vid").unwrap().is_none());
    }

    #[test]
    fn source_json_reports_overrides() {
        memory()
            .active
            .insert("nd-vid".into(), Active { song: song("so", "T", "A", 1, "flac", 1000) });
        let v = source_json("nd-vid", "current");
        assert_eq!(v["provider"], "navidrome");
        assert_eq!(v["suffix"], "flac");
        assert_eq!(v["bitRate"], 1000);
        assert_eq!(source_json("yt-vid", "current")["provider"], "youtube");
        assert!(source_json("nd-vid", "remote").is_null());
        memory().active.remove("nd-vid");
    }
}

//! Provider usage limits (Claude subscription, GitHub Copilot, Kimi for
//! Coding) — polled here, pushed to the UI as `usage:limits`.
//!
//! Credentials are read from where the user already signed in (Claude Code's
//! keychain item, opencode's auth.json); we never refresh or write them. A
//! provider is "attached" iff a credential is present; only attached providers
//! appear in the payload. Fetch errors keep the last good windows and only set
//! `error` (stale beats blank). Tokens are never logged.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::Notify;

use crate::chat::model::TurnStatus;
use crate::util::{now_ms, LockExt};

const EVENT: &str = "usage:limits";
const TICK: Duration = Duration::from_secs(300);
/// Wait after a turn ends so a burst of finishing turns yields one fetch.
const TURN_DEBOUNCE: Duration = Duration::from_secs(30);
const MIN_INTERVAL_MS: i64 = 60_000;
const COOLDOWN_429_MS: i64 = 600_000;
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const SIGN_IN_AGAIN: &str = "Sign in again in Claude Code";

// ---- wire types (mirrored in src/lib/types.ts) ---------------------------

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct UsagePayload {
    pub providers: Vec<UsageProvider>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageProvider {
    /// opencode provider id: "anthropic" | "github-copilot" | "kimi-for-coding".
    pub id: String,
    pub name: String,
    pub plan: Option<String>,
    pub windows: Vec<UsageWindow>,
    /// ms epoch; 0 if never fetched.
    pub fetched_at: i64,
    /// Last fetch error; when set the windows may be stale.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    pub id: String,
    pub label: String,
    /// 0..100
    pub used_pct: f64,
    pub resets_at: Option<i64>,
    pub detail: Option<String>,
}

// ---- credentials -----------------------------------------------------------

/// A detected credential. `token` is only ever sent to its provider.
struct Cred {
    id: &'static str,
    name: &'static str,
    token: String,
    /// Plan hint known before any fetch (Claude's subscription lives in the
    /// keychain item, not the usage response).
    plan: Option<String>,
    /// Token past its `expiresAt`: list the provider, skip the network.
    expired: bool,
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn opencode_auth_path() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".local/share"))
        .join("opencode/auth.json")
}

/// The keychain item is either JSON or hex-encoded JSON.
fn decode_keychain(raw: &str) -> Option<Value> {
    let raw = raw.trim();
    if raw.starts_with('{') {
        return serde_json::from_str(raw).ok();
    }
    let bytes: Option<Vec<u8>> =
        (0..raw.len() / 2).map(|i| u8::from_str_radix(raw.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
    serde_json::from_slice(&bytes?).ok()
}

fn read_claude_credentials() -> Option<Value> {
    #[cfg(target_os = "macos")]
    {
        // `-a $USER` is required: a stale second item with empty tokens exists.
        let user = std::env::var("USER").ok()?;
        let out = std::process::Command::new("security")
            .args(["find-generic-password", "-s", "Claude Code-credentials", "-a", &user, "-w"])
            .output()
            .ok()?;
        if out.status.success() {
            if let Some(v) = decode_keychain(&String::from_utf8_lossy(&out.stdout)) {
                return Some(v);
            }
        }
    }
    let raw = std::fs::read_to_string(home().join(".claude/.credentials.json")).ok()?;
    decode_keychain(&raw)
}

/// "team" + "default_claude_max_5x" → "team · max 5x".
fn claude_plan(oauth: &Value) -> Option<String> {
    let sub = oauth["subscriptionType"].as_str()?;
    let tier =
        oauth["rateLimitTier"].as_str().map(|t| t.strip_prefix("default_claude_").unwrap_or(t).replace('_', " "));
    Some(match tier {
        Some(t) if !t.is_empty() && t != sub => format!("{sub} · {t}"),
        _ => sub.to_string(),
    })
}

fn claude_cred(v: &Value) -> Option<Cred> {
    let oauth = &v["claudeAiOauth"];
    let token = oauth["accessToken"].as_str().filter(|t| !t.is_empty())?;
    Some(Cred {
        id: "anthropic",
        name: "Claude",
        token: token.to_string(),
        plan: claude_plan(oauth),
        expired: oauth["expiresAt"].as_i64().is_some_and(|t| t <= now_ms()),
    })
}

/// opencode's auth store: `{ "<provider>": {type:"api", key} | {type:"oauth", access, refresh, ...} }`.
fn opencode_creds(auth: &Value) -> Vec<Cred> {
    let mut out = Vec::new();
    // Copilot's GitHub OAuth token lives in `refresh` (opencode itself sends
    // `Bearer ${auth.refresh}`); `access` is the short-lived Copilot token.
    let copilot = &auth["github-copilot"];
    if let Some(tok) = ["refresh", "access", "key"].iter().find_map(|k| copilot[k].as_str()).filter(|t| !t.is_empty()) {
        out.push(Cred {
            id: "github-copilot",
            name: "GitHub Copilot",
            token: tok.to_string(),
            plan: None,
            expired: false,
        });
    }
    let kimi = &auth["kimi-for-coding"];
    if let Some(tok) = ["key", "access"].iter().find_map(|k| kimi[k].as_str()).filter(|t| !t.is_empty()) {
        out.push(Cred { id: "kimi-for-coding", name: "Kimi", token: tok.to_string(), plan: None, expired: false });
    }
    out
}

fn detect(auth_path: &std::path::Path) -> Vec<Cred> {
    let mut creds: Vec<Cred> = read_claude_credentials().and_then(|v| claude_cred(&v)).into_iter().collect();
    if let Some(auth) = std::fs::read_to_string(auth_path).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        creds.extend(opencode_creds(&auth));
    }
    creds
}

// ---- response mappers (pure; unit-tested on hand-built fixtures) ----------

/// Numbers arrive as JSON numbers (Claude, Copilot) or strings (Kimi).
fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())
}

fn pct(used: f64, limit: f64) -> f64 {
    if limit > 0.0 {
        (used / limit * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    }
}

fn map_claude(v: &Value) -> Vec<UsageWindow> {
    let win = |key: &str, label: &str| {
        let w = &v[key];
        let used = num(&w["utilization"])?;
        Some(UsageWindow {
            id: key.to_string(),
            label: label.to_string(),
            used_pct: used.clamp(0.0, 100.0),
            resets_at: w["resets_at"].as_str().and_then(iso_ms),
            detail: None,
        })
    };
    let mut out: Vec<UsageWindow> = [
        ("five_hour", "5-hour"),
        ("seven_day", "Weekly"),
        ("seven_day_opus", "Weekly (Opus)"),
        ("seven_day_sonnet", "Weekly (Sonnet)"),
    ]
    .iter()
    .filter_map(|(k, l)| win(k, l))
    .collect();
    let extra = &v["extra_usage"];
    let limit = num(&extra["monthly_limit"]).unwrap_or(0.0);
    // Enabled with a zero budget is the default state — nothing to show.
    if extra["is_enabled"].as_bool() == Some(true) && limit > 0.0 {
        let used = num(&extra["used_credits"]).unwrap_or(0.0);
        let dp = extra["decimal_places"].as_u64().unwrap_or(2) as i32;
        let cur = match extra["currency"].as_str().unwrap_or("USD") {
            "USD" => "$".to_string(),
            "EUR" => "€".to_string(),
            "GBP" => "£".to_string(),
            c => format!("{c} "),
        };
        let money = |credits: f64| format!("{cur}{:.*}", dp.max(0) as usize, credits / 10f64.powi(dp));
        out.push(UsageWindow {
            id: "extra_usage".into(),
            label: "Extra usage".into(),
            used_pct: num(&extra["utilization"]).unwrap_or_else(|| pct(used, limit)).clamp(0.0, 100.0),
            resets_at: None,
            detail: Some(format!("{} of {}", money(used), money(limit))),
        });
    }
    out
}

/// (plan, windows)
fn map_kimi(v: &Value) -> (Option<String>, Vec<UsageWindow>) {
    let plan = v["user"]["membership"]["level"]
        .as_str()
        .map(|l| l.strip_prefix("LEVEL_").unwrap_or(l))
        .filter(|l| !l.is_empty())
        .map(|l| format!("Kimi {}{}", &l[..1], l[1..].to_lowercase()));
    let quota = |d: &Value, id: String, label: String| {
        let (used, limit) = (num(&d["used"])?, num(&d["limit"])?);
        Some(UsageWindow {
            id,
            label,
            used_pct: pct(used, limit),
            resets_at: d["resetTime"].as_str().and_then(iso_ms),
            detail: Some(format!("{used} of {limit}")),
        })
    };
    let mut out: Vec<UsageWindow> = quota(&v["usage"], "quota".into(), "Quota".into()).into_iter().collect();
    for l in v["limits"].as_array().into_iter().flatten() {
        let d = num(&l["window"]["duration"]).unwrap_or(0.0) as i64;
        let label = match l["window"]["timeUnit"].as_str().unwrap_or("") {
            "TIME_UNIT_MINUTE" if d % 60 == 0 => format!("{}-hour", d / 60),
            "TIME_UNIT_MINUTE" => format!("{d}-minute"),
            "TIME_UNIT_HOUR" => format!("{d}-hour"),
            "TIME_UNIT_DAY" => format!("{d}-day"),
            u => format!("{d} {}", u.strip_prefix("TIME_UNIT_").unwrap_or(u).to_lowercase()),
        };
        out.extend(quota(&l["detail"], label.replace(['-', ' '], "_").to_lowercase(), label));
    }
    (plan, out)
}

/// (plan, windows)
fn map_copilot(v: &Value) -> (Option<String>, Vec<UsageWindow>) {
    let plan = v["copilot_plan"].as_str().map(str::to_string);
    let resets_at = v["quota_reset_date"].as_str().and_then(|d| iso_ms(&format!("{d}T00:00:00Z")));
    let Some(snaps) = v["quota_snapshots"].as_object() else { return (plan, vec![]) };
    let known = ["premium_interactions", "chat", "completions"];
    let keys = known
        .iter()
        .copied()
        .filter(|k| snaps.contains_key(*k))
        .chain(snaps.keys().map(String::as_str).filter(|k| !known.contains(k)));
    let windows = keys
        .filter_map(|k| {
            let s = &snaps[k];
            if s["unlimited"].as_bool() == Some(true) {
                return None;
            }
            let entitlement = num(&s["entitlement"])?;
            let remaining = num(&s["remaining"]).unwrap_or(0.0);
            let label = match k {
                "premium_interactions" => "Premium requests".to_string(),
                "chat" => "Chat".to_string(),
                "completions" => "Completions".to_string(),
                other => other.replace('_', " "),
            };
            Some(UsageWindow {
                id: k.to_string(),
                label,
                used_pct: num(&s["percent_remaining"])
                    .map(|p| (100.0 - p).clamp(0.0, 100.0))
                    .unwrap_or_else(|| pct(entitlement - remaining, entitlement)),
                resets_at,
                detail: Some(format!("{} of {} requests", (entitlement - remaining).max(0.0), entitlement)),
            })
        })
        .collect();
    (plan, windows)
}

/// ISO-8601 (`2026-09-07T15:48:45.935714Z`, `…+02:00`, or a bare date) → ms
/// epoch. std-only: chrono is not a direct dependency.
fn iso_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, rest) = s.split_at(s.find('T').unwrap_or(s.len()));
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let rest = rest.strip_prefix('T').unwrap_or("");
    let (time, off_ms) = match rest.find(['Z', '+', '-']) {
        Some(i) => {
            let (t, off) = rest.split_at(i);
            let off_ms = if off == "Z" {
                0
            } else {
                let mut hm = off[1..].split(':').map(|p| p.parse::<i64>().ok());
                let (h, mi) = (hm.next()??, hm.next().flatten().unwrap_or(0));
                (h * 60 + mi) * 60_000 * if off.starts_with('-') { -1 } else { 1 }
            };
            (t, off_ms)
        }
        None => (rest, 0),
    };
    let mut ms = 0i64;
    if !time.is_empty() {
        let mut t = time.split(':');
        let h: i64 = t.next()?.parse().ok()?;
        let mi: i64 = t.next()?.parse().ok()?;
        let sec: f64 = t.next().unwrap_or("0").parse().ok()?;
        ms = (h * 3600 + mi * 60) * 1000 + (sec * 1000.0).round() as i64;
    }
    // Howard Hinnant's days_from_civil.
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400_000 + ms - off_ms)
}

// ---- manager ----------------------------------------------------------------

struct Slot {
    snap: UsageProvider,
    last_fetch_ms: i64,
    cooldown_until_ms: i64,
}

#[derive(Default)]
struct StateInner {
    slots: HashMap<&'static str, Slot>,
    last_emitted: Option<UsagePayload>,
    fetched_once: bool,
}

struct Inner {
    app: AppHandle,
    client: reqwest::Client,
    state: Mutex<StateInner>,
    /// Serialises fetch cycles (poller vs. command).
    fetching: tokio::sync::Mutex<()>,
    turn_ended: Notify,
}

#[derive(Clone)]
pub struct UsageManager {
    inner: Arc<Inner>,
}

enum Fetched {
    Ok { plan: Option<String>, windows: Vec<UsageWindow> },
    Err(String),
    RateLimited,
}

impl UsageManager {
    pub fn new(app: AppHandle) -> Self {
        let client = reqwest::Client::builder().timeout(HTTP_TIMEOUT).build().unwrap_or_default();
        Self {
            inner: Arc::new(Inner {
                app,
                client,
                state: Mutex::default(),
                fetching: tokio::sync::Mutex::new(()),
                turn_ended: Notify::new(),
            }),
        }
    }

    /// Start the 5-minute poller plus the post-turn refresh. Call once.
    pub fn spawn(&self, chat: &crate::chat::manager::ChatManager) {
        let inner = Arc::clone(&self.inner);
        crate::util::spawn_watched("usage", "poll", async move {
            loop {
                inner.refresh(false).await;
                tokio::select! {
                    _ = tokio::time::sleep(TICK) => {}
                    // notify_waiters (no stored permit): turns ending mid-cycle
                    // are covered by the fetch that's already in flight.
                    _ = inner.turn_ended.notified() => tokio::time::sleep(TURN_DEBOUNCE).await,
                }
            }
        });
        let inner = Arc::clone(&self.inner);
        let mut rx = chat.subscribe_turns();
        crate::util::spawn_watched("usage", "turn-events", async move {
            loop {
                match rx.recv().await {
                    Ok(ev) => {
                        if matches!(ev.status, TurnStatus::Completed | TurnStatus::Cancelled | TurnStatus::Failed) {
                            inner.turn_ended.notify_waiters();
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });
    }
}

impl Inner {
    fn payload(&self) -> UsagePayload {
        let st = self.state.lock_safe();
        // Stable order regardless of detection order.
        let providers = ["anthropic", "github-copilot", "kimi-for-coding"]
            .iter()
            .filter_map(|id| st.slots.get(id).map(|s| s.snap.clone()))
            .collect();
        UsagePayload { providers }
    }

    /// One fetch cycle: re-detect attached providers, fetch those due, emit on
    /// change. `force` skips the 60 s minimum interval but not a 429 cooldown.
    async fn refresh(&self, force: bool) -> UsagePayload {
        let _guard = self.fetching.lock().await;
        let creds = tauri::async_runtime::spawn_blocking(|| detect(&opencode_auth_path())).await.unwrap_or_default();
        {
            let mut st = self.state.lock_safe();
            st.fetched_once = true;
            let attached: Vec<&str> = creds.iter().map(|c| c.id).collect();
            st.slots.retain(|id, _| attached.contains(id));
        }
        for cred in creds {
            let now = now_ms();
            let due = {
                let mut st = self.state.lock_safe();
                let slot = st.slots.entry(cred.id).or_insert_with(|| Slot {
                    snap: UsageProvider {
                        id: cred.id.into(),
                        name: cred.name.into(),
                        plan: cred.plan.clone(),
                        windows: vec![],
                        fetched_at: 0,
                        error: None,
                    },
                    last_fetch_ms: 0,
                    cooldown_until_ms: 0,
                });
                if cred.plan.is_some() {
                    slot.snap.plan = cred.plan.clone();
                }
                if cred.expired {
                    slot.snap.error = Some(SIGN_IN_AGAIN.into());
                    false
                } else {
                    now >= slot.cooldown_until_ms && (force || now - slot.last_fetch_ms >= MIN_INTERVAL_MS)
                }
            };
            if !due {
                continue;
            }
            let result = self.fetch(&cred).await;
            let mut st = self.state.lock_safe();
            let Some(slot) = st.slots.get_mut(cred.id) else { continue };
            slot.last_fetch_ms = now;
            match result {
                Fetched::Ok { plan, windows } => {
                    crate::logf!("usage", "{}: {} windows", cred.id, windows.len());
                    slot.snap.windows = windows;
                    slot.snap.fetched_at = now;
                    slot.snap.error = None;
                    if plan.is_some() {
                        slot.snap.plan = plan;
                    }
                }
                Fetched::RateLimited => {
                    crate::logf!("usage", "{}: 429 — cooling down 10 min", cred.id);
                    slot.cooldown_until_ms = now + COOLDOWN_429_MS;
                    slot.snap.error = Some("Rate limited — retrying in 10 minutes".into());
                }
                Fetched::Err(e) => {
                    crate::logf!("usage", "{}: {e}", cred.id);
                    slot.snap.error = Some(e);
                }
            }
        }
        let payload = self.payload();
        // Full PartialEq (fetched_at included): a completed fetch always
        // emits, a cycle where nothing was due emits nothing.
        let changed = self.state.lock_safe().last_emitted.as_ref() != Some(&payload);
        if changed {
            let _ = self.app.emit(EVENT, &payload);
            self.state.lock_safe().last_emitted = Some(payload.clone());
        }
        payload
    }

    async fn fetch(&self, cred: &Cred) -> Fetched {
        let req = match cred.id {
            "anthropic" => self
                .client
                .get("https://api.anthropic.com/api/oauth/usage")
                .bearer_auth(&cred.token)
                .header("anthropic-beta", "oauth-2025-04-20")
                .header("Accept", "application/json")
                // Mitigates a known 429 bucket for unknown clients.
                .header("User-Agent", "claude-code/2.1.212"),
            "github-copilot" => self
                .client
                .get("https://api.github.com/copilot_internal/user")
                .header("Authorization", format!("token {}", cred.token))
                .header("Accept", "application/json")
                .header("Editor-Version", "vscode/1.100.0")
                .header("User-Agent", "GitHubCopilotChat/0.26.7")
                .header("X-Github-Api-Version", "2025-04-01"),
            _ => self.client.get("https://api.kimi.com/coding/v1/usages").bearer_auth(&cred.token),
        };
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => return Fetched::Err(if e.is_timeout() { "Timed out".into() } else { "Network error".into() }),
        };
        match resp.status().as_u16() {
            200 => {}
            429 => return Fetched::RateLimited,
            401 | 403 if cred.id == "anthropic" => return Fetched::Err(SIGN_IN_AGAIN.into()),
            401 | 403 => return Fetched::Err("Credential rejected — sign in again in opencode".into()),
            s => return Fetched::Err(format!("HTTP {s}")),
        }
        let Ok(body) = resp.json::<Value>().await else { return Fetched::Err("Unexpected response".into()) };
        let (plan, windows) = match cred.id {
            "anthropic" => (None, map_claude(&body)),
            "github-copilot" => map_copilot(&body),
            _ => map_kimi(&body),
        };
        Fetched::Ok { plan, windows }
    }
}

// ---- commands ----------------------------------------------------------------

/// Cached snapshot; fetches first if nothing has been fetched yet.
#[tauri::command]
pub async fn usage_snapshot(usage: State<'_, UsageManager>) -> Result<UsagePayload, String> {
    let inner = Arc::clone(&usage.inner);
    if inner.state.lock_safe().fetched_once {
        return Ok(inner.payload());
    }
    Ok(inner.refresh(false).await)
}

/// Force a fetch now (still honours a provider's 429 cooldown).
#[tauri::command]
pub async fn usage_refresh(usage: State<'_, UsageManager>) -> Result<UsagePayload, String> {
    let inner = Arc::clone(&usage.inner);
    Ok(inner.refresh(true).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn iso_parse() {
        assert_eq!(iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(iso_ms("2026-09-07T15:48:45.935714Z"), Some(1_788_796_125_936));
        assert_eq!(iso_ms("2026-09-07T17:48:45+02:00"), Some(1_788_796_125_000));
        assert_eq!(iso_ms("2026-09-07"), Some(1_788_739_200_000));
        assert_eq!(iso_ms("nope"), None);
    }

    #[test]
    fn keychain_decode_json_and_hex() {
        let json = r#"{"claudeAiOauth":{"accessToken":"tok","expiresAt":9999999999999,"subscriptionType":"team","rateLimitTier":"default_claude_max_5x"}}"#;
        let hex: String = json.bytes().map(|b| format!("{b:02x}")).collect();
        for raw in [json.to_string(), hex, format!("{json}\n")] {
            let cred = claude_cred(&decode_keychain(&raw).unwrap()).unwrap();
            assert_eq!(cred.id, "anthropic");
            assert_eq!(cred.plan.as_deref(), Some("team · max 5x"));
            assert!(!cred.expired);
        }
        assert!(decode_keychain("zz").is_none());
        // Empty token = not attached; past expiresAt = attached but expired.
        assert!(claude_cred(&json!({"claudeAiOauth": {"accessToken": ""}})).is_none());
        assert!(claude_cred(&json!({"claudeAiOauth": {"accessToken": "t", "expiresAt": 1}})).unwrap().expired);
    }

    #[test]
    fn attached_from_auth_json() {
        let dir = std::env::temp_dir().join(format!("branchlab-usage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("auth.json");
        std::fs::write(
            &path,
            r#"{"kimi-for-coding":{"type":"api","key":"k"},"github-copilot":{"type":"oauth","access":"a","refresh":"r"},"openai":{"type":"api","key":"x"}}"#,
        )
        .unwrap();
        let auth: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let creds = opencode_creds(&auth);
        let ids: Vec<_> = creds.iter().map(|c| (c.id, c.token.as_str())).collect();
        assert_eq!(ids, vec![("github-copilot", "r"), ("kimi-for-coding", "k")]);
        assert!(opencode_creds(&json!({})).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn claude_mapper() {
        let v = json!({
            "five_hour": {"utilization": 12.5, "resets_at": "2026-09-07T18:00:00Z"},
            "seven_day": {"utilization": 40.0, "resets_at": "2026-09-11T00:00:00Z"},
            "seven_day_opus": null,
            "seven_day_sonnet": {"utilization": 3.0, "resets_at": null},
            "limits": [{"kind": "x", "percent": 12}],
            "extra_usage": {"is_enabled": true, "monthly_limit": 2000, "used_credits": 320, "utilization": 16.0,
                            "currency": "EUR", "decimal_places": 2},
            "spend": {}
        });
        let w = map_claude(&v);
        let labels: Vec<_> = w.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["5-hour", "Weekly", "Weekly (Sonnet)", "Extra usage"]);
        assert_eq!(w[0].used_pct, 12.5);
        assert_eq!(w[0].resets_at, iso_ms("2026-09-07T18:00:00Z"));
        assert_eq!(w[2].resets_at, None);
        assert_eq!(w[3].detail.as_deref(), Some("€3.20 of €20.00"));
        assert_eq!(w[3].used_pct, 16.0);
        // Drift tolerance: empty object → no windows, no panic.
        assert!(map_claude(&json!({})).is_empty());
        assert!(map_claude(&json!({"extra_usage": {"is_enabled": false}})).is_empty());
        assert!(map_claude(&json!({"extra_usage": {"is_enabled": true, "monthly_limit": 0, "used_credits": 0.0}}))
            .is_empty());
    }

    #[test]
    fn kimi_mapper() {
        let v = json!({
            "user": {"membership": {"level": "LEVEL_INTERMEDIATE"}},
            "usage": {"limit": "100", "used": "27", "remaining": "73", "resetTime": "2026-09-11T18:48:45.935714Z"},
            "limits": [{"window": {"duration": 300, "timeUnit": "TIME_UNIT_MINUTE"},
                        "detail": {"limit": "100", "used": "89", "remaining": "11", "resetTime": "2026-09-07T15:48:45Z"}}],
            "parallel": {"limit": "20"}
        });
        let (plan, w) = map_kimi(&v);
        assert_eq!(plan.as_deref(), Some("Kimi Intermediate"));
        assert_eq!(w.len(), 2);
        assert_eq!((w[0].id.as_str(), w[0].label.as_str(), w[0].used_pct), ("quota", "Quota", 27.0));
        assert_eq!(w[0].detail.as_deref(), Some("27 of 100"));
        assert_eq!(w[0].resets_at, iso_ms("2026-09-11T18:48:45.935714Z"));
        assert_eq!((w[1].id.as_str(), w[1].label.as_str(), w[1].used_pct), ("5_hour", "5-hour", 89.0));
        assert_eq!(map_kimi(&json!({})), (None, vec![]));
    }

    #[test]
    fn copilot_mapper() {
        let v = json!({
            "copilot_plan": "copilot_pro",
            "quota_reset_date": "2026-10-01",
            "quota_snapshots": {
                "chat": {"unlimited": true, "entitlement": 0, "remaining": 0, "percent_remaining": 100},
                "completions": {"unlimited": true},
                "premium_interactions": {"entitlement": 300, "remaining": 180, "percent_remaining": 60.0,
                                         "unlimited": false, "overage_permitted": false, "overage_count": 0}
            }
        });
        let (plan, w) = map_copilot(&v);
        assert_eq!(plan.as_deref(), Some("copilot_pro"));
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].label, "Premium requests");
        assert_eq!(w[0].used_pct, 40.0);
        assert_eq!(w[0].detail.as_deref(), Some("120 of 300 requests"));
        assert_eq!(w[0].resets_at, iso_ms("2026-10-01T00:00:00Z"));
        assert_eq!(map_copilot(&json!({})), (None, vec![]));
    }

    /// Hits the real endpoints with the local credentials. Prints ids, labels,
    /// percentages and reset times only — never tokens.
    /// `cargo test --lib usage::tests::live -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let client = reqwest::Client::builder().timeout(HTTP_TIMEOUT).build().unwrap();
            for cred in detect(&opencode_auth_path()) {
                let req = match cred.id {
                    "anthropic" => client
                        .get("https://api.anthropic.com/api/oauth/usage")
                        .bearer_auth(&cred.token)
                        .header("anthropic-beta", "oauth-2025-04-20")
                        .header("Accept", "application/json")
                        .header("User-Agent", "claude-code/2.1.212"),
                    "github-copilot" => client
                        .get("https://api.github.com/copilot_internal/user")
                        .header("Authorization", format!("token {}", cred.token))
                        .header("Accept", "application/json")
                        .header("Editor-Version", "vscode/1.100.0")
                        .header("User-Agent", "GitHubCopilotChat/0.26.7")
                        .header("X-Github-Api-Version", "2025-04-01"),
                    _ => client.get("https://api.kimi.com/coding/v1/usages").bearer_auth(&cred.token),
                };
                let resp = req.send().await.unwrap();
                let status = resp.status().as_u16();
                let body: Value = resp.json().await.unwrap_or(Value::Null);
                let (plan, windows) = match cred.id {
                    "anthropic" => (cred.plan.clone(), map_claude(&body)),
                    "github-copilot" => map_copilot(&body),
                    _ => map_kimi(&body),
                };
                println!("{} ({}) HTTP {status} plan={plan:?} expired={}", cred.id, cred.name, cred.expired);
                for w in windows {
                    println!(
                        "  {:<18} {:>6.1}%  resets_at={:?}  detail={:?}",
                        w.label, w.used_pct, w.resets_at, w.detail
                    );
                }
                assert_eq!(status, 200, "{}", cred.id);
            }
        });
    }
}

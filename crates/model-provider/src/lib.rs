//! Model provider adapters, shared HTTP/runtime pool, rate limiting, key
//! rotation, and async cloud batch APIs for Game Translation Lab.

pub mod anthropic;
pub mod batch;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SERVICE: &str = "game-translation-lab";

/// The error of `ask` when the model answered with nothing usable. The server
/// itself works, so this must not count as a server failure.
pub const EMPTY_REPLY: &str =
    "provider returned no message content; reasoning content is not a translation result";

/// The error when the provider blocked the reply due to safety/content filtering.
pub const CONTENT_FILTERED: &str = "provider blocked the reply (content filter)";

/// The error of a request given up because its `Watch` said stop.
pub const STOPPED: &str = "stopped by the user";

/// How the error of a request that ran out of time begins.
pub const TIMED_OUT: &str = "the model server did not answer in time";

/// Default maximum reply tokens for general LLM requests (sized for 60–150 line batches).
pub const DEFAULT_MAX_TOKENS: u32 = 16384;

/// Maximum reply tokens for dedicated translation-only models.
pub const TRANSLATION_ONLY_MAX_TOKENS: u32 = 4096;

/// How long a request is waited for before the first notice, and between notices.
const SLOW: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(15) };

/// Supported provider wire protocols and presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[default]
    OpenAiCompat,
    Gemini,
    Nvidia,
    Ollama,
    Anthropic,
    LmStudio,
}

impl ProviderKind {
    /// Infers the provider kind from a server base URL.
    pub fn infer(base_url: &str) -> Self {
        let lower = base_url.trim().to_ascii_lowercase();
        if lower.contains("api.anthropic.com") {
            Self::Anthropic
        } else if lower.contains("generativelanguage.googleapis.com") {
            Self::Gemini
        } else if lower.contains("integrate.api.nvidia.com") {
            Self::Nvidia
        } else if lower.contains(":11434") || lower.contains("://ollama") {
            Self::Ollama
        } else if lower.contains(":1234") || lower.contains("lmstudio") {
            Self::LmStudio
        } else {
            Self::OpenAiCompat
        }
    }
}

/// Result returned by [`Client::test_connection`] / [`OpenAiProvider::test_connection`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub status_code: Option<u16>,
    pub message: String,
    pub resolved_model: Option<String>,
    pub model_count: Option<usize>,
}

/// What a request is held up by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// Its turn under the request rate limit.
    Turn,
    /// The server: a slow or queued answer, or a retry after a refusal.
    Server,
}

/// What a caller sees of a request while it is under way.
pub struct Watch<'a> {
    /// Setting it gives the request up: the connection is dropped, nothing
    /// more is sent, and the error is `STOPPED`.
    pub stop: &'a AtomicBool,
    /// Told why there is no answer yet, on the thread that asked.
    pub note: &'a dyn Fn(String),
    /// What the request starts waiting for; `None` each time it is sent.
    pub waiting: &'a dyn Fn(Option<Wait>),
    /// A long job, such as studying a game: without a time set by the user it
    /// is waited for as long as a local model is.
    pub patient: bool,
}

static NEVER: AtomicBool = AtomicBool::new(false);
const UNWATCHED: Watch<'static> = Watch { stop: &NEVER, note: &|_| {}, waiting: &|_| {}, patient: false };

// ---------- shared process-wide async runtime & HTTP client pool ----------

pub(crate) fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("gtl-http")
            .enable_all()
            .build()
            .expect("failed to build shared HTTP tokio runtime")
    })
}

pub(crate) fn http_client(base_url: &str) -> &'static reqwest::Client {
    if is_local_url(base_url) {
        static LOCAL: OnceLock<reqwest::Client> = OnceLock::new();
        LOCAL.get_or_init(|| {
            reqwest::Client::builder()
                .no_proxy()
                .connect_timeout(Duration::from_secs(20))
                .pool_idle_timeout(Duration::from_secs(90))
                .pool_max_idle_per_host(16)
                .build()
                .expect("failed to build local HTTP client")
        })
    } else {
        static REMOTE: OnceLock<reqwest::Client> = OnceLock::new();
        REMOTE.get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(20))
                .pool_idle_timeout(Duration::from_secs(90))
                .pool_max_idle_per_host(16)
                .build()
                .expect("failed to build remote HTTP client")
        })
    }
}

fn blocking_client(base_url: &str, timeout: Duration) -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder().timeout(timeout);
    if is_local_url(base_url) {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|e| e.to_string())
}

// ---------- URL normalization & model capability helpers ----------

/// Normalizes a provider base URL: trims whitespace, strips trailing slashes and
/// accidental endpoint suffixes (`/chat/completions`, `/messages`, `/models`),
/// lowercases scheme/host, and ensures `/v1` on known OpenAI-compat roots.
pub fn normalize_base_url(raw: &str) -> String {
    let mut s = raw.trim().trim_end_matches('/').to_owned();
    for suffix in ["/chat/completions", "/completions", "/messages", "/models"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim_end_matches('/').to_owned();
        }
    }
    if let Ok(mut parsed) = reqwest::Url::parse(&s) {
        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        let port = parsed.port();
        let path = parsed.path().trim_end_matches('/').to_owned();
        let needs_v1 = path.is_empty()
            && (port == Some(11434)
                || port == Some(1234)
                || matches!(
                    host.as_str(),
                    "api.openai.com" | "api.deepseek.com" | "api.groq.com" | "api.x.ai" | "openrouter.ai"
                ));
        if host == "openrouter.ai" && path.is_empty() {
            parsed.set_path("/api/v1");
        } else if needs_v1 {
            parsed.set_path("/v1");
        } else if path != parsed.path() {
            parsed.set_path(&path);
        }
        return parsed.as_str().trim_end_matches('/').to_owned();
    }
    s
}

/// True when `raw` points to a loopback, link-local, or private LAN host.
/// Uses proper URL parsing so `http://localhost.evil.com` returns `false`.
pub fn is_local_url(raw: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(raw.trim()) else {
        return false;
    };
    parsed.host_str().is_some_and(is_local_host_str)
}

fn is_local_host_str(host: &str) -> bool {
    let h = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    if h == "localhost" || h == "host.docker.internal" || h.ends_with(".localhost") {
        return true;
    }
    if let Ok(v4) = h.parse::<std::net::Ipv4Addr>() {
        return v4.is_loopback() || v4.is_private() || v4.is_link_local();
    }
    if let Ok(v6) = h.parse::<std::net::Ipv6Addr>() {
        return v6.is_loopback();
    }
    false
}

/// Dedicated translation-only models that follow no system instructions or tools.
pub fn translation_only(model: &str) -> bool {
    let lower = model.to_ascii_lowercase();
    ["riva-translate", "nllb", "madlad", "opus-mt", "translategemma"]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// NVIDIA's dedicated translation models (hosted or self-hosted NIM).
fn is_riva(model: &str) -> bool {
    model.to_ascii_lowercase().contains("riva-translate")
}

/// Filters out obvious non-chat models (embeddings, audio, image, moderation, rerank).
pub fn is_chat_model(id: &str) -> bool {
    let lower = id.to_ascii_lowercase();
    ![
        "embedding", "embed-", "bge-", "e5-", "rerank",
        "whisper", "tts-", "dall-e", "gpt-image", "imagen-", "veo-",
        "moderation", "stable-diffusion", "sdxl", "flux-",
        "text-davinci-001", "babbage-002", "davinci-002",
    ]
    .iter()
    .any(|bad| lower.contains(bad))
}

/// Cleans a pasted API key (trims whitespace, surrounding quotes, optional `Bearer ` prefix).
pub fn clean_api_key_str(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches(['"', '\'']).trim();
    let stripped = trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
        .unwrap_or(trimmed)
        .trim();
    (!stripped.is_empty()).then(|| stripped.to_owned())
}

/// Returns a masked key preview suitable for display in UI (never exposes the secret).
pub fn mask_key_last4(secret: &str) -> String {
    let Some(clean) = clean_api_key_str(secret) else {
        return String::new();
    };
    let chars: Vec<char> = clean.chars().collect();
    if chars.len() >= 8 {
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("••••{tail}")
    } else {
        "••••".into()
    }
}

/// Stable short fingerprint for pacing per key without storing raw secrets in maps.
fn key_fingerprint(key: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

// ---------- Multi-Key Pool ----------

/// Thread-safe round-robin API key pool with automatic temporary quarantine on
/// 429 rate limits and 401/403 authentication errors.
#[derive(Clone, Debug, Default)]
pub struct KeyPool {
    keys: Vec<String>,
    cursor: Arc<AtomicUsize>,
    quarantine: Arc<Mutex<HashMap<String, Instant>>>,
}

impl KeyPool {
    pub fn new(raw_keys: Vec<String>) -> Self {
        let mut keys = Vec::new();
        for raw in raw_keys {
            if let Some(clean) = clean_api_key_str(&raw)
                && !keys.contains(&clean)
            {
                keys.push(clean);
            }
        }
        Self { keys, cursor: Arc::new(AtomicUsize::new(0)), quarantine: Arc::new(Mutex::new(HashMap::new())) }
    }

    pub fn single(api_key: Option<String>) -> Self {
        match api_key {
            Some(k) => Self::new(vec![k]),
            None => Self::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn keys(&self) -> &[String] {
        &self.keys
    }

    /// Picks the next healthy key via round-robin. If all keys are currently
    /// quarantined, picks the one whose quarantine expires soonest.
    pub fn next(&self) -> Option<(usize, String)> {
        let n = self.keys.len();
        if n == 0 {
            return None;
        }
        if n == 1 {
            return Some((0, self.keys[0].clone()));
        }
        let start = self.cursor.fetch_add(1, Ordering::Relaxed) % n;
        let now = Instant::now();
        let guard = self.quarantine.lock().unwrap_or_else(|e| e.into_inner());
        for offset in 0..n {
            let idx = (start + offset) % n;
            let key = &self.keys[idx];
            if guard.get(key).is_none_or(|until| *until <= now) {
                return Some((idx, key.clone()));
            }
        }
        // All quarantined: pick the earliest expiry.
        let (best_idx, _) = (0..n)
            .map(|i| (i, guard.get(&self.keys[i]).copied().unwrap_or(now)))
            .min_by_key(|&(_, until)| until)?;
        Some((best_idx, self.keys[best_idx].clone()))
    }

    pub fn mark_rate_limited(&self, key: &str, duration: Duration) {
        let mut guard = self.quarantine.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(key.to_owned(), Instant::now() + duration);
    }

    pub fn mark_auth_failed(&self, key: &str) {
        let mut guard = self.quarantine.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(key.to_owned(), Instant::now() + Duration::from_secs(300));
    }

    pub fn mark_ok(&self, key: &str) {
        let mut guard = self.quarantine.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(key);
    }
}

// ---------- Token-Bucket RPM Limiter & Adaptive 429 Cooldown ----------

/// Canonical key for pacing, timeouts, and cooldowns: lowercased scheme/host,
/// `localhost`/`[::1]` folded to `127.0.0.1`, trailing slash and endpoint stripped.
fn pace_key(base_url: &str) -> String {
    let norm = normalize_base_url(base_url);
    if let Ok(mut parsed) = reqwest::Url::parse(&norm) {
        let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
        if host == "localhost" || host == "[::1]" || host == "::1" {
            let _ = parsed.set_host(Some("127.0.0.1"));
        }
        return parsed.as_str().trim_end_matches('/').to_owned();
    }
    norm.to_ascii_lowercase()
}

fn bucket_key(base_url: &str, key_opt: Option<&str>) -> String {
    let base = pace_key(base_url);
    match key_opt {
        Some(k) if !k.is_empty() => format!("{base}::{}", key_fingerprint(k)),
        _ => base,
    }
}

struct TokenBucket {
    tokens: f64,
    capacity: f64,
    refill_per_sec: f64,
    last_refill: Instant,
    /// Temporary multiplier in [0.25, 1.0] reduced by repeated 429s and recovered on success.
    slowdown: f64,
}

impl TokenBucket {
    fn new(requests_per_minute: u32) -> Self {
        let rate = (requests_per_minute as f64) / 60.0;
        Self { tokens: 1.0, capacity: 1.0, refill_per_sec: rate, last_refill: Instant::now(), slowdown: 1.0 }
    }

    fn effective_rate(&self) -> f64 {
        (self.refill_per_sec * self.slowdown).max(0.01)
    }

    fn refill(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.last_refill).as_secs_f64();
        self.last_refill = now;
        self.tokens = (self.tokens + elapsed * self.effective_rate()).min(self.capacity);
    }

    fn try_take(&mut self, now: Instant) -> Duration {
        self.refill(now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Duration::ZERO
        } else {
            let deficit = 1.0 - self.tokens;
            Duration::from_secs_f64(deficit / self.effective_rate())
        }
    }
}

static BASE_RATES: LazyLock<Mutex<HashMap<String, u32>>> = LazyLock::new(Default::default);
static BUCKETS: LazyLock<Mutex<HashMap<String, TokenBucket>>> = LazyLock::new(Default::default);

/// Limits the chat requests (retries included) sent to `base_url` by every
/// thread of this process, using a smooth token bucket. `0` removes the limit.
/// When a multi-key pool is used, each API key receives this RPM budget independently.
pub fn set_rate_limit(base_url: &str, requests_per_minute: u32) {
    let base = pace_key(base_url);
    let mut rates = BASE_RATES.lock().unwrap_or_else(|e| e.into_inner());
    let mut buckets = BUCKETS.lock().unwrap_or_else(|e| e.into_inner());
    if requests_per_minute == 0 {
        rates.remove(&base);
        buckets.retain(|k, _| k != &base && !k.starts_with(&format!("{base}::")));
        return;
    }
    rates.insert(base.clone(), requests_per_minute);
    let new_rate = (requests_per_minute as f64) / 60.0;
    let now = Instant::now();
    // Update the base bucket and any per-key buckets for this server.
    let prefix = format!("{base}::");
    for (k, b) in buckets.iter_mut() {
        if k == &base || k.starts_with(&prefix) {
            b.refill(now);
            let raised = new_rate > b.refill_per_sec;
            b.refill_per_sec = new_rate;
            if raised {
                b.tokens = b.tokens.max(1.0);
                b.slowdown = 1.0;
            }
        }
    }
    buckets.entry(base).or_insert_with(|| TokenBucket::new(requests_per_minute));
}

/// Alias matching the v2 API naming.
pub fn set_timeout(base_url: &str, seconds: u64) {
    set_request_timeout(base_url, seconds);
}

static TIMEOUTS: LazyLock<Mutex<HashMap<String, u64>>> = LazyLock::new(Default::default);

/// How long one request to `base_url` may take, waits for the rate limit aside.
/// `0` restores the default: 120 s, or 600 s for a local server.
pub fn set_request_timeout(base_url: &str, seconds: u64) {
    let mut timeouts = TIMEOUTS.lock().unwrap_or_else(|e| e.into_inner());
    match seconds {
        0 => timeouts.remove(&pace_key(base_url)),
        n => timeouts.insert(pace_key(base_url), n),
    };
}

struct Cooling {
    until: Instant,
    refusals: u32,
}

static COOLING: LazyLock<Mutex<HashMap<String, Cooling>>> = LazyLock::new(Default::default);

const COOL_STEP: Duration = if cfg!(test) { Duration::from_millis(10) } else { Duration::from_secs(5) };
/// Refusals in a row after which the request is given up.
const MAX_REFUSALS: u32 = 8;

/// Parses `Retry-After` as integer seconds or an HTTP-date (IMF-fixdate / RFC 1123).
/// Floors `0` seconds to `1s` so servers returning `Retry-After: 0` cannot cause tight loops.
pub fn parse_retry_after(header_value: &str) -> Option<u64> {
    let s = header_value.trim();
    if let Ok(secs) = s.parse::<u64>() {
        return Some(secs.max(1));
    }
    parse_http_date_secs_from_now(s).map(|secs| secs.max(1))
}

fn parse_http_date_secs_from_now(s: &str) -> Option<u64> {
    // Format: "Wed, 21 Oct 2015 07:28:00 GMT"
    let rest = s.split_once(',').map_or(s, |(_, r)| r).trim();
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.len() < 4 {
        return None;
    }
    let day: u32 = parts[0].parse().ok()?;
    let month: u32 = match parts[1].to_ascii_lowercase().as_str() {
        "jan" => 1, "feb" => 2, "mar" => 3, "apr" => 4, "may" => 5, "jun" => 6,
        "jul" => 7, "aug" => 8, "sep" => 9, "oct" => 10, "nov" => 11, "dec" => 12,
        _ => return None,
    };
    let year: i64 = parts[2].parse().ok()?;
    let hms: Vec<&str> = parts[3].split(':').collect();
    if hms.len() != 3 {
        return None;
    }
    let hour: u64 = hms[0].parse().ok()?;
    let min: u64 = hms[1].parse().ok()?;
    let sec: u64 = hms[2].parse().ok()?;
    let days = days_from_civil(year, month, day)?;
    let target = (days as u64).checked_mul(86400)? + hour * 3600 + min * 60 + sec;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(target.saturating_sub(now))
}

/// Howard Hinnant's civil-from-days inverse: days since 1970-01-01.
fn days_from_civil(y: i64, m: u32, d: u32) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe as i64 - 719468)
}

const STAGGER_RPM: u32 = if cfg!(test) { 600 } else { 20 };

/// Notes a 429 and returns `(pause_duration, consecutive_refusals)`.
fn cool_down(base_url: &str, key_opt: Option<&str>, retry_after: Option<u64>) -> (Duration, u32) {
    let bkey = bucket_key(base_url, key_opt);
    let mut cooling = COOLING.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let one = cooling.entry(bkey.clone()).or_insert(Cooling { until: now, refusals: 0 });
    // Requests refused together count as one refusal, not one per worker.
    if one.until <= now {
        one.refusals += 1;
        let steps = (1u32 << (one.refusals - 1).min(4)).min(12);
        let asked = retry_after.map(|s| Duration::from_secs(s.clamp(1, 60)));
        one.until = now + asked.unwrap_or(COOL_STEP * steps);
        let mut buckets = BUCKETS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bucket) = buckets.get_mut(&bkey) {
            if one.refusals >= 2 {
                bucket.slowdown = (bucket.slowdown * 0.7).max(0.25);
            }
        } else {
            // Even when rate_limit_rpm == 0, stagger waking workers so they never
            // slam the server on the exact same millisecond after a 429 pause.
            let mut stagger = TokenBucket::new(STAGGER_RPM);
            stagger.slowdown = 0.7;
            stagger.tokens = 0.0;
            buckets.insert(bkey, stagger);
        }
    }
    (one.until - now, one.refusals)
}

/// Called ONLY on HTTP 2xx success (never on 400/401/500).
fn warmed_up(base_url: &str, key_opt: Option<&str>) {
    let bkey = bucket_key(base_url, key_opt);
    let base = pace_key(base_url);
    COOLING.lock().unwrap_or_else(|e| e.into_inner()).remove(&bkey);
    let has_configured_rate = BASE_RATES.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&base);
    let mut buckets = BUCKETS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(bucket) = buckets.get_mut(&bkey)
        && bucket.slowdown < 1.0
    {
        bucket.slowdown = (bucket.slowdown + 0.1).min(1.0);
        if !has_configured_rate && bucket.slowdown >= 1.0 {
            buckets.remove(&bkey);
        }
    }
}

/// Takes a slot for `base_url` (single-key compatibility helper).
#[cfg(test)]
fn take_slot(base_url: &str) -> Duration {
    take_slot_for(base_url, None)
}

fn take_slot_for(base_url: &str, key_opt: Option<&str>) -> Duration {
    let bkey = bucket_key(base_url, key_opt);
    let now = Instant::now();
    if let Some(one) = COOLING.lock().unwrap_or_else(|e| e.into_inner()).get(&bkey)
        && one.until > now
    {
        return one.until - now;
    }
    let base = pace_key(base_url);
    let configured_rpm = BASE_RATES.lock().unwrap_or_else(|e| e.into_inner()).get(&base).copied();
    let mut buckets = BUCKETS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(rpm) = configured_rpm {
        let bucket = buckets.entry(bkey).or_insert_with(|| TokenBucket::new(rpm));
        return bucket.try_take(Instant::now());
    }
    // Temporary adaptive stagger bucket inserted after a 429 when RPM is unlimited.
    if let Some(bucket) = buckets.get_mut(&bkey) {
        return bucket.try_take(Instant::now());
    }
    Duration::ZERO
}

/// True when a 429 error represents non-transient quota exhaustion (daily cap,
/// zero limit, billing/insufficient_quota) that retrying soon will not fix.
pub fn is_quota_exhausted(err_msg: &str) -> bool {
    let lower = err_msg.to_ascii_lowercase();
    if lower.contains("insufficient_quota")
        || lower.contains("exceeded your current quota")
        || lower.contains("per day")
        || lower.contains("per-day")
        || lower.contains("daily")
        || lower.contains("limit: 0")
        || lower.contains("free_tier_requests")
        || lower.contains("billing")
    {
        return true;
    }
    lower.contains("quota_exceeded")
        && !lower.contains("per minute")
        && !lower.contains("per-minute")
        && !lower.contains("rpm")
        && !lower.contains("tpm")
}

fn short_http_reason(err_msg: &str) -> String {
    let body = err_msg
        .split_once(':')
        .map_or(err_msg, |(_, rest)| rest)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    body.chars().take(140).collect()
}

// ---------- Reasoning-effort cache & model request fitting ----------

static REASONING_SUPPORT: LazyLock<Mutex<HashMap<(String, String), bool>>> = LazyLock::new(Default::default);
static STREAMING_SUPPORT: LazyLock<Mutex<HashMap<(String, String), bool>>> = LazyLock::new(Default::default);

fn reasoning_cache_key(base_url: &str, model: &str) -> (String, String) {
    (pace_key(base_url), model.strip_prefix("models/").unwrap_or(model).to_ascii_lowercase())
}

fn model_supports_reasoning_effort(base_url: &str, model: &str) -> bool {
    REASONING_SUPPORT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&reasoning_cache_key(base_url, model))
        .copied()
        .unwrap_or(true)
}

fn mark_reasoning_unsupported(base_url: &str, model: &str) {
    REASONING_SUPPORT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(reasoning_cache_key(base_url, model), false);
}

fn model_supports_streaming(base_url: &str, model: &str) -> bool {
    STREAMING_SUPPORT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&reasoning_cache_key(base_url, model))
        .copied()
        .unwrap_or(true)
}

fn mark_streaming_unsupported(base_url: &str, model: &str) {
    STREAMING_SUPPORT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(reasoning_cache_key(base_url, model), false);
}

fn is_streaming_rejection(error: &str) -> bool {
    if !(error.starts_with("HTTP 400") || error.starts_with("HTTP 422")) {
        return false;
    }
    let lower = error.to_ascii_lowercase();
    lower.contains("stream") || lower.contains("sse")
}

fn is_reasoning_rejection(error: &str) -> bool {
    if !(error.starts_with("HTTP 400") || error.starts_with("HTTP 422")) {
        return false;
    }
    let lower = error.to_ascii_lowercase();
    [
        "reasoning", "effort", "enable_thinking", "chat_template_kwargs", "thinking",
        "extra_body", "unknown", "unrecognized", "not supported", "unsupported",
        "additional properties", "extra inputs", "invalid parameter",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn is_max_completion_tokens_rejection(error: &str) -> bool {
    error.starts_with("HTTP 400") && error.to_ascii_lowercase().contains("max_completion_tokens")
}

/// Adapts thinking switches per provider and model family.
fn fit_thinking(body: &mut Value, base_url: &str) {
    let model = body["model"].as_str().unwrap_or_default().to_ascii_lowercase();
    let base_lower = base_url.to_ascii_lowercase();
    if body["reasoning_effort"] != "none" {
        return;
    }
    if !model_supports_reasoning_effort(base_url, &model)
        && let Some(fields) = body.as_object_mut()
    {
        fields.remove("reasoning_effort");
        fields.remove("chat_template_kwargs");
        return;
    }
    if base_lower.contains("integrate.api.nvidia.com") {
        let enable_false = model.starts_with("qwen/") || model.contains("/qwen") || model.starts_with("z-ai/glm");
        let thinking_false = model.starts_with("deepseek-ai/") || model.starts_with("moonshotai/");
        let strip_only = model.starts_with("minimaxai/")
            || model.starts_with("stepfun-ai/")
            || model.starts_with("meta/")
            || model.starts_with("google/");
        if (enable_false || thinking_false || strip_only)
            && let Some(fields) = body.as_object_mut()
        {
            fields.remove("reasoning_effort");
            if enable_false {
                fields.insert("chat_template_kwargs".into(), json!({"enable_thinking": false}));
            } else if thinking_false {
                fields.insert("chat_template_kwargs".into(), json!({"thinking": false}));
            }
        }
        return;
    }
    if base_lower.contains("generativelanguage.googleapis.com") && model.contains("pro") {
        // Gemini 2.5 Pro rejects reasoning_effort="none".
        if let Some(fields) = body.as_object_mut() {
            fields.remove("reasoning_effort");
        }
        return;
    }
}

/// Removes parameters a model's API would reject.
fn fit_request(body: &mut Value, base_url: &str) {
    let model = body["model"].as_str().unwrap_or_default();
    if !is_riva(model) {
        fit_thinking(body, base_url);
        return;
    }
    if body["max_tokens"].as_u64().is_some_and(|n| n > TRANSLATION_ONLY_MAX_TOKENS as u64) {
        body["max_tokens"] = TRANSLATION_ONLY_MAX_TOKENS.into();
    }
    if body["temperature"].as_f64().is_some_and(|t| t > 1.0) {
        body["temperature"] = 1.0.into();
    }
    if let Some(fields) = body.as_object_mut() {
        fields.remove("reasoning_effort");
        fields.remove("chat_template_kwargs");
    }
}

// ---------- Provider registry for metadata attached to legacy OpenAiProvider ----------

#[derive(Clone, Default)]
struct ProviderMeta {
    kind: Option<ProviderKind>,
    keys: Option<KeyPool>,
    max_tokens: Option<u32>,
}

static META: LazyLock<Mutex<HashMap<String, ProviderMeta>>> = LazyLock::new(Default::default);

/// Registers an explicit [`ProviderKind`] for `base_url`.
pub fn set_provider_kind(base_url: &str, kind: ProviderKind) {
    META.lock().unwrap_or_else(|e| e.into_inner()).entry(pace_key(base_url)).or_default().kind = Some(kind);
}

/// Registers a multi-key [`KeyPool`] for `base_url`.
pub fn set_key_pool(base_url: &str, pool: KeyPool) {
    META.lock().unwrap_or_else(|e| e.into_inner()).entry(pace_key(base_url)).or_default().keys = Some(pool);
}

/// Registers a default `max_tokens` for `base_url` (`0` restores default).
pub fn set_max_tokens(base_url: &str, max_tokens: u32) {
    let opt = (max_tokens > 0).then_some(max_tokens);
    META.lock().unwrap_or_else(|e| e.into_inner()).entry(pace_key(base_url)).or_default().max_tokens = opt;
}

// ---------- First-class v2 Client ----------

/// Rich multi-provider client supporting OpenAI-compatible, Gemini, NVIDIA,
/// Ollama, LM Studio, and Anthropic endpoints plus multi-key rotation.
#[derive(Clone, Debug)]
pub struct Client {
    pub kind: ProviderKind,
    pub base_url: String,
    pub keys: KeyPool,
    pub max_tokens: Option<u32>,
}

impl Client {
    pub fn new(kind: ProviderKind, base_url: impl Into<String>, keys: Vec<String>) -> Self {
        let base_url = normalize_base_url(&base_url.into());
        Self { kind, base_url, keys: KeyPool::new(keys), max_tokens: None }
    }

    pub fn from_url(base_url: impl Into<String>, api_key: Option<String>) -> Self {
        let base_url = normalize_base_url(&base_url.into());
        let kind = ProviderKind::infer(&base_url);
        Self { kind, base_url, keys: KeyPool::single(api_key), max_tokens: None }
    }

    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = (max_tokens > 0).then_some(max_tokens);
        self
    }

    pub fn set_rate_limit(&self, rpm: u32) {
        set_rate_limit(&self.base_url, rpm);
    }

    pub fn set_timeout(&self, seconds: u64) {
        set_request_timeout(&self.base_url, seconds);
    }

    pub fn is_local(&self) -> bool {
        is_local_url(&self.base_url)
    }

    pub fn default_max_tokens(&self, model: &str) -> u32 {
        if translation_only(model) {
            return self.max_tokens.unwrap_or(TRANSLATION_ONLY_MAX_TOKENS).min(TRANSLATION_ONLY_MAX_TOKENS);
        }
        self.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS)
    }

    fn request_timeout(&self, patient: bool) -> Duration {
        let set = TIMEOUTS.lock().unwrap_or_else(|e| e.into_inner()).get(&pace_key(&self.base_url)).copied();
        Duration::from_secs(set.unwrap_or(if patient || self.is_local() { 600 } else { 120 }))
    }

    fn timed_out(&self, patient: bool) -> String {
        format!("{TIMED_OUT} ({} s)", self.request_timeout(patient).as_secs())
    }

    fn failure(&self, error: reqwest::Error, patient: bool) -> String {
        if error.is_timeout() { self.timed_out(patient) } else { error.to_string() }
    }

    pub fn thinks_well(&self, model: &str) -> bool {
        self.kind != ProviderKind::Nvidia && !self.small_context(model)
    }

    pub fn list_models(&self) -> Result<Vec<String>, String> {
        let timeout = self.request_timeout(false);
        let client = blocking_client(&self.base_url, timeout)?;
        let api_key = self.keys.next().map(|(_, k)| k);

        // Anthropic uses its own headers & endpoint.
        if self.kind == ProviderKind::Anthropic {
            let mut req = client
                .get(anthropic::models_url(&self.base_url))
                .header("anthropic-version", anthropic::ANTHROPIC_VERSION);
            if let Some(ref key) = api_key {
                req = req.header("x-api-key", key);
            }
            let resp = req.send().map_err(|e| e.to_string())?;
            let value = read_json_response(resp)?;
            return Ok(value["data"]
                .as_array()
                .ok_or("Anthropic models response has no data array")?
                .iter()
                .filter_map(|m| m["id"].as_str().map(str::to_owned))
                .collect());
        }

        // Ollama native `/api/tags`, falling back to `/v1/models`.
        if self.kind == ProviderKind::Ollama {
            let root = self.base_url.trim_end_matches('/').strip_suffix("/v1").unwrap_or(self.base_url.trim_end_matches('/'));
            if let Ok(resp) = client.get(format!("{root}/api/tags")).timeout(Duration::from_secs(3)).send()
                && let Ok(value) = read_json_response(resp)
                && let Some(models) = value["models"].as_array()
            {
                let names: Vec<String> = models
                    .iter()
                    .filter_map(|m| m["name"].as_str().map(str::to_owned))
                    .collect();
                if !names.is_empty() {
                    return Ok(names);
                }
            }
        }

        // LM Studio: probe loaded models with a strict 700 ms timeout; fall back cleanly.
        if self.kind == ProviderKind::LmStudio
            || (self.kind == ProviderKind::OpenAiCompat && self.is_local())
        {
            if let Some(loaded) = self.lm_studio_loaded()? {
                return Ok(loaded);
            }
        }

        let mut request = client.get(format!("{}/models", self.base_url.trim_end_matches('/')));
        if let Some(ref key) = api_key {
            request = request.bearer_auth(key);
        }
        let response = request.send().map_err(|e| e.to_string())?;
        let value = read_json_response(response)?;
        let list = value["data"]
            .as_array()
            .ok_or("models response has no data array")?
            .iter()
            .filter_map(|m| m["id"].as_str().map(|id| id.strip_prefix("models/").unwrap_or(id).to_owned()))
            .collect();
        Ok(list)
    }

    /// Probes LM Studio's `/api/v0/models` with a **700 ms** timeout.
    /// Returns `Ok(None)` on any error, timeout, or non-LM-Studio response so
    /// callers fall back seamlessly to `/v1/models`.
    fn lm_studio_loaded(&self) -> Result<Option<Vec<String>>, String> {
        let base = self.base_url.trim().trim_end_matches('/');
        let Some(root) = base.strip_suffix("/v1").filter(|_| self.is_local()) else {
            return Ok(None);
        };
        let client = blocking_client(&self.base_url, Duration::from_millis(700))?;
        let mut request = client
            .get(format!("{root}/api/v0/models"))
            .timeout(Duration::from_millis(700));
        if let Some((_, key)) = self.keys.next() {
            request = request.bearer_auth(key);
        }
        let Ok(response) = request.send() else {
            return Ok(None);
        };
        let Ok(value) = read_json_response(response) else {
            return Ok(None);
        };
        let Some(models) = value["data"].as_array().filter(|m| m.iter().any(|m| m["state"].is_string())) else {
            return Ok(None);
        };
        let loaded: Vec<String> = models
            .iter()
            .filter(|m| m["state"] == "loaded" && m["type"] != "embeddings")
            .filter_map(|m| m["id"].as_str().map(str::to_owned))
            .collect();
        if loaded.is_empty() {
            return Err("no model is loaded in LM Studio; load one there first".into());
        }
        Ok(Some(loaded))
    }

    pub fn ensure_loaded(&self, model: &str) -> Result<(), String> {
        if self.kind != ProviderKind::LmStudio && !(self.kind == ProviderKind::OpenAiCompat && self.is_local()) {
            return Ok(());
        }
        match self.lm_studio_loaded() {
            Ok(Some(loaded)) if !loaded.iter().any(|id| id == model) => Err(format!(
                "this model is not loaded in LM Studio; press Find models and choose {}",
                loaded.join(" or ")
            )),
            Err(error) if error.starts_with("no model is loaded") => Err(error),
            _ => Ok(()),
        }
    }

    pub fn context_length(&self, model: &str) -> Option<usize> {
        if is_riva(model) {
            return Some(8192);
        }
        type Seen = HashMap<(String, String), (Instant, Option<usize>)>;
        static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Default::default);
        let key = (pace_key(&self.base_url), model.to_owned());
        if let Some((at, length)) = SEEN.lock().ok().and_then(|seen| seen.get(&key).copied())
            && at.elapsed().as_secs() < 60
        {
            return length;
        }
        let length = self.ask_context_length(model);
        if let Ok(mut seen) = SEEN.lock() {
            seen.insert(key, (Instant::now(), length));
        }
        length
    }

    fn ask_context_length(&self, model: &str) -> Option<usize> {
        let base = self.base_url.trim().trim_end_matches('/');
        let root = base.strip_suffix("/v1").filter(|_| self.is_local())?;
        let client = blocking_client(&self.base_url, Duration::from_millis(700)).ok()?;
        let value = read_json_response(
            client
                .get(format!("{root}/api/v0/models"))
                .timeout(Duration::from_millis(700))
                .send()
                .ok()?,
        )
        .ok()?;
        let found = value["data"].as_array()?.iter().find(|m| m["id"] == model)?;
        found["loaded_context_length"].as_u64().map(|n| n as usize)
    }

    pub fn small_context(&self, model: &str) -> bool {
        self.context_length(model).is_some_and(|n| n < 32_000)
    }

    /// Sends a lightweight connection test (1-token chat ping if `model` is set,
    /// otherwise lists available models) and reports latency and status details.
    pub fn test_connection(&self, model: Option<&str>) -> ConnectionTestResult {
        let started = Instant::now();
        let model = model.map(str::trim).filter(|m| !m.is_empty());
        if let Some(model_name) = model {
            let model_clean = model_name.strip_prefix("models/").unwrap_or(model_name);
            let body = json!({
                "model": model_clean,
                "max_tokens": 16,
                "temperature": 0.0,
                "messages": [{"role": "user", "content": "ok"}],
            });
            match self.post_chat(body, &UNWATCHED) {
                Ok(val) => {
                    let resolved = val["model"].as_str().map(str::to_owned).or_else(|| Some(model_clean.to_owned()));
                    ConnectionTestResult {
                        ok: true,
                        latency_ms: started.elapsed().as_millis() as u64,
                        status_code: Some(200),
                        message: "Connection successful".into(),
                        resolved_model: resolved,
                        model_count: None,
                    }
                }
                Err(err) => ConnectionTestResult {
                    ok: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    status_code: extract_http_status(&err),
                    message: err,
                    resolved_model: Some(model_clean.to_owned()),
                    model_count: None,
                },
            }
        } else {
            match self.list_models() {
                Ok(list) => ConnectionTestResult {
                    ok: true,
                    latency_ms: started.elapsed().as_millis() as u64,
                    status_code: Some(200),
                    message: format!("Connected ({} models available)", list.len()),
                    resolved_model: list.first().cloned(),
                    model_count: Some(list.len()),
                },
                Err(err) => ConnectionTestResult {
                    ok: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    status_code: extract_http_status(&err),
                    message: err,
                    resolved_model: None,
                    model_count: None,
                },
            }
        }
    }

    pub fn ask(&self, model: &str, system: &str, user: &str, temperature: f32, think: bool) -> Result<String, String> {
        self.ask_watched(model, system, user, temperature, think, &UNWATCHED)
    }

    pub fn ask_watched(
        &self,
        model: &str,
        system: &str,
        user: &str,
        temperature: f32,
        think: bool,
        watch: &Watch,
    ) -> Result<String, String> {
        self.ask_watched_with_tokens(model, system, user, temperature, think, self.default_max_tokens(model), watch)
    }

    pub fn ask_watched_with_tokens(
        &self,
        model: &str,
        system: &str,
        user: &str,
        temperature: f32,
        think: bool,
        max_tokens: u32,
        watch: &Watch,
    ) -> Result<String, String> {
        let model = model.strip_prefix("models/").unwrap_or(model);
        let mut body = json!({
            "model": model,
            "max_tokens": max_tokens,
            "temperature": temperature,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
        });
        if !think && self.kind != ProviderKind::Anthropic && model_supports_reasoning_effort(&self.base_url, model) {
            body["reasoning_effort"] = "none".into();
            match self.complete(body.clone(), watch) {
                Err(error) if is_reasoning_rejection(&error) => {
                    mark_reasoning_unsupported(&self.base_url, model);
                    if let Some(obj) = body.as_object_mut() {
                        obj.remove("reasoning_effort");
                        obj.remove("chat_template_kwargs");
                    }
                }
                answer => return answer,
            }
        }
        self.complete(body, watch)
    }

    pub fn chat(
        &self,
        model: &str,
        messages: &[Value],
        tools: Option<&[Value]>,
        temperature: f32,
    ) -> Result<ChatReply, String> {
        self.chat_watched(model, messages, tools, temperature, &UNWATCHED)
    }

    pub fn chat_watched(
        &self,
        model: &str,
        messages: &[Value],
        tools: Option<&[Value]>,
        temperature: f32,
        watch: &Watch,
    ) -> Result<ChatReply, String> {
        let model = model.strip_prefix("models/").unwrap_or(model);
        let mut body = json!({
            "model": model,
            "max_tokens": self.default_max_tokens(model).min(4096),
            "temperature": temperature,
            "messages": messages,
        });
        if let Some(tools) = tools.filter(|t| !t.is_empty()) {
            body["tools"] = Value::Array(tools.to_vec());
            body["tool_choice"] = "auto".into();
        }
        let quick = (self.kind == ProviderKind::Nvidia || self.small_context(model))
            && self.kind != ProviderKind::Anthropic
            && model_supports_reasoning_effort(&self.base_url, model);
        if quick {
            body["reasoning_effort"] = "none".into();
        }
        let value = match self.post_chat(body.clone(), watch) {
            Err(error) if quick && is_reasoning_rejection(&error) => {
                mark_reasoning_unsupported(&self.base_url, model);
                if let Some(obj) = body.as_object_mut() {
                    obj.remove("reasoning_effort");
                    obj.remove("chat_template_kwargs");
                }
                self.post_chat(body, watch)?
            }
            other => other?,
        };
        let message = &value["choices"][0]["message"];
        if message.is_null() {
            return Err("provider returned no choices[0].message".into());
        }
        let content = extract_content_str(&message["content"]);
        let reasoning = message["reasoning_content"]
            .as_str()
            .or_else(|| message["reasoning"].as_str())
            .unwrap_or_default()
            .to_owned();
        let tool_calls: Vec<ToolCall> = message["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tc| {
                let id = tc["id"].as_str().unwrap_or("call_0").to_owned();
                let name = tc["function"]["name"].as_str()?.to_owned();
                let arguments = match &tc["function"]["arguments"] {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                Some(ToolCall { id, name, arguments })
            })
            .collect();
        Ok(ChatReply { content, reasoning, tool_calls, raw_message: message.clone() })
    }

    fn complete(&self, body: Value, watch: &Watch) -> Result<String, String> {
        let value = self.post_chat(body, watch)?;
        extract_message_text(&value)
    }

    fn post_chat(&self, mut body: Value, watch: &Watch) -> Result<Value, String> {
        if self.kind != ProviderKind::Anthropic {
            fit_request(&mut body, &self.base_url);
        }
        let limit = self.request_timeout(watch.patient);
        let budget = ServerBudget::new(limit);
        runtime().block_on(async {
            let mut exchange = std::pin::pin!(self.exchange(&body, watch, &budget));
            let mut told = 1u32;
            loop {
                if watch.stop.load(Ordering::Relaxed) {
                    return Err(STOPPED.to_owned());
                }
                if budget.expired() {
                    return Err(self.timed_out(watch.patient));
                }
                let tick = Duration::from_millis(100).min(budget.remaining());
                if let Ok(answer) = tokio::time::timeout(tick, exchange.as_mut()).await {
                    return answer;
                }
                if budget.expired() {
                    return Err(self.timed_out(watch.patient));
                }
                let waited = budget.used();
                if waited >= SLOW * told && waited < budget.limit {
                    told += 1;
                    (watch.note)(format!(
                        "still waiting for the model server ({} s; a request is given up after {} s)",
                        waited.as_secs(),
                        budget.limit.as_secs()
                    ));
                    (watch.waiting)(Some(Wait::Server));
                }
            }
        })
    }

    async fn exchange(&self, body: &Value, watch: &Watch<'_>, budget: &ServerBudget) -> Result<Value, String> {
        let note = watch.note;
        let waiting = |on: Option<Wait>| {
            budget.set_turn_wait(on == Some(Wait::Turn));
            (watch.waiting)(on);
        };
        let client = http_client(&self.base_url);
        let is_anthropic = self.kind == ProviderKind::Anthropic;
        let url = if is_anthropic {
            anthropic::messages_url(&self.base_url)
        } else {
            format!("{}/chat/completions", self.base_url.trim_end_matches('/'))
        };
        let mut active_body = if is_anthropic {
            anthropic::to_messages_body(body)
        } else {
            body.clone()
        };
        let model_name = active_body["model"].as_str().unwrap_or_default().to_owned();
        let mut want_stream = !is_anthropic
            && !is_riva(&model_name)
            && active_body.get("stream").is_none()
            && model_supports_streaming(&self.base_url, &model_name);
        if want_stream {
            active_body["stream"] = Value::Bool(true);
        }
        let idle_chunk_timeout = if self.is_local() {
            Duration::from_secs(120)
        } else {
            Duration::from_secs(45)
        };
        let mut attempt = 0u32;
        let mut key_rotations = 0usize;
        let max_key_rotations = self.keys.len().saturating_sub(1);

        loop {
            let current_key = self.keys.next().map(|(_, k)| k);
            let mut told = false;
            loop {
                let wait = take_slot_for(&self.base_url, current_key.as_deref());
                if wait.is_zero() {
                    break;
                }
                if !told && wait >= Duration::from_secs(5) {
                    note(format!("waiting {} s for the rate limit before the next request", wait.as_secs()));
                    told = true;
                }
                waiting(Some(Wait::Turn));
                tokio::time::sleep(wait).await;
            }
            waiting(None);

            let rem = budget.remaining();
            if rem.is_zero() {
                return Err(self.timed_out(watch.patient));
            }

            let mut request = client.post(&url).timeout(rem).json(&active_body);
            if is_anthropic {
                request = request.header("anthropic-version", anthropic::ANTHROPIC_VERSION);
                if let Some(ref key) = current_key {
                    request = request.header("x-api-key", key);
                }
            } else if let Some(ref key) = current_key {
                request = request.bearer_auth(key);
            }

            let backoff = (1u64 << attempt.min(4)).min(16);
            let (why, wait_secs) = match request.send().await {
                Ok(response) => {
                    let status = response.status();
                    // NVIDIA NVCF queued answer.
                    if status.as_u16() == 202
                        && let Some(id) = response.headers().get("nvcf-reqid").and_then(|v| v.to_str().ok())
                    {
                        note("the server queued the request; waiting for its answer".into());
                        waiting(Some(Wait::Server));
                        return self.poll_result(client, id, current_key.as_deref(), watch.patient, budget).await;
                    }
                    let asked = response
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(parse_retry_after);

                    if status.as_u16() == 429 {
                        let text = self.read_text_budgeted(response, budget, watch.patient).await?;
                        let err_msg = parse_response(status, &text).unwrap_err();
                        let reason = short_http_reason(&err_msg);
                        if is_quota_exhausted(&err_msg) {
                            if let Some(ref key) = current_key {
                                self.keys.mark_rate_limited(key, Duration::from_secs(600));
                                if key_rotations < max_key_rotations {
                                    key_rotations += 1;
                                    note(format!("HTTP 429 quota exhausted ({reason}), rotating to next API key"));
                                    continue;
                                }
                            }
                            return Err(err_msg);
                        }
                        let (pause, refusals) = cool_down(&self.base_url, current_key.as_deref(), asked);
                        if let Some(ref key) = current_key {
                            self.keys.mark_rate_limited(key, pause);
                            if key_rotations < max_key_rotations {
                                key_rotations += 1;
                                note(format!("HTTP 429 ({reason}), rotating to next API key"));
                                continue;
                            }
                        }
                        if refusals < MAX_REFUSALS {
                            if reason.is_empty() || reason == "{}" {
                                note(format!("HTTP 429, too many requests: every agent pauses {} s", pause.as_secs()));
                            } else {
                                note(format!("HTTP 429: {reason} — pausing {} s", pause.as_secs()));
                            }
                            waiting(Some(Wait::Turn));
                            continue;
                        }
                        return Err(err_msg);
                    }

                    // Key rotation on 401/403 when multiple keys exist.
                    if matches!(status.as_u16(), 401 | 403)
                        && let Some(ref key) = current_key
                        && key_rotations < max_key_rotations
                    {
                        self.keys.mark_auth_failed(key);
                        key_rotations += 1;
                        note(format!("HTTP {}, rotating to next API key", status.as_u16()));
                        continue;
                    }

                    if status.is_success() {
                        warmed_up(&self.base_url, current_key.as_deref());
                        if let Some(ref key) = current_key {
                            self.keys.mark_ok(key);
                        }
                        let is_sse = !is_anthropic
                            && response
                                .headers()
                                .get(reqwest::header::CONTENT_TYPE)
                                .and_then(|v| v.to_str().ok())
                                .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));
                        if is_sse {
                            return self.read_sse_response(response, idle_chunk_timeout, budget, watch).await;
                        }
                        let text = self.read_text_budgeted(response, budget, watch.patient).await?;
                        let value = parse_response(status, &text)?;
                        return Ok(if is_anthropic {
                            anthropic::from_messages_response(&value)
                        } else {
                            value
                        });
                    }

                    // Retry once without streaming or with `max_completion_tokens` on 400/422.
                    if !is_anthropic && matches!(status.as_u16(), 400 | 422) {
                        let text = self.read_text_budgeted(response, budget, watch.patient).await?;
                        let err = parse_response(status, &text).unwrap_err();
                        if want_stream && is_streaming_rejection(&err) {
                            mark_streaming_unsupported(&self.base_url, &model_name);
                            want_stream = false;
                            if let Some(fields) = active_body.as_object_mut() {
                                fields.remove("stream");
                            }
                            note("server rejected streaming; retrying with standard JSON".into());
                            continue;
                        }
                        if status.as_u16() == 400
                            && is_max_completion_tokens_rejection(&err)
                            && let Some(fields) = active_body.as_object_mut()
                            && let Some(mt) = fields.remove("max_tokens")
                        {
                            fields.insert("max_completion_tokens".into(), mt);
                            note("switching max_tokens to max_completion_tokens".into());
                            continue;
                        }
                        return Err(err);
                    }

                    if !matches!(status.as_u16(), 500 | 502 | 503 | 504) || attempt >= 3 {
                        let text = self.read_text_budgeted(response, budget, watch.patient).await?;
                        return parse_response(status, &text);
                    }
                    let after = asked.map_or(backoff, |s| s.clamp(1, 30));
                    (format!("HTTP {status}"), after)
                }
                Err(e) => {
                    if attempt >= 3 || e.is_timeout() || budget.expired() {
                        return Err(self.failure(e, watch.patient));
                    }
                    (e.to_string(), backoff)
                }
            };
            let sleep_for = Duration::from_secs(wait_secs);
            let rem = budget.remaining();
            if rem.is_zero() || sleep_for >= rem {
                return Err(self.timed_out(watch.patient));
            }
            note(format!("request failed ({why}); trying again in {wait_secs} s (try {} of 4)", attempt + 2));
            waiting(Some(Wait::Server));
            tokio::time::sleep(sleep_for).await;
            attempt += 1;
        }
    }

    async fn read_text_budgeted(
        &self,
        response: reqwest::Response,
        budget: &ServerBudget,
        patient: bool,
    ) -> Result<String, String> {
        let rem = budget.remaining();
        if rem.is_zero() {
            return Err(self.timed_out(patient));
        }
        match tokio::time::timeout(rem, response.text()).await {
            Ok(Ok(text)) => Ok(text),
            Ok(Err(e)) => Err(self.failure(e, patient)),
            Err(_) => Err(self.timed_out(patient)),
        }
    }

    async fn read_sse_response(
        &self,
        mut response: reqwest::Response,
        idle_limit: Duration,
        budget: &ServerBudget,
        watch: &Watch<'_>,
    ) -> Result<Value, String> {
        let mut acc = SseAccumulator::default();
        let mut buf: Vec<u8> = Vec::new();
        loop {
            if watch.stop.load(Ordering::Relaxed) {
                return Err(STOPPED.to_owned());
            }
            let rem = budget.remaining();
            if rem.is_zero() {
                return Err(self.timed_out(watch.patient));
            }
            let wait = idle_limit.min(rem);
            let chunk = match tokio::time::timeout(wait, response.chunk()).await {
                Ok(Ok(Some(bytes))) => bytes,
                Ok(Ok(None)) => break,
                Ok(Err(e)) => return Err(self.failure(e, watch.patient)),
                Err(_) => {
                    return if budget.expired() || idle_limit >= rem {
                        Err(self.timed_out(watch.patient))
                    } else {
                        Err(format!(
                            "{TIMED_OUT} (stream stalled with no data for {} s)",
                            idle_limit.as_secs()
                        ))
                    };
                }
            };
            buf.extend_from_slice(&chunk);
            while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let raw_line: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&raw_line);
                if acc.push_line(&line)? {
                    return Ok(acc.finish());
                }
            }
        }
        if !buf.is_empty() {
            let line = String::from_utf8_lossy(&buf);
            let _ = acc.push_line(&line)?;
        }
        Ok(acc.finish())
    }

    async fn poll_result(
        &self,
        client: &reqwest::Client,
        id: &str,
        key: Option<&str>,
        patient: bool,
        budget: &ServerBudget,
    ) -> Result<Value, String> {
        if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err("provider returned an invalid request id".into());
        }
        let url = format!("{}/status/{id}", self.base_url.trim_end_matches('/'));
        loop {
            let rem = budget.remaining();
            if rem.is_zero() {
                return Err(self.timed_out(patient));
            }
            tokio::time::sleep(Duration::from_secs(1).min(rem)).await;
            let rem = budget.remaining();
            if rem.is_zero() {
                return Err(self.timed_out(patient));
            }
            let mut request = client.get(&url).timeout(Duration::from_secs(30).min(rem));
            if let Some(k) = key {
                request = request.bearer_auth(k);
            }
            let response = request.send().await.map_err(|e| self.failure(e, patient))?;
            let status = response.status();
            if status.as_u16() == 429 {
                let wait = response
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_retry_after)
                    .unwrap_or(2);
                let rem = budget.remaining();
                if rem.is_zero() {
                    return Err(self.timed_out(patient));
                }
                tokio::time::sleep(Duration::from_secs(wait).min(rem)).await;
                continue;
            }
            if status.as_u16() != 202 {
                let text = self.read_text_budgeted(response, budget, patient).await?;
                return parse_response(status, &text);
            }
        }
    }
}

/// Hard server-wait budget shared across `post_chat`, `exchange`, SSE reads,
/// retries, and `poll_result`. Pauses only while waiting for the rate-limit turn.
struct ServerBudget {
    limit: Duration,
    state: Mutex<(Duration, Option<Instant>)>,
}

impl ServerBudget {
    fn new(limit: Duration) -> Self {
        Self { limit, state: Mutex::new((Duration::ZERO, Some(Instant::now()))) }
    }

    fn set_turn_wait(&self, waiting_for_turn: bool) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if waiting_for_turn {
            if let Some(started) = guard.1.take() {
                guard.0 += started.elapsed();
            }
        } else if guard.1.is_none() {
            guard.1 = Some(Instant::now());
        }
    }

    fn used(&self) -> Duration {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 + guard.1.map_or(Duration::ZERO, |s| s.elapsed())
    }

    fn remaining(&self) -> Duration {
        self.limit.saturating_sub(self.used())
    }

    fn expired(&self) -> bool {
        self.used() >= self.limit
    }
}

/// Merges JSON object deltas (used for split `extra_content` such as Gemini's
/// `google.thought_signature` across streaming SSE chunks).
fn merge_json_field(map: &mut serde_json::Map<String, Value>, key: String, incoming: Value) {
    match (map.get_mut(&key), incoming) {
        (Some(Value::Object(existing)), Value::Object(new_obj)) => {
            for (k, v) in new_obj {
                merge_json_field(existing, k, v);
            }
        }
        (Some(Value::String(existing)), Value::String(new_str)) => {
            if !new_str.is_empty() {
                existing.push_str(&new_str);
            }
        }
        (_, val) => {
            if !val.is_null() {
                map.insert(key, val);
            }
        }
    }
}

#[derive(Default)]
struct SseToolCall {
    id: String,
    kind: String,
    name: String,
    arguments: String,
    extra: serde_json::Map<String, Value>,
}

/// Assembles OpenAI-compatible Server-Sent Events (`text/event-stream`) into a
/// single standard `/chat/completions` JSON response, preserving vendor
/// extensions such as Gemini 3/3.5 `extra_content.google.thought_signature`.
#[derive(Default)]
struct SseAccumulator {
    model: Option<String>,
    content: String,
    reasoning: String,
    finish_reason: Option<String>,
    tool_calls: std::collections::BTreeMap<usize, SseToolCall>,
    extra_message: serde_json::Map<String, Value>,
}

impl SseAccumulator {
    /// Processes one SSE line. Returns `Ok(true)` on `data: [DONE]`.
    fn push_line(&mut self, raw: &str) -> Result<bool, String> {
        let line = raw.trim_end_matches(['\r', '\n']);
        if line.is_empty() || line.starts_with(':') {
            return Ok(false);
        }
        let Some(rest) = line.strip_prefix("data:") else {
            return Ok(false);
        };
        let payload = rest.trim();
        if payload.is_empty() {
            return Ok(false);
        }
        if payload == "[DONE]" {
            return Ok(true);
        }
        let value: Value = match serde_json::from_str(payload) {
            Ok(v) => v,
            Err(_) => return Ok(false),
        };
        if value.get("error").is_some_and(|e| !e.is_null()) {
            return Err(format!("stream error: {}", extract_error_detail(payload)));
        }
        if self.model.is_none()
            && let Some(m) = value["model"].as_str().filter(|s| !s.is_empty())
        {
            self.model = Some(m.to_owned());
        }
        let choice = &value["choices"][0];
        if let Some(reason) = choice["finish_reason"].as_str().filter(|s| !s.is_empty()) {
            self.finish_reason = Some(reason.to_owned());
        }
        let delta = &choice["delta"];
        if let Some(text) = delta["content"].as_str() {
            self.content.push_str(text);
        } else if delta["content"].is_array() {
            self.content.push_str(&extract_content_str(&delta["content"]));
        }
        if let Some(r) = delta["reasoning_content"]
            .as_str()
            .or_else(|| delta["reasoning"].as_str())
        {
            self.reasoning.push_str(r);
        }
        if let Some(calls) = delta["tool_calls"].as_array() {
            for tc in calls {
                let idx = tc["index"].as_u64().unwrap_or(0) as usize;
                let entry = self.tool_calls.entry(idx).or_default();
                if let Some(id) = tc["id"].as_str() {
                    entry.id.push_str(id);
                }
                if let Some(kind) = tc["type"].as_str().filter(|s| !s.is_empty()) {
                    entry.kind = kind.to_owned();
                }
                if let Some(name) = tc["function"]["name"].as_str() {
                    entry.name.push_str(name);
                }
                if let Some(args) = tc["function"]["arguments"].as_str() {
                    entry.arguments.push_str(args);
                }
                if let Some(obj) = tc.as_object() {
                    for (k, v) in obj {
                        if !matches!(k.as_str(), "index" | "id" | "type" | "function") {
                            merge_json_field(&mut entry.extra, k.clone(), v.clone());
                        }
                    }
                }
            }
        }
        if let Some(obj) = delta.as_object() {
            for (k, v) in obj {
                if !matches!(k.as_str(), "role" | "content" | "reasoning_content" | "reasoning" | "tool_calls") {
                    merge_json_field(&mut self.extra_message, k.clone(), v.clone());
                }
            }
        }
        Ok(false)
    }

    fn finish(self) -> Value {
        let content_val = if self.content.is_empty() && !self.tool_calls.is_empty() {
            Value::Null
        } else {
            Value::String(self.content)
        };
        let mut msg_obj = serde_json::Map::new();
        msg_obj.insert("role".into(), Value::String("assistant".into()));
        msg_obj.insert("content".into(), content_val);
        if !self.reasoning.is_empty() {
            msg_obj.insert("reasoning_content".into(), Value::String(self.reasoning));
        }
        if !self.tool_calls.is_empty() {
            let calls: Vec<Value> = self
                .tool_calls
                .into_values()
                .map(|tc| {
                    let mut obj = serde_json::Map::new();
                    obj.insert("id".into(), Value::String(if tc.id.is_empty() { "call_0".to_owned() } else { tc.id }));
                    obj.insert("type".into(), Value::String(if tc.kind.is_empty() { "function".to_owned() } else { tc.kind }));
                    obj.insert(
                        "function".into(),
                        json!({
                            "name": tc.name,
                            "arguments": tc.arguments,
                        }),
                    );
                    for (k, v) in tc.extra {
                        obj.insert(k, v);
                    }
                    Value::Object(obj)
                })
                .collect();
            msg_obj.insert("tool_calls".into(), Value::Array(calls));
        }
        for (k, v) in self.extra_message {
            msg_obj.insert(k, v);
        }
        let mut out = json!({
            "choices": [{
                "index": 0,
                "message": Value::Object(msg_obj),
                "finish_reason": self.finish_reason.unwrap_or_else(|| "stop".into()),
            }]
        });
        if let Some(model) = self.model {
            out["model"] = Value::String(model);
        }
        out
    }
}

#[cfg(test)]
fn parse_sse_stream(raw: &str) -> Result<Value, String> {
    let mut acc = SseAccumulator::default();
    for line in raw.split('\n') {
        if acc.push_line(line)? {
            break;
        }
    }
    Ok(acc.finish())
}

// ---------- Backwards-compatible OpenAiProvider ----------

#[derive(Clone, Debug)]
pub struct OpenAiProvider {
    pub base_url: String,
    pub api_key: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug)]
pub struct ChatReply {
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    pub raw_message: Value,
}

impl OpenAiProvider {
    pub fn local_lm_studio() -> Self {
        Self { base_url: "http://127.0.0.1:1234/v1".into(), api_key: None }
    }

    /// Converts this provider into a full [`Client`], inheriting any registered
    /// `ProviderKind`, `KeyPool`, and `max_tokens` for `base_url`.
    pub fn to_client(&self) -> Client {
        let base_url = normalize_base_url(&self.base_url);
        let meta = META.lock().unwrap_or_else(|e| e.into_inner()).get(&pace_key(&base_url)).cloned().unwrap_or_default();
        let kind = meta.kind.unwrap_or_else(|| ProviderKind::infer(&base_url));
        let keys = meta.keys.filter(|p| !p.is_empty()).unwrap_or_else(|| KeyPool::single(self.api_key.clone()));
        Client { kind, base_url, keys, max_tokens: meta.max_tokens }
    }

    pub fn thinks_well(&self, model: &str) -> bool {
        self.to_client().thinks_well(model)
    }

    pub fn list_models(&self) -> Result<Vec<String>, String> {
        self.to_client().list_models()
    }

    pub fn ensure_loaded(&self, model: &str) -> Result<(), String> {
        self.to_client().ensure_loaded(model)
    }

    pub fn context_length(&self, model: &str) -> Option<usize> {
        self.to_client().context_length(model)
    }

    pub fn small_context(&self, model: &str) -> bool {
        self.to_client().small_context(model)
    }

    pub fn test_connection(&self, model: Option<&str>) -> ConnectionTestResult {
        self.to_client().test_connection(model)
    }

    pub fn ask(&self, model: &str, system: &str, user: &str, temperature: f32, think: bool) -> Result<String, String> {
        self.to_client().ask(model, system, user, temperature, think)
    }

    pub fn ask_watched(
        &self,
        model: &str,
        system: &str,
        user: &str,
        temperature: f32,
        think: bool,
        watch: &Watch,
    ) -> Result<String, String> {
        self.to_client().ask_watched(model, system, user, temperature, think, watch)
    }

    pub fn chat(
        &self,
        model: &str,
        messages: &[Value],
        tools: Option<&[Value]>,
        temperature: f32,
    ) -> Result<ChatReply, String> {
        self.to_client().chat(model, messages, tools, temperature)
    }

    pub fn chat_watched(
        &self,
        model: &str,
        messages: &[Value],
        tools: Option<&[Value]>,
        temperature: f32,
        watch: &Watch,
    ) -> Result<ChatReply, String> {
        self.to_client().chat_watched(model, messages, tools, temperature, watch)
    }

    #[cfg(test)]
    fn request_timeout(&self, patient: bool) -> Duration {
        self.to_client().request_timeout(patient)
    }
}

// ---------- Response parsing helpers ----------

fn read_json_response(response: reqwest::blocking::Response) -> Result<Value, String> {
    let status = response.status();
    let text = response.text().map_err(|e| e.to_string())?;
    parse_response(status, &text)
}

pub(crate) fn parse_response(status: reqwest::StatusCode, text: &str) -> Result<Value, String> {
    if !status.is_success() {
        let detail = extract_error_detail(text);
        return Err(format!(
            "HTTP {} {}: {}",
            status.as_u16(),
            status.canonical_reason().unwrap_or(""),
            detail.trim()
        ));
    }
    serde_json::from_str(text).map_err(|e| format!("invalid JSON response: {e}"))
}

fn extract_error_detail(text: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        let found = v["error"]["metadata"]["raw"]
            .as_str()
            .or_else(|| v["error"]["message"].as_str())
            .or_else(|| v["error"].as_str())
            .or_else(|| v["errors"][0]["message"].as_str())
            .or_else(|| v["detail"][0]["msg"].as_str())
            .or_else(|| v["detail"].as_str())
            .or_else(|| v["message"].as_str());
        if let Some(msg) = found.filter(|s| !s.trim().is_empty()) {
            return msg.to_owned();
        }
    }
    text.chars().take(300).collect()
}

fn extract_http_status(error: &str) -> Option<u16> {
    error.strip_prefix("HTTP ")?.split_whitespace().next()?.parse().ok()
}

fn extract_content_str(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.to_owned();
    }
    if let Some(parts) = content.as_array() {
        return parts
            .iter()
            .filter_map(|p| p["text"].as_str().or_else(|| p.as_str()))
            .collect::<Vec<_>>()
            .join("");
    }
    String::new()
}

pub(crate) fn extract_message_text(value: &Value) -> Result<String, String> {
    let choice = &value["choices"][0];
    let finish = choice["finish_reason"].as_str().unwrap_or_default();
    if matches!(finish, "content_filter" | "refusal") {
        return Err(CONTENT_FILTERED.into());
    }
    let raw = extract_content_str(&choice["message"]["content"]);
    let mut content = raw.as_str();
    // Cut off by the token limit: keep complete lines; keep a single non-empty line too.
    if finish == "length"
        && let Some((whole, _)) = content.rsplit_once('\n')
        && !whole.trim().is_empty()
    {
        content = whole;
    }
    let trimmed = content.trim();
    // Unclosed leading `<think>` block means thinking ran out before any answer.
    if trimmed.is_empty() || (trimmed.starts_with("<think>") && !trimmed.contains("</think>")) {
        return Err(EMPTY_REPLY.into());
    }
    Ok(content.to_owned())
}

// ---------- Keyring helpers (explicit Result, never silently swallowed) ----------

pub fn store_api_key(account: &str, secret: &str) -> Result<(), String> {
    if account.trim().is_empty() || secret.trim().is_empty() {
        return Err("account and token are required".into());
    }
    keyring::Entry::new(SERVICE, account)
        .map_err(|e| format!("credential store error for '{account}': {e}"))?
        .set_password(secret)
        .map_err(|e| format!("could not save key for '{account}': {e}"))
}

pub fn load_api_key(account: &str) -> Result<Option<String>, String> {
    match keyring::Entry::new(SERVICE, account)
        .map_err(|e| format!("credential store error for '{account}': {e}"))?
        .get_password()
    {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(format!("could not read key for '{account}': {e}")),
    }
}

pub fn delete_api_key(account: &str) -> Result<(), String> {
    match keyring::Entry::new(SERVICE, account)
        .map_err(|e| format!("credential store error for '{account}': {e}"))?
        .delete_credential()
    {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("could not delete key for '{account}': {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_default_is_lm_studio() {
        let provider = OpenAiProvider::local_lm_studio();
        assert_eq!(provider.base_url, "http://127.0.0.1:1234/v1");
        assert!(provider.api_key.is_none());
        assert_eq!(provider.to_client().kind, ProviderKind::LmStudio);
    }

    #[test]
    fn rejects_empty_credentials_before_keyring_call() {
        assert!(store_api_key("", "token").is_err());
        assert!(store_api_key("openrouter", "").is_err());
        assert!(store_api_key("openrouter", "   ").is_err());
    }

    #[test]
    fn masks_and_cleans_api_keys() {
        assert_eq!(clean_api_key_str("  \"Bearer sk-12345678\" ").as_deref(), Some("sk-12345678"));
        assert_eq!(clean_api_key_str("   "), None);
        assert_eq!(mask_key_last4("Bearer sk-abcdefgh"), "••••efgh");
        assert_eq!(mask_key_last4("short"), "••••");
        assert_eq!(mask_key_last4("  "), "");
    }

    #[test]
    fn url_normalization_and_is_local_security() {
        assert_eq!(normalize_base_url("http://localhost:11434"), "http://localhost:11434/v1");
        assert_eq!(normalize_base_url("https://api.openai.com/"), "https://api.openai.com/v1");
        assert_eq!(normalize_base_url("https://openrouter.ai"), "https://openrouter.ai/api/v1");
        assert_eq!(
            normalize_base_url("https://api.example.com/v1/chat/completions/"),
            "https://api.example.com/v1"
        );
        assert!(is_local_url("http://127.0.0.1:1234/v1"));
        assert!(is_local_url("http://localhost:11434/v1"));
        assert!(is_local_url("https://[::1]:1234/v1"));
        assert!(is_local_url("http://192.168.1.10:8000/v1"));
        assert!(!is_local_url("http://localhost.evil.com/v1"));
        assert!(!is_local_url("https://integrate.api.nvidia.com/v1"));
        assert_eq!(pace_key("http://localhost:1234/v1/"), pace_key("http://127.0.0.1:1234/v1"));
    }

    #[test]
    fn rejects_reasoning_when_content_is_empty() {
        let response = json!({"choices":[{"message":{"content":"", "reasoning_content":"Mira, Samir"}}]});
        let error = extract_message_text(&response).unwrap_err();
        assert!(error.contains("reasoning content is not a translation result"));
    }

    #[test]
    fn detects_content_filter_array_parts_and_keeps_usable_length_output() {
        let filtered = json!({"choices":[{"finish_reason":"content_filter","message":{"content":""}}]});
        assert_eq!(extract_message_text(&filtered).unwrap_err(), CONTENT_FILTERED);

        let array_parts = json!({"choices":[{"finish_reason":"stop","message":{"content":[{"type":"text","text":"أهلاً "},{"type":"text","text":"بك"}]}}]});
        assert_eq!(extract_message_text(&array_parts).unwrap(), "أهلاً بك");

        let single_line_len = json!({"choices":[{"finish_reason":"length","message":{"content":"1|أهلاً"}}]});
        assert_eq!(extract_message_text(&single_line_len).unwrap(), "1|أهلاً");

        let literal_think = json!({"choices":[{"finish_reason":"stop","message":{"content":"Use <think> carefully"}}]});
        assert_eq!(extract_message_text(&literal_think).unwrap(), "Use <think> carefully");
    }

    #[test]
    fn prefers_regular_content_over_reasoning() {
        let response = json!({"choices":[{"message":{"content":"answer", "reasoning_content":"private thought"}}]});
        assert_eq!(extract_message_text(&response).unwrap(), "answer");
    }

    #[test]
    fn parses_error_bodies_across_providers() {
        let status = reqwest::StatusCode::BAD_REQUEST;
        assert!(parse_response(status, r#"{"error":{"metadata":{"raw":"upstream down"}}}"#).unwrap_err().contains("upstream down"));
        assert!(parse_response(status, r#"{"error":"model not found"}"#).unwrap_err().contains("model not found"));
        assert!(parse_response(status, r#"{"errors":[{"message":"bad gemini key"}]}"#).unwrap_err().contains("bad gemini key"));
        assert!(parse_response(status, r#"{"detail":[{"msg":"field required"}]}"#).unwrap_err().contains("field required"));
    }

    #[test]
    fn parses_numeric_and_http_date_retry_after() {
        assert_eq!(parse_retry_after("0"), Some(1));
        assert_eq!(parse_retry_after("15"), Some(15));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT"), Some(1));
        assert_eq!(parse_retry_after("invalid"), None);
    }

    #[test]
    fn model_classification_helpers() {
        assert!(translation_only("nvidia/riva-translate-4b-instruct-v2"));
        assert!(translation_only("facebook/nllb-200-distilled-600M"));
        assert!(!translation_only("gemini-2.5-flash"));
        assert!(is_chat_model("gpt-4o-mini"));
        assert!(is_chat_model("gemini-2.5-pro"));
        assert!(!is_chat_model("text-embedding-3-small"));
        assert!(!is_chat_model("whisper-1"));
        assert!(!is_chat_model("dall-e-3"));
        assert!(!is_chat_model("omni-moderation-latest"));
    }

    #[test]
    fn key_pool_rotates_and_skips_quarantined_keys() {
        let pool = KeyPool::new(vec!["k1".into(), "Bearer k2".into(), "k1".into()]);
        assert_eq!(pool.len(), 2);
        let first = pool.next().unwrap().1;
        let second = pool.next().unwrap().1;
        assert_ne!(first, second);
        pool.mark_rate_limited(&first, Duration::from_secs(60));
        assert_eq!(pool.next().unwrap().1, second);
        assert_eq!(pool.next().unwrap().1, second);
        pool.mark_ok(&first);
        let seen = [pool.next().unwrap().1, pool.next().unwrap().1];
        assert!(seen.contains(&first) && seen.contains(&second));
    }

    #[test]
    fn retries_on_429_and_surfaces_api_error_body() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::AtomicUsize;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let n = hits_bg.fetch_add(1, Ordering::SeqCst);
                let resp = match n {
                    0 => "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 2\r\n\r\n{}".to_owned(),
                    1 => {
                        let body = r#"{"choices":[{"message":{"content":"أهلاً"}}]}"#;
                        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                    }
                    _ => {
                        let body = r#"{"error":{"message":"invalid model quota"}}"#;
                        format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                    }
                };
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let provider = OpenAiProvider { base_url: format!("http://{addr}/v1"), api_key: None };
        let ok = provider.ask("m", "sys", "hi", 0.0, true).unwrap();
        assert_eq!(ok, "أهلاً");
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        let err = provider.ask("m", "sys", "hi", 0.0, true).unwrap_err();
        assert!(err.contains("400") && err.contains("invalid model quota"), "got: {err}");
        server.join().unwrap();
    }

    #[test]
    fn repeated_429s_slow_down_instead_of_failing() {
        let refused = std::sync::atomic::AtomicUsize::new(0);
        let (url, hits) = server(move |_| {
            Some(if refused.fetch_add(1, Ordering::SeqCst) < 6 {
                http("429 Too Many Requests", "", "{}")
            } else {
                http("200 OK", "", r#"{"choices":[{"message":{"content":"ok"}}]}"#)
            })
        });
        let provider = OpenAiProvider { base_url: url, api_key: None };
        assert_eq!(provider.ask("m", "s", "u", 0.0, true).unwrap(), "ok");
        assert_eq!(hits.load(Ordering::SeqCst), 7);
    }

    #[test]
    fn rate_limit_spaces_slots_across_threads() {
        let url = "http://pace.test/v1";
        set_rate_limit("http://pace.test/v1/", 60);
        let waits: Vec<Duration> = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..4).map(|_| scope.spawn(|| take_slot(url))).collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert_eq!(waits.iter().filter(|w| w.is_zero()).count(), 1, "{waits:?}");
        assert!(waits.iter().all(|w| *w <= Duration::from_secs(1)), "{waits:?}");
        set_rate_limit(url, 60);
        assert!(take_slot(url) > Duration::ZERO);
        set_rate_limit(url, 600);
        assert!(take_slot(url) <= Duration::from_millis(100));
        set_rate_limit(url, 0);
        assert_eq!(take_slot(url), Duration::ZERO);
        assert_eq!(take_slot("http://other.test/v1"), Duration::ZERO);
    }

    #[test]
    fn reasoning_rejection_is_cached_and_not_retried() {
        let (url, hits) = server(move |req| {
            if req.contains("reasoning_effort") {
                Some(http("400 Bad Request", "", r#"{"error":{"message":"unknown field reasoning_effort"}}"#))
            } else {
                Some(http("200 OK", "", r#"{"choices":[{"message":{"content":"ok"}}]}"#))
            }
        });
        let provider = OpenAiProvider { base_url: url, api_key: None };
        assert_eq!(provider.ask("cached-m", "s", "u", 0.0, false).unwrap(), "ok");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        // Second call must skip reasoning_effort immediately -> only 1 more hit!
        assert_eq!(provider.ask("cached-m", "s", "u", 0.0, false).unwrap(), "ok");
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn lm_studio_probe_falls_back_to_v1_models_and_test_connection_works() {
        let (url, _) = server(move |req| {
            if req.starts_with("GET /api/v0/models") {
                Some(http("404 Not Found", "", ""))
            } else if req.starts_with("GET /v1/models") {
                Some(http("200 OK", "", r#"{"data":[{"id":"my-model"}]}"#))
            } else {
                Some(http("200 OK", "", r#"{"model":"my-model","choices":[{"message":{"content":"ok"}}]}"#))
            }
        });
        let client = Client::from_url(&url, None);
        assert_eq!(client.list_models().unwrap(), vec!["my-model".to_owned()]);
        let ping = client.test_connection(Some("my-model"));
        assert!(ping.ok && ping.status_code == Some(200), "{ping:?}");
        assert_eq!(ping.resolved_model.as_deref(), Some("my-model"));
    }

    fn server(
        reply: impl Fn(&str) -> Option<String> + Send + 'static,
    ) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = hits.clone();
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                seen.fetch_add(1, Ordering::SeqCst);
                let text = String::from_utf8_lossy(&buf[..n]);
                match reply(&text) {
                    Some(response) => drop(stream.write_all(response.as_bytes())),
                    None => held.push(stream),
                }
            }
        });
        (url, hits)
    }

    fn stop_while_waiting(url: &str, after: Duration) -> (Duration, Vec<String>) {
        let provider = OpenAiProvider { base_url: url.to_owned(), api_key: None };
        let stop = AtomicBool::new(false);
        let notes = std::cell::RefCell::new(Vec::new());
        let took = std::thread::scope(|scope| {
            let stopper = scope.spawn(|| {
                std::thread::sleep(after);
                stop.store(true, Ordering::SeqCst);
                Instant::now()
            });
            let watch = Watch { stop: &stop, note: &|l| notes.borrow_mut().push(l), waiting: &|_| {}, patient: false };
            assert_eq!(provider.ask_watched("m", "s", "u", 0.0, true, &watch).unwrap_err(), STOPPED);
            stopper.join().unwrap().elapsed()
        });
        (took, notes.into_inner())
    }

    #[test]
    fn stop_abandons_a_hung_request_a_retry_wait_and_a_queued_answer() {
        let soon = Duration::from_secs(1);
        let (url, hits) = server(|_| None);
        assert!(stop_while_waiting(&url, Duration::from_millis(300)).0 < soon);
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let (url, hits) = server(|_| Some(http("429 Too Many Requests", "Retry-After: 30\r\n", "{}")));
        let (took, notes) = stop_while_waiting(&url, Duration::from_millis(500));
        assert!(took < soon && notes[0].contains("429") && notes[0].contains("30 s"), "{took:?} {notes:?}");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        let (url, hits) = server(|_| Some(http("202 Accepted", "NVCF-REQID: ab-12\r\n", "")));
        let (took, notes) = stop_while_waiting(&url, Duration::from_millis(1500));
        assert!(took < soon && notes[0].contains("queued"), "{took:?} {notes:?}");
        let sent = hits.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(hits.load(Ordering::SeqCst), sent, "still polling after stop");
    }

    #[test]
    fn a_silent_server_is_reported_early_and_given_up_after_the_set_time() {
        let (url, hits) = server(|_| None);
        let provider = OpenAiProvider { base_url: url.clone(), api_key: None };
        assert_eq!(provider.request_timeout(false), Duration::from_secs(600));
        let remote = OpenAiProvider { base_url: "https://integrate.api.nvidia.com/v1".into(), api_key: None };
        assert_eq!(remote.request_timeout(false), Duration::from_secs(120));
        assert_eq!(remote.request_timeout(true), Duration::from_secs(600));
        assert!(!remote.thinks_well("qwen/qwen4-35b-a3b"));
        set_request_timeout(&url, 1);
        let notes = std::cell::RefCell::new(Vec::new());
        let waited = std::cell::Cell::new(false);
        let watch = Watch {
            stop: &NEVER,
            note: &|l| notes.borrow_mut().push(l),
            waiting: &|on| waited.set(waited.get() || on == Some(Wait::Server)),
            patient: false,
        };
        let started = Instant::now();
        let error = provider.ask_watched("m", "s", "u", 0.0, false, &watch).unwrap_err();
        assert!(error.starts_with(TIMED_OUT) && started.elapsed() < Duration::from_secs(3), "{error}");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert!(notes.borrow().len() >= 2 && waited.get(), "{:?}", notes.borrow());
        assert_eq!(provider.request_timeout(true), Duration::from_secs(1));
        set_request_timeout(&url, 0);
        assert_eq!(provider.request_timeout(false), Duration::from_secs(600));
    }

    #[test]
    fn nvidia_models_are_asked_not_to_think_in_their_own_way() {
        let nvidia = "https://integrate.api.nvidia.com/v1";
        let fitted = |model: &str, url: &str| {
            let mut body = json!({"model":model,"reasoning_effort":"none"});
            fit_request(&mut body, url);
            body.as_object_mut().unwrap().remove("model");
            body
        };
        assert_eq!(fitted("qwen/qwen4-35b-a3b", nvidia), json!({"chat_template_kwargs":{"enable_thinking":false}}));
        assert_eq!(fitted("z-ai/glm-5.1", nvidia), json!({"chat_template_kwargs":{"enable_thinking":false}}));
        assert_eq!(fitted("minimaxai/minimax-m3.1-flash", nvidia), json!({}));
        assert_eq!(fitted("deepseek-ai/deepseek-r1", nvidia), json!({"chat_template_kwargs":{"thinking":false}}));
        assert_eq!(fitted("moonshotai/kimi-k3.1-pro", nvidia), json!({"chat_template_kwargs":{"thinking":false}}));
        assert_eq!(fitted("nvidia/nemotron-3-ultra-550b-a55b", nvidia), json!({"reasoning_effort":"none"}));
        assert_eq!(fitted("qwen/qwen4-35b-a3b", "http://127.0.0.1:1234/v1"), json!({"reasoning_effort":"none"}));
    }

    #[test]
    fn sse_stream_assembles_content_reasoning_tool_calls_and_crlf() {
        let stream = concat!(
            ": keep-alive\r\n",
            "\r\n",
            "data: {\"model\":\"qwen/qwen4\",\"choices\":[{\"delta\":{\"reasoning_content\":\"plan \"}}]}\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"1|أه\"}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"لاً\"}}]}\r\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"tc_1\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{\\\"q\\\":\"}}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"hero\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\r\n",
            "data: [DONE]\r\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"ignored\"}}]}\r\n",
        );
        let parsed = parse_sse_stream(stream).unwrap();
        assert_eq!(parsed["model"], "qwen/qwen4");
        assert_eq!(parsed["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(parsed["choices"][0]["message"]["reasoning_content"], "plan ");
        assert_eq!(parsed["choices"][0]["message"]["content"], "1|أهلاً");
        assert_eq!(parsed["choices"][0]["message"]["tool_calls"][0]["id"], "tc_1");
        assert_eq!(parsed["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "lookup");
        assert_eq!(parsed["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"], "{\"q\":\"hero\"}");

        let err_stream = "data: {\"error\":{\"message\":\"overloaded\"}}\n";
        assert!(parse_sse_stream(err_stream).unwrap_err().contains("overloaded"));
    }

    #[test]
    fn gemini_sse_preserves_thought_signature_and_null_tool_content() {
        let stream = concat!(
            "data: {\"model\":\"gemini-3.5-flash-lite\",\"choices\":[{\"delta\":{\"role\":\"assistant\",\"extra_content\":{\"google\":{\"msg_sig\":\"m1\"}},\"tool_calls\":[{\"index\":0,\"id\":\"call_42\",\"type\":\"function\",\"extra_content\":{\"google\":{\"thought_signature\":\"sig_abc123\"}},\"function\":{\"name\":\"search_wiki\",\"arguments\":\"{\\\"q\\\":\"}}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"hero\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n",
            "data: [DONE]\n",
        );
        let parsed = parse_sse_stream(stream).unwrap();
        let msg = &parsed["choices"][0]["message"];
        assert!(msg["content"].is_null(), "content should be null for pure tool turn: {msg}");
        assert_eq!(msg["extra_content"]["google"]["msg_sig"], "m1");
        let tc = &msg["tool_calls"][0];
        assert_eq!(tc["id"], "call_42");
        assert_eq!(tc["type"], "function");
        assert_eq!(tc["extra_content"]["google"]["thought_signature"], "sig_abc123");
        assert_eq!(tc["function"]["name"], "search_wiki");
        assert_eq!(tc["function"]["arguments"], "{\"q\":\"hero\"}");
    }

    #[test]
    fn detects_quota_exhaustion_and_fails_fast_on_daily_429() {
        assert!(is_quota_exhausted("HTTP 429: insufficient_quota"));
        assert!(is_quota_exhausted("HTTP 429: You exceeded your current quota, check billing"));
        assert!(is_quota_exhausted("HTTP 429: Quota exceeded for requests per day (limit: 0)"));
        assert!(is_quota_exhausted("HTTP 429: quota_exceeded"));
        assert!(!is_quota_exhausted("HTTP 429: Rate limit exceeded per minute (RPM)"));
        assert!(!is_quota_exhausted("HTTP 429: quota_exceeded per-minute limit"));
        assert!(!is_quota_exhausted("HTTP 429: too many requests"));

        let (url, hits) = server(|_| {
            Some(http(
                "429 Too Many Requests",
                "",
                r#"{"error":{"message":"You exceeded your current quota per day"}}"#,
            ))
        });
        let provider = OpenAiProvider { base_url: url, api_key: None };
        let started = Instant::now();
        let err = provider.ask("m", "s", "u", 0.0, true).unwrap_err();
        assert!(err.contains("exceeded your current quota"), "got: {err}");
        assert_eq!(hits.load(Ordering::SeqCst), 1, "should fail fast without retrying");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn unlimited_rpm_staggers_workers_after_429_and_recovers() {
        let url = "http://stagger-test.invalid/v1";
        set_rate_limit(url, 0);
        assert_eq!(take_slot(url), Duration::ZERO);
        let (pause, refusals) = cool_down(url, None, Some(1));
        assert_eq!(refusals, 1);
        assert!(pause <= Duration::from_secs(1));
        // Expire cooldown so we observe the temporary stagger bucket directly.
        if let Some(c) = COOLING.lock().unwrap().get_mut(&bucket_key(url, None)) {
            c.until = Instant::now() - Duration::from_millis(1);
        }
        // Stagger bucket was created with tokens = 0.0 -> immediate wait > 0!
        let wait = take_slot(url);
        assert!(wait > Duration::ZERO, "expected stagger wait after 429, got {wait:?}");
        // Repeated successes recover and remove the temporary stagger bucket.
        for _ in 0..5 {
            warmed_up(url, None);
        }
        assert_eq!(take_slot(url), Duration::ZERO);
        assert!(!BUCKETS.lock().unwrap().contains_key(&bucket_key(url, None)));
    }

    #[test]
    fn hard_deadline_aborts_hanging_sse_chunk_and_never_overshoots_notes() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut s = stream;
                let _ = s.read(&mut [0u8; 4096]);
                let headers = concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: text/event-stream\r\n",
                    "Connection: close\r\n\r\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n",
                );
                let _ = s.write_all(headers.as_bytes());
                let _ = s.flush();
                // Hold open far beyond the 1 s request timeout.
                std::thread::sleep(Duration::from_secs(5));
            }
        });
        set_request_timeout(&url, 1);
        let notes = std::cell::RefCell::new(Vec::new());
        let watch = Watch {
            stop: &NEVER,
            note: &|l| notes.borrow_mut().push(l),
            waiting: &|_| {},
            patient: false,
        };
        let provider = OpenAiProvider { base_url: url.clone(), api_key: None };
        let started = Instant::now();
        let err = provider.ask_watched("m", "s", "u", 0.0, true, &watch).unwrap_err();
        let elapsed = started.elapsed();
        set_request_timeout(&url, 0);
        assert!(err.starts_with(TIMED_OUT), "got: {err}");
        assert!(elapsed < Duration::from_secs(2), "timeout overshot: {elapsed:?}");
        // No "still waiting" message may ever report waited >= timeout (1 s).
        for note in notes.borrow().iter() {
            assert!(
                !note.contains("(1 s; a request is given up after 1 s)")
                    && !note.contains("(2 s; a request is given up after 1 s)"),
                "note overshot timeout: {note}"
            );
        }
    }

    #[test]
    fn stop_ends_a_rate_limit_wait_without_sending() {
        let (url, hits) = server(|_| None);
        set_rate_limit(&url, 1);
        assert_eq!(take_slot(&url), Duration::ZERO);
        let (took, notes) = stop_while_waiting(&url, Duration::from_millis(300));
        assert!(took < Duration::from_secs(1) && notes[0].contains("rate limit"), "{took:?} {notes:?}");
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        set_rate_limit(&url, 0);
    }

    fn mock(responses: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            responses
                .into_iter()
                .map(|response| {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let n = stream.read(&mut buf).unwrap();
                        request.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&request);
                        let complete = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                            let length = head
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase()
                                        .strip_prefix("content-length:")?
                                        .trim()
                                        .parse::<usize>()
                                        .ok()
                                });
                            body.len() >= length.unwrap_or(0)
                        });
                        if n == 0 || complete {
                            break;
                        }
                    }
                    stream.write_all(response.as_bytes()).unwrap();
                    String::from_utf8_lossy(&request).into_owned()
                })
                .collect()
        });
        (url, server)
    }

    fn http(status: &str, extra: &str, body: &str) -> String {
        format!("HTTP/1.1 {status}\r\nConnection: close\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len())
    }

    #[test]
    fn retries_count_against_the_rate_limit() {
        let (url, server) = mock(vec![
            http("429 Too Many Requests", "Retry-After: 1\r\n", "{}"),
            http("200 OK", "", r#"{"choices":[{"message":{"content":"ok"}}]}"#),
        ]);
        set_rate_limit(&url, 30);
        let provider = OpenAiProvider { base_url: url.clone(), api_key: None };
        let started = Instant::now();
        assert_eq!(provider.ask("m", "s", "u", 0.0, true).unwrap(), "ok");
        assert!(started.elapsed() >= Duration::from_millis(1900), "{:?}", started.elapsed());
        set_rate_limit(&url, 0);
        server.join().unwrap();
    }

    #[test]
    fn riva_request_fits_its_schema() {
        let (url, server) = mock(vec![http("200 OK", "", r#"{"choices":[{"message":{"content":"ok"}}]}"#)]);
        let provider = OpenAiProvider { base_url: url, api_key: None };
        let model = "nvidia/riva-translate-4b-instruct-v2";
        assert_eq!(provider.context_length(model), Some(8192));
        assert_eq!(provider.ask(model, "en-ar", "Hello", 1.5, false).unwrap(), "ok");
        let request = server.join().unwrap().remove(0);
        let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["max_tokens"], 4096);
        assert_eq!(body["temperature"], 1.0);
        assert!(body.get("reasoning_effort").is_none());
    }

    #[test]
    fn riva_is_recognised_in_any_case() {
        let model = "nvidia/Riva-Translate-4B-Instruct-v2";
        let mut body = json!({"model":model,"max_tokens":8192,"reasoning_effort":"none"});
        fit_request(&mut body, "http://127.0.0.1:1234/v1");
        assert_eq!(body, json!({"model":model,"max_tokens":4096}));
        assert_eq!(OpenAiProvider::local_lm_studio().context_length(model), Some(8192));
    }

    #[test]
    fn pending_answer_is_polled_and_problem_detail_is_shown() {
        let (url, server) = mock(vec![
            http("202 Accepted", "NVCF-REQID: ab-12\r\n", ""),
            http("200 OK", "", r#"{"choices":[{"message":{"content":"ok"}}]}"#),
            http("422 Unprocessable Entity", "", r#"{"title":"Unprocessable Entity","detail":"bad field"}"#),
        ]);
        let provider = OpenAiProvider { base_url: url, api_key: None };
        assert_eq!(provider.ask("m", "s", "u", 0.0, true).unwrap(), "ok");
        let error = provider.ask("m", "s", "u", 0.0, true).unwrap_err();
        assert!(error.contains("422") && error.ends_with("bad field"), "got: {error}");
        assert!(server.join().unwrap()[1].starts_with("GET /v1/status/ab-12 "));
    }
}

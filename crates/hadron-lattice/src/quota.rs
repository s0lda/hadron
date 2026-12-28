//! A durable home for the quota buckets a provider has reported and manual
//! quark cooldowns/benches, so a daemon restart or a `/clear` does not lose a
//! still-valid rate-limit window or bench duration.
//!
//! Before this existed the only copy lived in an ACP session's in-memory
//! `Arc<Mutex<Vec<QuotaBucket>>>` — real for the life of that session and gone
//! the moment it re-boots. [`is_bucket_live`] decides what is still current
//! (an expired bucket is hidden/inactive); [`save`] and [`load`] only decide
//! what to *keep*, so they do not filter anything.
//!
//! Same shape as [`crate::live`]: one small JSON file per quark, atomic
//! temp+rename writes via [`crate::json_store`], and a directory derived from
//! the field path so every process agrees on the location without a second
//! setting.

use crate::{EnergyState, QuarkId, QuotaBucket};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// On-disk schema version for `<quota_dir>/cooldowns.json`.
pub const COOLDOWN_SCHEMA_VERSION: u32 = 1;

/// Conservative fallback cooldown (6 hours) applied when a hard-quota /
/// credit-exhaustion error does not include a parseable reset window.
pub const DEFAULT_HARD_QUOTA_COOLDOWN_SECS: u64 = 6 * 3600;

/// Minimum auto-bench duration (5 minutes) after clamping parsed reset windows.
pub const MIN_HARD_QUOTA_COOLDOWN_SECS: u64 = 300;

/// Maximum auto-bench duration (30 days) after clamping parsed reset windows.
pub const MAX_HARD_QUOTA_COOLDOWN_SECS: u64 = 30 * 86_400;

fn default_cooldown_schema_version() -> u32 {
    COOLDOWN_SCHEMA_VERSION
}

/// A manual or automated cooldown / bench entry for a quark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CooldownEntry {
    pub until: DateTime<Utc>,
    #[serde(default)]
    pub reason: String,
    /// When `true` (e.g., billing/credit exhaustion), the bench stays active
    /// regardless of `until` until explicitly removed via [`clear_cooldown`].
    #[serde(default)]
    pub sticky: bool,
}

impl CooldownEntry {
    /// Whether this cooldown is still active at `now`.
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.sticky || self.until > now
    }
}

/// Persisted cooldown table stored at `<quota_dir>/cooldowns.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CooldownStore {
    #[serde(default = "default_cooldown_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub cooldowns: BTreeMap<String, CooldownEntry>,
}

impl Default for CooldownStore {
    fn default() -> Self {
        Self {
            schema_version: COOLDOWN_SCHEMA_VERSION,
            cooldowns: BTreeMap::new(),
        }
    }
}

/// The directory that holds one quota file per quark, derived from the field
/// path the same way [`crate::live::live_dir`] is: `<field-dir>/quota`.
pub fn quota_dir(field: &Path) -> PathBuf {
    crate::hadron_dir_of(field).join("quota")
}

fn file_for(dir: &Path, quark: &QuarkId) -> PathBuf {
    dir.join(format!("{}.json", quark.as_str()))
}

fn cooldowns_file(dir: &Path) -> PathBuf {
    dir.join("cooldowns.json")
}

/// Persist the full set of buckets last known for this quark. Atomic
/// (unique temp + rename), so readers and concurrent writers never collide.
pub fn save(dir: &Path, quark: &QuarkId, buckets: &[QuotaBucket]) -> std::io::Result<()> {
    crate::json_store::write_json_atomic(&file_for(dir, quark), &buckets)
        .map_err(std::io::Error::other)
}

/// The buckets last persisted for this quark. Absent, unreadable, or malformed
/// all read as "nothing known" — an empty `Vec`, same honesty rule as
/// `Usage::quota`: empty means unknown, never "full".
///
/// Deliberately does **not** drop expired buckets — that filter belongs at the
/// consumer ([`is_bucket_live`] / [`depleted_bucket_for_model`]), not here, so
/// a caller that wants to know "was there ever a window" can still see one
/// that has lapsed.
const MAX_QUOTA_FILE_BYTES: usize = 8 * 1024 * 1024;

pub fn load(dir: &Path, quark: &QuarkId) -> Vec<QuotaBucket> {
    let Ok(body) = crate::json_store::read_bounded_utf8(&file_for(dir, quark), MAX_QUOTA_FILE_BYTES)
    else {
        return Vec::new();
    };
    serde_json::from_str(&body).unwrap_or_default()
}

/// Whether `bucket` still describes current state at `now`. A bucket with no
/// `reset_time` is treated as live; a bucket whose `reset_time` has passed is
/// expired history.
pub fn is_bucket_live(bucket: &QuotaBucket, now: DateTime<Utc>) -> bool {
    bucket.reset_time.map_or(true, |t| t > now)
}

/// Return the depleted live bucket blocking `model` at `now`, if any.
///
/// If `model` is non-empty and any bucket's [`QuotaBucket::family`] matches
/// [`crate::quota_family_for_model(model)`], only those matching-family buckets
/// are inspected (so a depleted `3p-weekly` never depletes a `gemini-*` seat).
/// Otherwise all buckets are inspected (handling provider-native buckets such
/// as `claude-five_hour`).
///
/// A bucket counts as depleted iff `remaining_fraction <= 0.0` AND
/// `reset_time.is_some_and(|t| t > now)`.
pub fn depleted_bucket_for_model<'a>(
    buckets: &'a [QuotaBucket],
    model: &str,
    now: DateTime<Utc>,
) -> Option<&'a QuotaBucket> {
    let model_trimmed = model.trim();
    let match_family = if model_trimmed.is_empty() {
        None
    } else {
        let fam = crate::quota_family_for_model(model_trimmed);
        buckets.iter().any(|b| b.family() == fam).then_some(fam)
    };

    buckets
        .iter()
        .filter(|b| match_family.is_none_or(|fam| b.family() == fam))
        .filter(|b| b.remaining_fraction <= 0.0 && b.reset_time.is_some_and(|t| t > now))
        .max_by_key(|b| b.reset_time)
}

/// Coarse availability derived from `buckets` for `model` at `now`.
pub fn energy_state_from_buckets(
    buckets: &[QuotaBucket],
    model: &str,
    now: DateTime<Utc>,
) -> EnergyState {
    if depleted_bucket_for_model(buckets, model, now).is_some() {
        EnergyState::Depleted
    } else {
        EnergyState::Available
    }
}

/// Load `<quota_dir>/cooldowns.json`. Absent returns an empty v1 store;
/// forward schema versions (`schema_version > COOLDOWN_SCHEMA_VERSION`) and
/// malformed JSON return `Err`.
pub fn load_cooldowns(dir: &Path) -> Result<CooldownStore, String> {
    let path = cooldowns_file(dir);
    let Some(store) = crate::json_store::read_json_if_exists::<CooldownStore>(&path)? else {
        return Ok(CooldownStore::default());
    };
    crate::json_store::check_schema_version(&path, store.schema_version, COOLDOWN_SCHEMA_VERSION)?;
    Ok(store)
}

/// Atomically persist a cooldown for `quark` until `until`.
/// Refuses to overwrite a file written by a newer schema version.
pub fn set_cooldown(
    dir: &Path,
    quark: &QuarkId,
    until: DateTime<Utc>,
    reason: impl Into<String>,
) -> Result<(), String> {
    let mut store = load_cooldowns(dir)?;
    store.schema_version = COOLDOWN_SCHEMA_VERSION;
    store.cooldowns.insert(
        quark.as_str().to_string(),
        CooldownEntry {
            until,
            reason: reason.into(),
            sticky: false,
        },
    );
    crate::json_store::write_json_atomic(&cooldowns_file(dir), &store)
}

/// Atomically persist a sticky cooldown for `quark` that remains active until
/// explicitly removed via [`clear_cooldown`] (`/unbench`).
/// Refuses to overwrite a file written by a newer schema version.
pub fn set_sticky_cooldown(
    dir: &Path,
    quark: &QuarkId,
    reason: impl Into<String>,
) -> Result<(), String> {
    let mut store = load_cooldowns(dir)?;
    store.schema_version = COOLDOWN_SCHEMA_VERSION;
    store.cooldowns.insert(
        quark.as_str().to_string(),
        CooldownEntry {
            until: Utc::now(),
            reason: reason.into(),
            sticky: true,
        },
    );
    crate::json_store::write_json_atomic(&cooldowns_file(dir), &store)
}

/// Remove any cooldown for `quark`, returning `true` if one existed.
pub fn clear_cooldown(dir: &Path, quark: &QuarkId) -> Result<bool, String> {
    let mut store = load_cooldowns(dir)?;
    if store.cooldowns.remove(quark.as_str()).is_none() {
        return Ok(false);
    }
    store.schema_version = COOLDOWN_SCHEMA_VERSION;
    crate::json_store::write_json_atomic(&cooldowns_file(dir), &store)?;
    Ok(true)
}

/// Return `quark`'s active cooldown at `now` (`entry.is_active(now)`), if any.
pub fn active_cooldown(dir: &Path, quark: &QuarkId, now: DateTime<Utc>) -> Option<CooldownEntry> {
    let store = load_cooldowns(dir).ok()?;
    store
        .cooldowns
        .get(quark.as_str())
        .filter(|entry| entry.is_active(now))
        .cloned()
}

/// Return all active cooldowns at `now` (`entry.is_active(now)`).
pub fn active_cooldowns_map(dir: &Path, now: DateTime<Utc>) -> BTreeMap<String, CooldownEntry> {
    let Ok(store) = load_cooldowns(dir) else {
        return BTreeMap::new();
    };
    store
        .cooldowns
        .into_iter()
        .filter(|(_, entry)| entry.is_active(now))
        .collect()
}

/// Parse a cooldown specification relative to `now`: accepts positive integer
/// `<N>m`, `<N>h`, `<N>d`, `<N>w` durations or future RFC3339 timestamps.
pub fn parse_cooldown_duration(spec: &str, now: DateTime<Utc>) -> Result<DateTime<Utc>, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err("cooldown duration cannot be empty".to_string());
    }

    if let Some(unit) = trimmed.chars().last().filter(|c| matches!(c, 'm' | 'M' | 'h' | 'H' | 'd' | 'D' | 'w' | 'W')) {
        let num_str = &trimmed[..trimmed.len() - unit.len_utf8()];
        if let Ok(n) = num_str.parse::<i64>() {
            if n <= 0 {
                return Err(format!("cooldown duration must be positive: '{trimmed}'"));
            }
            let dur = match unit.to_ascii_lowercase() {
                'm' => Duration::try_minutes(n),
                'h' => Duration::try_hours(n),
                'd' => Duration::try_days(n),
                'w' => Duration::try_weeks(n),
                _ => None,
            }
            .ok_or_else(|| format!("cooldown duration out of range: '{trimmed}'"))?;
            return now
                .checked_add_signed(dur)
                .ok_or_else(|| format!("cooldown timestamp overflow: '{trimmed}'"));
        }
        return Err(format!("invalid cooldown duration: '{trimmed}'"));
    }

    let parsed = DateTime::parse_from_rfc3339(trimmed)
        .map_err(|e| format!("invalid cooldown duration or RFC3339 timestamp '{trimmed}': {e}"))?;
    let utc = parsed.with_timezone(&Utc);
    if utc <= now {
        return Err(format!("cooldown timestamp must be in the future: '{trimmed}'"));
    }
    Ok(utc)
}

fn quota_unit_multiplier(unit: &str) -> Option<u64> {
    match unit {
        "w" | "wk" | "wks" | "week" | "weeks" => Some(7 * 86_400),
        "d" | "day" | "days" => Some(86_400),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(3_600),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(60),
        "s" | "sec" | "secs" | "second" | "seconds" => Some(1),
        _ => None,
    }
}

fn parse_duration_term(b: &[u8], pos: usize, chained_from_unit: bool) -> Option<(u64, usize)> {
    if pos >= b.len() || !b[pos].is_ascii_digit() {
        return None;
    }
    if !chained_from_unit
        && pos > 0
        && (b[pos - 1].is_ascii_alphanumeric()
            || matches!(b[pos - 1], b'-' | b'_' | b'.' | b':'))
    {
        return None;
    }
    let mut num_end = pos;
    let mut value = 0u64;
    while num_end < b.len() && b[num_end].is_ascii_digit() {
        let digit = (b[num_end] - b'0') as u64;
        value = value.saturating_mul(10).saturating_add(digit);
        num_end += 1;
    }
    let mut u_start = num_end;
    while u_start < b.len() && matches!(b[u_start], b' ' | b'\t') {
        u_start += 1;
    }
    let mut u_end = u_start;
    while u_end < b.len() && b[u_end].is_ascii_alphabetic() {
        u_end += 1;
    }
    if u_end == u_start {
        return None;
    }
    let unit = std::str::from_utf8(&b[u_start..u_end]).ok()?;
    let mult = quota_unit_multiplier(unit)?;
    if u_end < b.len() {
        let next = b[u_end];
        if next.is_ascii_alphanumeric() || matches!(next, b'_' | b'-') {
            let compact_chain =
                u_end - u_start == 1 && next.is_ascii_digit() && parse_duration_term(b, u_end, true).is_some();
            if !compact_chain {
                return None;
            }
        }
    }
    Some((value.saturating_mul(mult), u_end))
}

/// Deterministically parse a quota-reset duration phrase (in seconds) from an
/// error message, clamped to `[MIN_HARD_QUOTA_COOLDOWN_SECS, MAX_HARD_QUOTA_COOLDOWN_SECS]`.
///
/// Supports forms like `"6 days and 30 min"`, `"2h 15m"`, `"2h15m"`,
/// `"in 45 minutes"`, and `"resets in 3 hours"`, while ignoring bare HTTP status
/// codes (`429`, `503`), hyphenated window names (`"5-hour limit"`), and
/// non-duration units (`"100ms"`, `"3pm"`). Returns `None` when no positive
/// duration is found.
pub fn parse_quota_reset_duration(msg: &str) -> Option<u64> {
    let lower = msg.to_ascii_lowercase();
    let b = lower.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if let Some((first_secs, mut cursor)) = parse_duration_term(b, i, false) {
            let mut total_secs = first_secs;
            loop {
                if cursor < b.len() && b[cursor].is_ascii_digit() {
                    if let Some((next_secs, next_cursor)) = parse_duration_term(b, cursor, true) {
                        total_secs = total_secs.saturating_add(next_secs);
                        cursor = next_cursor;
                        continue;
                    }
                    break;
                }
                let mut sep = cursor;
                let mut saw_sep = false;
                while sep < b.len() && matches!(b[sep], b' ' | b'\t' | b',' | b';' | b'+') {
                    saw_sep = true;
                    sep += 1;
                }
                if saw_sep && b[sep..].starts_with(b"and") {
                    let after_and = sep + 3;
                    if after_and < b.len() && matches!(b[after_and], b' ' | b'\t') {
                        let mut after_ws = after_and;
                        while after_ws < b.len() && matches!(b[after_ws], b' ' | b'\t') {
                            after_ws += 1;
                        }
                        sep = after_ws;
                    }
                }
                if saw_sep {
                    if let Some((next_secs, next_cursor)) = parse_duration_term(b, sep, false) {
                        total_secs = total_secs.saturating_add(next_secs);
                        cursor = next_cursor;
                        continue;
                    }
                }
                break;
            }
            if total_secs > 0 {
                return Some(
                    total_secs.clamp(MIN_HARD_QUOTA_COOLDOWN_SECS, MAX_HARD_QUOTA_COOLDOWN_SECS),
                );
            }
            i = cursor;
            continue;
        }
        i += 1;
    }
    None
}

/// Parse a quota-reset duration from `msg` relative to `now`, checking
/// [`parse_quota_reset_duration`] first and falling back to any future RFC3339
/// timestamp token in `msg`, clamped to
/// `[MIN_HARD_QUOTA_COOLDOWN_SECS, MAX_HARD_QUOTA_COOLDOWN_SECS]`.
pub fn parse_quota_reset_duration_at(msg: &str, now: DateTime<Utc>) -> Option<u64> {
    if let Some(secs) = parse_quota_reset_duration(msg) {
        return Some(secs);
    }
    for tok in msg.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '"' | '\'')) {
        let trimmed = tok.trim_end_matches('.');
        if !trimmed.contains('T') {
            continue;
        }
        if let Ok(parsed) = DateTime::parse_from_rfc3339(trimmed) {
            let utc = parsed.with_timezone(&Utc);
            if utc > now {
                let secs = (utc - now).num_seconds().max(1) as u64;
                return Some(secs.clamp(MIN_HARD_QUOTA_COOLDOWN_SECS, MAX_HARD_QUOTA_COOLDOWN_SECS));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let p = std::env::temp_dir().join(format!("hadron-quota-{}", ulid::Ulid::new()));
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn bucket(key: &str, remaining: f64) -> QuotaBucket {
        QuotaBucket { key: key.to_string(), remaining_fraction: remaining, reset_time: None }
    }

    fn bucket_at(key: &str, remaining: f64, reset_time: Option<DateTime<Utc>>) -> QuotaBucket {
        QuotaBucket {
            key: key.to_string(),
            remaining_fraction: remaining,
            reset_time,
        }
    }

    #[test]
    fn the_quota_dir_sits_beside_the_field() {
        let field = Path::new("/home/user/project/.hadron/field.jsonl");
        assert_eq!(quota_dir(field), PathBuf::from("/home/user/project/.hadron/quota"));
    }

    #[test]
    fn a_saved_bucket_round_trips() {
        let dir = tmp();
        let id = QuarkId::new("acp-claude");
        let buckets = vec![bucket("claude-five_hour", 0.42)];
        save(&dir, &id, &buckets).unwrap();
        assert_eq!(load(&dir, &id), buckets);
    }

    /// Absence is "nothing known", not an error — a quark that has never
    /// reported quota must not block a fresh boot.
    #[test]
    fn an_absent_file_loads_as_empty() {
        let dir = tmp();
        assert_eq!(load(&dir, &QuarkId::new("nobody")), Vec::<QuotaBucket>::new());
    }

    /// **The property that matters**: the store does not decide what is still
    /// valid. A bucket whose window has already lapsed round-trips exactly as
    /// saved — `is_bucket_live` decides whether it is still active.
    #[test]
    fn an_expired_bucket_still_round_trips() {
        let dir = tmp();
        let id = QuarkId::new("acp-claude");
        let expired = QuotaBucket {
            key: "claude-five_hour".to_string(),
            remaining_fraction: 0.06,
            reset_time: Some(Utc::now() - Duration::hours(6)),
        };
        save(&dir, &id, &[expired.clone()]).unwrap();
        assert_eq!(load(&dir, &id), vec![expired], "the store must not filter — consumers decide what is live");
    }

    /// Saving again for the same quark replaces the file wholesale — the
    /// caller always hands over the full accumulated set, same contract as
    /// `live::publish` overwriting in place.
    #[test]
    fn saving_again_replaces_the_prior_snapshot() {
        let dir = tmp();
        let id = QuarkId::new("acp-claude");
        save(&dir, &id, &[bucket("claude-five_hour", 0.42)]).unwrap();
        save(&dir, &id, &[bucket("claude-five_hour", 0.10), bucket("claude-seven_day", 0.55)]).unwrap();
        let loaded = load(&dir, &id);
        assert_eq!(loaded.len(), 2);
        assert!(loaded.iter().any(|b| b.key == "claude-five_hour" && b.remaining_fraction == 0.10));
    }

    #[test]
    fn is_bucket_live_checks_future_or_absent_reset_time() {
        let now = Utc::now();
        assert!(is_bucket_live(&bucket_at("3p-weekly", 0.0, Some(now + Duration::minutes(5))), now));
        assert!(!is_bucket_live(&bucket_at("3p-weekly", 0.0, Some(now - Duration::minutes(5))), now));
        assert!(!is_bucket_live(&bucket_at("3p-weekly", 0.0, Some(now)), now));
        assert!(is_bucket_live(&bucket_at("3p-weekly", 0.0, None), now));
    }

    #[test]
    fn depleted_bucket_for_model_is_family_scoped_and_requires_future_reset() {
        let now = Utc::now();
        let future = Some(now + Duration::hours(12));
        let past = Some(now - Duration::minutes(1));

        let agy_buckets = vec![
            bucket_at("3p-5h", 0.9, future),
            bucket_at("3p-weekly", 0.0, future),
            bucket_at("gemini-5h", 0.8, future),
            bucket_at("gemini-weekly", 0.5, future),
        ];

        // Depleted 3p-weekly blocks Claude/Opus models, NOT Gemini models.
        assert_eq!(
            depleted_bucket_for_model(&agy_buckets, "claude-opus-5-5-high", now).map(|b| b.key.as_str()),
            Some("3p-weekly")
        );
        assert_eq!(
            energy_state_from_buckets(&agy_buckets, "claude-opus-5-5-high", now),
            EnergyState::Depleted
        );
        assert_eq!(
            depleted_bucket_for_model(&agy_buckets, "gemini-4-hydrogen", now),
            None
        );
        assert_eq!(
            energy_state_from_buckets(&agy_buckets, "gemini-4-hydrogen", now),
            EnergyState::Available
        );

        // Missing reset_time or expired reset_time does NOT trigger depletion.
        let no_future_reset = vec![
            bucket_at("3p-5h", 0.0, None),
            bucket_at("3p-weekly", 0.0, past),
        ];
        assert_eq!(depleted_bucket_for_model(&no_future_reset, "claude-opus-5-5-high", now), None);
        assert_eq!(
            energy_state_from_buckets(&no_future_reset, "claude-opus-5-5-high", now),
            EnergyState::Available
        );

        // Provider-native buckets (e.g. claude-five_hour) fall back to all buckets when
        // no bucket matches quota_family_for_model(model).
        let native_claude = vec![bucket_at("claude-five_hour", 0.0, future)];
        assert_eq!(
            depleted_bucket_for_model(&native_claude, "claude-opus-4-6", now).map(|b| b.key.as_str()),
            Some("claude-five_hour")
        );
        assert_eq!(
            energy_state_from_buckets(&native_claude, "claude-opus-4-6", now),
            EnergyState::Depleted
        );

        // Empty model inspects all buckets.
        assert_eq!(
            depleted_bucket_for_model(&agy_buckets, "", now).map(|b| b.key.as_str()),
            Some("3p-weekly")
        );
    }

    #[test]
    fn cooldown_set_load_clear_expiry_and_forward_version_guard() {
        let dir = tmp();
        let now = Utc::now();
        let opus = QuarkId::new("cli-agy-2");
        let hydro = QuarkId::new("acp-agy");

        // Absent file loads empty without error.
        assert_eq!(load_cooldowns(&dir).unwrap(), CooldownStore::default());
        assert_eq!(active_cooldown(&dir, &opus, now), None);
        assert!(active_cooldowns_map(&dir, now).is_empty());

        // Set active and expired cooldowns.
        let future = now + Duration::hours(48);
        let past = now - Duration::minutes(10);
        set_cooldown(&dir, &opus, future, "Opus quota hit").unwrap();
        set_cooldown(&dir, &hydro, past, "Already expired").unwrap();

        let active = active_cooldown(&dir, &opus, now).expect("active cooldown");
        assert_eq!(active.until, future);
        assert_eq!(active.reason, "Opus quota hit");
        assert_eq!(active_cooldown(&dir, &hydro, now), None);

        let map = active_cooldowns_map(&dir, now);
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("cli-agy-2"));

        // Clear existing and absent cooldowns.
        assert!(clear_cooldown(&dir, &opus).unwrap());
        assert!(!clear_cooldown(&dir, &opus).unwrap());
        assert_eq!(active_cooldown(&dir, &opus, now), None);

        // Forward schema_version > 1 is rejected on load, set, and clear.
        std::fs::write(
            cooldowns_file(&dir),
            r#"{"schema_version":99,"cooldowns":{}}"#,
        )
        .unwrap();
        let err = load_cooldowns(&dir).unwrap_err();
        assert!(err.contains("schema_version 99"), "unexpected error: {err}");
        assert!(set_cooldown(&dir, &opus, future, "blocked").is_err());
        assert!(clear_cooldown(&dir, &opus).is_err());

        // Legacy v0 payload (omitting schema_version) loads cleanly and upgrades to v1 on write.
        std::fs::write(
            cooldowns_file(&dir),
            format!(
                r#"{{"cooldowns":{{"cli-agy-2":{{"until":"{}","reason":"legacy"}}}}}}"#,
                future.to_rfc3339()
            ),
        )
        .unwrap();
        let migrated = load_cooldowns(&dir).unwrap();
        assert_eq!(migrated.schema_version, COOLDOWN_SCHEMA_VERSION);
        let legacy_entry = migrated.cooldowns.get("cli-agy-2").unwrap();
        assert_eq!(legacy_entry.reason, "legacy");
        assert!(!legacy_entry.sticky);

        // Sticky cooldown stays active indefinitely until explicitly cleared.
        set_sticky_cooldown(&dir, &opus, "AI credits exhausted").unwrap();
        let far_future = now + Duration::days(3650);
        let sticky = active_cooldown(&dir, &opus, far_future).expect("sticky cooldown must stay active");
        assert!(sticky.sticky);
        assert_eq!(sticky.reason, "AI credits exhausted");
        assert!(active_cooldowns_map(&dir, far_future).contains_key("cli-agy-2"));
        assert!(clear_cooldown(&dir, &opus).unwrap());
        assert_eq!(active_cooldown(&dir, &opus, far_future), None);
    }

    #[test]
    fn parse_cooldown_duration_handles_units_timestamps_and_rejects_invalid() {
        let now = DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        assert_eq!(parse_cooldown_duration("15m", now).unwrap(), now + Duration::minutes(15));
        assert_eq!(parse_cooldown_duration("24h", now).unwrap(), now + Duration::hours(24));
        assert_eq!(parse_cooldown_duration("2d", now).unwrap(), now + Duration::days(2));
        assert_eq!(parse_cooldown_duration("1w", now).unwrap(), now + Duration::weeks(1));
        assert_eq!(
            parse_cooldown_duration("2026-12-02T15:30:00Z", now).unwrap(),
            DateTime::parse_from_rfc3339("2026-12-02T15:30:00Z").unwrap().with_timezone(&Utc)
        );

        assert!(parse_cooldown_duration("", now).is_err());
        assert!(parse_cooldown_duration("0m", now).is_err());
        assert!(parse_cooldown_duration("0h", now).is_err());
        assert!(parse_cooldown_duration("-2h", now).is_err());
        assert!(parse_cooldown_duration("2026-11-30T12:00:00Z", now).is_err());
        assert!(parse_cooldown_duration("2026-11-29T12:00:00Z", now).is_err());
        assert!(parse_cooldown_duration("not-a-duration", now).is_err());
    }

    #[test]
    fn parse_quota_reset_duration_parses_clamps_and_ignores_noise() {
        assert_eq!(
            parse_quota_reset_duration("Quota resets in 6 days and 30 min."),
            Some(6 * 86_400 + 30 * 60)
        );
        assert_eq!(
            parse_quota_reset_duration("Try again in 2h 15m"),
            Some(2 * 3_600 + 15 * 60)
        );
        assert_eq!(
            parse_quota_reset_duration("Retry in 2h15m30s"),
            Some(2 * 3_600 + 15 * 60 + 30)
        );
        assert_eq!(
            parse_quota_reset_duration("Try again in 45 minutes"),
            Some(45 * 60)
        );
        assert_eq!(
            parse_quota_reset_duration("Limit resets in 3 hours"),
            Some(3 * 3_600)
        );
        // Clamping bounds: [300, 30 * 86_400].
        assert_eq!(
            parse_quota_reset_duration("Resets in 10 seconds"),
            Some(MIN_HARD_QUOTA_COOLDOWN_SECS)
        );
        assert_eq!(
            parse_quota_reset_duration("Resets in 60 days"),
            Some(MAX_HARD_QUOTA_COOLDOWN_SECS)
        );
        // Noise & hyphenated window descriptions must not false-match.
        assert_eq!(
            parse_quota_reset_duration(
                "Your AI credits balance is too low (code 429). error_id: 23078bca-1-2008"
            ),
            None
        );
        assert_eq!(
            parse_quota_reset_duration("You've hit your 5-hour limit; resets 3pm (100ms)"),
            None
        );
        assert_eq!(
            parse_quota_reset_duration("You've hit your 5-hour limit; try again in 1 hour 20 mins"),
            Some(3_600 + 20 * 60)
        );
        assert_eq!(parse_quota_reset_duration("resets in 0 minutes"), None);

        // RFC3339 fallback in `parse_quota_reset_duration_at`.
        let now = DateTime::parse_from_rfc3339("2026-12-05T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            parse_quota_reset_duration_at("Rate limit resets at 2026-12-05T14:30:00Z.", now),
            Some(4 * 3_600 + 30 * 60)
        );
        assert_eq!(
            parse_quota_reset_duration_at("Rate limit resets at 2026-12-05T09:00:00Z", now),
            None
        );
        assert_eq!(DEFAULT_HARD_QUOTA_COOLDOWN_SECS, 6 * 3_600);
    }
}

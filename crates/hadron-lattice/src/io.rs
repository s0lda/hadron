//! Runtime-free field IO. Lives in `hadron-lattice` (no tokio/anyhow) so both the
//! gluon daemon and the GPUI chamber can read/append the field without pulling in
//! each other's runtime. The two-process decoupling depends on this being here.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::Event;

/// Cap the leading-line cache fingerprint read in [`read_events`] so a malformed
/// or unterminated first line in `field.jsonl` cannot trigger unbounded allocation.
const MAX_FIRST_LINE_FINGERPRINT_BYTES: usize = 64 * 1024;

/// Maximum byte length of a single `field.jsonl` line (including trailing `\n`)
/// accepted by [`read_new`]. Protects streaming ledger reads from OOM on corrupt
/// or unterminated multi-megabyte lines.
pub const MAX_FIELD_LINE_BYTES: usize = 8 * 1024 * 1024;

/// Maximum number of distinct `field.jsonl` paths kept in the in-process
/// incremental reader cache.
pub const MAX_FIELD_CACHE_ENTRIES: usize = 16;

#[derive(Clone, Debug)]
struct CachedField {
    offset: u64,
    first_line: Vec<u8>,
    events: Vec<Event>,
    last_used: u64,
}

#[derive(Default)]
struct FieldCacheState {
    entries: HashMap<PathBuf, CachedField>,
    tick: u64,
}

impl FieldCacheState {
    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn insert_capped(&mut self, path: PathBuf, mut entry: CachedField, max_entries: usize) {
        entry.last_used = self.next_tick();
        self.entries.insert(path, entry);
        while self.entries.len() > max_entries {
            let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.entries.remove(&oldest_key);
        }
    }

    fn remove(&mut self, path: &Path) {
        self.entries.remove(path);
    }
}

fn read_bounded_first_line_fingerprint(file: File, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let mut first_line = Vec::new();
    let _ = BufReader::new(file)
        .take(max_bytes as u64)
        .read_until(b'\n', &mut first_line)?;
    Ok(first_line)
}

/// Read the bounded leading-line fingerprint of `path` (up to `64 KiB`) so
/// watchers and caches can detect in-place rewrites even when the new file is
/// the same length or larger than the previous offset.
pub fn read_first_line_fingerprint(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = File::open(path)?;
    read_bounded_first_line_fingerprint(file, MAX_FIRST_LINE_FINGERPRINT_BYTES)
}

fn field_cache() -> &'static Mutex<FieldCacheState> {
    static CACHE: OnceLock<Mutex<FieldCacheState>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(FieldCacheState::default()))
}

fn append_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Append a single event as one JSON line. Line-atomic; creates the file if
/// missing. Never rewrites existing content.
pub fn append_event(path: &Path, event: &Event) -> std::io::Result<()> {
    let mut ev = event.clone();
    if let crate::Kind::Message { ref mut body } = ev.kind {
        *body = crate::context_governor::ContextGovernor::govern_message(
            body,
            &crate::context_governor::GovernorConfig::default(),
        );
        *body = crate::transport_scrubber::TransportScrubber::scrub_string(body);
    }
    let mut line = serde_json::to_string(&ev)?;
    line.push('\n');
    let _guard = append_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(line.as_bytes())?;
    Ok(())
}

/// Append multiple events as JSON lines atomically.
pub fn append_events(path: &Path, events: &[Event]) -> std::io::Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let mut payload = String::new();
    for event in events {
        let mut ev = event.clone();
        if let crate::Kind::Message { ref mut body } = ev.kind {
            *body = crate::context_governor::ContextGovernor::govern_message(
                body,
                &crate::context_governor::GovernorConfig::default(),
            );
            *body = crate::transport_scrubber::TransportScrubber::scrub_string(body);
        }
        let line = serde_json::to_string(&ev)?;
        payload.push_str(&line);
        payload.push('\n');
    }
    let _guard = append_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(payload.as_bytes())?;
    Ok(())
}

/// Atomically replace the entire contents of `path` with `events` under the
/// process-wide [`append_lock`] and invalidate the incremental read cache for
/// `path`. Used by `/clear` and `/resume` so concurrent in-process readers
/// never observe a truncated empty file between clearing and seeding.
pub fn replace_events(path: &Path, events: &[Event]) -> std::io::Result<()> {
    let mut payload = String::new();
    for event in events {
        let mut ev = event.clone();
        if let crate::Kind::Message { ref mut body } = ev.kind {
            *body = crate::transport_scrubber::TransportScrubber::scrub_string(body);
        }
        let line = serde_json::to_string(&ev)?;
        payload.push_str(&line);
        payload.push('\n');
    }
    let _guard = append_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)?;
    f.write_all(payload.as_bytes())?;
    if let Ok(mut cache) = field_cache().lock() {
        cache.remove(path);
    }
    Ok(())
}

/// Read every event in order. A missing file yields an empty vec. Blank lines
/// are skipped. A line that fails to parse is skipped rather than crashing the
/// reader (append-only integrity means a torn final line can be ignored).
///
/// Uses an incremental per-path cursor cache backed by [`read_new`] so repeated
/// reads on an append-only `field.jsonl` parse only newly appended bytes ($O(1)$
/// per tick). Automatically invalidates and re-reads from byte 0 if the file is
/// truncated, deleted, or its leading line changes (e.g. `/clear` or session swap).
fn read_events_cached_with<T>(
    path: &Path,
    project: impl Fn(&[Event]) -> T,
) -> std::io::Result<T> {
    let _append_guard = append_lock().lock().unwrap_or_else(|e| e.into_inner());
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Ok(mut guard) = field_cache().lock() {
                guard.remove(path);
            }
            return Ok(project(&[]));
        }
        Err(e) => return Err(e),
    };
    let file_len = file.metadata()?.len();
    let first_line = read_bounded_first_line_fingerprint(file, MAX_FIRST_LINE_FINGERPRINT_BYTES)?;

    let cache_lookup = field_cache().lock().ok().and_then(|mut guard| {
        let valid = guard.entries.get(path).is_some_and(|entry| {
            entry.offset > 0 && entry.offset <= file_len && entry.first_line == first_line
        });
        if !valid {
            return None;
        }
        let next_tick = guard.next_tick();
        let entry = guard.entries.get_mut(path)?;
        entry.last_used = next_tick;
        if entry.offset == file_len {
            return Some(Ok(project(&entry.events)));
        }
        Some(Err(entry.offset))
    });

    if let Some(res) = cache_lookup {
        match res {
            Ok(projected) => return Ok(projected),
            Err(prev_offset) => {
                let (more, new_off) = read_new(path, prev_offset)?;
                if let Ok(mut guard) = field_cache().lock() {
                    let next_tick = guard.next_tick();
                    if let Some(entry) = guard.entries.get_mut(path) {
                        if entry.offset == prev_offset && entry.first_line == first_line {
                            if !more.is_empty() || new_off != entry.offset {
                                entry.events.extend(more);
                                entry.offset = new_off;
                            }
                            entry.last_used = next_tick;
                            return Ok(project(&entry.events));
                        }
                    }
                }
            }
        }
    }

    let (events, off) = read_new(path, 0)?;
    let result = project(&events);
    if off > 0 {
        if let Ok(mut guard) = field_cache().lock() {
            guard.insert_capped(
                path.to_path_buf(),
                CachedField {
                    offset: off,
                    first_line,
                    events,
                    last_used: 0,
                },
                MAX_FIELD_CACHE_ENTRIES,
            );
        }
    } else if let Ok(mut guard) = field_cache().lock() {
        guard.remove(path);
    }
    Ok(result)
}

pub fn read_events(path: &Path) -> std::io::Result<Vec<Event>> {
    read_events_cached_with(path, <[Event]>::to_vec)
}

/// Count complete events in `path` using the incremental [`field_cache`] cursor
/// without cloning the cached `Vec<Event>`. Returns `Ok(0)` when missing.
pub fn read_event_count(path: &Path) -> std::io::Result<usize> {
    read_events_cached_with(path, <[Event]>::len)
}

/// Incrementally read events appended after byte `offset`. Returns the newly
/// parsed events and the byte offset to pass on the next call.
///
/// Only *complete* lines (terminated by a newline at or before EOF) are
/// consumed; a torn final line — bytes written after the last newline, e.g. a
/// half-flushed append — is left unread, and the returned offset points at the
/// last newline boundary so the completed line is picked up next time. Blank
/// and un-parseable lines are skipped (same contract as [`read_events`]). A
/// missing file yields `(vec![], offset)`.
pub fn read_new(path: &Path, offset: u64) -> std::io::Result<(Vec<Event>, u64)> {
    read_new_with_warning_sink(path, offset, |msg| {
        crate::term::warn(crate::term::Source::Gluon, msg);
    })
}

fn read_new_with_warning_sink(
    path: &Path,
    offset: u64,
    on_warn: impl FnMut(&str),
) -> std::io::Result<(Vec<Event>, u64)> {
    read_new_bounded_with_warning_sink(path, offset, MAX_FIELD_LINE_BYTES, on_warn)
}

fn read_new_bounded_with_warning_sink(
    path: &Path,
    offset: u64,
    max_line_bytes: usize,
    mut on_warn: impl FnMut(&str),
) -> std::io::Result<(Vec<Event>, u64)> {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), offset)),
        Err(e) => return Err(e),
    };
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = BufReader::new(file);
    let mut out = Vec::new();
    let mut line_buf = Vec::new();
    let mut next_offset = offset;
    let line_limit = (max_line_bytes as u64).saturating_add(1);

    loop {
        line_buf.clear();
        let n = (&mut reader).take(line_limit).read_until(b'\n', &mut line_buf)?;
        if n == 0 {
            break;
        }
        let has_newline = line_buf.last() == Some(&b'\n');
        if line_buf.len() > max_line_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "ledger line in {} at byte {next_offset} exceeds {max_line_bytes} byte limit",
                    path.display()
                ),
            ));
        }
        if !has_newline {
            // Torn final line (EOF before '\n'): leave unread so the next call
            // picks it up once the writer finishes flushing the newline.
            break;
        }
        let this_offset = next_offset;
        next_offset = next_offset.saturating_add(n as u64);

        let raw_line = &line_buf[..line_buf.len() - 1];
        let text = match std::str::from_utf8(raw_line) {
            Ok(t) => t.trim(),
            Err(err) => {
                on_warn(&format!(
                    "skipping non-UTF-8 ledger line in {} at byte {this_offset}: {err}",
                    path.display()
                ));
                continue;
            }
        };
        if text.is_empty() {
            continue;
        }
        if let Ok(ev) = serde_json::from_str::<Event>(text) {
            out.push(ev);
        } else {
            for item in serde_json::Deserializer::from_str(text).into_iter::<Event>() {
                match item {
                    Ok(ev) => out.push(ev),
                    Err(err) => {
                        on_warn(&format!(
                            "skipping unparseable ledger line in {} at byte {this_offset}: {err}",
                            path.display()
                        ));
                        break;
                    }
                }
            }
        }
    }
    Ok((out, next_offset))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Actor, Kind, QuarkId, QuarkState};
    use tempfile::tempdir;

    #[test]
    fn append_then_read_preserves_order() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");

        let e1 = Event::new(Actor::Human, Some(QuarkId::new("claude")), Kind::Message { body: "one".into() });
        let e2 = Event::new(Actor::Quark(QuarkId::new("claude")), None, Kind::Status { state: QuarkState::Ground });
        append_event(&path, &e1).unwrap();
        append_event(&path, &e2).unwrap();

        let events = read_events(&path).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], e1);
        assert_eq!(events[1], e2);
    }

    #[test]
    fn missing_file_reads_empty() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nope.jsonl");
        assert_eq!(read_events(&path).unwrap().len(), 0);
    }

    #[test]
    fn unknown_kind_line_survives_read() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");
        std::fs::write(
            &path,
            "{\"v\":2,\"id\":\"01ARZ3NDEKTSV4RRFFQ69G5FAV\",\"ts\":\"2026-07-10T14:00:00Z\",\"from\":\"gluon\",\"to\":null,\"kind\":\"future_thing\",\"x\":1}\n",
        )
        .unwrap();
        let events = read_events(&path).unwrap();
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0].kind, Kind::Unknown { .. }));
    }

    #[test]
    fn torn_line_is_skipped() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");
        std::fs::write(&path, "{not valid json\n").unwrap();
        assert_eq!(read_events(&path).unwrap().len(), 0);
    }

    #[test]
    fn read_new_reads_only_appended_events() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");

        let e1 = Event::new(Actor::Human, Some(QuarkId::new("claude")), Kind::Message { body: "one".into() });
        append_event(&path, &e1).unwrap();

        // First read from offset 0 sees e1.
        let (batch1, off1) = read_new(&path, 0).unwrap();
        assert_eq!(batch1, vec![e1.clone()]);
        assert_eq!(off1, std::fs::metadata(&path).unwrap().len());

        // Nothing new yet.
        let (batch_empty, off_same) = read_new(&path, off1).unwrap();
        assert!(batch_empty.is_empty());
        assert_eq!(off_same, off1);

        // Append e2; only e2 comes back.
        let e2 = Event::new(Actor::Quark(QuarkId::new("claude")), None, Kind::Status { state: QuarkState::Ground });
        append_event(&path, &e2).unwrap();
        let (batch2, off2) = read_new(&path, off1).unwrap();
        assert_eq!(batch2, vec![e2]);
        assert_eq!(off2, std::fs::metadata(&path).unwrap().len());
    }

    #[test]
    fn read_new_missing_file_is_empty() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nope.jsonl");
        let (batch, off) = read_new(&path, 0).unwrap();
        assert!(batch.is_empty());
        assert_eq!(off, 0);
    }

    #[test]
    fn read_new_does_not_consume_a_torn_final_line() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");

        // A complete line followed by a torn (newline-less) partial line.
        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "done".into() });
        let complete = serde_json::to_string(&e1).unwrap();
        std::fs::write(&path, format!("{complete}\n{{\"partial\": ")).unwrap();

        let (batch, off) = read_new(&path, 0).unwrap();
        assert_eq!(batch, vec![e1.clone()]);
        // Offset stops at the newline after the complete line, NOT at EOF.
        assert_eq!(off, (complete.len() + 1) as u64);

        // Completing the torn line makes it readable on the next call.
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "more".into() });
        std::fs::write(&path, format!("{complete}\n{}\n", serde_json::to_string(&e2).unwrap())).unwrap();
        let (batch2, _off2) = read_new(&path, off).unwrap();
        assert_eq!(batch2, vec![e2]);
    }

    #[test]
    fn read_new_skips_blank_and_unparseable_lines() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");
        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "ok".into() });
        let good = serde_json::to_string(&e1).unwrap();
        // blank line, garbage line, then a good line — all newline-terminated.
        std::fs::write(&path, format!("\n{{bad json\n{good}\n")).unwrap();
        let (batch, off) = read_new(&path, 0).unwrap();
        assert_eq!(batch, vec![e1]);
        assert_eq!(off, std::fs::metadata(&path).unwrap().len());
    }

    #[test]
    fn read_events_incremental_cache_handles_append_and_truncate() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");

        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "first".into() });
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "second".into() });
        append_event(&path, &e1).unwrap();
        assert_eq!(read_events(&path).unwrap(), vec![e1.clone()]);

        append_event(&path, &e2).unwrap();
        assert_eq!(read_events(&path).unwrap(), vec![e1.clone(), e2.clone()]);

        // Truncating and replacing with a new session invalidates the cache.
        let e3 = Event::new(Actor::Human, None, Kind::Message { body: "fresh".into() });
        std::fs::write(&path, "").unwrap();
        assert!(read_events(&path).unwrap().is_empty());
        append_event(&path, &e3).unwrap();
        assert_eq!(read_events(&path).unwrap(), vec![e3]);
    }

    #[test]
    fn read_new_recovers_concatenated_events_on_same_line() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");

        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "@team Let's debate: topic".into() });
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "```\nfenced quote\n```".into() });
        let raw = format!(
            "{}{}\n\n",
            serde_json::to_string(&e1).unwrap(),
            serde_json::to_string(&e2).unwrap()
        );
        std::fs::write(&path, raw).unwrap();

        let events = read_events(&path).unwrap();
        assert_eq!(events, vec![e1, e2]);
    }

    #[test]
    fn concurrent_append_event_never_interleaves_lines() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");

        std::thread::scope(|s| {
            for t in 0..8 {
                let p = path.clone();
                s.spawn(move || {
                    for i in 0..25 {
                        let ev = Event::new(
                            Actor::Human,
                            None,
                            Kind::Message {
                                body: format!("thread-{t}-msg-{i}"),
                            },
                        );
                        append_event(&p, &ev).unwrap();
                    }
                });
            }
        });

        let events = read_events(&path).unwrap();
        assert_eq!(events.len(), 200);
    }

    #[test]
    fn append_event_preserves_long_commands_and_brainstorm_messages_verbatim() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");

        let mut body = String::from("### `/commands` & `/team-brainstorm` Output\n\n");
        for i in 1..=80 {
            body.push_str(&format!(
                "- `/command-{i}` — Interactive Task-DAG Drag-and-Drop Visualizer and Task-Dependency feature #{i}\n"
            ));
        }
        assert!(body.len() > 4096);

        let ev = Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: body.clone(),
            },
        );
        append_event(&path, &ev).unwrap();

        let events = read_events(&path).unwrap();
        assert_eq!(events.len(), 1);
        if let Kind::Message { body: read_body } = &events[0].kind {
            assert!(!read_body.contains("ContextGovernor: omitted"));
            assert!(!read_body.contains("[REDACTED_SECRET]"));
            assert_eq!(read_body, &body);
        } else {
            panic!("expected Kind::Message");
        }
    }

    #[test]
    fn replace_events_atomically_replaces_field_and_invalidates_cache() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");

        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "before-1".into() });
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "before-2".into() });
        append_events(&path, &[e1.clone(), e2.clone()]).unwrap();
        assert_eq!(read_events(&path).unwrap(), vec![e1, e2]);

        let post1 = Event::new(
            Actor::Human,
            None,
            Kind::Command {
                cmd: "/clear".into(),
                exit: 0,
                out_summary: "Session reset".into(),
            },
        );
        let post2 = Event::new(Actor::Human, None, Kind::ModeSet { mode: crate::Mode::Bypass });
        replace_events(&path, &[post1.clone(), post2.clone()]).unwrap();

        let after = read_events(&path).unwrap();
        assert_eq!(after, vec![post1, post2]);
    }

    #[test]
    fn read_new_warns_on_unparseable_and_non_utf8_lines_while_skipping() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("field.jsonl");
        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "first".into() });
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "second".into() });
        let mut raw = Vec::new();
        raw.extend_from_slice(serde_json::to_string(&e1).unwrap().as_bytes());
        raw.push(b'\n');
        raw.extend_from_slice(b"{corrupt json\n");
        raw.extend_from_slice(&[0xff, 0xfe, b'\n']);
        raw.extend_from_slice(serde_json::to_string(&e2).unwrap().as_bytes());
        raw.push(b'\n');
        std::fs::write(&path, &raw).unwrap();

        let mut warnings = Vec::new();
        let (events, off) = read_new_with_warning_sink(&path, 0, |msg| {
            warnings.push(msg.to_string());
        })
        .unwrap();

        assert_eq!(events, vec![e1, e2]);
        assert_eq!(off, raw.len() as u64);
        assert_eq!(warnings.len(), 2, "expected 2 warnings, got: {warnings:?}");
        assert!(
            warnings[0].contains("unparseable ledger line") && warnings[0].contains("field.jsonl"),
            "unexpected json warning: {}",
            warnings[0]
        );
        assert!(
            warnings[1].contains("non-UTF-8 ledger line") && warnings[1].contains("field.jsonl"),
            "unexpected utf-8 warning: {}",
            warnings[1]
        );

        // Concatenated valid JSON objects on one line must recover with zero warnings.
        let concat_path = dir.path().join("concat.jsonl");
        let e3 = Event::new(Actor::Human, None, Kind::Message { body: "a".into() });
        let e4 = Event::new(Actor::Human, None, Kind::Message { body: "b".into() });
        std::fs::write(
            &concat_path,
            format!(
                "{}{}\n",
                serde_json::to_string(&e3).unwrap(),
                serde_json::to_string(&e4).unwrap()
            ),
        )
        .unwrap();
        let mut concat_warnings = Vec::new();
        let (concat_events, _) = read_new_with_warning_sink(&concat_path, 0, |msg| {
            concat_warnings.push(msg.to_string());
        })
        .unwrap();
        assert_eq!(concat_events, vec![e3, e4]);
        assert!(
            concat_warnings.is_empty(),
            "valid concatenated events must not warn: {concat_warnings:?}"
        );
    }

    #[test]
    fn first_line_fingerprint_is_bounded_and_tolerates_non_utf8_first_line() {
        let dir = tempdir().unwrap();
        let big_path = dir.path().join("big_first_line.jsonl");
        std::fs::write(&big_path, vec![b'a'; 1024]).unwrap();
        let fp = read_bounded_first_line_fingerprint(File::open(&big_path).unwrap(), 64).unwrap();
        assert_eq!(fp.len(), 64, "fingerprint read must cap at max_bytes");

        // Non-UTF-8 corrupt first line must not crash read_events; subsequent valid events load.
        let path = dir.path().join("corrupt_first.jsonl");
        let valid = Event::new(Actor::Human, None, Kind::Message { body: "survives".into() });
        let mut raw = vec![0xff, 0xfe, b'\n'];
        raw.extend_from_slice(serde_json::to_string(&valid).unwrap().as_bytes());
        raw.push(b'\n');
        std::fs::write(&path, &raw).unwrap();

        let events = read_events(&path).unwrap();
        assert_eq!(events, vec![valid.clone()]);
        // Second call hits the cache cleanly with matching bounded byte fingerprint.
        let cached = read_events(&path).unwrap();
        assert_eq!(cached, vec![valid]);
    }

    #[test]
    fn read_new_streaming_handles_torn_lines_crlf_exact_cap_and_oversized_rejection() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("stream.jsonl");
        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "one".into() });
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "two".into() });
        let line1 = format!("{}\r\n", serde_json::to_string(&e1).unwrap());
        let line2 = format!("{}\n", serde_json::to_string(&e2).unwrap());

        // Write line1 + partial torn prefix of line2.
        let split_at = line2.len() / 2;
        std::fs::write(&path, format!("{line1}{}", &line2[..split_at])).unwrap();

        // Exact line cap accepts line1 and stops before the torn tail without advancing past line1.
        let exact_cap = line1.len().max(line2.len());
        let (evs1, off1) =
            read_new_bounded_with_warning_sink(&path, 0, exact_cap, |_| {}).unwrap();
        assert_eq!(evs1, vec![e1]);
        assert_eq!(off1, line1.len() as u64);

        // Complete the torn line2 and resume from off1.
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(line2[split_at..].as_bytes()).unwrap();
        let (evs2, off2) =
            read_new_bounded_with_warning_sink(&path, off1, exact_cap, |_| {}).unwrap();
        assert_eq!(evs2, vec![e2]);
        assert_eq!(off2, (line1.len() + line2.len()) as u64);

        // A single line exceeding max_line_bytes returns InvalidData instead of unbounded allocation.
        let oversize_path = dir.path().join("oversize.jsonl");
        std::fs::write(&oversize_path, format!("{}\n", "x".repeat(200))).unwrap();
        let err = read_new_bounded_with_warning_sink(&oversize_path, 0, 128, |_| {})
            .expect_err("oversized ledger line must return InvalidData");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("exceeds 128 byte limit"));
    }

    #[test]
    fn read_event_count_tracks_appends_truncations_and_errors() {
        let dir = tempdir().unwrap();
        let missing = dir.path().join("missing.jsonl");
        assert_eq!(read_event_count(&missing).unwrap(), 0);

        let path = dir.path().join("count.jsonl");
        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "one".into() });
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "two".into() });
        append_event(&path, &e1).unwrap();
        assert_eq!(read_event_count(&path).unwrap(), 1);
        append_event(&path, &e2).unwrap();
        assert_eq!(read_event_count(&path).unwrap(), 2);
        assert_eq!(read_event_count(&path).unwrap(), 2);

        replace_events(&path, &[e1]).unwrap();
        assert_eq!(read_event_count(&path).unwrap(), 1);

        let dir_path = dir.path().join("subdir");
        std::fs::create_dir(&dir_path).unwrap();
        assert!(read_event_count(&dir_path).is_err());
    }

    #[test]
    fn field_cache_state_evicts_least_recently_used_entries() {
        let mut cache = FieldCacheState::default();
        for i in 0..4 {
            cache.insert_capped(
                PathBuf::from(format!("field-{i}.jsonl")),
                CachedField {
                    offset: i as u64 + 1,
                    first_line: vec![i as u8],
                    events: Vec::new(),
                    last_used: 0,
                },
                3,
            );
        }
        assert_eq!(cache.entries.len(), 3);
        assert!(!cache.entries.contains_key(Path::new("field-0.jsonl")));
        assert!(cache.entries.contains_key(Path::new("field-1.jsonl")));
        assert!(cache.entries.contains_key(Path::new("field-2.jsonl")));
        assert!(cache.entries.contains_key(Path::new("field-3.jsonl")));
    }
}

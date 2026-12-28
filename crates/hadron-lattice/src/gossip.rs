//! Quark Cross-Worktree Gossip Bus (Capability #3).
//!
//! Broadcasts file touches, locks, and collision warnings across active quarks.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Maximum byte length accepted for a single NDJSON line in `gossip/bus.ndjson`.
pub const MAX_GOSSIP_LINE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GossipPayload {
    FileTouch {
        path: String,
        is_edit: bool,
    },
    FileLock {
        path: String,
        reason: String,
    },
    Heartbeat {
        status: String,
    },
    CollisionWarning {
        path: String,
        quarks: Vec<String>,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GossipMessage {
    pub quark: String,
    pub timestamp: DateTime<Utc>,
    pub payload: GossipPayload,
}

#[derive(Debug, Clone)]
pub struct GossipBus {
    bus_file: PathBuf,
    touch_history: Arc<Mutex<HashMap<String, Vec<(String, DateTime<Utc>, bool)>>>>,
}

impl GossipBus {
    /// Initializes GossipBus with backing file under `<hadron_dir>/gossip/bus.ndjson`.
    pub fn new(hadron_dir: &Path) -> io::Result<Self> {
        let dir = hadron_dir.join("gossip");
        fs::create_dir_all(&dir)?;
        let bus_file = dir.join("bus.ndjson");
        Ok(Self {
            bus_file,
            touch_history: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Appends a message to the gossip log with a single `write_all` call.
    pub fn publish(&self, msg: &GossipMessage) -> io::Result<()> {
        let mut line = serde_json::to_string(msg)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.bus_file)?;
        file.write_all(line.as_bytes())?;
        Ok(())
    }

    /// Reads all gossip messages from the start or after a given line offset.
    pub fn read_messages(&self, start_offset: usize) -> io::Result<(Vec<GossipMessage>, usize)> {
        let file = match fs::File::open(&self.bus_file) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
            Err(err) => return Err(err),
        };

        let mut reader = BufReader::new(file);
        let mut line_buf = Vec::new();
        let mut messages = Vec::new();
        let mut count = 0;
        let mut ix = 0usize;

        while let Some(truncated) =
            read_bounded_line(&mut reader, MAX_GOSSIP_LINE_BYTES, &mut line_buf)?
        {
            count = ix + 1;
            if ix >= start_offset && !truncated {
                if let Ok(text) = std::str::from_utf8(&line_buf) {
                    if let Ok(msg) = serde_json::from_str::<GossipMessage>(text) {
                        messages.push(msg);
                    }
                }
            }
            ix += 1;
        }

        Ok((messages, count))
    }

    /// Broadcasts a file touch and returns a collision warning if multiple quarks are editing concurrently.
    pub fn publish_touch(
        &self,
        quark: &str,
        path: &str,
        is_edit: bool,
        window_secs: i64,
    ) -> io::Result<Option<GossipMessage>> {
        let now = Utc::now();
        let mut hist = self.touch_history.lock().unwrap_or_else(|e| e.into_inner());
        let entries = hist.entry(path.to_string()).or_default();

        // Prune older than window_secs
        entries.retain(|(_, ts, _)| *ts >= now - Duration::seconds(window_secs));

        let mut warning = None;
        if is_edit {
            let other_quarks: Vec<String> = entries
                .iter()
                .filter(|(q, _, other_edit)| q != quark && *other_edit)
                .map(|(q, _, _)| q.clone())
                .collect();

            if !other_quarks.is_empty() {
                let mut involved = other_quarks;
                involved.push(quark.to_string());
                involved.sort();
                involved.dedup();

                let warn_msg = GossipMessage {
                    quark: "gluon".to_string(),
                    timestamp: now,
                    payload: GossipPayload::CollisionWarning {
                        path: path.to_string(),
                        quarks: involved.clone(),
                        message: format!(
                            "Collision warning: quarks {:?} are concurrently editing '{}'",
                            involved, path
                        ),
                    },
                };
                self.publish(&warn_msg)?;
                warning = Some(warn_msg);
            }
        }

        entries.push((quark.to_string(), now, is_edit));

        let msg = GossipMessage {
            quark: quark.to_string(),
            timestamp: now,
            payload: GossipPayload::FileTouch {
                path: path.to_string(),
                is_edit,
            },
        };
        self.publish(&msg)?;

        Ok(warning)
    }
}

/// Reads a single `\n`-delimited line bounded to `max_bytes`.
///
/// Returns `Ok(None)` at EOF, `Ok(Some(false))` for a complete line stored in `buf`
/// (without trailing `\r`/`\n`), and `Ok(Some(true))` when the line exceeded `max_bytes`
/// (draining the remainder through `\n` or EOF so the next call aligns on a record boundary).
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
    buf: &mut Vec<u8>,
) -> io::Result<Option<bool>> {
    buf.clear();
    // Allow up to `max_bytes + 2` so an exact-length line ending in `\r\n` is accepted intact.
    let limit = (max_bytes as u64).saturating_add(2);
    let n = reader.by_ref().take(limit).read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(None);
    }

    if buf.ends_with(b"\n") {
        buf.pop();
        if buf.ends_with(b"\r") {
            buf.pop();
        }
        if buf.len() > max_bytes {
            buf.truncate(max_bytes);
            return Ok(Some(true));
        }
        return Ok(Some(false));
    }

    if buf.len() > max_bytes {
        buf.truncate(max_bytes);
        drain_until_newline(reader)?;
        return Ok(Some(true));
    }

    Ok(Some(false))
}

fn drain_until_newline<R: BufRead>(reader: &mut R) -> io::Result<()> {
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok(());
        }
        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            reader.consume(pos + 1);
            return Ok(());
        }
        let len = chunk.len();
        reader.consume(len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_gossip_bus_touch_and_collision_detection() {
        let tmp = tempdir().unwrap();
        let bus = GossipBus::new(tmp.path()).unwrap();

        // 1. Quark A edits file.rs -> No collision
        let warn1 = bus.publish_touch("quark-a", "src/lib.rs", true, 60).unwrap();
        assert!(warn1.is_none());

        // 2. Quark B reads file.rs -> No collision
        let warn2 = bus.publish_touch("quark-b", "src/lib.rs", false, 60).unwrap();
        assert!(warn2.is_none());

        // 3. Quark B edits file.rs -> Collision triggered!
        let warn3 = bus.publish_touch("quark-b", "src/lib.rs", true, 60).unwrap();
        assert!(warn3.is_some());
        let warn = warn3.unwrap();
        match warn.payload {
            GossipPayload::CollisionWarning { quarks, path, .. } => {
                assert_eq!(path, "src/lib.rs");
                assert_eq!(quarks, vec!["quark-a", "quark-b"]);
            }
            _ => panic!("Expected collision warning"),
        }

        // 4. Read messages
        let (msgs, count) = bus.read_messages(0).unwrap();
        assert_eq!(msgs.len(), 4); // touch-a, touch-b-read, collision-warn, touch-b-edit
        assert_eq!(count, 4);
    }

    #[test]
    fn test_gossip_bus_missing_file_returns_empty_and_dir_errors() {
        let tmp = tempdir().unwrap();
        let bus = GossipBus::new(tmp.path()).unwrap();
        assert_eq!(bus.read_messages(0).unwrap(), (Vec::new(), 0));

        // Replacing bus.ndjson with a directory must surface an error rather than
        // masquerading as an empty bus via an `is_file()` pre-check.
        fs::create_dir_all(&bus.bus_file).unwrap();
        assert!(bus.read_messages(0).is_err());
    }

    #[test]
    fn test_gossip_bus_publish_writes_single_newline_terminated_record() {
        let tmp = tempdir().unwrap();
        let bus = GossipBus::new(tmp.path()).unwrap();
        let msg = GossipMessage {
            quark: "alpha".to_string(),
            timestamp: Utc::now(),
            payload: GossipPayload::Heartbeat {
                status: "ok".to_string(),
            },
        };
        bus.publish(&msg).unwrap();

        let raw = hadron_lattice_read_bus(&bus.bus_file);
        assert!(raw.ends_with('\n'), "published line must end with newline");
        assert_eq!(raw.lines().count(), 1);
        let parsed: GossipMessage = serde_json::from_str(raw.trim_end()).unwrap();
        assert_eq!(parsed, msg);
    }

    fn hadron_lattice_read_bus(path: &Path) -> String {
        crate::json_store::read_bounded_utf8(path, 2 * MAX_GOSSIP_LINE_BYTES).unwrap()
    }

    #[test]
    fn test_gossip_bus_skips_oversized_line_and_reads_following_record() {
        let tmp = tempdir().unwrap();
        let bus = GossipBus::new(tmp.path()).unwrap();

        let msg1 = GossipMessage {
            quark: "first".to_string(),
            timestamp: Utc::now(),
            payload: GossipPayload::Heartbeat {
                status: "before".to_string(),
            },
        };
        let msg2 = GossipMessage {
            quark: "second".to_string(),
            timestamp: Utc::now(),
            payload: GossipPayload::Heartbeat {
                status: "after".to_string(),
            },
        };

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&bus.bus_file)
            .unwrap();
        let mut line1 = serde_json::to_string(&msg1).unwrap();
        line1.push('\n');
        file.write_all(line1.as_bytes()).unwrap();
        let oversized = vec![b'x'; MAX_GOSSIP_LINE_BYTES + 4096];
        file.write_all(&oversized).unwrap();
        file.write_all(b"\n").unwrap();
        let mut line2 = serde_json::to_string(&msg2).unwrap();
        line2.push('\n');
        file.write_all(line2.as_bytes()).unwrap();
        drop(file);

        let (msgs, count) = bus.read_messages(0).unwrap();
        assert_eq!(count, 3, "count must include the skipped oversized line");
        assert_eq!(msgs, vec![msg1, msg2.clone()]);

        let (tail, tail_count) = bus.read_messages(2).unwrap();
        assert_eq!(tail_count, 3);
        assert_eq!(tail, vec![msg2]);
    }

    #[test]
    fn test_read_bounded_line_edges() {
        let data = b"exact\r\nabcdefgh\n1234\r\r\n123456\nlast";
        let mut reader = BufReader::with_capacity(3, &data[..]);
        let mut buf = Vec::new();

        assert_eq!(read_bounded_line(&mut reader, 5, &mut buf).unwrap(), Some(false));
        assert_eq!(buf, b"exact");

        assert_eq!(read_bounded_line(&mut reader, 5, &mut buf).unwrap(), Some(true));
        assert_eq!(buf, b"abcde");

        assert_eq!(read_bounded_line(&mut reader, 5, &mut buf).unwrap(), Some(false));
        assert_eq!(buf, b"1234\r");

        assert_eq!(read_bounded_line(&mut reader, 5, &mut buf).unwrap(), Some(true));
        assert_eq!(buf, b"12345");

        assert_eq!(read_bounded_line(&mut reader, 5, &mut buf).unwrap(), Some(false));
        assert_eq!(buf, b"last");

        assert_eq!(read_bounded_line(&mut reader, 5, &mut buf).unwrap(), None);
    }
}

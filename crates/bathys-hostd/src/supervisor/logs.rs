// SPDX-License-Identifier: GPL-2.0-or-later
//! Per-plugin logs (§5.2 `log`, §8.2 `plugin.logs`).
//!
//! Every plugin has a log file `state/logs/<id>.log`, capped at 1 MiB with one rotation
//! ([`crate::util::logfile::RotatingFile`], so at most 2 MiB per plugin), written as one JSON
//! [`LogEntry`] per line, and an in-memory ring of the most recent [`RING_CAPACITY`] entries that
//! `plugin.logs` answers from. The ring is seeded from the files on the first read, so lines from
//! earlier hostd runs are visible too.
//!
//! Plugin lines (`log` messages, `console.*`) are limited to [`LOG_LINES_PER_SECOND`] per plugin
//! and second; the rest are dropped and one `n lines dropped` line is recorded once the second is
//! over. Each `msg` is cut to [`MAX_LOG_MSG_BYTES`]. Host lines about the plugin (protocol errors,
//! timeouts, crashes) are not rate limited. Nothing here ever sees broker params or results: the
//! supervisor writes only the plugin's own `log` text and host-written diagnostics (§4).

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use tokio::time::{Duration, Instant};

use bathys_proto::api::LogEntry;
use bathys_proto::paths::Paths;
use bathys_proto::rpc::{LogLevel, LOG_LINES_PER_SECOND, MAX_LOG_FILE_BYTES, MAX_LOG_MSG_BYTES};

use crate::types::PluginId;
use crate::util::logfile::RotatingFile;

/// Entries kept in memory per plugin (and the most `plugin.logs` returns).
pub const RING_CAPACITY: usize = 2000;
/// `plugin.logs` without `lines`.
pub const DEFAULT_TAIL: usize = 200;

/// Cut `msg` to at most `max` bytes on a character boundary.
pub fn cut(msg: &str, max: usize) -> &str {
    if msg.len() <= max {
        return msg;
    }
    let mut end = max;
    while !msg.is_char_boundary(end) {
        end -= 1;
    }
    &msg[..end]
}

#[derive(Debug)]
struct Book {
    file: Option<RotatingFile>,
    file_failed: bool,
    ring: VecDeque<LogEntry>,
    loaded: bool,
    window_start: Option<Instant>,
    in_window: u32,
    dropped: u64,
}

impl Book {
    fn new() -> Book {
        Book {
            file: None,
            file_failed: false,
            ring: VecDeque::new(),
            loaded: false,
            window_start: None,
            in_window: 0,
            dropped: 0,
        }
    }
}

/// The log books of every plugin.
#[derive(Debug)]
pub struct PluginLogs {
    paths: Paths,
    books: Mutex<HashMap<PluginId, Book>>,
}

impl PluginLogs {
    /// Logs under `paths.logs_dir()`.
    pub fn new(paths: Paths) -> PluginLogs {
        PluginLogs { paths, books: Mutex::new(HashMap::new()) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PluginId, Book>> {
        self.books.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn file_path(&self, plugin: &PluginId) -> PathBuf {
        self.paths.plugin_log_file(plugin)
    }

    /// A line the plugin wrote (`log` message): rate limited and cut.
    pub fn plugin_line(&self, plugin: &PluginId, level: LogLevel, msg: &str, now_ms: u64) {
        let now = Instant::now();
        let mut books = self.lock();
        let book = books.entry(plugin.clone()).or_insert_with(Book::new);
        let expired = book.window_start.is_none_or(|s| now.duration_since(s) >= Duration::from_secs(1));
        if expired {
            self.flush_dropped(plugin, book, now_ms);
            book.window_start = Some(now);
            book.in_window = 0;
        }
        if book.in_window >= LOG_LINES_PER_SECOND {
            book.dropped += 1;
            return;
        }
        book.in_window += 1;
        self.append(plugin, book, LogEntry { ts: now_ms, level, msg: cut(msg, MAX_LOG_MSG_BYTES).to_owned() });
    }

    /// A line hostd writes about the plugin (not rate limited; cut like plugin lines).
    pub fn host_line(&self, plugin: &PluginId, level: LogLevel, msg: &str, now_ms: u64) {
        let mut books = self.lock();
        let book = books.entry(plugin.clone()).or_insert_with(Book::new);
        self.append(plugin, book, LogEntry { ts: now_ms, level, msg: cut(msg, MAX_LOG_MSG_BYTES).to_owned() });
    }

    /// Record the pending "n lines dropped" line now (a sandbox run ended).
    pub fn flush(&self, plugin: &PluginId, now_ms: u64) {
        let mut books = self.lock();
        if let Some(book) = books.get_mut(plugin) {
            self.flush_dropped(plugin, book, now_ms);
        }
    }

    fn flush_dropped(&self, plugin: &PluginId, book: &mut Book, now_ms: u64) {
        if book.dropped > 0 {
            let n = std::mem::take(&mut book.dropped);
            let msg = format!("{n} log lines dropped (at most {LOG_LINES_PER_SECOND} per second)");
            self.append(plugin, book, LogEntry { ts: now_ms, level: LogLevel::Warn, msg });
        }
    }

    fn append(&self, plugin: &PluginId, book: &mut Book, entry: LogEntry) {
        if book.file.is_none() && !book.file_failed {
            match RotatingFile::open(self.file_path(plugin), MAX_LOG_FILE_BYTES) {
                Ok(f) => book.file = Some(f),
                Err(e) => {
                    book.file_failed = true;
                    tracing::warn!(plugin = %plugin, error = %e, "cannot open the plugin's log file");
                }
            }
        }
        if let Some(f) = book.file.as_mut() {
            if let Ok(mut line) = serde_json::to_vec(&entry) {
                line.push(b'\n');
                if let Err(e) = f.write_all(&line) {
                    tracing::warn!(plugin = %plugin, error = %e, "cannot write the plugin's log file");
                    book.file = None;
                    book.file_failed = true;
                }
            }
        }
        book.ring.push_back(entry);
        while book.ring.len() > RING_CAPACITY {
            book.ring.pop_front();
        }
    }

    /// The most recent `lines` entries (default [`DEFAULT_TAIL`], at most [`RING_CAPACITY`]),
    /// oldest first. A rate-limit window that has ended with lines dropped is recorded first
    /// (its note gets `now_ms`, wall-clock Unix ms).
    pub fn tail(&self, plugin: &PluginId, lines: Option<u32>, now_ms: u64) -> Vec<LogEntry> {
        let n = lines.map_or(DEFAULT_TAIL, |n| n as usize).min(RING_CAPACITY);
        let mut books = self.lock();
        let book = books.entry(plugin.clone()).or_insert_with(Book::new);
        if !book.loaded {
            book.loaded = true;
            if let Some(from_disk) = self.read_files(plugin) {
                book.ring = from_disk;
            }
        }
        // A window that ended with lines dropped is reported now, not only when the plugin
        // writes again or its run ends: a flood followed by silence still says what was lost.
        let ended = book.window_start.is_some_and(|s| Instant::now().duration_since(s) >= Duration::from_secs(1));
        if ended && book.dropped > 0 {
            self.flush_dropped(plugin, book, now_ms);
        }
        let skip = book.ring.len().saturating_sub(n);
        book.ring.iter().skip(skip).cloned().collect()
    }

    /// Forget the plugin's log: its book and both files (`plugin.uninstall` with `purge`).
    pub fn remove(&self, plugin: &PluginId) -> std::io::Result<()> {
        let mut books = self.lock();
        books.remove(plugin);
        self.files(plugin).iter().try_for_each(|p| crate::registry::data::remove_tree(p))
    }

    /// `<id>.log.1` and `<id>.log`.
    fn files(&self, plugin: &PluginId) -> [PathBuf; 2] {
        let path = self.file_path(plugin);
        let mut rotated = path.clone().into_os_string();
        rotated.push(".1");
        [PathBuf::from(rotated), path]
    }

    /// The tail of `<id>.log.1` followed by `<id>.log`, or `None` when neither can be read.
    fn read_files(&self, plugin: &PluginId) -> Option<VecDeque<LogEntry>> {
        let mut out = VecDeque::new();
        let mut any = false;
        for p in self.files(plugin) {
            // A file of ours is at most the cap; allow some slack for a line cut at rotation.
            let Ok(bytes) = crate::util::fs::read_limited(&p, MAX_LOG_FILE_BYTES + 64 * 1024) else { continue };
            any = true;
            for line in bytes.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
                if let Ok(e) = serde_json::from_slice::<LogEntry>(line) {
                    out.push_back(e);
                    if out.len() > RING_CAPACITY {
                        out.pop_front();
                    }
                }
            }
        }
        any.then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> PluginId {
        PluginId::new("io.example.logs.test").unwrap()
    }

    #[test]
    fn cut_respects_char_boundaries() {
        assert_eq!(cut("abc", 10), "abc");
        assert_eq!(cut("aé", 2), "a");
        assert_eq!(cut("éé", 3), "é");
    }

    #[tokio::test(start_paused = true)]
    async fn rate_limit_drops_and_reports() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        std::fs::create_dir_all(paths.logs_dir()).unwrap();
        let logs = PluginLogs::new(paths.clone());
        for i in 0..80 {
            logs.plugin_line(&id(), LogLevel::Info, &format!("line {i}"), 1);
        }
        assert_eq!(logs.tail(&id(), Some(1000), 9).len(), LOG_LINES_PER_SECOND as usize);
        tokio::time::advance(Duration::from_millis(1001)).await;
        logs.plugin_line(&id(), LogLevel::Info, "after", 2);
        let t = logs.tail(&id(), Some(1000), 9);
        assert_eq!(t.len(), 52);
        assert_eq!(t[50].msg, "30 log lines dropped (at most 50 per second)");
        assert_eq!(t[50].level, LogLevel::Warn);
        assert_eq!(t[51].msg, "after");
        // A flood followed by silence: the note appears once the window is over.
        tokio::time::advance(Duration::from_millis(1001)).await;
        for i in 0..60 {
            logs.plugin_line(&id(), LogLevel::Info, &format!("again {i}"), 4);
        }
        assert!(!logs.tail(&id(), Some(1000), 9).iter().any(|e| e.msg.starts_with("10 log lines")));
        tokio::time::advance(Duration::from_millis(1001)).await;
        let t = logs.tail(&id(), Some(1000), 9);
        assert_eq!(t.last().unwrap().msg, "10 log lines dropped (at most 50 per second)");
        let t = logs.tail(&id(), Some(1000), 9);
        assert_eq!(t.iter().filter(|e| e.msg.starts_with("10 log lines")).count(), 1, "recorded once");
        // Host lines are never rate limited, and messages are cut to 4 KiB.
        for _ in 0..100 {
            logs.host_line(&id(), LogLevel::Error, "protocol error", 3);
        }
        logs.host_line(&id(), LogLevel::Error, &"x".repeat(10_000), 3);
        let t = logs.tail(&id(), Some(1000), 9);
        assert_eq!(t.len(), 52 + 50 + 1 + 101);
        assert_eq!(t.last().unwrap().msg.len(), MAX_LOG_MSG_BYTES);
        // A fresh book reads the file back (a restarted hostd).
        let again = PluginLogs::new(paths);
        let t2 = again.tail(&id(), Some(5), 9);
        assert_eq!(t2.len(), 5);
        assert_eq!(t2.last().unwrap().msg.len(), MAX_LOG_MSG_BYTES);
        assert_eq!(again.tail(&id(), None, 9).len(), DEFAULT_TAIL.min(52 + 50 + 1 + 101));
    }

    #[tokio::test]
    async fn file_rotates_at_the_cap() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        std::fs::create_dir_all(paths.logs_dir()).unwrap();
        let logs = PluginLogs::new(paths.clone());
        let line = "y".repeat(4000);
        for _ in 0..600 {
            logs.host_line(&id(), LogLevel::Info, &line, 1);
        }
        let main = std::fs::metadata(paths.plugin_log_file(&id())).unwrap().len();
        let mut rotated = paths.plugin_log_file(&id()).into_os_string();
        rotated.push(".1");
        let old = std::fs::metadata(PathBuf::from(rotated)).unwrap().len();
        assert!(main <= MAX_LOG_FILE_BYTES && old <= MAX_LOG_FILE_BYTES, "{main} {old}");
    }
}

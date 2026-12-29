//! Read only known transcript layouts. Never follow paths supplied inside a transcript.
use crate::i18n::tr;
use crate::{Message, Session, Sink};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::{
    collections::HashSet,
    fs::{self, File, Metadata},
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
};

mod database;
mod segments;
#[cfg(test)]
mod tests;
mod text;

pub const LAYOUTS: &[(&str, &[&str])] = &[
    (
        "codex",
        &[
            ".codex/sessions/*/*/*/rollout-*.jsonl*",
            ".codex/sessions/rollout-*.jsonl*",
            ".codex/archived_sessions/rollout-*.jsonl*",
        ],
    ),
    ("claude", &[".claude/projects/*/*.jsonl"]),
    ("gemini", &[".gemini/tmp/*/chats/session-*.json*"]),
    (
        "cursor",
        &[
            ".cursor/projects/*/agent-transcripts/*/*.jsonl",
            ".cursor/projects/*/agent-transcripts/*.jsonl",
            ".cursor/chats/*/*/store.db",
            "AppData/Roaming/Cursor/User/globalStorage/state.vscdb",
            "Library/Application Support/Cursor/User/globalStorage/state.vscdb",
            ".config/Cursor/User/globalStorage/state.vscdb",
        ],
    ),
    ("opencode", &[".local/share/opencode/opencode.db"]),
];
const MAX_DOCUMENT: usize = 128 << 20;
const MAX_LINE: usize = 16 << 20;

fn linked(st: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if st.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    st.is_symlink()
}

fn name(path: &Path) -> &str {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}

fn stem(path: &Path) -> &str {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}

fn eligible(pattern: &str, file: &str) -> bool {
    match pattern {
        "*.jsonl" => file.ends_with(".jsonl"),
        "rollout-*.jsonl*" => {
            file.starts_with("rollout-")
                && (file.ends_with(".jsonl") || file.ends_with(".jsonl.zst"))
        }
        "session-*.json*" => {
            file.starts_with("session-") && (file.ends_with(".jsonl") || file.ends_with(".json"))
        }
        _ => false,
    }
}

// Only accept XDG overrides inside the selected home. The resulting components
// go through the same no-symlink walk as built-in layouts, even for overrides.
#[cfg(any(unix, test))]
fn xdg_layout(home: &Path, location: &Path, default: &str, suffix: &str) -> Option<String> {
    if !location.is_absolute() {
        return None;
    }
    let relative = location.strip_prefix(home).ok()?;
    let mut prefix = String::new();
    for part in relative.components() {
        let std::path::Component::Normal(name) = part else {
            return None;
        };
        let name = name.to_str()?;
        if name.contains('*') {
            return None;
        }
        prefix.push_str(name);
        prefix.push('/');
    }
    if prefix == default {
        return None;
    }
    prefix.push_str(suffix);
    Some(prefix)
}

#[cfg(unix)]
fn extra_layout(home: &Path, source: &str) -> Option<String> {
    let (variable, default, suffix) = match source {
        "cursor" => (
            "XDG_CONFIG_HOME",
            ".config/",
            "Cursor/User/globalStorage/state.vscdb",
        ),
        "opencode" => ("XDG_DATA_HOME", ".local/share/", "opencode/opencode.db"),
        _ => return None,
    };
    let path = std::env::var_os(variable)?;
    xdg_layout(home, Path::new(&path), default, suffix)
}

#[cfg(not(unix))]
fn extra_layout(_: &Path, _: &str) -> Option<String> {
    None
}

/// Check only fixed directories and database paths, without opening any chats.
pub fn source_present(home: &Path, source: &str) -> bool {
    let Some(&(_, patterns)) = LAYOUTS.iter().find(|(id, _)| *id == source) else {
        return false;
    };
    let extra = extra_layout(home, source);
    patterns
        .iter()
        .copied()
        .chain(extra.as_deref())
        .any(|layout| {
            let mut path = home.to_owned();
            let mut parts = layout.split('/').peekable();
            while let Some(part) = parts.next() {
                if part.contains('*') {
                    return true;
                }
                path.push(part);
                let Ok(st) = fs::symlink_metadata(&path) else {
                    return false;
                };
                if linked(&st) {
                    return false;
                }
                if parts.peek().is_none() {
                    return st.is_file();
                }
                if !st.is_dir() {
                    return false;
                }
            }
            false
        })
}

#[derive(Debug)]
struct WriteError;
impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr("无法保存本机会话", "cannot persist local chat"))
    }
}

pub fn scan(home: &Path, sources: &[String], sink: &mut dyn Sink) -> Result<()> {
    let mut seen = HashSet::new();
    for &(source, patterns) in LAYOUTS {
        if !sources.iter().any(|s| s == source) {
            continue;
        }
        let mut scanner = Scan {
            source,
            sink,
            seen: &mut seen,
            rollouts: Vec::new(),
        };
        let extra = extra_layout(home, source);
        for pattern in patterns.iter().copied().chain(extra.as_deref()) {
            scanner.walk(home, pattern)?;
        }
        if source == "codex" {
            scanner.finish_rollouts()?;
        }
    }
    Ok(())
}

struct Scan<'a> {
    source: &'static str,
    sink: &'a mut dyn Sink,
    seen: &'a mut HashSet<String>,
    rollouts: Vec<segments::Rollout>,
}

impl Scan<'_> {
    fn warn(&mut self) {
        self.sink.warn(&format!(
            "{}: unreadable transcript or directory",
            self.source
        ));
    }

    fn walk(&mut self, base: &Path, layout: &str) -> Result<()> {
        let (part, remaining) = layout.split_once('/').unwrap_or((layout, ""));
        if !part.contains('*') {
            let path = base.join(part);
            match fs::symlink_metadata(&path) {
                Ok(st) => self.visit(path, st, remaining)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => self.warn(),
            }
            return Ok(());
        }
        let Ok(entries) = fs::read_dir(base) else {
            self.warn();
            return Ok(());
        };
        for entry in entries {
            let Ok(entry) = entry else {
                self.warn();
                continue;
            };
            let path = entry.path();
            if !remaining.is_empty() || eligible(part, name(&path)) {
                // DirEntry::metadata does not follow symlinks and reuses FindFirstFile data.
                match entry.metadata() {
                    Ok(st) => self.visit(path, st, remaining)?,
                    Err(_) => self.warn(),
                }
            }
        }
        Ok(())
    }

    fn visit(&mut self, path: PathBuf, st: Metadata, remaining: &str) -> Result<()> {
        if linked(&st) {
            return Ok(());
        }
        if !remaining.is_empty() {
            if st.is_dir() {
                self.walk(&path, remaining)?;
            }
            return Ok(());
        }
        if !st.is_file() {
            return Ok(());
        }
        if self.source == "codex"
            && let Some(id) = segments::thread_id(name(&path))
        {
            self.rollouts.push(segments::Rollout { id, path, st });
            return Ok(());
        }
        self.single(&path, &st)
    }

    fn single(&mut self, path: &Path, st: &Metadata) -> Result<()> {
        if self.source == "cursor" && name(path) != "state.vscdb" {
            let id = if name(path) == "store.db" {
                name(path.parent().unwrap())
            } else {
                stem(path)
            };
            if !self.seen.insert(id.to_owned()) {
                return Ok(());
            }
        }
        if self.sink.unchanged_meta(path, self.source, st)? {
            return Ok(());
        }
        let result = match self.source {
            "codex" => text::codex(path).and_then(|s| self.save(s)),
            "gemini" => text::gemini(path, st.len()).and_then(|s| self.save(s)),
            "claude" | "cursor" if path.extension().is_some_and(|v| v == "jsonl") => {
                text::transcript(path, self.source).and_then(|s| self.save(s))
            }
            _ => database::scan(self, path),
        };
        self.report(result)
    }

    fn report(&mut self, result: Result<()>) -> Result<()> {
        if let Err(e) = result {
            if e.is::<WriteError>() {
                return Err(e);
            }
            // Do not interpolate the original error, filenames or transcript contents.
            let reason = if let Some(e) = e.downcast_ref::<serde_json::Error>() {
                if e.is_eof() {
                    "incomplete JSON"
                } else if e.is_data() {
                    "unsupported JSON schema"
                } else {
                    "invalid JSON"
                }
            } else if e.is::<rusqlite::Error>() {
                "unsupported or busy database"
            } else if e.is::<io::Error>() {
                "file or compression error"
            } else {
                "unsupported or oversized record"
            };
            self.sink.warn(&format!("{}: {reason}", self.source));
        }
        Ok(())
    }

    fn save(&mut self, mut doc: Session) -> Result<()> {
        if doc.session_id.is_empty() || !doc.messages.iter().any(|m| m.role == "user") {
            return Ok(());
        }
        if doc.updated.is_empty() {
            doc.updated = doc.messages.last().unwrap().time.clone();
        }
        if self.source == "cursor" {
            self.seen.insert(doc.session_id.clone());
        }
        self.sink.emit(doc).context(WriteError)
    }
}

fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn flag(v: &Value, key: &str) -> bool {
    !matches!(v.get(key), None | Some(Value::Null | Value::Bool(false)))
}

fn timestamp(v: &Value) -> String {
    if let Some(t) = v.as_str()
        && DateTime::parse_from_rfc3339(t).is_ok()
    {
        return t.to_owned();
    }
    if let Some(mut n) = v.as_i64() {
        if n <= 100_000_000_000 {
            n = n.saturating_mul(1000);
        }
        if let Some(dt) = DateTime::<Utc>::from_timestamp_millis(n) {
            return dt.to_rfc3339();
        }
    }
    String::new()
}

fn visible(text: &str, role: &str, source: &str) -> Option<Message> {
    if !matches!(role, "assistant" | "user") {
        return None;
    }
    let mut text = text.trim();
    if role == "user" {
        if source == "cursor"
            && let Some((_, query)) = text.rsplit_once("<user_query>")
        {
            text = query.split("</user_query>").next()?.trim();
        }
        static PREFIXES: &[&str] = &[
            "# agents.md instructions",
            "<environment_context",
            "<permissions instructions",
            "<system-reminder",
            "<system_reminder",
            "<user_instructions",
            "<user_info",
            "<local-command-",
            "<command-name",
            "<command-message",
            "<task-notification",
            "<ide_opened_file",
            "<ide_selection",
            "<turn_aborted",
            "<subagent_notification",
            "<user_message",
            "<app-context",
            "<context",
            "<image",
            "<codex_",
            "<additional_data",
            "<open_and_recently_viewed_files",
            "<attached_files",
            "<git_status",
            "<rules",
            "<system_instructions",
            "<teammate-message",
            "this session is being continued from a previous conversation",
        ];
        if PREFIXES.iter().any(|p| {
            text.as_bytes()
                .get(..p.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(p.as_bytes()))
        }) {
            return None;
        }
    }
    if text.is_empty() {
        return None;
    }
    Some(Message {
        role: role.to_owned(),
        text: text.to_owned(),
        time: String::new(),
    })
}

fn message(content: &Value, role: &str, source: &str) -> Option<Message> {
    if !matches!(role, "assistant" | "user") {
        return None;
    }
    let mut result: Option<Message> = None;
    for part in content
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(content))
    {
        let body = if let Some(s) = part.as_str() {
            s
        } else {
            if [
                "thought",
                "synthetic",
                "ignored",
                "toolResult",
                "functionResponse",
            ]
            .iter()
            .any(|k| flag(part, k))
            {
                continue;
            }
            match field(part, "type") {
                "text" => {}
                "input_text" if role == "user" => {}
                "output_text" if role == "assistant" => {}
                "" if matches!(source, "gemini" | "opencode") => {}
                _ => continue,
            }
            field(part, "text")
        };
        if let Some(next) = visible(body, role, source) {
            if let Some(msg) = &mut result {
                msg.text.push('\n');
                msg.text.push_str(&next.text);
            } else {
                result = Some(next);
            }
        }
    }
    result
}

/// Enforce a per-session cap before constructing an arbitrarily large message array.
#[derive(Default)]
struct Messages {
    size: usize,
    rows: Vec<Message>,
}
impl Messages {
    fn add(&mut self, msg: Option<Message>, time: &Value) -> Result<()> {
        if let Some(mut m) = msg {
            self.size += m.text.len() + 128;
            ensure!(self.size <= MAX_DOCUMENT, "oversized session");
            if m.time.is_empty() {
                m.time = timestamp(time);
            }
            self.rows.push(m);
        }
        Ok(())
    }
}

//! Explicit offline exports only. Nothing here opens browser profiles or extracts ZIP members.
use crate::i18n::tr;
use crate::{Message, Session, Sink};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDateTime, SecondsFormat, Utc};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::LazyLock;
use zip::{CompressionMethod, ZipArchive};

mod json;
#[cfg(test)]
mod tests;
mod text;

const MIB: u64 = 1024 * 1024;
const MAX_MEMBER: u64 = 512 * MIB;
const MAX_RECORD: usize = 16 * 1024 * 1024;
const BLOCK: usize = 64 * 1024;

#[derive(Copy, Clone)]
struct Input<'a> {
    source: &'a str,
    project: &'a str,
}

// Parsing failures are reported without leaking private text. A database failure
// is different: stop the scan so its checkpoint can be rolled back.
#[derive(Debug)]
struct OutputFailed;
impl std::fmt::Display for OutputFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(
            "收件箱中的会话无法保存",
            "inbox: cannot save imported chat",
        ))
    }
}

fn timestamp(input: &str) -> String {
    let seconds = |us| {
        if us == 0 {
            SecondsFormat::Secs
        } else {
            SecondsFormat::Micros
        }
    };
    if let Ok(mut n) = input.parse::<f64>() {
        if n > 1e11 {
            n /= 1000.0;
        }
        if n.is_finite()
            && let Some(dt) = DateTime::<Utc>::from_timestamp_micros((n * 1e6).round() as i64)
        {
            return dt.to_rfc3339_opts(seconds(dt.timestamp_subsec_micros()), false);
        }
    } else if let Ok(dt) = DateTime::parse_from_rfc3339(input) {
        return dt.to_rfc3339_opts(seconds(dt.timestamp_subsec_micros()), false);
    } else if let Ok(dt) = input.parse::<NaiveDateTime>() {
        return dt.format("%Y-%m-%dT%H:%M:%S%.f").to_string();
    }
    String::new()
}

// Preserve the Python archive's import IDs. Hash ASCII-escaped compact JSON
// directly, without building another copy of a potentially long transcript.
struct AsciiHash(Sha256);
impl Write for AsciiHash {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut begin = 0;
        while let Some(i) = bytes[begin..].iter().position(|b| *b >= 127) {
            self.0.update(&bytes[begin..begin + i]);
            begin += i;
            let end = begin
                + bytes[begin..]
                    .iter()
                    .position(|b| *b < 127)
                    .unwrap_or(bytes.len() - begin);
            let s = std::str::from_utf8(&bytes[begin..end]).map_err(io::Error::other)?;
            const HEX: &[u8] = b"0123456789abcdef";
            for unit in s.encode_utf16() {
                let n = unit as usize;
                self.0.update([
                    b'\\',
                    b'u',
                    HEX[n >> 12],
                    HEX[(n >> 8) & 15],
                    HEX[(n >> 4) & 15],
                    HEX[n & 15],
                ]);
            }
            begin = end;
        }
        self.0.update(&bytes[begin..]);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn emit(sink: &mut dyn Sink, input: Input<'_>, mut session: Session) -> Result<()> {
    let Some(last) = session.messages.last() else {
        return Ok(());
    };
    if session.updated.is_empty() {
        session.updated.clone_from(&last.time);
    }
    if session.session_id.trim().is_empty() {
        let mut out = AsciiHash(Sha256::new());
        serde_json::to_writer(&mut out, &(input.project, &session.messages))?;
        session.session_id = format!("import-{:x}", out.0.finalize());
    }
    session.source = input.source.to_owned();
    session.project = input.project.to_owned();
    sink.emit(session).context(OutputFailed)
}

fn role(label: &str) -> Option<&'static str> {
    match label.trim().to_ascii_lowercase().as_str() {
        "user" | "human" | "用户" | "我" | "提问" => Some("user"),
        "assistant" | "model" | "ai" | "助手" | "cursor" | "claude" | "chatgpt" | "豆包"
        | "deepseek" | "gemini" | "回答" => Some("assistant"),
        _ => None,
    }
}

fn visible(who: &str, body: &str, time: String) -> Option<Message> {
    static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?is)<(?:think|thinking|analysis)(?:\s[^>]*)?>.*?(?:</(?:think|thinking|analysis)>|\z)"
        ).unwrap()
    });
    let body = body.trim();
    let text = if who == "assistant" && body.contains('<') {
        PRIVATE.replace_all(body, "").trim().to_owned()
    } else {
        body.to_owned()
    };
    (!text.is_empty()).then(|| Message {
        role: who.to_owned(),
        text,
        time,
    })
}

fn parse(
    reader: &mut dyn Read,
    ext: &str,
    title: &str,
    input: Input<'_>,
    sink: &mut dyn Sink,
) -> Result<()> {
    let mut buf = BufReader::with_capacity(BLOCK, reader.take(MAX_MEMBER + 1));
    if buf.fill_buf()?.starts_with(&[0xef, 0xbb, 0xbf]) {
        buf.consume(3);
    }
    match ext {
        "json" => json::parse(&mut buf, input, sink)?,
        "html" => text::takeout(&mut buf, input, sink)?,
        "txt" | "md" => text::transcript(&mut buf, input, title, sink)?,
        _ => return Ok(()),
    }
    ensure!(buf.get_ref().limit() > 0, "oversized archive member");
    Ok(())
}

fn member_source<'a>(name: &str, source: &'a str) -> Option<&'a str> {
    static CHAT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^conversations(?:[-_][0-9]+)?\.json$").unwrap());
    if name.contains(':')
        || name
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.'))
    {
        return None;
    }
    let (dirs, file) = name.rsplit_once('/').unwrap_or(("", name));
    let parent = dirs.rsplit('/').next().unwrap_or_default();
    if !dirs.contains('/') && !parent.ends_with("_files") && CHAT.is_match(file) {
        Some(source)
    } else if parent == "chat_sessions" && file.ends_with(".json") {
        Some("deepseek")
    } else if (dirs.contains("gemini") || (dirs.is_empty() && source == "gemini"))
        && matches!(
            file,
            "myactivity.html" | "myactivity.json" | "我的活动记录.json" | "我的活动记录.html"
        )
    {
        Some("gemini")
    } else {
        None
    }
}

fn archive(file: File, input: Input<'_>, sink: &mut dyn Sink) -> Result<()> {
    let mut zip = ZipArchive::new(BufReader::new(file))?;
    ensure!(zip.len() <= 50_000, "too many archive members");
    let mut total = 0;
    for i in 0..zip.len() {
        // Reject unrelated files using the central directory. In particular
        // never seek to individual photo/attachment entries in a large export.
        let Some(name) = zip.name_for_index(i) else {
            continue;
        };
        let Some((_, suffix)) = name.rsplit_once('.') else {
            continue;
        };
        if !suffix.eq_ignore_ascii_case("json") && !suffix.eq_ignore_ascii_case("html") {
            continue;
        }
        let mut name = name.replace('\\', "/");
        name.make_ascii_lowercase();
        let Some(source) = member_source(&name, input.source) else {
            continue;
        };
        let Ok(member) = zip.by_index_raw(i) else {
            sink.warn("inbox: unreadable ZIP entry");
            continue;
        };
        if member.is_dir() || member.is_symlink() || member.enclosed_name().is_none() {
            continue;
        }
        ensure!(member.size() <= 1024 * MIB - total, "archive too large");
        total += member.size();
        if member.size() > MAX_MEMBER
            || member.encrypted()
            || !matches!(
                member.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            )
        {
            sink.warn("inbox: skipped oversized, encrypted or unsupported ZIP entry");
            continue;
        }
        drop(member);
        let ext = name.rsplit('.').next().unwrap_or_default();
        let result = match zip.by_index(i) {
            Ok(mut data) => parse(&mut data, ext, "", Input { source, ..input }, sink),
            Err(e) => Err(e.into()),
        };
        if let Err(e) = result {
            if e.is::<OutputFailed>() {
                return Err(e);
            }
            sink.warn("inbox: unreadable ZIP conversation");
        }
    }
    Ok(())
}

fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.is_symlink()
}

fn visit(folder: &Path, input: Input<'_>, depth: u8, sink: &mut dyn Sink) -> Result<()> {
    let Ok(entries) = fs::read_dir(folder) else {
        sink.warn("inbox: cannot list directory");
        return Ok(());
    };
    let mut paths = Vec::new();
    for entry in entries {
        match entry {
            Ok(e) => paths.push(e.path()),
            Err(_) => sink.warn("inbox: unreadable directory entry"),
        }
    }
    paths.sort_unstable();
    for path in paths {
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with(['.', '~']) {
            continue;
        }
        let Ok(info) = fs::symlink_metadata(&path) else {
            sink.warn("inbox: cannot stat file");
            continue;
        };
        if linked(&info) {
            continue;
        }
        if info.is_dir() && depth < 2 {
            if depth == 0 {
                visit(
                    &path,
                    Input {
                        source: &name.to_lowercase(),
                        ..input
                    },
                    depth + 1,
                    sink,
                )?;
            } else {
                visit(
                    &path,
                    Input {
                        project: name,
                        ..input
                    },
                    depth + 1,
                    sink,
                )?;
            }
            continue;
        }
        if !info.is_file() {
            continue;
        }
        let Some((title, suffix)) = name.rsplit_once('.') else {
            continue;
        };
        let ext = suffix.to_ascii_lowercase();
        if !matches!(ext.as_str(), "zip" | "json" | "html" | "md" | "txt")
            || sink.unchanged(&path, input.source)?
        {
            continue;
        }
        let result = match File::open(&path) {
            Ok(file) if ext == "zip" => archive(file, input, sink),
            Ok(mut file) if info.len() <= MAX_MEMBER => parse(&mut file, &ext, title, input, sink),
            _ => {
                sink.warn("inbox: unreadable or oversized file");
                continue;
            }
        };
        if let Err(e) = result {
            if e.is::<OutputFailed>() {
                return Err(e);
            }
            sink.warn("inbox: invalid or unsupported export");
        }
    }
    Ok(())
}

pub fn scan(inbox: &Path, sink: &mut dyn Sink) -> Result<()> {
    match fs::symlink_metadata(inbox) {
        Ok(meta) if meta.is_dir() && !linked(&meta) => visit(
            inbox,
            Input {
                source: "manual",
                project: "",
            },
            0,
            sink,
        ),
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            sink.warn("inbox: cannot access inbox");
            Ok(())
        }
        _ => Ok(()),
    }
}

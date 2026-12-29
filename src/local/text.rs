use super::*;
use memchr::{memchr, memmem::find};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::io::Read;

/// Most bytes in rollout logs belong to tool output. Drop those lines while still
/// streaming from the decompressor instead of parsing them or allocating a line buffer.
fn candidate(prefix: &[u8]) -> bool {
    [
        b"\"agent_message\"".as_slice(),
        b"\"user_message\"",
        b"\"session_meta\"",
        b"\"message\"",
    ]
    .iter()
    .any(|needle| find(prefix, needle).is_some())
}

fn lines(path: &Path, codex: bool, mut read: impl FnMut(&[u8]) -> Result<bool>) -> Result<()> {
    let file = File::open(path)?;
    let mut source: Box<dyn BufRead> = if path.extension().is_some_and(|s| s == "zst") {
        let mut decoder = zstd::stream::read::Decoder::new(file)?;
        decoder.window_log_max(27)?;
        Box::new(BufReader::with_capacity(128 << 10, decoder))
    } else {
        Box::new(BufReader::with_capacity(128 << 10, file))
    };
    let mut partial = Vec::new();
    let mut skip = false;
    loop {
        let block = source.fill_buf()?;
        if block.is_empty() {
            if !skip && !partial.is_empty() {
                read(&partial)?;
            }
            break;
        }
        let end = memchr(b'\n', block);
        let chunk = &block[..end.unwrap_or(block.len())];
        if !skip {
            if partial.len() + chunk.len() > MAX_LINE
                || (partial.is_empty() && codex && chunk.len() >= 512 && !candidate(&chunk[..512]))
            {
                skip = true;
            } else if partial.is_empty() && end.is_some() {
                if !chunk.iter().all(u8::is_ascii_whitespace) && !read(chunk)? {
                    break;
                }
            } else {
                partial.extend_from_slice(chunk);
                if codex && partial.len() >= 512 && !candidate(&partial[..512]) {
                    skip = true;
                } else if end.is_some()
                    && !partial.iter().all(u8::is_ascii_whitespace)
                    && !read(&partial)?
                {
                    break;
                }
            }
        }
        if end.is_some() {
            skip = false;
            partial.clear();
        }
        let consumed = chunk.len() + usize::from(end.is_some());
        source.consume(consumed);
    }
    Ok(())
}

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(default, rename = "type")]
    kind: &'a str,
    timestamp: Option<&'a str>,
    #[serde(borrow)]
    payload: Option<&'a RawValue>,
}

#[derive(Deserialize, Default)]
struct Payload<'a> {
    #[serde(default, rename = "type")]
    kind: &'a str,
    role: Option<&'a str>,
    phase: Option<&'a str>,
    channel: Option<&'a str>,
    #[serde(borrow)]
    content: Option<&'a RawValue>,
    message: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Meta {
    id: Option<String>,
    cwd: Option<String>,
    #[serde(default)]
    source: Value,
}

fn finish(mut doc: Session, path: &Path, history: Messages) -> Session {
    doc.messages = history.rows;
    if doc.updated.is_empty()
        && doc.messages.last().is_some_and(|m| m.time.is_empty())
        && let Ok(t) = path.metadata().and_then(|m| m.modified())
    {
        doc.updated = DateTime::<Utc>::from(t).to_rfc3339();
    }
    doc
}

pub(super) fn codex(path: &Path) -> Result<Session> {
    let mut doc = Session {
        source: "codex".into(),
        session_id: segments::thread_id(name(path))
            .map(|id| String::from_utf8_lossy(&id).into_owned())
            .unwrap_or_else(|| name(path).split(".jsonl").next().unwrap_or_default().into()),
        ..Session::default()
    };
    let mut history = Messages::default();
    let mut seen = [false; 2];
    lines(path, true, |line| {
        let record: Envelope = serde_json::from_slice(line)?;
        let Some(raw) = record.payload else {
            return Ok(true);
        };
        if record.kind == "session_meta" {
            let meta: Meta = serde_json::from_str(raw.get())?;
            if meta.source == "subagent" || meta.source.get("subagent").is_some() {
                history.rows.clear();
                return Ok(false);
            }
            if let Some(id) = meta.id {
                doc.session_id = id;
            }
            doc.project = meta.cwd.unwrap_or_default();
            return Ok(true);
        }
        if !matches!(record.kind, "event_msg" | "response_item") {
            return Ok(true);
        }
        let item: Payload = serde_json::from_str(raw.get())?;
        if !matches!(
            item.phase,
            None | Some("commentary" | "final_answer" | "final")
        ) || matches!(item.channel, Some("analysis" | "summary"))
        {
            return Ok(true);
        }
        let event = record.kind == "event_msg";
        let (role, data) = match (event, item.kind) {
            (true, "user_message") => ("user", item.message),
            (true, "agent_message") => ("assistant", item.message),
            (false, "message") => (item.role.unwrap_or_default(), item.content),
            _ => return Ok(true),
        };
        let idx = usize::from(role == "assistant");
        if !matches!(role, "user" | "assistant") || (!event && seen[idx]) {
            return Ok(true);
        }
        let Some(data) = data else {
            return Ok(true);
        };
        let value: Value = serde_json::from_str(data.get())?;
        if let Some(mut msg) = message(&value, role, "codex") {
            if event && !seen[idx] {
                // Prefer UI events; old transcripts may only have response_item.
                history.rows.retain(|m| m.role != role);
                history.size = history.rows.iter().map(|m| m.text.len() + 128).sum();
                seen[idx] = true;
            }
            if let Some(t) = record.timestamp
                && DateTime::parse_from_rfc3339(t).is_ok()
            {
                msg.time = t.to_owned();
            }
            history.add(Some(msg), &Value::Null)?;
        }
        Ok(true)
    })?;
    Ok(finish(doc, path, history))
}

pub(super) fn transcript(path: &Path, source: &str) -> Result<Session> {
    let cursor = source == "cursor";
    let mut parent = path.parent().unwrap();
    if cursor {
        if name(parent) != "agent-transcripts" {
            parent = parent.parent().unwrap();
        }
        parent = parent.parent().unwrap();
    }
    let mut doc = Session {
        source: source.into(),
        session_id: stem(path).to_owned(),
        project: name(parent).to_owned(),
        ..Session::default()
    };
    let mut history = Messages::default();
    lines(path, false, |line| {
        let row: Value = serde_json::from_slice(line)?;
        if [
            "isSidechain",
            "isMeta",
            "isCompactSummary",
            "isSynthetic",
            "toolUseResult",
        ]
        .iter()
        .any(|k| flag(&row, k))
        {
            return Ok(true);
        }
        let data = &row["message"];
        let role = field(&row, if cursor { "role" } else { "type" });
        if data.get("role").is_some_and(|r| r != role) {
            return Ok(true);
        }
        if let Some(msg) = message(&data["content"], role, source) {
            if !cursor && let Some(sid) = row["sessionId"].as_str() {
                doc.session_id = sid.into();
            }
            if let Some(cwd) = row["cwd"].as_str() {
                doc.project = cwd.into();
            }
            history.add(Some(msg), &row["timestamp"])?;
        }
        Ok(true)
    })?;
    Ok(finish(doc, path, history))
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct GeminiMeta {
    session_id: String,
    last_updated: Value,
    kind: String,
    subagent_metadata: Option<serde::de::IgnoredAny>,
    messages: Vec<GeminiMessage>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct GeminiMessage {
    #[serde(rename = "type")]
    kind: String,
    content: Value,
    display_content: Value,
    timestamp: Value,
}

fn gemini_log(path: &Path) -> Result<GeminiMeta> {
    let mut meta = serde_json::Map::new();
    let mut rows = serde_json::Map::new();
    lines(path, false, |line| {
        let mut row: Value = serde_json::from_slice(line)?;
        if row.get("sessionId").is_some() || row.get("$set").is_some() {
            let data = if row.get("$set").is_some() {
                &mut row["$set"]
            } else {
                &mut row
            };
            if let Some(messages) = data.get_mut("messages").and_then(Value::as_array_mut) {
                rows.clear();
                for m in messages {
                    if let Some(id) = m["id"].as_str() {
                        rows.insert(id.to_owned(), m.take());
                    }
                }
            }
            for k in ["sessionId", "lastUpdated", "kind", "subagentMetadata"] {
                if let Some(v) = data.get_mut(k) {
                    meta.insert(k.into(), v.take());
                }
            }
        } else if let Some(patch) = row.get("$patch") {
            for u in patch["updates"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_else(|| std::slice::from_ref(patch))
            {
                if let Some(prev) = rows.get_mut(field(u, "id"))
                    && let Some(val) = u.get("content")
                {
                    prev["content"] = val.clone();
                }
            }
            if let Some(remove) = patch["removeIds"].as_array() {
                for id in remove.iter().filter_map(Value::as_str) {
                    rows.shift_remove(id);
                }
            }
        } else if let Some(id) = row["$rewindTo"].as_str() {
            while let Some((last, _)) = rows.iter().next_back() {
                if last == id {
                    break;
                }
                let key = last.to_owned();
                rows.shift_remove(&key);
            }
        } else if let Some(id) = row["id"].as_str() {
            let id = id.to_owned();
            if let Some(m) = row.as_object_mut() {
                m.retain(|k, _| {
                    matches!(
                        k.as_str(),
                        "content" | "displayContent" | "timestamp" | "type"
                    )
                });
            }
            rows.insert(id, row);
        }
        Ok(true)
    })?;
    let mut session: GeminiMeta = serde_json::from_value(Value::Object(meta))?;
    for (_, v) in rows {
        session.messages.push(serde_json::from_value(v)?);
    }
    Ok(session)
}

pub(super) fn gemini(path: &Path, bytes: u64) -> Result<Session> {
    ensure!(bytes <= MAX_DOCUMENT as u64);
    let data = if path.extension().is_some_and(|s| s == "json") {
        serde_json::from_reader(BufReader::new(File::open(path)?.take(MAX_DOCUMENT as u64)))?
    } else {
        gemini_log(path)?
    };
    if data.kind == "subagent" || data.subagent_metadata.is_some() {
        return Ok(Session::default());
    }
    let mut history = Messages::default();
    for row in data.messages {
        let role = match row.kind.as_str() {
            "user" => "user",
            "gemini" => "assistant",
            _ => continue,
        };
        let content = if row.display_content.is_null() {
            &row.content
        } else {
            &row.display_content
        };
        history.add(message(content, role, "gemini"), &row.timestamp)?;
    }
    let sid = if data.session_id.is_empty() {
        stem(path).to_owned()
    } else {
        data.session_id
    };
    let cat = path
        .parent()
        .and_then(Path::parent)
        .map(name)
        .unwrap_or_default();
    Ok(Session {
        source: "gemini".into(),
        session_id: sid,
        project: cat.into(),
        updated: timestamp(&data.last_updated),
        messages: history.rows,
        ..Session::default()
    })
}

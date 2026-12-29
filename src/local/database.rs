//! Cursor/OpenCode read-only SQLite. Never enumerate discarded Cursor bubbles or run tools.
use super::*;
use rusqlite::{Connection, OpenFlags, Row, types::ValueRef};
use std::time::Duration;

fn open(path: &Path) -> Result<Connection> {
    let mut wal = false;
    let mut shm = false;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        match fs::symlink_metadata(&sidecar) {
            Ok(st) => {
                ensure!(st.is_file() && !linked(&st));
                match suffix {
                    "-wal" => wal = true,
                    "-shm" => shm = true,
                    _ => anyhow::bail!("busy"),
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    // An immutable handle ignores a live WAL. Avoid building a stale snapshot, and
    // refuse a transition instead of creating missing sidecars in another app.
    ensure!(!wal || shm);
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = if wal {
        Connection::open_with_flags(path, flags)?
    } else {
        let abs = std::path::absolute(path)?;
        let full = abs.to_str().context("invalid path")?;
        // A backslash can be part of a directory's actual name on Unix.
        #[cfg(windows)]
        let full = full.replace('\\', "/");
        #[cfg(windows)]
        let full = full.strip_prefix("//?/").unwrap_or(&full);
        let prefix = if full.starts_with('/') {
            "file:"
        } else {
            "file:/"
        };
        let escaped = full
            .replace('%', "%25")
            .replace('?', "%3f")
            .replace('#', "%23");
        Connection::open_with_flags(
            format!("{prefix}{escaped}?mode=ro&immutable=1"),
            flags | OpenFlags::SQLITE_OPEN_URI,
        )?
    };
    conn.busy_timeout(Duration::from_secs(1))?;
    conn.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; PRAGMA cache_size=-512; BEGIN",
    )?;
    Ok(conn)
}

fn bytes<'a>(row: &'a Row<'_>, col: usize) -> rusqlite::Result<&'a [u8]> {
    match row.get_ref(col)? {
        ValueRef::Text(v) | ValueRef::Blob(v) if v.len() <= MAX_LINE => Ok(v),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

fn json(row: &Row<'_>, col: usize) -> Result<Value> {
    Ok(serde_json::from_slice(bytes(row, col)?)?)
}

pub(super) fn scan(scan: &mut Scan<'_>, path: &Path) -> Result<()> {
    let db = open(path)?;
    match name(path) {
        "opencode.db" => opencode(scan, &db),
        "store.db" => scan.save(cursor_cli(&db, path)?),
        _ => cursor_editor(scan, &db),
    }
}

fn opencode(scan: &mut Scan<'_>, db: &Connection) -> Result<()> {
    let mut seen = HashSet::new();
    let tables = db
        .prepare("SELECT name FROM sqlite_schema WHERE type='table'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<HashSet<_>>>()?;
    for table in ["session_v2", "session"] {
        if !tables.contains(table) {
            continue;
        }
        let v2 = table == "session_v2";
        let sql =
            format!("SELECT id,directory,title,time_updated FROM {table} WHERE parent_id IS NULL");
        let mut sessions = db.prepare(&sql)?;
        let mut rows = sessions.query([])?;
        let mut messages = db.prepare(if v2 {
            "SELECT id,data,time_created,type FROM session_message WHERE session_id=?1 AND type IN ('user','assistant','text') ORDER BY seq"
        } else {
            "SELECT id,data,time_created FROM message WHERE session_id=?1 ORDER BY time_created,id"
        })?;
        let mut parts = if v2 {
            if tables.contains("session_part") {
                Some(db.prepare("SELECT data FROM session_part WHERE message_id=?1 AND session_id=?2 AND type='text' ORDER BY ordinal")?)
            } else {
                None
            }
        } else {
            Some(db.prepare(
                "SELECT data FROM part WHERE message_id=?1 AND session_id=?2 ORDER BY id",
            )?)
        };
        while let Some(row) = rows.next()? {
            let sid: String = row.get(0)?;
            if !seen.insert(sid.clone()) {
                continue;
            }
            let mut history = Messages::default();
            let mut records = messages.query([&sid])?;
            while let Some(msg) = records.next()? {
                let data = json(msg, 1)?;
                if flag(&data, "synthetic") || data["summary"] == true {
                    continue;
                }
                let kind: String = if v2 {
                    msg.get(3)?
                } else {
                    field(&data, "role").into()
                };
                let role = if v2 && kind == "text" {
                    "assistant"
                } else {
                    kind.as_str()
                };
                if !matches!(role, "user" | "assistant") {
                    continue;
                }
                let mut result = None;
                if v2 {
                    result = message(&data["text"], role, "opencode")
                        .or_else(|| message(&data["content"], role, "opencode"));
                }
                if result.is_none()
                    && let Some(parts) = parts.as_mut()
                {
                    let mid: String = msg.get(0)?;
                    let mut chunks = parts.query([&mid, &sid])?;
                    while let Some(chunk) = chunks.next()? {
                        let part = json(chunk, 0)?;
                        if !v2 && field(&part, "type") != "text" {
                            continue;
                        }
                        if let Some(next) = message(&part, role, "opencode") {
                            if let Some(prev) = &mut result {
                                ensure!(prev.text.len() + next.text.len() < MAX_DOCUMENT);
                                prev.text.push('\n');
                                prev.text.push_str(&next.text);
                            } else {
                                result = Some(next);
                            }
                        }
                    }
                }
                history.add(result, &Value::from(msg.get::<_, Option<i64>>(2)?))?;
            }
            scan.save(Session {
                source: "opencode".into(),
                session_id: sid,
                project: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                title: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                updated: timestamp(&Value::from(row.get::<_, Option<i64>>(3)?)),
                messages: history.rows,
            })?;
        }
    }
    Ok(())
}

fn cursor_editor(scan: &mut Scan<'_>, db: &Connection) -> Result<()> {
    let mut query =
        db.prepare("SELECT key, value FROM cursorDiskKV WHERE key GLOB 'composerData:*'")?;
    let mut composers = query.query([])?;
    while let Some(row) = composers.next()? {
        let key: String = row.get(0)?;
        let sid = key.trim_start_matches("composerData:");
        if sid.is_empty()
            || !sid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            || scan.seen.contains(sid)
        {
            continue;
        }
        match json(row, 1).and_then(|data| composer(db, sid, data)) {
            Ok(doc) => scan.save(doc)?,
            Err(_) => scan.sink.warn("cursor: unreadable composer"),
        }
    }
    Ok(())
}

fn composer(db: &Connection, sid: &str, meta: Value) -> Result<Session> {
    if !meta.is_object() || !field(&meta, "parentComposerId").is_empty() {
        return Ok(Session::default());
    }
    let mut history = Messages::default();
    let mut bubble = db.prepare_cached("SELECT value FROM cursorDiskKV WHERE key=?1")?;
    let mut visit = |headers: &[Value]| -> Result<()> {
        for item in headers {
            let fetched;
            let data = if item.get("text").is_some() {
                item
            } else {
                let id = item["bubbleId"].as_str().context("missing bubble")?;
                let mut q = bubble.query([format!("bubbleId:{sid}:{id}")])?;
                fetched = json(q.next()?.context("incomplete composer")?, 0)?;
                &fetched
            };
            let role = match data["type"].as_i64() {
                Some(1) => "user",
                Some(2) => "assistant",
                _ => continue,
            };
            history.add(message(&data["text"], role, "cursor"), &data["createdAt"])?;
        }
        Ok(())
    };
    let prefix = format!("composerConvHeaders:{sid}:");
    let mut chunks = db.prepare_cached(
        "SELECT value FROM cursorDiskKV WHERE key GLOB ?1 ORDER BY CAST(substr(key, ?2) AS INTEGER)")?;
    let mut rows = chunks.query(rusqlite::params![format!("{prefix}*"), prefix.len() + 1])?;
    let mut active = false;
    while let Some(row) = rows.next()? {
        let value = json(row, 0)?;
        if let Some(items) = value.as_array().or_else(|| value["headers"].as_array()) {
            active |= !items.is_empty();
            visit(items)?;
        }
    }
    if !active
        && let Some(items) = meta["fullConversationHeadersOnly"]
            .as_array()
            .filter(|a| !a.is_empty())
            .or_else(|| meta["conversation"].as_array())
    {
        visit(items)?;
    }
    Ok(Session {
        source: "cursor".into(),
        session_id: sid.into(),
        project: field(&meta["workspaceIdentifier"]["uri"], "fsPath").into(),
        title: field(&meta, "name").into(),
        updated: timestamp(meta.get("lastUpdatedAt").unwrap_or(&meta["createdAt"])),
        messages: history.rows,
    })
}

fn varint(input: &mut &[u8]) -> Result<u64> {
    let mut result = 0u64;
    for shift in (0..=63).step_by(7) {
        let (&b, rest) = input.split_first().context("truncated varint")?;
        ensure!(shift < 63 || b <= 1);
        *input = rest;
        result |= ((b & 127) as u64) << shift;
        if b < 128 {
            return Ok(result);
        }
    }
    anyhow::bail!("invalid varint")
}

fn cursor_cli(db: &Connection, path: &Path) -> Result<Session> {
    let raw = db.query_row("SELECT value FROM meta WHERE key='0'", [], |r| {
        Ok(bytes(r, 0)?.to_owned())
    })?;
    let meta: Value = serde_json::from_slice(&hex::decode(raw)?)?;
    let root = meta["latestRootBlobId"]
        .as_str()
        .context("missing transcript")?;
    let mut query = db.prepare_cached("SELECT data FROM blobs WHERE id=?1")?;
    let data = query.query_row([root], |r| Ok(bytes(r, 0)?.to_owned()))?;
    let mut input = data.as_slice();
    let mut history = Messages::default();
    // The active protobuf root references ordered messages in field 1. Query only
    // these IDs. Scanning all blobs would include orphaned replies and tool data.
    while !input.is_empty() {
        let tag = varint(&mut input)?;
        let wire = tag & 7;
        let n = match wire {
            0 => {
                varint(&mut input)?;
                continue;
            }
            1 => 8,
            2 => usize::try_from(varint(&mut input)?)?,
            5 => 4,
            _ => anyhow::bail!("unsupported wire type"),
        };
        let (value, rest) = input.split_at_checked(n).context("truncated blob")?;
        input = rest;
        if tag != 10 {
            continue;
        }
        let id = match n {
            32 => hex::encode(value),
            64 if value.iter().all(u8::is_ascii_hexdigit) => std::str::from_utf8(value)?.to_owned(),
            _ => anyhow::bail!("unknown message id format"),
        };
        let mut row = query.query([id])?;
        let item = json(row.next()?.context("missing blob")?, 0)?;
        history.add(
            message(&item["content"], field(&item, "role"), "cursor"),
            &item["timestamp"],
        )?;
    }
    Ok(Session {
        source: "cursor".into(),
        session_id: name(path.parent().unwrap()).into(),
        project: name(path.parent().and_then(Path::parent).unwrap()).into(),
        title: field(&meta, "name").into(),
        updated: timestamp(meta.get("updatedAt").unwrap_or(&meta["createdAt"])),
        messages: history.rows,
    })
}

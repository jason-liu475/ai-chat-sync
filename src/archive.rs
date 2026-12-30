use crate::i18n::tr;
use crate::{
    Session, Sink, config::Config, imports, index::*, local, transport::GitStore, vault::*,
};
use anyhow::{Context, Result, ensure};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::LazyLock,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

fn clean(s: &mut String) {
    static RULES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
        (r"(?is)<think(?:\s[^>]*)?>.*?(?:</think>|\z)",""),
        (r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|\z)","[已隐藏]"),
        (r"(?im)(\b(?:authorization|proxy-authorization|cookie|set-cookie)\s*[:=]\s*)[^\r\n]+","$1[已隐藏]"),
        (r#"(?i)(["']?\b(?:api[_-]?key|password|passwd|secret|access[_-]?key[_-]?secret|(?:[a-z]+[_-])?token|密码|密钥)["']?\s*[:=]\s*)(?:"[^"\n]*"|'[^'\n]*'|[^\s,;&]+)"#,"$1[已隐藏]"),
        (r"(?i)(https?://)[^/@\s]+@","$1[已隐藏]@"),
        (r"(?-u:\b(?:sk-[A-Za-z0-9_-]{14,}|gh[pousr]_[A-Za-z0-9_-]{14,}|github_pat_[A-Za-z0-9_-]{12,}|glpat-[A-Za-z0-9_-]{10,}|AKIA[A-Z0-9]{16}|LTAI[a-zA-Z0-9]{12,}|AIza[A-Za-z0-9_-]{20,})\b)","[已隐藏]")
    ].map(|(p,r)|(Regex::new(p).unwrap(),r)).into()
    });
    if s.contains('\0') {
        s.retain(|c| c != '\0');
    }
    let bytes = s.as_bytes();
    let tags = memchr::memchr(b'<', bytes).is_some();
    let assign = memchr::memchr2(b':', b'=', bytes).is_some();
    let url = assign && memchr::memchr(b'@', bytes).is_some();
    let pem = memchr::memmem::find(bytes, b"PRIVATE KEY").is_some();
    for ((regex, replacement), needed) in RULES.iter().zip([tags, pem, assign, assign, url, true]) {
        if !needed {
            continue;
        }
        if let std::borrow::Cow::Owned(r) = regex.replace_all(s, *replacement) {
            *s = r;
        }
    }
    if s.trim().len() != s.len() {
        *s = s.trim().into();
    }
}
fn truncate(s: &mut String, max: usize) {
    if let Some((n, _)) = s.char_indices().nth(max) {
        s.truncate(n);
    }
}
pub fn store(
    db: &Connection,
    v: &Vault,
    cfg: &Config,
    mut doc: Session,
    inbox: bool,
) -> Result<bool> {
    doc.project = cfg.project(&doc.project);
    clean(&mut doc.project);
    clean(&mut doc.source);
    truncate(&mut doc.source, 60);
    let id = v.digest(&serde_json::to_vec(&(inbox, &doc.source, &doc.session_id))?);
    let mut name = format!("data/{}/{id}.bin", cfg.device);
    // Export IDs can be local counters. Preserve the original path on upgrade,
    // but do not let another inbox project overwrite or quarantine that record.
    if inbox
        && db
            .prepare_cached("SELECT 1 FROM catalog WHERE name=? AND project<>?")?
            .exists((&name, v.digest(doc.project.as_bytes())))?
    {
        let scoped = v.digest(&serde_json::to_vec(&(
            inbox,
            &doc.source,
            &doc.session_id,
            &doc.project,
        ))?);
        name = format!("data/{}/{scoped}.bin", cfg.device);
    }
    if !cfg.allowed(&doc.project) {
        db.prepare_cached(
            "INSERT OR IGNORE INTO quarantined SELECT name FROM docs WHERE name=? AND own=1",
        )?
        .execute([&name])?;
        return Ok(false);
    }
    db.prepare_cached("DELETE FROM quarantined WHERE name=?")?
        .execute([&name])?;
    doc.messages.retain_mut(|m| {
        if !matches!(m.role.as_str(), "user" | "assistant") {
            return false;
        }
        clean(&mut m.text);
        truncate(&mut m.time, 40);
        !m.text.is_empty()
    });
    if doc.messages.is_empty() {
        return Ok(false);
    }
    if doc.title.is_empty() {
        doc.title = doc.messages[0].text.chars().take(120).collect();
    }
    clean(&mut doc.title);
    truncate(&mut doc.title, 120);
    truncate(&mut doc.updated, 40);
    let body = serde_json::to_vec(&doc)?;
    let fp = v.digest(&body);
    let old = db
        .prepare_cached("SELECT fingerprint,meta FROM docs WHERE name=?")?
        .query_row([&name], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .optional()?;
    let label = format!("meta/{name}");
    if let Some((old, meta)) = old {
        if fp == old {
            return Ok(false);
        }
        if inbox {
            let prior: Meta = serde_json::from_slice(&v.open(&label, meta)?)?;
            if stamp(&doc.updated) > 0 && stamp(&prior.updated) > stamp(&doc.updated) {
                return Ok(false);
            }
        }
    }
    if body.len() > MAX {
        return Err(TooLarge.into());
    }
    let data = v.seal(&name, &body)?;
    drop(body);
    if data.len() > 64 << 20 {
        return Err(TooLarge.into());
    }
    let meta = Meta::new(&doc, inbox);
    let encrypted_meta = v.seal(&label, &serde_json::to_vec(&meta)?)?;
    db.prepare_cached("INSERT INTO docs VALUES(?,?,?,?,1,1,NULL) ON CONFLICT(name) DO UPDATE SET fingerprint=excluded.fingerprint,meta=excluded.meta,data=excluded.data,own=1,pending=1")?
        .execute(params![&name,&fp,encrypted_meta,data])?;
    write_index(db, v, &name, &fp, &doc, &meta)?;
    Ok(true)
}
#[derive(Debug)]
struct TooLarge;
impl std::fmt::Display for TooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(
            "单条归档超限",
            "The archived conversation exceeds the size limit.",
        ))
    }
}
impl std::error::Error for TooLarge {}

// These strings also occur in older vaults. Keep persisted state, issue keys
// and scan counters stable across languages, even when watch and CLI differ.
const SYNC_PENDING: &str = "未完成";
const SYNC_FAILED: &str = "同步出错，请运行 sync 查看详情";
const OVERSIZED: &str = "跳过单条超过 128 MiB 的会话";
const LIMIT_EXCEEDED: &str = "跳过超限会话";

pub(crate) fn sync_error(db: &Connection) -> Result<Option<String>> {
    let stored = state(db, "error")?;
    Ok(match stored.as_deref() {
        Some(SYNC_PENDING) => Some(tr(SYNC_PENDING, "Sync did not finish.").to_owned()),
        Some(SYNC_FAILED) => Some(tr(SYNC_FAILED, "Sync failed. Run sync for details.").to_owned()),
        _ => stored,
    })
}

fn issue_message(key: &str, count: &Value) -> Option<Value> {
    let (source, reason) = match key.split_once(": ") {
        Some((source, reason)) if source == "inbox" || crate::config::SOURCES.contains(&source) => {
            (Some(source), reason)
        }
        Some(_) => return None,
        None => (None, key),
    };
    let message = match reason {
        OVERSIZED => tr(OVERSIZED, "Skipped a conversation larger than 128 MiB."),
        LIMIT_EXCEEDED => tr(
            LIMIT_EXCEEDED,
            "Skipped a conversation that exceeded the size limit.",
        ),
        "unreadable transcript or directory" => tr(
            "无法读取会话文件或目录",
            "Cannot read a transcript or directory.",
        ),
        "incomplete JSON" => tr("JSON 内容不完整", "Incomplete JSON."),
        "unsupported JSON schema" => tr("不支持的 JSON 结构", "Unsupported JSON structure."),
        "invalid JSON" => tr("JSON 格式无效", "Invalid JSON."),
        "unsupported or busy database" => tr(
            "数据库正在使用或格式不受支持",
            "Database busy or unsupported.",
        ),
        "file or compression error" => {
            tr("文件读取或解压失败", "Cannot read or decompress a file.")
        }
        "unsupported or oversized record" => {
            tr("记录格式不受支持或过大", "Unsupported or oversized record.")
        }
        "unreadable composer" => tr("无法读取 Cursor 会话", "Cannot read a Cursor conversation."),
        "unreadable ZIP entry" => tr("无法读取 ZIP 中的文件", "Cannot read a ZIP entry."),
        "skipped oversized, encrypted or unsupported ZIP entry" => tr(
            "已跳过过大、已加密或格式不受支持的 ZIP 文件条目",
            "Skipped an oversized, encrypted or unsupported ZIP entry.",
        ),
        "unreadable ZIP conversation" => tr(
            "无法读取 ZIP 中的会话",
            "Cannot read a conversation in a ZIP archive.",
        ),
        "cannot list directory" => tr("无法列出目录内容", "Cannot list directory contents."),
        "unreadable directory entry" => tr("无法读取目录项", "Cannot read a directory entry."),
        "cannot stat file" => tr("无法读取文件属性", "Cannot read file metadata."),
        "unreadable or oversized file" => tr("文件无法读取或过大", "Unreadable or oversized file."),
        "invalid or unsupported export" => tr(
            "导出文件无效或格式不受支持",
            "Invalid or unsupported export.",
        ),
        "cannot access inbox" => tr("无法访问收件箱", "Cannot access the inbox."),
        _ => return None,
    };
    Some(json!({"source":source,"message":message,"count":count.as_u64()?}))
}

pub(crate) fn describe_scan(mut stats: Value) -> Value {
    if let Some(issues) = stats.get("issues").and_then(Value::as_object) {
        let messages: Vec<_> = issues
            .iter()
            .filter_map(|(k, v)| issue_message(k, v))
            .collect();
        if !messages.is_empty() {
            stats["issue_messages"] = Value::Array(messages);
        }
    }
    stats
}

struct Collector<'a> {
    db: &'a Connection,
    v: &'a Vault,
    cfg: &'a Config,
    scope: String,
    inbox: bool,
    current: Option<(String, String)>,
    files: usize,
    skipped: usize,
    changed: usize,
    issues: BTreeMap<String, usize>,
}
impl Collector<'_> {
    fn finish_file(&mut self) -> Result<()> {
        if let Some((name, sig)) = self.current.take() {
            self.db
                .prepare_cached("INSERT OR REPLACE INTO scanned VALUES(?,?)")?
                .execute((name, sig))?;
            if self.files.is_multiple_of(64) {
                self.db.execute_batch("COMMIT;BEGIN IMMEDIATE")?;
            }
        }
        Ok(())
    }
}
fn mtime(st: &fs::Metadata) -> u128 {
    st.modified()
        .unwrap_or(SystemTime::UNIX_EPOCH)
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}
impl Sink for Collector<'_> {
    fn unchanged_group(&mut self, group: &str, members: &[(&Path, &fs::Metadata)]) -> Result<bool> {
        self.finish_file()?;
        let key = self.v.digest(&serde_json::to_vec(&("codex-group", group))?);
        let files: Vec<_> = members
            .iter()
            .map(|(p, m)| (p.to_string_lossy(), m.len(), mtime(m)))
            .collect();
        let sig = self.v.digest(&serde_json::to_vec(&(&self.scope, files))?);
        if self
            .db
            .prepare_cached("SELECT 1 FROM scanned WHERE name=? AND signature=?")?
            .exists((&key, &sig))?
        {
            self.skipped += members.len();
            return Ok(true);
        }
        self.current = Some((key, sig));
        self.files += members.len();
        Ok(false)
    }
    fn unchanged(&mut self, path: &Path, source: &str) -> Result<bool> {
        self.unchanged_meta(path, source, &fs::symlink_metadata(path)?)
    }
    fn unchanged_meta(&mut self, path: &Path, source: &str, st: &fs::Metadata) -> Result<bool> {
        self.finish_file()?;
        let key = self
            .v
            .digest(&serde_json::to_vec(&(source, path.to_string_lossy()))?);
        let mut sig = format!("{}/{}/{}", self.scope, st.len(), mtime(st));
        if path
            .extension()
            .is_some_and(|ext| ext == "db" || ext == "vscdb")
        {
            let mut wal = path.as_os_str().to_owned();
            wal.push("-wal");
            if let Ok(st) = fs::symlink_metadata(wal) {
                sig.push_str(&format!("/wal/{}/{}", st.len(), mtime(&st)));
            }
        }
        if self
            .db
            .prepare_cached("SELECT 1 FROM scanned WHERE name=? AND signature=?")?
            .exists((&key, &sig))?
        {
            self.skipped += 1;
            return Ok(true);
        }
        self.current = Some((key, sig));
        self.files += 1;
        Ok(false)
    }
    fn emit(&mut self, doc: Session) -> Result<()> {
        if doc.messages.iter().map(|m| m.text.len()).sum::<usize>() >= MAX {
            self.warn(OVERSIZED);
            return Ok(());
        }
        match store(self.db, self.v, self.cfg, doc, self.inbox) {
            Ok(changed) => self.changed += usize::from(changed),
            Err(e) if e.is::<TooLarge>() => self.warn(LIMIT_EXCEEDED),
            Err(e) => return Err(e),
        }
        Ok(())
    }
    fn warn(&mut self, msg: &str) {
        self.current = None;
        *self.issues.entry(msg.to_string()).or_default() += 1;
    }
}
pub fn collect(
    db: &Connection,
    v: &Vault,
    cfg: &Config,
    home: &Path,
    root: &Path,
) -> Result<Value> {
    let scope = v.digest(&serde_json::to_vec(&(
        "rust-3",
        &cfg.projects,
        &cfg.exclude,
        &cfg.aliases,
    ))?);
    let mut sink = Collector {
        db,
        v,
        cfg,
        scope,
        inbox: false,
        current: None,
        files: 0,
        skipped: 0,
        changed: 0,
        issues: BTreeMap::new(),
    };
    db.execute_batch("BEGIN IMMEDIATE")?;
    let result = (|| -> Result<_> {
        local::scan(home, &cfg.sources, &mut sink)?;
        sink.finish_file()?;
        sink.inbox = true;
        // Revisit exports once so previously colliding projects can be recovered.
        sink.scope.push_str("-inbox-2");
        imports::scan(&root.join("inbox"), &mut sink)?;
        sink.finish_file()?;
        let result = json!({"files":sink.files,"unchanged":sink.skipped,"updated":sink.changed,
            "warnings":sink.issues.values().sum::<usize>(),"issues":sink.issues});
        set(db, "scan", &result.to_string())?;
        set(db, "last_scan", &now())?;
        Ok(result)
    })();
    if result.is_ok() {
        db.execute_batch("COMMIT")?
    } else {
        db.execute_batch("ROLLBACK")?
    }
    result
}

pub(crate) fn receive(db: &Connection, v: &Vault, git: &GitStore) -> Result<usize> {
    let snap = git.snapshot();
    let old = state(db, "vault_oid")?;
    let Some(marker) = snap.get("vault.bin") else {
        ensure!(
            old.is_none(),
            tr(
                "仓库标记缺失，已停止同步",
                "The repository marker is missing. Sync stopped."
            )
        );
        return Ok(0);
    };
    ensure!(
        v.open("vault.bin", git.read("vault.bin")?)? == MARKER,
        tr("仓库标记无效", "Invalid repository marker.")
    );
    ensure!(
        old.as_ref().is_none_or(|x| x == marker),
        tr("远端已更换", "The remote repository has changed.")
    );
    let mut known: BTreeMap<String, String> = db
        .prepare("SELECT name,oid FROM docs WHERE oid IS NOT NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    ensure!(
        known.keys().all(|k| snap.contains_key(k)),
        tr(
            "远端文件被删除，已暂停同步",
            "A file was deleted from the remote repository. Sync paused."
        )
    );
    known.insert("vault.bin".into(), marker.clone());
    let tx = db.unchecked_transaction()?;
    set(&tx, "vault_oid", marker)?;
    let mut count = 0;
    git.files(&known, &mut |path, bytes| {
        let body = v.open(path, bytes.to_vec())?;
        let doc: Session =
            serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!(tr("远端会话格式无效", "Invalid conversation format in the remote repository.")))?;
        let oid = &snap[path];
        let prior: Option<bool> = tx
            .query_row(
                "SELECT data=? FROM docs WHERE name=? AND own=1",
                (bytes, path),
                |r| r.get(0),
            )
            .optional()?;
        if let Some(equal) = prior {
            ensure!(
                equal
                    || tx
                        .prepare("SELECT 1 FROM publishing WHERE name=? AND digest=?")?
                        .exists((path, v.digest(bytes)))?,
                tr("同一设备出现冲突，请不要复制配置文件", "Conflicting changes share a device ID. Do not copy config.json between devices.")
            );
            tx.execute(
                "UPDATE docs SET oid=?,pending=? WHERE name=?",
                (oid, !equal, path),
            )?;
            tx.execute("DELETE FROM publishing WHERE name=?", [path])?;
        } else {
            let meta = Meta::new(&doc, false);
            let encrypted = v.seal(&format!("meta/{path}"), &serde_json::to_vec(&meta)?)?;
            let fp = v.digest(&body);
            tx.execute(
                "INSERT OR REPLACE INTO docs VALUES(?,?,?,?,0,0,?)",
                params![path, &fp, encrypted, bytes, oid],
            )?;
            write_index(&tx, v, path, &fp, &doc, &meta)?;
            count += 1;
        }
        Ok(())
    })?;
    tx.commit()?;
    Ok(count)
}
fn flush(
    db: &Connection,
    v: &Vault,
    git: &mut GitStore,
    batch: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    for (path, bytes) in batch.iter().filter(|(k, _)| k.as_str() != "vault.bin") {
        tx.execute(
            "INSERT OR REPLACE INTO publishing VALUES(?,?)",
            (path, v.digest(bytes)),
        )?;
    }
    tx.commit()?;
    git.publish(batch)?;
    let tx = db.unchecked_transaction()?;
    set(
        &tx,
        "vault_oid",
        git.snapshot()
            .get("vault.bin")
            .context(tr("远端标记缺失", "The remote archive marker is missing."))?,
    )?;
    for path in batch.keys().filter(|k| k.as_str() != "vault.bin") {
        tx.execute(
            "UPDATE docs SET oid=?,pending=0 WHERE name=?",
            (
                git.snapshot().get(path).context(tr(
                    "提交未包含预期文件",
                    "An expected file is missing from the commit.",
                ))?,
                path,
            ),
        )?;
        tx.execute("DELETE FROM publishing WHERE name=?", [path])?;
    }
    tx.commit()?;
    batch.clear();
    Ok(())
}
pub fn replicate(
    db: &Connection,
    v: &Vault,
    cfg: &Config,
    git: &mut GitStore,
) -> Result<(usize, usize)> {
    db.pragma_update(None, "synchronous", "FULL")?;
    git.pull()?;
    let mut received = receive(db, v, git)?;
    let mut batch = BTreeMap::new();
    if !git.snapshot().contains_key("vault.bin") {
        batch.insert("vault.bin".into(), v.seal("vault.bin", MARKER)?);
    }
    let (mut sent, mut bytes) = (0, 0);
    let mut last = String::new();
    loop {
        let mut stmt=db.prepare("SELECT name,meta,data FROM docs WHERE own=1 AND pending=1 AND name>? AND name NOT IN (SELECT name FROM quarantined) ORDER BY name")?;
        let mut rows = stmt.query([last.clone()])?;
        let mut more = false;
        while let Some(row) = rows.next()? {
            last = row.get(0)?;
            let m: Meta = serde_json::from_slice(&v.open(&format!("meta/{last}"), row.get(1)?)?)?;
            if !cfg.allowed(&m.project) || (!m.inbox && !cfg.sources.contains(&m.source)) {
                continue;
            }
            let data: Vec<u8> = row.get(2)?;
            bytes += data.len();
            batch.insert(last.clone(), data);
            sent += 1;
            if bytes >= 4 << 20 {
                more = true;
                break;
            }
        }
        drop(rows);
        drop(stmt);
        flush(db, v, git, &mut batch)?;
        if !more {
            break;
        }
        bytes = 0;
    }
    if sent != 0 {
        received += receive(db, v, git)?;
    }
    Ok((sent, received))
}
// A restore intentionally skips both the local collectors and publish(), even
// if there are pending records on disk. It must never initialize an empty remote.
fn restore(db: &Connection, v: &Vault, git: &mut GitStore) -> Result<usize> {
    db.pragma_update(None, "synchronous", "FULL")?;
    git.pull()?;
    ensure!(
        git.snapshot().contains_key("vault.bin"),
        tr(
            "仓库还没有可恢复的归档，请先在首台设备运行 sync",
            "There is no archive to restore yet. Run sync on the first device."
        )
    );
    receive(db, v, git)
}

pub fn pull(root: &Path) -> Result<Value> {
    run(root, None, false, false)
}

pub fn sync(root: &Path, home: &Path, offline: bool, scheduled: bool) -> Result<Value> {
    run(root, Some(home), offline, scheduled)
}

fn run(root: &Path, home: Option<&Path>, offline: bool, scheduled: bool) -> Result<Value> {
    let start = Instant::now();
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("worker.lock"))
        .context(tr(
            "无法访问资料库，请先执行 init 并检查目录权限。",
            "Cannot access the archive. Run init first and check directory permissions.",
        ))?;
    if let Err(e) = file.try_lock() {
        if scheduled && matches!(e, fs::TryLockError::WouldBlock) {
            return Ok(json!({"busy":true}));
        }
        return Err(anyhow::Error::from(e).context(tr(
            "无法锁定资料库，请稍后重试。",
            "Cannot lock the archive. Try again later.",
        )));
    }
    let cfg = Config::load(root)?;
    if scheduled && cfg.download_only {
        return Ok(json!({"download_only": true}));
    }
    let remote = !offline && !cfg.remote.is_empty();
    ensure!(
        home.is_some() || remote,
        tr(
            "请先配置恢复仓库地址和首台设备的密钥",
            "Configure the repository address and the key from the first device before restoring."
        )
    );
    let db = connect(root)?;
    if scheduled && recent(&db, remote, cfg.interval)? {
        return Ok(json!({"recent":true}));
    }
    let v = Vault::load(root)?;
    let identity = v.digest(&serde_json::to_vec(&(&cfg.device, "v1"))?);
    ensure!(
        state(&db, "identity")?.is_none_or(|s| s == identity),
        tr(
            "本地数据库与密钥或设备不匹配",
            "The local database does not match the key or device."
        )
    );
    set(&db, "identity", &identity)?;
    set(&db, "last_attempt", &now())?;
    if remote && home.is_some() {
        set(&db, "last_remote_attempt", &now())?;
    }
    set(&db, "error", SYNC_PENDING)?;
    let result = (|| -> Result<Value> {
        if state(&db, "catalog_version")?.as_deref() != Some("2") {
            let tx = db.unchecked_transaction()?;
            rebuild(&tx, &v)?;
            set(&tx, "catalog_version", "2")?;
            tx.commit()?;
        }
        let mut stats = match home {
            Some(home) => collect(&db, &v, &cfg, home, root)?,
            None => json!({"mode":"pull"}),
        };
        if remote {
            let mut git = GitStore::new(&root.join("mirror.git"), &cfg.remote)?;
            let (sent, received) = if home.is_none() {
                (0, restore(&db, &v, &mut git)?)
            } else {
                replicate(&db, &v, &cfg, &mut git)?
            };
            stats["sent"] = sent.into();
            stats["received"] = received.into();
            set(&db, "last_remote", &now())?;
        }
        stats["sessions"] = session_count(&db, &cfg, None, &v)?.into();
        stats["elapsed_ms"] = json!(start.elapsed().as_millis());
        Ok(describe_scan(stats))
    })();
    set(&db, "error", if result.is_ok() { "" } else { SYNC_FAILED })?;
    result
}

// A setup scan must not delay the first network sync on this device.
fn recent(db: &Connection, remote: bool, interval: u64) -> Result<bool> {
    let throttle = if remote {
        "last_remote_attempt"
    } else {
        "last_attempt"
    };
    let Some(last) = state(db, throttle)? else {
        return Ok(false);
    };
    let delta = chrono::Utc::now().timestamp_millis() - stamp(&last);
    Ok((0..(interval as i64 * 1000 - 750)).contains(&delta))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn translated_scan_keeps_machine_keys_and_never_echoes_unrecognized_inputs() {
        let raw = json!({"issues":{"inbox: invalid or unsupported export":2,
            "private-project: invalid JSON":1,"codex: private-message":1,
            "cursor: unreadable composer":"private-value"}});
        let stats = describe_scan(raw.clone());
        assert_eq!(stats["issues"], raw["issues"]);
        assert_eq!(
            stats["issue_messages"],
            json!([{
                "source":"inbox","count":2,
                "message":tr("导出文件无效或格式不受支持","Invalid or unsupported export.")
            }])
        );
        let ok = json!({"warnings":0,"issues":{}});
        assert_eq!(describe_scan(ok.clone()), ok);
    }
    #[test]
    fn install_scan_does_not_throttle_first_network_sync() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = connect(dir.path())?;
        set(&db, "last_attempt", &now())?;
        assert!(recent(&db, false, 300)?);
        assert!(!recent(&db, true, 300)?);
        set(&db, "last_remote_attempt", &now())?;
        assert!(recent(&db, true, 300)?);
        Ok(())
    }

    #[test]
    fn same_export_id_in_distinct_projects_survives_rescan() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("device");
        Config::new(String::new(), vec!["*".into()], vec![], 300)?.init(&root, None)?;
        for project in ["album", "camera"] {
            let p = root.join("inbox/manual").join(project);
            fs::create_dir_all(&p)?;
            fs::write(
                p.join("chat.json"),
                json!({"id":"1","messages":[{"role":"user","content":project}]}).to_string(),
            )?;
        }
        assert_eq!(sync(&root, dir.path(), true, false)?["sessions"], 2);
        connect(&root)?.execute("DELETE FROM scanned", [])?;
        let again = sync(&root, dir.path(), true, false)?;
        assert_eq!(again["sessions"], 2);
        assert_eq!(again["updated"], 0);
        assert!(pull(&root).is_err());
        Ok(())
    }

    #[test]
    fn independent_devices_roundtrip_and_wrong_key() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = std::path::absolute(dir.path())?;
        let repo = root.join("sync.git");
        ensure!(
            std::process::Command::new("git")
                .args(["init", "--bare", "--quiet", "--initial-branch=main"])
                .arg(&repo)
                .status()?
                .success()
        );
        let a = root.join("a");
        let b = root.join("b");
        let wrong = root.join("wrong");
        let cfg = || Config::new(String::new(), vec!["*".into()], vec![], 300);
        let ca = cfg()?;
        let cb = cfg()?;
        ca.init(&a, None)?;
        let keypath = root.join("test.key");
        create(&keypath, &Vault::key(&a)?)?;
        cb.init(&b, Some(&keypath))?;
        cfg()?.init(&wrong, None)?;
        let va = Vault::load(&a)?;
        let vb = Vault::load(&b)?;
        let mut ga = GitStore::local(&a.join("git"), &repo)?;
        let mut gb = GitStore::local(&b.join("git"), &repo)?;
        let da = connect(&a)?;
        let db = connect(&b)?;
        for (folder, txt) in [(&a, "首台电脑的中文交接"), (&b, "第二台电脑的回复")]
        {
            let path = folder.join("inbox/doubao/demo");
            fs::create_dir_all(&path)?;
            fs::write(path.join("note.txt"), txt)?;
            sync(folder, &root, true, false)?;
        }
        assert!(restore(&db, &vb, &mut gb).is_err());
        assert!(gb.snapshot().is_empty());
        assert_eq!(replicate(&da, &va, &ca, &mut ga)?, (1, 0));
        assert_eq!(restore(&db, &vb, &mut gb)?, 1);
        assert_eq!(restore(&db, &vb, &mut gb)?, 0);
        assert_eq!(gb.snapshot().len(), 2);
        assert_eq!(session_count(&db, &cb, None, &vb)?, 2);
        assert_eq!(replicate(&db, &vb, &cb, &mut gb)?, (1, 0));
        assert_eq!(replicate(&da, &va, &ca, &mut ga)?, (0, 1));
        assert_eq!(replicate(&da, &va, &ca, &mut ga)?, (0, 0));
        let history = crate::reader::call(&a, None, "prepare_handoff", &json!({"project":"demo"}))?;
        assert_eq!(history["history"].as_array().unwrap().len(), 2);
        assert!(history.to_string().contains("第二台电脑"));
        let mut bad = GitStore::local(&wrong.join("git"), &repo)?;
        assert!(
            replicate(
                &connect(&wrong)?,
                &Vault::load(&wrong)?,
                &Config::load(&wrong)?,
                &mut bad
            )
            .is_err()
        );
        assert_eq!(ga.snapshot().len(), 3);
        Ok(())
    }
    #[test]
    fn redact() {
        for raw in [
            "Authorization: Bearer abc123",
            "password=abc123",
            "<think>abc123</think>",
            "https://a:abc123@site",
            "api_key: abc123",
            "sk-abc123456789012345",
        ] {
            let mut s = raw.to_owned();
            clean(&mut s);
            assert!(!s.contains("abc123"));
        }
    }
}

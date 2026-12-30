//! Per-session encrypted filters. Only matches go through decryption and JSON parsing.
use crate::i18n::tr;
use crate::{Session, config::Config, vault::Vault};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::Path, time::Duration};

pub fn connect(root: &Path) -> Result<Connection> {
    let db = Connection::open(root.join("history.db"))?;
    db.busy_timeout(Duration::from_secs(20))?;
    db.execute_batch("
      PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
      PRAGMA trusted_schema=OFF; PRAGMA cache_size=-2048; PRAGMA temp_store=FILE;
      CREATE TABLE IF NOT EXISTS state(name TEXT PRIMARY KEY,value TEXT);
      CREATE TABLE IF NOT EXISTS scanned(name TEXT PRIMARY KEY,signature TEXT);
      CREATE TABLE IF NOT EXISTS publishing(name TEXT PRIMARY KEY,digest TEXT);
      CREATE TABLE IF NOT EXISTS docs(name TEXT PRIMARY KEY,fingerprint TEXT,meta BLOB,data BLOB,own INTEGER,pending INTEGER,oid TEXT);
      CREATE INDEX IF NOT EXISTS queue ON docs(pending,name) WHERE pending=1;
      CREATE INDEX IF NOT EXISTS published ON docs(name,oid) WHERE oid IS NOT NULL;
      CREATE TABLE IF NOT EXISTS quarantined(name TEXT PRIMARY KEY);
      CREATE TABLE IF NOT EXISTS catalog(name TEXT PRIMARY KEY,fp TEXT,stamp INTEGER,project TEXT,brief BLOB);
      CREATE INDEX IF NOT EXISTS recent ON catalog(stamp DESC,name);
      CREATE INDEX IF NOT EXISTS by_project ON catalog(project,stamp DESC,name);
      CREATE TABLE IF NOT EXISTS filters(name TEXT PRIMARY KEY,mask BLOB);
    ")?;
    Ok(db)
}
/// Count visible versions and local uploads in one project, without opening
/// transcripts. Published and remote-only versions still count as sessions.
pub(crate) fn project_counts(
    db: &Connection,
    cfg: &Config,
    project: &str,
    v: &Vault,
) -> Result<(usize, usize)> {
    if !cfg.allowed(project) {
        return Ok((0, 0));
    }
    Ok(db.query_row(
        "SELECT count(DISTINCT substr(c.name,39,64) || c.fp), count(d.name)
         FROM catalog c LEFT JOIN docs d
           ON d.name=c.name AND d.fingerprint=c.fp AND d.own=1 AND d.pending=1
         WHERE c.project=? AND c.name NOT IN (SELECT name FROM quarantined)",
        [v.digest(project.as_bytes())],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

/// Count the same visible versions as list_projects and search_sessions, without
/// opening any transcript. Device copies share a session digest and fingerprint.
pub fn session_count(
    db: &Connection,
    cfg: &Config,
    scope: Option<&str>,
    v: &Vault,
) -> Result<usize> {
    if let Some(project) = scope {
        return Ok(project_counts(db, cfg, project, v)?.0);
    }
    // data/<32 hex device>/<64 hex session>.bin. The fixed-width ID starts
    // at SQLite character 39. Keep different edits of the same session visible.
    const COUNT: &str = "SELECT project, count(DISTINCT substr(name,39,64) || fp)
        FROM catalog WHERE name NOT IN (SELECT name FROM quarantined)
        GROUP BY project";
    let digest = |p: &String| v.digest(p.as_bytes());
    let excluded: HashSet<_> = cfg.exclude.iter().map(digest).collect();
    let allowed = (!cfg.projects.iter().any(|p| p == "*"))
        .then(|| cfg.projects.iter().map(digest).collect::<HashSet<_>>());
    let mut query = db.prepare(COUNT)?;
    let mut rows = query.query([])?;
    let mut total = 0;
    while let Some(row) = rows.next()? {
        let project = row.get_ref(0)?.as_str()?;
        if allowed.as_ref().is_none_or(|set| set.contains(project)) && !excluded.contains(project) {
            total += row.get::<_, usize>(1)?;
        }
    }
    Ok(total)
}
pub fn state(db: &Connection, name: &str) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT value FROM state WHERE name=?", [name], |r| r.get(0))
        .optional()?)
}
pub fn set(db: &Connection, name: &str, value: &str) -> Result<()> {
    db.execute("INSERT OR REPLACE INTO state VALUES (?,?)", (name, value))?;
    Ok(())
}
pub fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}
pub fn stamp(t: &str) -> i64 {
    DateTime::parse_from_rfc3339(t).map_or(0, |x| x.timestamp_millis())
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Meta {
    pub project: String,
    pub source: String,
    pub title: String,
    pub updated: String,
    pub count: usize,
    #[serde(default)]
    pub inbox: bool,
}
impl Meta {
    pub fn new(d: &Session, inbox: bool) -> Self {
        Self {
            project: d.project.clone(),
            source: d.source.clone(),
            title: d.title.clone(),
            updated: d.updated.clone(),
            count: d.messages.len(),
            inbox,
        }
    }
}
pub fn fold(s: &str) -> String {
    if s.is_ascii() {
        s.to_ascii_lowercase()
    } else {
        s.chars().flat_map(char::to_lowercase).collect()
    }
}
// Hash byte trigrams for CJK and Latin substrings. Arbitrary collisions only add candidates.
#[inline]
fn positions(b: &[u8], len: usize) -> [usize; 2] {
    let v = u32::from_le_bytes([b[0], b[1], b[2], 0]);
    let h = v.wrapping_mul(0x9e3779b1);
    let mask = len * 8 - 1;
    [
        ((h ^ (h >> 16)) as usize) & mask,
        ((v.wrapping_mul(0x85ebca6b) >> 9) as usize) & mask,
    ]
}
fn filter(d: &Session) -> Vec<u8> {
    let size = d.messages.iter().map(|m| m.text.len()).sum::<usize>();
    let mut mask = vec![0u8; size.clamp(128, 32768).next_power_of_two()];
    for text in d
        .messages
        .iter()
        .map(|m| m.text.as_str())
        .chain([d.title.as_str(), d.project.as_str()])
    {
        let normalized = fold(text);
        for window in normalized.as_bytes().windows(3) {
            for bit in positions(window, mask.len()) {
                mask[bit >> 3] |= 1 << (bit & 7);
            }
        }
    }
    mask
}
pub fn maybe(mask: &[u8], q: &str) -> bool {
    !mask.len().is_power_of_two()
        || q.as_bytes().windows(3).take(64).all(|w| {
            positions(w, mask.len())
                .iter()
                .all(|&b| mask[b >> 3] & (1 << (b & 7)) != 0)
        })
}
pub fn write_index(
    db: &Connection,
    v: &Vault,
    name: &str,
    fp: &str,
    d: &Session,
    meta: &Meta,
) -> Result<()> {
    let brief = v.wrap(&format!("brief/{name}"), serde_json::to_vec(meta)?)?;
    let encrypted = v.wrap(&format!("mask/{name}"), filter(d))?;
    db.prepare_cached("INSERT OR REPLACE INTO catalog VALUES(?,?,?,?,?)")?
        .execute(params![
            name,
            fp,
            stamp(&d.updated),
            v.digest(d.project.as_bytes()),
            brief
        ])?;
    db.prepare_cached("INSERT OR REPLACE INTO filters VALUES(?,?)")?
        .execute((name, encrypted))?;
    Ok(())
}
pub fn rebuild(db: &Connection, v: &Vault) -> Result<()> {
    // Migrate v1 incrementally, without loading the archive into memory.
    let mut stmt=db.prepare("SELECT name, fingerprint,meta,data FROM docs WHERE NOT EXISTS(SELECT 1 FROM catalog c WHERE c.name=docs.name AND c.fp=docs.fingerprint)")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let meta: Meta = serde_json::from_slice(&v.open(&format!("meta/{name}"), row.get(2)?)?)?;
        let d: Session = serde_json::from_slice(&v.open(&name, row.get(3)?)?)?;
        ensure!(
            d.project == meta.project,
            tr(
                "归档项目校验失败",
                "The project in the archive does not match the index."
            )
        );
        write_index(db, v, &name, row.get_ref(1)?.as_str()?, &d, &meta)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn count_matches_visible_sessions_across_devices() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("archive");
        let mut cfg = Config::new(String::new(), vec!["*".into()], vec![], 300)?;
        cfg.init(&root, None)?;
        let v = Vault::load(&root)?;
        let db = connect(&root)?;
        for (device, id, project, title) in [
            ("a", "1", "相册", "原文"),
            ("b", "1", "相册", "原文"),
            ("c", "1", "相册", "分歧版本"),
            ("a", "2", "相册", "原文"),
            ("a", "3", "其他", "独立会话"),
            ("a", "4", "相册", "隔离中"),
        ] {
            let name = format!("data/{}/{}.bin", device.repeat(32), id.repeat(64));
            let doc = Session {
                project: project.into(),
                title: title.into(),
                ..Default::default()
            };
            let fp = v.digest(&serde_json::to_vec(&doc)?);
            write_index(&db, &v, &name, &fp, &doc, &Meta::new(&doc, true))?;
            let local = device == "a";
            db.execute(
                "INSERT INTO docs(name,fingerprint,own,pending) VALUES(?,?,?,?)",
                params![name, fp, local, local && id != "2"],
            )?;
            if id == "4" {
                db.execute("INSERT INTO quarantined VALUES(?)", [&name])?;
            }
        }
        for (scope, expected) in [(None, 4), (Some("相册"), 3), (Some("其他"), 1)] {
            let call = |method| crate::reader::call(&root, scope, method, &serde_json::Value::Null);
            assert_eq!(call("sync_status")?["sessions"], expected);
            assert_eq!(call("search_sessions")?.as_array().unwrap().len(), expected);
            let listed: usize = call("list_projects")?
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["sessions"].as_u64().unwrap() as usize)
                .sum();
            assert_eq!(listed, expected);
        }
        let status = |project| {
            crate::reader::call(
                &root,
                Some(project),
                "sync_status",
                &serde_json::Value::Null,
            )
        };
        assert_eq!(status("相册")?["pending"], 1);
        assert_eq!(status("其他")?["pending"], 1);
        assert_eq!(
            status("empty")?,
            serde_json::json!({"sessions":0,"pending":0})
        );
        cfg.exclude.push("其他".into());
        // The MCP process may outlive its original project authorization.
        std::fs::write(root.join("config.json"), serde_json::to_vec(&cfg)?)?;
        assert_eq!(
            status("其他")?,
            serde_json::json!({"sessions":0,"pending":0})
        );
        assert_eq!(session_count(&db, &cfg, None, &v)?, 3);
        assert_eq!(session_count(&db, &cfg, Some("其他"), &v)?, 0);
        cfg.projects = vec!["其他".into(), "相册".into()];
        assert_eq!(session_count(&db, &cfg, None, &v)?, 3);
        cfg.projects = vec!["其他".into()];
        assert_eq!(session_count(&db, &cfg, None, &v)?, 0);
        Ok(())
    }

    #[test]
    fn masks_do_not_drop_matches() {
        let mut d = Session {
            title: "标题".into(),
            project: "照片".into(),
            ..Default::default()
        };
        d.messages.push(crate::Message {
            text: "文本测试Coding开发ΣΔ".into(),
            ..Default::default()
        });
        for q in [
            "文本",
            "测试Coding开",
            "coDINg",
            "ΣΔ",
            "开",
            "标题",
            "照片",
            "x",
            "1a",
        ] {
            assert!(maybe(&filter(&d), &fold(q)));
        }
        assert!(!maybe(&filter(&d), "no such phrase anywhere"));
    }
}

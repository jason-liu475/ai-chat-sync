//! Preserve local-only history when a device adopts a different vault key.
use crate::{
    Session,
    config::Config,
    index::{Meta, state, write_index},
    vault::Vault,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags, params};
use std::{collections::HashSet, fs, path::Path};
use zeroize::Zeroizing;

fn check_identity(db: &Connection, v: &Vault, cfg: &Config) -> Result<()> {
    let expected = v.digest(&serde_json::to_vec(&(&cfg.device, "v1"))?);
    ensure!(
        state(db, "identity")?.is_none_or(|id| id == expected),
        crate::i18n::tr(
            "资料库与设备或密钥不匹配，已停止合并",
            "Merge stopped because the archive does not match the device or key."
        )
    );
    Ok(())
}

// Called after restoring the remote and rescanning local sources in a staging
// directory. Never rewrite the original database or copy its encrypted indexes.
pub(super) fn preserve(
    old_root: &Path,
    db: &Connection,
    new_vault: &Vault,
    cfg: &Config,
) -> Result<usize> {
    let old_cfg = Config::load(old_root)?;
    let old_vault = Vault::load(old_root)?;
    let path = old_root.join("history.db");
    ensure!(
        fs::symlink_metadata(&path)?.is_file(),
        crate::i18n::tr("原资料库文件无效", "The original archive file is invalid.")
    );
    let old = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    old.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA cache_size=-1024")?;
    let source = old.unchecked_transaction()?;
    let tx = db.unchecked_transaction()?;
    check_identity(&source, &old_vault, &old_cfg)?;
    check_identity(&tx, new_vault, cfg)?;

    // The authenticated body includes the normalized project and source.
    // Only fingerprints need to be retained in memory, never full transcripts.
    let mut seen: HashSet<String> = tx
        .prepare("SELECT fp FROM catalog WHERE name NOT IN (SELECT name FROM quarantined)")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let prefix = format!("data/{}/", old_cfg.device);
    let mut query = source.prepare(
        "SELECT name, fingerprint, meta, data FROM docs
         WHERE own=1 AND oid IS NULL AND name NOT IN (SELECT name FROM quarantined)
         ORDER BY name",
    )?;
    let mut rows = query.query([])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let old_name = row.get_ref(0)?.as_str()?;
        ensure!(
            old_name.starts_with(&prefix),
            crate::i18n::tr(
                "原会话与设备不匹配，已停止合并",
                "Merge stopped because an original conversation does not match the device."
            )
        );
        let meta: Meta =
            serde_json::from_slice(&old_vault.open(&format!("meta/{old_name}"), row.get(2)?)?)
                .map_err(|_| {
                    anyhow::anyhow!(crate::i18n::tr(
                        "原会话索引格式无效",
                        "Invalid original conversation index."
                    ))
                })?;
        if ![&old_cfg, cfg]
            .iter()
            .all(|c| c.allowed(&meta.project) && (meta.inbox || c.sources.contains(&meta.source)))
        {
            continue;
        }
        let body = Zeroizing::new(old_vault.open(old_name, row.get(3)?)?);
        ensure!(
            old_vault.digest(&body) == row.get_ref(1)?.as_str()?,
            crate::i18n::tr(
                "原会话指纹不匹配，已停止合并",
                "Merge stopped because a conversation fingerprint did not match."
            )
        );
        let fp = new_vault.digest(&body);
        if !seen.insert(fp.clone()) {
            continue;
        }
        let doc: Session = serde_json::from_slice(&body).map_err(|_| {
            anyhow::anyhow!(crate::i18n::tr(
                "原会话格式无效",
                "Invalid original conversation format."
            ))
        })?;
        ensure!(
            (doc.project == meta.project) && (doc.source == meta.source),
            crate::i18n::tr(
                "原会话与授权信息不匹配，已停止合并",
                "Merge stopped because a conversation does not match the authorized scope."
            )
        );
        // Session IDs are not serialized in v1. Use a separate namespace for
        // these snapshots and never overwrite an existing device's record.
        let id = new_vault.digest(format!("preserved-v1/{old_name}").as_bytes());
        let name = format!("data/{}/{id}.bin", cfg.device);
        let data = new_vault.seal(&name, &body)?;
        ensure!(
            data.len() <= 64 << 20,
            crate::i18n::tr(
                "单条会话密文超限，已停止合并",
                "Merge stopped because an encrypted conversation exceeds the size limit."
            )
        );
        let meta = Meta::new(&doc, meta.inbox);
        let encrypted = new_vault.seal(&format!("meta/{name}"), &serde_json::to_vec(&meta)?)?;
        tx.execute(
            "INSERT INTO docs VALUES(?,?,?,?,1,1,NULL)",
            params![&name, &fp, encrypted, data],
        )?;
        write_index(&tx, new_vault, &name, &fp, &doc, &meta)?;
        count += 1;
    }
    tx.commit()?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, archive::store, index, reader};
    use serde_json::json;

    fn sample(project: &str, id: &str) -> Session {
        Session {
            source: "codex".into(),
            session_id: id.into(),
            project: project.into(),
            messages: vec![Message {
                role: "user".into(),
                text: "仅存于旧资料库".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn preserves_only_authorized_local_snapshots_and_reindexes() -> Result<()> {
        let t = tempfile::tempdir()?;
        let old = t.path().join("old");
        let new = t.path().join("new");
        let a = Config::new(String::new(), vec!["*".into()], vec!["codex".into()], 300)?;
        let mut b = Config::new(String::new(), vec!["*".into()], vec![], 300)?;
        b.exclude.push("excluded".into());
        a.init(&old, None)?;
        b.init(&new, None)?;
        let va = Vault::load(&old)?;
        let vb = Vault::load(&new)?;
        let src = index::connect(&old)?;
        let dest = index::connect(&new)?;
        store(&src, &va, &a, sample("published", "a"), true)?;
        src.execute("UPDATE docs SET oid='published'", [])?;
        store(&src, &va, &a, sample("isolated", "b"), true)?;
        src.execute(
            "INSERT INTO quarantined SELECT name FROM docs WHERE oid IS NULL",
            [],
        )?;
        store(&src, &va, &a, sample("disabled-source", "c"), false)?;
        for p in ["excluded", "rescanned", "archive-only"] {
            store(&src, &va, &a, sample(p, p), true)?;
        }
        store(&dest, &vb, &b, sample("rescanned", "rescanned"), true)?;
        assert_eq!(preserve(&old, &dest, &vb, &b)?, 1);
        assert_eq!(preserve(&old, &dest, &vb, &b)?, 0);
        let count = |db: &Connection| {
            db.query_row("SELECT count(*) FROM docs", [], |r| r.get::<_, usize>(0))
        };
        assert_eq!(count(&src)?, 6);
        assert_eq!(count(&dest)?, 2);
        let matches = reader::call(
            &new,
            None,
            "search_sessions",
            &json!({"query":"仅存于旧资料库","project":"archive-only"}),
        )?;
        assert_eq!(matches.as_array().unwrap().len(), 1);
        Ok(())
    }

    #[test]
    fn corruption_rolls_back_all_imports() -> Result<()> {
        let t = tempfile::tempdir()?;
        let old = t.path().join("old");
        let cfg = Config::new(String::new(), vec!["*".into()], vec![], 300)?;
        cfg.init(&old, None)?;
        let src = index::connect(&old)?;
        let va = Vault::load(&old)?;
        let dest = index::connect(t.path())?;
        let vb = Vault::from_key(&[7; 32])?;
        for p in ["a", "b"] {
            store(&src, &va, &cfg, sample(p, p), true)?;
        }
        src.execute(
            "UPDATE docs SET data=x'00' WHERE name=(SELECT max(name) FROM docs)",
            [],
        )?;
        assert!(preserve(&old, &dest, &vb, &cfg).is_err());
        for table in ["docs", "catalog", "filters"] {
            assert!(
                !dest
                    .prepare(&format!("SELECT 1 FROM {table}"))?
                    .exists([])?
            );
        }
        Ok(())
    }
}

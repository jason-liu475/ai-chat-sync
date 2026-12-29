//! A single orphan commit. Old clients only inspect the default branch.
use super::*;

const BRANCH: &str = "refs/heads/ai-chat-recovery-v1";
const CACHE: &str = "refs/aichat/recovery";
const FILE: &str = "recovery.bin";
const LIMIT: usize = 1024;

impl GitStore {
    fn recovery_auth(&self) -> Result<Option<Basic>> {
        ensure!(
            self.head.as_ref().is_some_and(|head| !head.is_empty())
                && self.entries.contains_key(VAULT),
            crate::i18n::tr(
                "请先同步会话，在私有仓库建立加密归档。",
                "Sync your conversations first to create an encrypted archive in the private repository."
            )
        );
        let (auth, default) = self.authorization()?;
        ensure!(
            default == self.branch && default != BRANCH,
            crate::i18n::tr(
                "默认分支异常或已变更，请核对仓库后重新同步。",
                "The default branch changed or is invalid. Check the repository and sync again."
            )
        );
        Ok(auth)
    }

    fn recovery_tip(&self, auth: Option<&Basic>) -> Result<Option<String>> {
        let refs = self.network(
            &["ls-remote", "--refs", &self.remote, &self.branch, BRANCH],
            auth,
        )?;
        let mut archive = None;
        let mut tip = None;
        for line in std::str::from_utf8(&refs)?.lines() {
            let (oid, name) = line.split_once('\t').context(crate::i18n::tr(
                "远端分支信息异常。",
                "Invalid remote branch information.",
            ))?;
            ensure!(
                is_hex(oid, 40),
                crate::i18n::tr("远端提交标识异常。", "Invalid remote commit ID.")
            );
            match name {
                BRANCH if tip.is_none() => tip = Some(oid.to_owned()),
                branch if branch == self.branch && archive.is_none() => archive = Some(oid),
                _ => bail!(crate::i18n::tr(
                    "远端分支信息异常。",
                    "Invalid remote branch information."
                )),
            }
        }
        ensure!(
            archive == self.head.as_deref(),
            crate::i18n::tr(
                "远端会话已更新，请刷新后重试。",
                "Remote conversations changed. Refresh and try again."
            )
        );
        Ok(tip)
    }

    pub fn read_recovery(&self) -> Result<Option<Vec<u8>>> {
        let auth = self.recovery_auth()?;
        let Some(tip) = self.recovery_tip(auth.as_ref())? else {
            return Ok(None);
        };
        let cached = self.small(&["for-each-ref", "--format=%(objectname)", CACHE])?;
        if cached != tip {
            self.network(
                &[
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--no-recurse-submodules",
                    "--no-write-fetch-head",
                    "--depth=1",
                    &self.remote,
                    &format!("{BRANCH}:{CACHE}"),
                ],
                auth.as_ref(),
            )?;
            ensure!(
                self.small(&["rev-parse", "--verify", CACHE])? == tip,
                crate::i18n::tr(
                    "恢复分支已变更，请刷新后重试。",
                    "The recovery branch changed. Refresh and try again."
                )
            );
        }
        // A shallow fetch masks parents in rev-list. Inspect the stored commit
        // header directly, and bound all object reads before parsing.
        let commit = run_timed(self.git(&["cat-file", "commit", &tip]), &[], 20, 4096)?;
        let (headers, _) =
            std::str::from_utf8(&commit)?
                .split_once("\n\n")
                .context(crate::i18n::tr(
                    "恢复分支提交异常。",
                    "Invalid recovery branch commit.",
                ))?;
        ensure!(
            !headers.lines().any(|line| line.starts_with("parent ")),
            crate::i18n::tr(
                "恢复分支必须为独立的根提交。",
                "The recovery branch must contain a single independent root commit."
            )
        );
        let tree = run_timed(self.git(&["ls-tree", "-lz", &tip]), &[], 20, 512)?;
        let (info, path) = std::str::from_utf8(&tree)?
            .strip_suffix('\0')
            .and_then(|line| line.split_once('\t'))
            .context(crate::i18n::tr(
                "恢复分支目录异常。",
                "Invalid recovery branch directory.",
            ))?;
        let mut fields = info.split_ascii_whitespace();
        ensure!(
            path == FILE && fields.next() == Some("100644") && fields.next() == Some("blob"),
            crate::i18n::tr(
                "恢复分支包含非预期文件。",
                "The recovery branch contains unexpected files."
            )
        );
        let oid = fields.next().unwrap_or("");
        let size = fields.next().and_then(|n| n.parse::<usize>().ok());
        ensure!(
            is_hex(oid, 40)
                && size.is_some_and(|n| (1..=LIMIT).contains(&n))
                && fields.next().is_none(),
            crate::i18n::tr(
                "恢复文件大小或格式异常。",
                "Invalid recovery file size or format."
            )
        );
        let bytes = run_timed(self.git(&["cat-file", "blob", oid]), &[], 20, LIMIT)?;
        ensure!(
            Some(bytes.len()) == size,
            crate::i18n::tr("恢复文件不完整。", "The recovery file is incomplete.")
        );
        Ok(Some(bytes))
    }

    pub fn create_recovery(&self, bytes: &[u8]) -> Result<()> {
        ensure!(
            (1..=LIMIT).contains(&bytes.len()),
            crate::i18n::tr("恢复文件大小无效。", "Invalid recovery file size.")
        );
        let auth = self.recovery_auth()?;
        ensure!(
            self.recovery_tip(auth.as_ref())?.is_none(),
            crate::i18n::tr(
                "仓库已设置恢复密码，不能覆盖。",
                "This repository already has a recovery password. It cannot be overwritten."
            )
        );
        // This commit has no parent. A normal push cannot fast-forward over
        // another device's concurrent creation, even if both saw no branch.
        let commit = self.commit(None, &[(FILE, bytes)])?;
        let auth = self.recovery_auth()?;
        self.network(
            &[
                "push",
                "--quiet",
                "--no-verify",
                &self.remote,
                &format!("{commit}:{BRANCH}"),
            ],
            auth.as_ref(),
        )
        .context(crate::i18n::tr(
            "无法确认恢复文件是否创建成功，请先检查恢复状态。",
            "Could not confirm creation of the recovery file. Check backup status first.",
        ))?;
        ensure!(
            self.read_recovery()?.as_deref() == Some(bytes),
            crate::i18n::tr(
                "恢复文件回读不一致，请检查仓库。",
                "The recovery file read back from the server did not match. Check the repository."
            )
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(dir: &Path) -> Result<(GitStore, GitStore)> {
        let remote = dir.join("restore.git");
        ensure!(
            base_cmd(dir)
                .args([
                    "init",
                    "--bare",
                    "--quiet",
                    "--template=",
                    "--initial-branch=main",
                    "--object-format=sha1"
                ])
                .arg(&remote)
                .status()?
                .success()
        );
        Ok((
            GitStore::local(&dir.join("a"), &remote)?,
            GitStore::local(&dir.join("b"), &remote)?,
        ))
    }

    #[test]
    fn recovery_creation_is_exclusive_and_independent_of_the_archive() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (mut a, mut b) = pair(temp.path())?;
        assert!(a.read_recovery().is_err());
        a.pull()?;
        assert!(a.create_recovery(b"no archive").is_err());
        a.publish(&BTreeMap::from([(VAULT.into(), b"marker".to_vec())]))?;
        b.pull()?;
        assert!(a.create_recovery(&[]).is_err());
        assert!(a.create_recovery(&[0; LIMIT + 1]).is_err());
        assert_eq!(b.read_recovery()?, None);
        let before = b.head.clone();
        let (left, right) = std::thread::scope(|scope| {
            let left = scope.spawn(|| a.create_recovery(b"fixture-a\0\n"));
            let right = scope.spawn(|| b.create_recovery(b"fixture-b\0\n"));
            (left.join().unwrap(), right.join().unwrap())
        });
        assert_ne!(left.is_ok(), right.is_ok(), "{left:?} {right:?}");
        let winner = if left.is_ok() {
            b"fixture-a\0\n"
        } else {
            b"fixture-b\0\n"
        };
        assert!(a.create_recovery(b"attempted overwrite").is_err());
        assert_eq!(b.read_recovery()?.unwrap(), winner);
        assert_eq!(a.read_recovery()?, b.read_recovery()?);
        b.pull()?;
        assert_eq!(b.head, before);
        assert_eq!(b.snapshot().len(), 1);
        assert_eq!(b.read(VAULT)?, b"marker");
        assert!(b.read(FILE).is_err());
        let path = format!("data/{}/{}.bin", "a".repeat(32), "b".repeat(64));
        b.publish(&BTreeMap::from([(path.clone(), b"new record".to_vec())]))?;
        a.pull()?;
        assert_eq!(a.read(&path)?, b"new record");
        assert_eq!(a.read_recovery()?.unwrap(), winner);
        Ok(())
    }

    #[test]
    fn refuses_non_orphan_recovery_even_after_shallow_fetch() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let (mut a, mut b) = pair(temp.path())?;
        a.publish(&BTreeMap::from([(VAULT.into(), b"marker".to_vec())]))?;
        let root = a.commit(None, &[(FILE, b"fixture")])?;
        let child = a.commit(Some(&root), &[(FILE, b"replacement")])?;
        a.network(
            &[
                "push",
                "--quiet",
                "--no-verify",
                &a.remote,
                &format!("{child}:{BRANCH}"),
            ],
            None,
        )?;
        b.pull()?;
        assert!(
            b.read_recovery()
                .unwrap_err()
                .to_string()
                .contains(crate::i18n::tr("根提交", "root commit"))
        );
        assert!(b.create_recovery(b"refuse overwrite").is_err());
        Ok(())
    }
}

use crate::i18n::tr;
use crate::{transport::validate_remote, vault::*};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};
use zeroize::Zeroizing;
pub const SOURCES: [&str; 5] = ["codex", "claude", "cursor", "gemini", "opencode"];

#[derive(Serialize, Deserialize, Debug)]
pub struct Config {
    pub version: u32,
    pub device: String,
    pub remote: String,
    // Provisioning and enabling background uploads are separate decisions.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pending_remote: String,
    // A download-only restore does not authorize scheduled imports on this device.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub download_only: bool,
    pub projects: Vec<String>,
    pub exclude: Vec<String>,
    pub sources: Vec<String>,
    pub aliases: BTreeMap<String, String>,
    pub interval: u64,
}
impl Config {
    pub fn load(root: &Path) -> Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            private_root(root)?;
            let cfg = fs::symlink_metadata(root.join("config.json")).context(tr(
                "需要先执行 init",
                "Run init first to create the local archive.",
            ))?;
            ensure!(
                cfg.is_file() && cfg.mode() & 0o022 == 0,
                tr(
                    "config.json 必须为其他用户不可写的普通文件",
                    "config.json must be a regular file that other users cannot modify."
                )
            );
        }
        let text = fs::read_to_string(root.join("config.json")).context(tr(
            "需要先执行 init",
            "Run init first to create the local archive.",
        ))?;
        let mut res: Self =
            serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| {
                anyhow::anyhow!(tr("config.json 格式错误", "Invalid config.json format."))
            })?;
        res.validate()?;
        // Older restores kept their bound Git mirror even if the pending URL was discarded.
        // A fresh local archive and a newly staged repository do not have a mirror.
        res.download_only =
            res.remote.is_empty() && (res.download_only || root.join("mirror.git").try_exists()?);
        Ok(res)
    }
    pub fn validate(&mut self) -> Result<()> {
        ensure!(
            self.version == 1
                && self.device.len() == 32
                && self
                    .device
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            tr("设备配置无效", "Invalid device configuration.")
        );
        ensure!(
            (30..=86400).contains(&self.interval),
            tr(
                "同步间隔为 30 到 86400 秒",
                "The sync interval must be between 30 and 86,400 seconds."
            )
        );
        ensure!(
            !self.projects.is_empty()
                && self
                    .projects
                    .iter()
                    .chain(&self.exclude)
                    .all(|s| !s.trim().is_empty()),
            tr(
                "请指定允许归档的项目",
                "Specify which projects may be archived."
            )
        );
        ensure!(
            self.aliases
                .iter()
                .all(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty()),
            tr("项目映射无效", "Invalid project alias.")
        );
        ensure!(
            self.sources.iter().all(|s| SOURCES.contains(&s.as_str())),
            tr("未知的本地数据来源", "Unknown local source.")
        );
        if !self.remote.is_empty() {
            self.remote = validate_remote(&self.remote)?;
        }
        if !self.pending_remote.is_empty() {
            ensure!(
                self.remote.is_empty(),
                tr(
                    "已有同步地址，请先核对配置中的待启用地址",
                    "A sync repository is already configured. Check the pending repository address in config.json."
                )
            );
            self.pending_remote = validate_remote(&self.pending_remote)?;
        }
        Ok(())
    }
    pub fn new(
        remote: String,
        projects: Vec<String>,
        sources: Vec<String>,
        interval: u64,
    ) -> Result<Self> {
        let mut c = Self {
            version: 1,
            device: hex::encode(random::<16>()?),
            remote,
            pending_remote: String::new(),
            download_only: false,
            projects,
            exclude: vec![],
            sources,
            aliases: BTreeMap::new(),
            interval,
        };
        c.validate()?;
        Ok(c)
    }
    pub fn init(&self, root: &Path, key_file: Option<&Path>) -> Result<()> {
        let key = match key_file {
            Some(p) => read_raw_key(p)?,
            None => Zeroizing::new(random::<32>()?.to_vec()),
        };
        self.init_with_key(root, &key)
    }
    pub(crate) fn init_with_key(&self, root: &Path, key: &[u8]) -> Result<()> {
        ensure!(
            key.len() == 32,
            tr("无效的恢复密钥", "Invalid recovery key.")
        );
        ensure!(
            !root.is_symlink() && (!root.exists() || fs::read_dir(root)?.next().is_none()),
            tr(
                "请使用空目录，不能覆盖已有资料库",
                "Choose an empty directory. An existing archive cannot be overwritten."
            )
        );
        let wrapped = protect(key, false)?;
        let mut dirs = fs::DirBuilder::new();
        dirs.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dirs.mode(0o700);
        }
        dirs.create(root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
            private_root(root)?;
        }
        create(&root.join(".gitignore"), b"*\n")?;
        create(&root.join("vault.key"), &wrapped)?;
        create(&root.join("config.json"), &serde_json::to_vec_pretty(self)?)?;
        dirs.recursive(false).create(root.join("inbox"))?;
        Ok(())
    }
    pub fn allowed(&self, p: &str) -> bool {
        self.projects.iter().any(|s| s == "*" || s == p) && !self.exclude.iter().any(|s| s == p)
    }
    pub fn project(&self, original: &str) -> String {
        let path = original.replace('\\', "/");
        let path = path.trim_end_matches('/');
        let mut best = 0;
        let mut project = path.rsplit('/').next().unwrap_or("");
        for (prefix, alias) in &self.aliases {
            let prefix = prefix.replace('\\', "/");
            let prefix = prefix.trim_end_matches('/');
            if prefix.len() > best
                && path
                    .strip_prefix(prefix)
                    .is_some_and(|s| s.is_empty() || s.starts_with('/'))
            {
                best = prefix.len();
                project = alias;
            }
        }
        if project.is_empty() {
            "未归类".into()
        } else {
            project.chars().take(200).collect()
        }
    }
}
pub fn backup(root: &Path, path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    ensure!(
        !parent.starts_with(root.canonicalize()?)
            && !parent.ancestors().any(|p| p.join(".git").exists()),
        tr(
            "请将恢复密钥备份到资料目录和 Git 工作区以外的离线介质",
            "Save the recovery key on offline storage outside the archive directory and any Git working tree."
        )
    );
    create(path, &Vault::key(root)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn key_file_roundtrip_and_size_validation() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let key = temp.path().join("test.key");
        create(&key, &[7; 32])?;
        let cfg = Config::new(String::new(), vec!["*".into()], vec![], 300)?;
        let root = temp.path().join("test data");
        cfg.init(&root, Some(&key))?;
        assert_eq!(&**Vault::key(&root)?, &[7; 32]);
        for len in [0, 31, 33] {
            fs::write(&key, vec![0; len])?;
            let invalid = temp.path().join("invalid");
            assert!(cfg.init(&invalid, Some(&key)).is_err());
            assert!(!invalid.exists());
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn unix_rejects_shared_or_linked_secrets_and_writable_config() -> Result<()> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("data");
        let cfg = Config::new(String::new(), vec!["*".into()], vec![], 300)?;
        cfg.init(&root, None)?;
        let key = root.join("vault.key");
        let config = root.join("config.json");
        for path in [&key, &config, &root, &root.join("inbox")] {
            assert_eq!(fs::metadata(path)?.mode() & 0o077, 0);
        }
        Config::load(&root)?;
        Vault::load(&root)?;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755))?;
        assert!(Config::load(&root).is_err());
        assert!(Vault::key(&root).is_err());
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(&config, fs::Permissions::from_mode(0o660))?;
        assert!(Config::load(&root).is_err());
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644))?;
        assert!(Vault::key(&root).is_err());
        let moved = root.join("old.key");
        fs::rename(&key, &moved)?;
        fs::set_permissions(&moved, fs::Permissions::from_mode(0o600))?;
        symlink(&moved, &key)?;
        assert!(Vault::key(&root).is_err());
        Ok(())
    }
}

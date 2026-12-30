//! Passwords arrive only in memory from the native desktop client. No command-line arguments,
//! browser storage, Git credentials, or plaintext key files are used for recovery.
mod envelope;
mod migrate;

use crate::{
    archive,
    config::{Config, SOURCES},
    index, repository,
    transport::{self, GitStore},
    vault::{Vault, random},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use zeroize::Zeroizing;

static BUSY: Mutex<()> = Mutex::new(());
fn busy_message() -> &'static str {
    crate::i18n::tr(
        "正在同步或恢复，请稍后重试。",
        "Sync or recovery is in progress. Try again shortly.",
    )
}
const KEY: &str = "password_backup_url";

pub(crate) fn known(root: &Path, cfg: &Config) -> bool {
    let remote = if cfg.remote.is_empty() {
        &cfg.pending_remote
    } else {
        &cfg.remote
    };
    if remote.is_empty() {
        return false;
    }
    // Last verified presence only. All writes re-check the actual remote.
    rusqlite::Connection::open_with_flags(
        root.join("history.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()
    .and_then(|db| index::state(&db, KEY).ok().flatten())
    .is_some_and(|s| s == *remote)
}

pub(crate) fn check_format(bytes: &[u8]) -> Result<()> {
    envelope::check_format(bytes)
}

pub(crate) fn record_backup_presence(root: &Path, remote: &str, present: bool) -> Result<()> {
    if !root.join("history.db").is_file() {
        return Ok(());
    }
    let db = index::connect(root)?;
    index::set(&db, KEY, if present { remote } else { "" })?;
    Ok(())
}

fn lock(root: &Path) -> Result<fs::File> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("worker.lock"))?;
    lock.try_lock().context(busy_message())?;
    Ok(lock)
}

pub(crate) fn request(root: &Path, action: &str, mut args: Value) -> Result<Value> {
    let password = match args
        .get_mut("password")
        .map(Value::take)
        .unwrap_or_default()
    {
        Value::String(s) => Zeroizing::new(s),
        _ => Zeroizing::new(String::new()),
    };
    let _guard = BUSY
        .try_lock()
        .map_err(|_| anyhow::anyhow!(busy_message()))?;
    let remote = transport::validate_remote(
        args["remote"]
            .as_str()
            .context(crate::i18n::tr(
                "需要仓库地址。",
                "Enter a repository address.",
            ))?
            .trim(),
    )?;
    if action != "recovery-info" {
        ensure!(
            args["confirm"] == true,
            crate::i18n::tr(
                "请确认密码恢复操作。",
                "Confirm the password recovery operation."
            )
        );
        envelope::validate(&password)?;
    }
    if action == "restore" {
        let merge = args["merge"].as_bool().context(crate::i18n::tr(
            "请确认是否合并。",
            "Choose whether to merge local conversations.",
        ))?;
        return restore(
            root,
            &remote,
            &password,
            merge,
            &dirs::home_dir().context(crate::i18n::tr(
                "找不到用户目录。",
                "Could not locate your home directory.",
            ))?,
        );
    }
    ensure!(
        root.join("config.json").is_file(),
        crate::i18n::tr(
            "请先配置私有仓库。",
            "Configure a private repository first."
        )
    );
    let _lock = lock(root)?;
    let cfg = Config::load(root)?;
    ensure!(
        cfg.remote == remote,
        crate::i18n::tr(
            "与本机同步仓库不一致，请刷新后核对。",
            "This address does not match your sync repository. Refresh and check the address."
        )
    );
    let mut git = GitStore::new(&root.join("mirror.git"), &remote)?;
    git.pull()?;
    ensure!(
        git.snapshot().contains_key("vault.bin"),
        crate::i18n::tr(
            "仓库中还没有会话归档，请先完成一次同步。",
            "No archived conversations were found. Complete a sync first."
        )
    );
    let marker = git.read("vault.bin")?;
    let key = Vault::key(root)?;
    envelope::check_marker(&key, &marker)?;
    if action == "recovery-info" {
        let file = git.read_recovery()?;
        if let Some(f) = &file {
            envelope::check_format(f)?;
        }
        index::set(
            &index::connect(root)?,
            KEY,
            if file.is_some() { &remote } else { "" },
        )?;
        return Ok(json!({"enabled":file.is_some()}));
    }
    ensure!(
        action == "set-recovery",
        crate::i18n::tr("不支持的操作", "Unsupported action.")
    );
    let file = envelope::seal(&password, &key, &marker)?;
    git.create_recovery(&file)?;
    // create_recovery fetched the pushed bytes and verified byte equality.
    // Exercise the unlock path before reporting success.
    envelope::open(&password, &file, &marker)?;
    index::set(&index::connect(root)?, KEY, &remote)?;
    repository::status(root)
}

fn no_link(path: &Path) -> Result<()> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            crate::i18n::tr(
                "恢复目录不能包含重解析点。",
                "The recovery directory cannot contain reparse points."
            )
        );
    }
    ensure!(
        meta.is_dir() || meta.is_file(),
        crate::i18n::tr(
            "恢复目录不能包含链接或特殊文件。",
            "The recovery directory cannot contain links or special files."
        )
    );
    Ok(())
}

pub(crate) fn bound_remote(root: &Path) -> Result<Option<String>> {
    let mirror = root.join("mirror.git");
    if !mirror.try_exists()? {
        return Ok(None);
    }
    no_link(&mirror)?;
    let marker = mirror.join("aichat-remote");
    no_link(&marker)?;
    let remote = fs::read_to_string(marker)?;
    Ok(Some(transport::validate_remote(&remote)?))
}

fn copy_inbox(from: &Path, to: &Path, depth: usize) -> Result<()> {
    ensure!(
        depth < 32,
        crate::i18n::tr(
            "原收件箱目录层级过深。",
            "The original inbox contains too many nested directories."
        )
    );
    no_link(from)?;
    for file in from.read_dir()? {
        let file = file?;
        let path = file.path();
        no_link(&path)?;
        let next = to.join(file.file_name());
        if file.file_type()?.is_dir() {
            fs::create_dir(&next)?;
            copy_inbox(&path, &next, depth + 1)?;
        } else {
            fs::copy(path, next)?;
        }
    }
    Ok(())
}

fn install(root: &Path, next: &Path, existing: bool) -> Result<Option<PathBuf>> {
    if !existing {
        if root.try_exists()? {
            no_link(root)?;
            fs::remove_dir(root).context(crate::i18n::tr(
                "目标目录不为空，已停止恢复。",
                "Recovery stopped because the destination directory is not empty.",
            ))?;
        }
        fs::rename(next, root).context(crate::i18n::tr(
            "无法安装已验证的资料库。",
            "Could not install the verified archive.",
        ))?;
        return Ok(None);
    }
    // Never place the original library under an auto-deleted temporary path.
    let leaf = root
        .file_name()
        .context(crate::i18n::tr(
            "无法选择备份目录",
            "Could not select a backup directory.",
        ))?
        .to_string_lossy();
    let backup = root.with_file_name(format!(
        "{leaf}.before-restore-{}",
        hex::encode(random::<8>()?)
    ));
    ensure!(
        !backup.try_exists()?,
        crate::i18n::tr("备份目录已存在。", "The backup directory already exists.")
    );
    fs::rename(root, &backup).context(crate::i18n::tr(
        "原资料库正被占用，请关闭使用它的客户端后重试。",
        "The original archive is busy. Close the clients using it and try again.",
    ))?;
    if let Err(e) = fs::rename(next, root) {
        fs::rename(&backup, root).with_context(|| {
            if crate::i18n::is_zh() {format!("原资料库已安全保存在 {}，请关闭客户端后还原目录。", backup.display())} else {format!("Your original archive is safe in {}. Close the client before restoring that directory.", backup.display())}
        })?;
        return Err(e).context(crate::i18n::tr(
            "未能切换资料库，原目录已恢复。",
            "Could not switch archives. The original directory was restored.",
        ));
    }
    Ok(Some(backup))
}

fn restore_config(previous: Option<Config>, remote: &str, merge: bool) -> Result<Config> {
    let mut cfg = if let Some(mut previous) = previous {
        previous.device = hex::encode(random::<16>()?);
        previous
    } else {
        Config::new(
            String::new(),
            vec!["*".to_string()],
            SOURCES.map(String::from).to_vec(),
            300,
        )?
    };
    cfg.download_only = !merge;
    cfg.pending_remote.clear();
    if merge {
        cfg.remote = remote.to_owned();
    } else {
        cfg.pending_remote = remote.to_owned();
    }
    cfg.validate()?;
    Ok(cfg)
}

fn restore(root: &Path, remote: &str, password: &str, merge: bool, home: &Path) -> Result<Value> {
    let parent = root.parent().context(crate::i18n::tr(
        "恢复目录无效",
        "Invalid recovery directory.",
    ))?;
    fs::create_dir_all(parent)?;
    if root.try_exists()? {
        no_link(root)?;
    }
    let existed = root.join("config.json").try_exists()?;
    let _lock = if existed { Some(lock(root)?) } else { None };
    let original = if existed {
        no_link(&root.join("config.json"))?;
        let cfg = Config::load(root)?;
        ensure!(
            cfg.remote.is_empty(),
            crate::i18n::tr(
                "本机已有同步仓库。请使用独立资料库恢复。",
                "A sync repository is already configured. Restore to a separate archive."
            )
        );
        ensure!(
            cfg.pending_remote.is_empty() || cfg.pending_remote == remote,
            crate::i18n::tr(
                "请先核对待启用仓库的地址。",
                "Verify the pending repository address first."
            )
        );
        ensure!(
            !cfg.download_only,
            crate::i18n::tr(
                "此资料库已绑定归档，请直接启用同步或选择新目录。",
                "This archive is already linked. Enable sync directly or choose a new directory."
            )
        );
        if !merge && root.join("history.db").is_file() {
            let db = rusqlite::Connection::open_with_flags(
                root.join("history.db"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            ensure!(
                !db.prepare("SELECT 1 FROM docs LIMIT 1")?.exists([])?,
                crate::i18n::tr(
                    "本机已有会话，请勾选合并，或在一个空资料库中仅恢复。",
                    "This device already has conversations. Choose merge or download into an empty archive."
                )
            );
        }
        Some(fs::read(root.join("config.json"))?)
    } else {
        ensure!(
            !root.try_exists()? || root.read_dir()?.next().is_none(),
            crate::i18n::tr(
                "该目录有其他文件，请先使用独立的空资料库。",
                "This directory contains other files. Use a separate, empty directory."
            )
        );
        None
    };
    let temp = tempfile::Builder::new()
        .prefix(".acs-restore-")
        .tempdir_in(parent)?;
    let scratch = temp.path().join("mirror.git");
    let mut git = GitStore::new(&scratch, remote)?;
    git.pull()?;
    let file = git.read_recovery()?.context(crate::i18n::tr(
        "未找到密钥备份。请先在原设备设置恢复密码。",
        "No key backup was found. Set a recovery password on the original device first.",
    ))?;
    let key = envelope::open(password, &file, &git.read("vault.bin")?)?;
    let next = temp.path().join("new");
    let previous = existed.then(|| Config::load(root)).transpose()?;
    let cfg = restore_config(previous, remote, merge)?;
    cfg.init_with_key(&next, &key)?;
    let v = Vault::from_key(&key)?;
    drop(key);
    if existed && root.join("inbox").try_exists()? {
        copy_inbox(&root.join("inbox"), &next.join("inbox"), 0)?;
    }
    let db = index::connect(&next)?;
    let received = archive::receive(&db, &v, &git)?;
    index::set(
        &db,
        "identity",
        &v.digest(&serde_json::to_vec(&(&cfg.device, "v1"))?),
    )?;
    index::set(&db, "catalog_version", "2")?;
    index::set(&db, "last_remote", &index::now())?;
    index::set(&db, KEY, remote)?;
    let mut preserved = 0;
    if merge && existed && root.join("history.db").is_file() {
        archive::collect(&db, &v, &cfg, home, &next)?;
        preserved = migrate::preserve(root, &db, &v, &cfg)?;
    }
    drop(db);
    drop(git);
    fs::rename(scratch, next.join("mirror.git"))?;
    if let Some(raw) = original {
        ensure!(
            fs::read(root.join("config.json"))? == raw,
            crate::i18n::tr(
                "原配置已更改，恢复已停止。",
                "The original configuration changed. Recovery stopped."
            )
        );
    }
    // Windows refuses to rename a directory while a child handle (including
    // our own worker.lock) is open. Release it only at the rename boundary.
    // A concurrent worker opening that file also prevents the rename.
    #[cfg(windows)]
    let backup = install_windows(root, &next, existed, _lock)?;
    #[cfg(not(windows))]
    let backup = {
        let backup = install(root, &next, existed)?;
        drop(_lock);
        backup
    };
    let (mut sent, mut more, mut retry) = (0, 0, false);
    if merge {
        match archive::sync(root, home, false, false) {
            Ok(s) => {
                sent = s["sent"].as_u64().unwrap_or(0);
                more = s["received"].as_u64().unwrap_or(0);
            }
            Err(_) => retry = true,
        }
    }
    let mut out = repository::status(root)?;
    out["transfer"] = json!({"received":received as u64+more,"sent":sent,"merged":merge,"preserved":preserved,"retry":retry,"backup":backup});
    Ok(out)
}

#[cfg(windows)]
fn install_windows(
    root: &Path,
    next: &Path,
    existed: bool,
    guard: Option<fs::File>,
) -> Result<Option<PathBuf>> {
    drop(guard);
    install(root, next, existed)
}

#[cfg(all(windows, test))]
#[test]
fn existing_library_releases_its_own_handle_at_install() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("existing");
    let next = temp.path().join("replacement");
    for path in [&root, &next] {
        Config::new(String::new(), vec!["*".into()], vec![], 300)?.init(path, None)?;
        index::connect(path)?;
    }
    let original = Config::load(&root)?.device;
    let fresh = Config::load(&next)?.device;
    let guard = lock(&root)?;
    ensure!(lock(&root).is_err(), "should exclude concurrent workers");
    let backup = install_windows(&root, &next, true, Some(guard))?.unwrap();
    assert_eq!(Config::load(&backup)?.device, original);
    assert_eq!(Config::load(&root)?.device, fresh);
    lock(&root)?;
    Ok(())
}

#[test]
fn restore_config_defers_import_unless_merge_is_selected() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("archive");
    let remote = "https://gitee.com/user/history.git";
    let restored = restore_config(None, remote, false)?;
    assert!(restored.remote.is_empty());
    assert_eq!(restored.pending_remote, remote);
    restored.init(&root, None)?;
    // The choice must survive even if the Git cache is missing.
    assert!(Config::load(&root)?.download_only);
    assert_eq!(
        archive::sync(&root, dir.path(), false, true)?["download_only"],
        true
    );
    assert!(!root.join("history.db").exists());

    let mut existing = Config::new(String::new(), vec!["demo".into()], vec![], 600)?;
    existing.pending_remote = remote.to_owned();
    existing.exclude.push("private".into());
    let merged = restore_config(Some(existing), remote, true)?;
    assert!(!merged.download_only);
    assert!(merged.pending_remote.is_empty());
    assert_eq!(merged.remote, remote);
    assert_eq!(merged.projects, ["demo"]);
    assert_eq!(merged.exclude, ["private"]);
    assert!(merged.sources.is_empty());
    assert_eq!(merged.interval, 600);
    Ok(())
}

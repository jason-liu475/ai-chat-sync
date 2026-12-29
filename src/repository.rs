//! The UI and terminal share one provisioning workflow. No credentials cross the UI boundary.
use crate::{
    config::{Config, SOURCES},
    index, reader,
    transport::{self, GitStore},
    vault::{MARKER, Vault},
};
use anyhow::{Context, Result, bail, ensure};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

#[derive(Subcommand, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
pub enum Command {
    #[command(about = crate::i18n::tr("查看仓库网页链接、Git 地址和启用状态，不访问网络", "Show the web URL, Git URL and sync status without connecting"))]
    Show,
    #[command(about = crate::i18n::tr("根据本机已有凭据，查询将用于建仓的个人账号", "Check which personal account will create the repository using local credentials"))]
    Account {
        #[arg(long, value_parser = ["gitee", "github", "gitlab"], help = crate::i18n::tr("Git 托管平台", "Git hosting provider"))]
        provider: String,
    },
    #[command(about = crate::i18n::tr("在确认的个人账号下创建私有空仓库并保存地址，暂不上传", "Create an empty private repository and save its URL without uploading chats"))]
    Create {
        #[arg(long, value_parser = ["gitee", "github", "gitlab"], help = crate::i18n::tr("Git 托管平台", "Git hosting provider"))]
        provider: String,
        #[arg(help = crate::i18n::tr("先用 repo account 确认账号", "Confirm the account first with repo account"))]
        #[arg(long)]
        account: String,
        #[arg(long, default_value = "ai-chat-history", help = crate::i18n::tr("新仓库名", "Name of the new repository"))]
        name: String,
        #[arg(help = crate::i18n::tr("确认创建远端私有仓库", "Confirm creation of the private repository"))]
        #[arg(long)]
        confirm: bool,
    },
    #[command(about = crate::i18n::tr("验证并保存已有私有仓库的 HTTPS 或 SSH 地址，暂不上传", "Verify and save an existing private HTTPS or SSH URL without uploading chats"))]
    Connect {
        #[arg(help = crate::i18n::tr("私有仓库的 HTTPS 或 SSH 地址", "HTTPS or SSH URL of the private repository"))]
        remote: String,
    },
    #[command(about = crate::i18n::tr("核对已保存的地址与仓库内容，允许下次同步发送范围内的加密会话", "Check the saved URL and contents, then allow encrypted uploads on the next sync"))]
    Enable {
        #[arg(help = crate::i18n::tr("已保存的仓库地址", "Saved repository URL"))]
        remote: String,
        #[arg(long, help = crate::i18n::tr("确认启用同步", "Confirm enabling sync"))]
        confirm: bool,
    },
    #[command(about = crate::i18n::tr("移除本机待启用的地址，保留远端仓库和所有会话", "Discard the pending local URL and keep the remote repository and chats"))]
    Discard {
        #[arg(help = crate::i18n::tr("待移除的仓库地址", "Pending repository URL to discard"))]
        remote: String,
    },
}

pub fn details(cfg: &Config) -> Result<Value> {
    match (&*cfg.remote, &*cfg.pending_remote) {
        ("", "") => Ok(Value::Null),
        ("", pending) => transport::describe_remote(pending),
        (active, _) => transport::describe_remote(active),
    }
}

pub(crate) fn status(root: &Path) -> Result<Value> {
    if !root.join("config.json").try_exists()? {
        return Ok(json!({"state":"uninitialized","repository":null}));
    }
    let cfg = Config::load(root)?;
    // A missing/unavailable SQLite index must not hide the saved address.
    let stats = reader::call(root, None, "sync_status", &Value::Null).unwrap_or(Value::Null);
    let state = if !cfg.remote.is_empty() {
        "configured"
    } else if !cfg.pending_remote.is_empty() {
        "staged"
    } else {
        "local"
    };
    Ok(json!({
        "state":state, "repository":details(&cfg)?,
        "recovery_enabled":crate::recovery::known(root,&cfg),
        "sessions":stats["sessions"],"pending":stats["pending"],
        "last_remote":stats["last_remote"],"last_scan":stats["last_scan"],
        "sync_error":stats["error"].as_str().is_some_and(|s|!s.is_empty()),
        "interval":cfg.interval, "all_projects":cfg.projects.iter().any(|s|s=="*"),
        "project_count":cfg.projects.len(), "excluded_count":cfg.exclude.len()
    }))
}

trait Provider {
    fn account(&self, provider: &str) -> Result<String>;
    fn create(&self, provider: &str, name: &str, account: &str) -> Result<String>;
    fn verify(&self, remote: &str) -> Result<()>;
    fn check_contents(&self, root: &Path, remote: &str) -> Result<()>;
}
struct Live;
#[cfg(test)]
mod tests;
impl Provider for Live {
    fn account(&self, provider: &str) -> Result<String> {
        transport::account(provider)
    }
    fn create(&self, provider: &str, name: &str, account: &str) -> Result<String> {
        transport::create_private(provider, name, account)
    }
    fn verify(&self, remote: &str) -> Result<()> {
        transport::verify_private(remote)
    }
    fn check_contents(&self, root: &Path, remote: &str) -> Result<()> {
        let vault = Vault::load(root)?;
        // A failed check must not bind the device's persistent Git cache or publish any data.
        let scratch = tempfile::tempdir_in(root)?;
        let mut git = GitStore::new(scratch.path(), remote)?;
        git.pull()?;
        if git.snapshot().contains_key("vault.bin") {
            let marker = git.read("vault.bin")?;
            ensure!(
                vault.open("vault.bin", marker).is_ok_and(|v| v == MARKER),
                crate::i18n::tr(
                    "已有归档与本机密钥不匹配。请用首台设备导出的恢复密钥初始化独立资料库。",
                    "This archive uses a different key. Initialize a separate archive with a recovery key from your first device."
                )
            );
        }
        Ok(())
    }
}

fn persist(root: &Path, original: &str, cfg: &Config) -> Result<()> {
    let path = root.join("config.json");
    // Preserve fields added by a newer build or maintained by the owner.
    let mut raw: Value = serde_json::from_str(original.trim_start_matches('\u{feff}'))?;
    raw["remote"] = json!(cfg.remote);
    if cfg.pending_remote.is_empty() {
        raw.as_object_mut()
            .context(crate::i18n::tr(
                "配置格式无效",
                "Invalid configuration format.",
            ))?
            .remove("pending_remote");
    } else {
        raw["pending_remote"] = json!(cfg.pending_remote);
    }
    let mut file = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer_pretty(&mut file, &raw)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    ensure!(
        fs::read_to_string(&path)? == original,
        crate::i18n::tr(
            "本地配置已更改，请刷新页面",
            "Local settings changed. Refresh the page."
        )
    );
    file.persist(path).map_err(|_| {
        anyhow::anyhow!(crate::i18n::tr(
            "无法保存本地配置，请检查目录权限",
            "Could not save local settings. Check directory permissions."
        ))
    })?;
    Ok(())
}

fn execute(root: &Path, action: Command, api: &impl Provider) -> Result<Value> {
    match action {
        Command::Show => return status(root),
        Command::Account { provider } => return Ok(json!({"account":api.account(&provider)?})),
        Command::Create { confirm: false, .. } => {
            bail!(crate::i18n::tr(
                "请核对平台和个人账号，确认后使用 --confirm 新建私有仓库",
                "Confirm your provider and personal account, then use --confirm to create a private repository."
            ))
        }
        Command::Enable { confirm: false, .. } => {
            bail!(crate::i18n::tr(
                "启用后会同步已授权的会话，请核对地址和范围后使用 --confirm",
                "Review the address and project scope. Use --confirm to enable sync for authorized conversations."
            ))
        }
        _ => {}
    }
    let path = root.join("config.json");
    ensure!(
        path.is_file() && !path.is_symlink(),
        crate::i18n::tr(
            "请先初始化本机资料库或检查配置文件",
            "Initialize a local archive first or check its configuration file."
        )
    );
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("worker.lock"))?;
    lock.try_lock().context(crate::i18n::tr(
        "正在同步或配置仓库，请稍后刷新页面重试",
        "Sync or repository setup is in progress. Refresh the page and try again shortly.",
    ))?;
    let original = fs::read_to_string(path)?;
    let mut cfg = Config::load(root)?;
    ensure!(
        cfg.remote.is_empty(),
        crate::i18n::tr(
            "此资料库已启用同步。更换仓库请使用独立的资料库，以免混用历史和密钥。",
            "Sync is already enabled. Use a separate archive to switch repositories and keep keys and histories apart."
        )
    );
    let mut created = false;
    match action {
        Command::Connect { .. } | Command::Create { .. } => {
            ensure!(
                cfg.pending_remote.is_empty(),
                crate::i18n::tr(
                    "本机已有待启用地址，请先核对或移除它。",
                    "Review or remove the pending repository before adding another."
                )
            );
            cfg.pending_remote = match action {
                Command::Connect { remote } => {
                    let remote = transport::validate_remote(remote.trim())?;
                    api.verify(&remote)?;
                    remote
                }
                Command::Create {
                    provider,
                    name,
                    account,
                    ..
                } => {
                    created = true;
                    api.create(&provider, name.trim(), account.trim())?
                }
                _ => unreachable!(),
            };
        }
        Command::Discard { ref remote } | Command::Enable { ref remote, .. } => {
            let remote = transport::validate_remote(remote.trim())?;
            ensure!(
                cfg.pending_remote == remote,
                crate::i18n::tr(
                    "地址与本机待启用仓库不一致，请刷新后核对。",
                    "The address does not match the pending repository. Refresh and check the address."
                )
            );
            if matches!(action, Command::Enable { .. }) {
                let bound = root.join("mirror.git/aichat-remote");
                ensure!(
                    !bound.try_exists()? || fs::read_to_string(bound)? == remote,
                    crate::i18n::tr(
                        "本机已绑定其他仓库，请改用独立资料库。",
                        "This archive is already linked to a different repository. Use a separate archive."
                    )
                );
                api.check_contents(root, &remote)?;
                cfg.remote = remote;
            }
            cfg.pending_remote.clear();
        }
        _ => unreachable!(),
    }
    cfg.validate()?;
    if let Err(err) = persist(root, &original, &cfg) {
        if created {
            let r = details(&cfg)?;
            bail!(if crate::i18n::is_zh() {
                format!(
                    "仓库已创建，但地址未保存。请复制 {} 并通过“已有仓库”重新连接。",
                    r["web_url"].as_str().unwrap_or(&cfg.pending_remote)
                )
            } else {
                format!(
                    "The repository was created but its address could not be saved. Copy {} and reconnect using Connect existing repository.",
                    r["web_url"].as_str().unwrap_or(&cfg.pending_remote)
                )
            });
        }
        return Err(err);
    }
    status(root)
}

pub fn run(root: &Path, action: Command) -> Result<Value> {
    execute(root, action, &Live)
}

pub fn request(root: &Path, action: &str, mut params: Value) -> Result<Value> {
    if matches!(action, "set-recovery" | "restore" | "recovery-info") {
        return crate::recovery::request(root, action, params);
    }
    if action == "language" {
        use crate::i18n::Mode;
        let mode = match params
            .as_object()
            .filter(|o| o.len() == 1)
            .and_then(|o| o.get("mode"))
            .and_then(Value::as_str)
        {
            Some("zh") => Mode::Zh,
            Some("en") => Mode::En,
            Some("auto") => Mode::Auto,
            _ => bail!(crate::i18n::tr(
                "请选择 auto、zh 或 en。",
                "Choose auto, zh or en."
            )),
        };
        return crate::i18n::save(root, mode);
    }
    let args = params
        .as_object_mut()
        .context(crate::i18n::tr("请求格式无效", "Invalid request format."))?;
    ensure!(
        !args.contains_key("action"),
        crate::i18n::tr("重复的操作名", "Duplicate action name.")
    );
    if action == "init" {
        ensure!(
            params == json!({"all_projects":true}),
            crate::i18n::tr(
                "请确认已获授权的项目范围",
                "Confirm which projects you are authorized to archive."
            )
        );
        Config::new(
            String::new(),
            vec!["*".to_owned()],
            SOURCES.map(String::from).to_vec(),
            300,
        )?
        .init(root, None)?;
        index::connect(root)?;
        return status(root);
    }
    args.insert(
        "action".into(),
        json!(if action == "status" { "show" } else { action }),
    );
    let command = serde_json::from_value(params).map_err(|_| {
        anyhow::anyhow!(crate::i18n::tr(
            "操作或参数无效",
            "Invalid action or arguments."
        ))
    })?;
    let language = (action == "status").then(|| crate::i18n::refresh(root));
    let mut result = run(root, command)?;
    if let Some(language) = language {
        result["language"] = language;
    }
    Ok(result)
}

use ai_chat_sync::{
    archive,
    config::{Config, SOURCES, backup},
    i18n::{self, Mode, tr},
    index, local, mcp, reader, repository, startup,
};
use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::Duration,
};

mod cli_language;

const SETUP_COMMAND: &str = if cfg!(feature = "gui") {
    "ai-chat-sync ui"
} else {
    "ai-chat-sync repo --help"
};

fn setup_help() -> String {
    let setup = if cfg!(feature = "gui") {
        tr("打开会话仓库向导", "Open the setup wizard")
    } else {
        tr("查看仓库配置命令", "View repository setup commands")
    };
    if i18n::is_zh() {
        format!(
            "用 {SETUP_COMMAND} {setup}，或用 ai-chat-sync repo show 查看地址。\n首次使用可运行 doctor 检查环境。初始化后，使用 sync --local-only 建立本机索引，再用 search、read 或 handoff 查询。\n用 language en、language zh 或 language auto 保存语言偏好。"
        )
    } else {
        format!(
            "{setup} with {SETUP_COMMAND} or check the saved address with ai-chat-sync repo show.\nRun doctor to check local sources. After init, run sync --local-only, then use search, read or handoff.\nSave a language preference with language en, language zh or language auto."
        )
    }
}

#[cfg(not(feature = "gui"))]
fn headless_help() -> &'static str {
    tr(
        "当前为无界面命令行版本（CLI）。请使用 repo、sync、watch 或 search 命令，或下载桌面客户端版本。",
        "This build is a headless CLI. Use repo, sync, watch or search commands, or download the desktop client build.",
    )
}

#[derive(Parser)]
#[command(
    version,
    about = tr("本机加密会话归档、私有 Git 同步与只读 MCP", "Encrypted local chat history, private Git sync and read-only MCP tools"),
    after_help = setup_help()
)]
struct Cli {
    #[arg(help = tr("资料库目录，默认为用户主目录下的 .ai-chat-sync", "Archive directory (defaults to .ai-chat-sync in your home directory)"))]
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    #[arg(long, global = true, value_name = "auto|zh|en", help = tr("仅本次使用指定语言，auto 跟随系统", "Override the language for this invocation. Use auto to follow the system"))]
    lang: Option<Mode>,
    #[arg(help = tr("将命令结果输出为单行 JSON，便于管道处理", "Write single-line JSON for scripts and pipelines"))]
    #[arg(long, global = true)]
    compact: bool,
    #[command(subcommand)]
    cmd: Action,
}
#[derive(Args)]
struct Service {
    #[arg(help = tr("限制客户端只能读取指定项目", "Limit this client to one project"))]
    #[arg(long)]
    project: Option<String>,
    #[arg(help = tr("禁用随 MCP 启动的定时同步", "Disable scheduled sync while the MCP server is running"))]
    #[arg(long)]
    no_watch: bool,
}
#[derive(Subcommand)]
enum Action {
    #[command(about = tr("查看或保存语言偏好", "Show or save the language preference"))]
    Language {
        #[arg(value_name = "auto|zh|en", help = tr("auto 跟随系统，zh 简体中文，en 英文。省略时查看当前设置", "Use auto for the system language, zh for Chinese or en for English. Omit to show the current setting"))]
        mode: Option<Mode>,
    },
    #[cfg_attr(feature = "gui", command(about = tr("打开原生桌面客户端与系统托盘，后台自动定时同步", "Open the native desktop client with system tray and background scheduled sync")))]
    #[cfg_attr(not(feature = "gui"), command(hide = true, about = headless_help()))]
    Ui {
        #[cfg_attr(not(feature = "gui"), arg(hide = true))]
        #[arg(help = tr("启动后直接隐藏到系统托盘后台运行", "Start hidden in the system tray running background sync"))]
        #[arg(long)]
        minimized: bool,
    },
    #[command(about = tr("管理会话仓库。默认在本机查看已保存的地址", "Manage the chat repository or show its saved address"))]
    Repo {
        #[command(subcommand)]
        action: Option<repository::Command>,
    },
    #[command(about = tr("离线检查程序路径、配置、Git 及默认来源位置，不读取会话正文", "Check paths, configuration, Git and local sources offline without reading chats"))]
    Doctor,
    #[command(about = tr("初始化新的本地资料库。默认不会连接任何远端", "Create a local archive, offline by default"))]
    Init {
        #[arg(help = tr("专用私有 Git 仓库地址，不要在地址中包含凭据", "Dedicated private Git URL without credentials"))]
        #[arg(long, default_value = "")]
        remote: String,
        #[arg(help = tr("归档全部已授权项目，包括未归类会话", "Archive all authorized projects, including unclassified chats"))]
        #[arg(long, conflicts_with = "project", required_unless_present = "project")]
        all_projects: bool,
        #[arg(help = tr("仅允许指定项目，可重复指定", "Allow one project by name. Repeat to allow more"))]
        #[arg(long)]
        project: Vec<String>,
        #[arg(help = tr("启用指定来源，可重复指定。仅导入文件时使用 --source inbox", "Enable one source. Repeat to add more, or use --source inbox for imports only"))]
        #[arg(long, value_name = "codex|claude|cursor|gemini|opencode|inbox")]
        source: Vec<String>,
        #[arg(help = tr("其他设备用 export-key 导出的离线恢复密钥文件", "Offline recovery key file saved with export-key on another device"))]
        #[arg(long)]
        key_file: Option<PathBuf>,
        #[arg(help = tr("自动同步间隔，单位为秒，范围 30 到 86400", "Automatic sync interval in seconds, from 30 to 86400"))]
        #[arg(long, default_value_t = 300)]
        interval: u64,
    },
    #[command(about = tr("把设备间共享的密钥备份到安全的离线介质", "Back up the shared archive key to secure offline storage"))]
    ExportKey {
        #[arg(help=tr("新建的离线密钥文件路径", "Path for the new offline key file"))]
        out: PathBuf,
    },
    #[command(about = tr("从已配置的私有仓库恢复会话。本次不扫描本机来源、不推送", "Download archived chats without scanning local sources or uploading changes"))]
    Pull,
    #[command(about = tr("执行一次增量同步", "Run one incremental sync"))]
    Sync {
        #[arg(help = tr("仅更新本机索引，不访问远端", "Refresh the local index without connecting to a remote"))]
        #[arg(long)]
        local_only: bool,
        #[arg(long, hide = true)]
        scheduled: bool,
    },
    #[command(about = tr("管理当前用户登录自启", "Manage automatic startup at sign-in"))]
    Startup {
        #[arg(value_parser=["enable","disable"], help=tr("启用或停用登录自启", "Enable or disable startup at sign-in"))]
        mode: String,
    },
    #[command(about = tr("定时同步进程", "Run periodic sync in the foreground"))]
    Watch,
    #[command(about = tr("查看索引、同步和待发送记录的统计", "Show indexing, sync and pending upload statistics"))]
    Status,
    #[command(about = tr("列出可访问的项目和会话数量", "List accessible projects and chat counts"))]
    Projects,
    #[command(about = tr("按关键词检索历史，传入空字符串可按更新时间倒序列出", "Find chats by keyword. An empty query lists the most recently updated first"))]
    Search {
        #[arg(help = tr("在项目名、标题及消息正文中查找的关键词", "Match a keyword in project names, titles or messages"))]
        query: String,
        #[arg(help = tr("仅查找指定的完整项目名", "Match this exact project name"))]
        #[arg(long)]
        project: Option<String>,
        #[arg(help = tr("仅查找指定的来源", "Limit results to one source"))]
        #[arg(long)]
        source: Option<String>,
        #[arg(help = tr("跳过前几条匹配的会话", "Skip this many matching chats"))]
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(help = tr("返回会话数量，最多 50 条", "Maximum number of chats to return, up to 50"))]
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    #[command(about = tr("用 search 返回的 id 读取会话，下一页使用结果中的 next 游标", "Read a chat by ID from search. Use the next cursor to continue"))]
    Read {
        #[arg(help = tr("search 结果的完整 id，保留中间的斜杠", "Full chat ID returned by search, including slashes"))]
        session_id: String,
        #[arg(help = tr("从零开始的消息序号，使用 next.offset", "Zero-based message index from next.offset"))]
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(help = tr("在首条消息内跳过的字符数，使用 next.char_offset", "Skip characters in the first message using next.char_offset"))]
        #[arg(long, default_value_t = 0)]
        char_offset: usize,
        #[arg(help = tr("每页消息条数，范围 1 到 100，单页最多 24000 个字符", "Messages per page, from 1 to 100, up to 24000 characters per page"))]
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u8).range(1..=100))]
        limit: u8,
    },
    #[command(about = tr("汇总指定项目的历史摘录，便于在另一台设备接续工作", "Collect project excerpts to resume work on another device"))]
    Handoff {
        #[arg(help = tr("projects 返回的完整项目名", "Exact project name returned by projects"))]
        project: String,
        #[arg(help = tr("仅汇总匹配关键词的会话", "Include only chats matching this keyword"))]
        #[arg(long, default_value = "")]
        query: String,
        #[arg(help = tr("汇总的会话数量，范围 1 到 5", "Number of chats to include, from 1 to 5"))]
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=5))]
        limit: u8,
    },
    #[command(about = tr("启动标准输入输出 MCP", "Start the MCP server over standard input and output"))]
    Mcp(Service),
    #[command(about = tr("生成客户端 JSON 配置", "Generate JSON configuration for an MCP client"))]
    McpConfig(Service),
}

// Probe PATH without executing programs or triggering the macOS developer tools installer.
fn git_in_path() -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    let git = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::split_paths(&paths).any(|dir| {
        let Ok(meta) = dir.join(git).metadata() else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 == 0 {
                return false;
            }
        }
        meta.is_file()
    })
}

fn doctor(root: &Path, home: &Path) -> Result<Value> {
    let present = root.join("config.json").is_file();
    let config = if present {
        Config::load(root).ok()
    } else {
        None
    };
    let mut sources = json!({});
    for source in SOURCES {
        sources[source] = json!({
            "present": local::source_present(home, source),
            "enabled": config.as_ref().is_some_and(|c| c.sources.iter().any(|s| s == source)),
        });
    }
    Ok(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "executable": std::env::current_exe()?.display().to_string(),
        "root": root.display().to_string(),
        "git_in_path": git_in_path(),
        "config_present": present,
        "config_valid": config.is_some(),
        "remote_configured": config.as_ref().is_some_and(|c| !c.remote.is_empty()),
        "key_present": root.join("vault.key").is_file(),
        "database_present": root.join("history.db").is_file(),
        "inbox_present": root.join("inbox").is_dir(),
        "sources": sources,
    }))
}

fn watch(root: &Path) -> Result<()> {
    let exe = std::env::current_exe()?;
    // A short-lived worker frees native SQLite, zstd and parser buffers immediately when done.
    loop {
        let interval = Config::load(root).map(|c| c.interval).unwrap_or(60);
        let mut worker = Command::new(&exe);
        worker
            .current_dir(root)
            .arg("--root")
            .arg(root)
            .args(["sync", "--scheduled"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            worker.creation_flags(0x08000000);
        }
        let _ = worker.status();
        thread::sleep(Duration::from_secs(interval));
    }
}
fn run(args: Cli) -> Result<Option<Value>> {
    let home =
        dirs::home_dir().context(tr("找不到用户目录", "Could not find your home directory"))?;
    let root = std::path::absolute(args.root.unwrap_or_else(|| home.join(".ai-chat-sync")))?;
    let out = match args.cmd {
        Action::Language { mode: Some(mode) } => i18n::save(&root, mode)?,
        Action::Language { mode: None } => i18n::activate(&root, args.lang),
        Action::Ui { minimized } => {
            #[cfg(all(windows, feature = "gui"))]
            {
                use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
                // Hide the console when launched directly (e.g., double-clicking the executable).
                unsafe {
                    if GetConsoleProcessList(&mut 0u32, 1) == 1 {
                        FreeConsole();
                    }
                }
            }
            #[cfg(feature = "gui")]
            {
                ai_chat_sync::gui::run(root, minimized)?;
                return Ok(None);
            }
            #[cfg(not(feature = "gui"))]
            {
                let _ = minimized;
                anyhow::bail!(headless_help());
            }
        }
        Action::Repo { action } => {
            repository::run(&root, action.unwrap_or(repository::Command::Show))?
        }
        Action::Doctor => doctor(&root, &home)?,
        Action::Init {
            remote,
            all_projects,
            project,
            source,
            key_file,
            interval,
        } => {
            let sources = if source.is_empty() {
                SOURCES.map(String::from).to_vec()
            } else {
                source.into_iter().filter(|s| s != "inbox").collect()
            };
            let cfg = Config::new(
                remote,
                if all_projects {
                    vec!["*".into()]
                } else {
                    project
                },
                sources,
                interval,
            )?;
            cfg.init(&root, key_file.as_deref())?;
            index::connect(&root)?;
            json!({"root":root,"remote_configured":!cfg.remote.is_empty(),"sources":cfg.sources,
                "repository":repository::details(&cfg)?,"setup":SETUP_COMMAND})
        }
        Action::ExportKey { out } => {
            backup(&root, &out)?;
            json!({"exported":true,"notice":tr("密钥应离线保管，不能上传到 Git", "Keep the key offline. Never upload it to Git.")})
        }
        Action::Pull => archive::pull(&root)?,
        Action::Sync {
            local_only,
            scheduled,
        } => archive::sync(&root, &home, local_only, scheduled)?,
        Action::Status => reader::call(&root, None, "sync_status", &Value::Null)?,
        Action::Projects => reader::call(&root, None, "list_projects", &Value::Null)?,
        Action::Search {
            query,
            project,
            source,
            offset,
            limit,
        } => reader::call(
            &root,
            None,
            "search_sessions",
            &json!({"query":query,"project":project,"source":source,"offset":offset,"limit":limit}),
        )?,
        Action::Read {
            session_id,
            offset,
            char_offset,
            limit,
        } => reader::call(
            &root,
            None,
            "read_session",
            &json!({"session_id":session_id,"offset":offset,"char_offset":char_offset,"limit":limit}),
        )?,
        Action::Handoff {
            project,
            query,
            limit,
        } => reader::call(
            &root,
            None,
            "prepare_handoff",
            &json!({"project":project,"query":query,"limit":limit}),
        )?,
        Action::Startup { mode } => {
            if mode == "enable" {
                Config::load(&root)?;
            }
            Value::String(startup::configure(&root, mode == "enable")?)
        }
        Action::Watch => {
            Config::load(&root)?;
            #[cfg(windows)]
            {
                use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
                // Detach when Explorer created a new console for a login item. Leave a user's terminal alone.
                unsafe {
                    if GetConsoleProcessList(&mut 0u32, 1) == 1 {
                        FreeConsole();
                    }
                }
            }
            watch(&root)?;
            return Ok(None);
        }
        Action::McpConfig(s) => {
            let mut arguments = vec![
                "--root".to_owned(),
                root.display().to_string(),
                "mcp".to_string(),
            ];
            if let Some(p) = s.project {
                arguments.extend(["--project".into(), p])
            }
            if s.no_watch {
                arguments.push("--no-watch".into())
            }
            json!({"mcpServers":{"ai-chat-sync":{"command":std::env::current_exe()?,"args":arguments}}})
        }
        Action::Mcp(s) => {
            let cfg = Config::load(&root)?;
            // Do not retain an IDE's throwaway worktree as the MCP process working directory.
            std::env::set_current_dir(&root)?;
            ensure!(
                s.project
                    .as_ref()
                    .is_none_or(|p| !p.is_empty() && cfg.allowed(p)),
                tr("未授权的项目", "This project is not authorized")
            );
            if !s.no_watch {
                let path = root.clone();
                thread::Builder::new()
                    .name("sync-timer".into())
                    .spawn(move || {
                        let _ = watch(&path);
                    })?;
            }
            mcp::serve(|name, params| reader::call(&root, s.project.as_deref(), name, params))?;
            return Ok(None);
        }
    };
    Ok(Some(out))
}
fn main() {
    let args = cli_language::parse();
    let compact = args.compact;
    match run(args) {
        Ok(Some(value)) if compact => println!("{value}"),
        Ok(Some(value)) => println!("{value:#}"),
        Ok(None) => (),
        Err(err) => {
            eprintln!("ai-chat-sync: {err}");
            std::process::exit(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn doctor_works_before_init_and_redacts_private_configuration() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let home = temp.path();
        let root = home.join("local archive");
        let fresh = doctor(&root, home)?;
        assert_eq!(fresh["config_present"], false);
        assert_eq!(fresh["sources"]["codex"]["present"], false);
        assert_eq!(fresh["version"], env!("CARGO_PKG_VERSION"));
        assert!(fresh["git_in_path"].is_boolean());
        assert!(!root.exists());

        fs::create_dir_all(home.join(".codex/sessions"))?;
        let cfg = Config::new(
            "https://gitee.com/private_owner/private_repo.git".into(),
            vec!["sensitive_project".into()],
            vec!["claude".into()],
            300,
        )?;
        cfg.init(&root, None)?;
        let entries = fs::read_dir(&root)?.count();
        let path = root.join("config.json");
        let data = fs::read(&path)?;
        let result = doctor(&root, home)?;
        assert_eq!(result["config_valid"], true);
        assert_eq!(result["remote_configured"], true);
        assert_eq!(result["sources"]["claude"]["enabled"], true);
        assert_eq!(result["sources"]["codex"]["enabled"], false);
        assert_eq!(result["sources"]["codex"]["present"], true);
        for secret in [
            &cfg.device[..],
            "private_owner",
            "private_repo",
            "sensitive_project",
        ] {
            assert!(!result.to_string().contains(secret));
        }
        assert_eq!(fs::read(&path)?, data);
        fs::write(&path, "{")?;
        let invalid = doctor(&root, home)?;
        assert_eq!(invalid["config_present"], true);
        assert_eq!(invalid["config_valid"], false);
        assert_eq!(fs::read_dir(&root)?.count(), entries);
        Ok(())
    }
}

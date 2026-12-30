//! UI state and off-thread worker runner so Git, API, and Argon2id work never blocks rendering.
use super::search::Search;
use crate::{i18n::Mode, reader, repository, startup};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Screen {
    Main,
    Review,
    Restore,
    Search,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SetupTab {
    NewRepo,
    ExistingRepo,
}

pub(super) enum Job {
    Request { action: &'static str, params: Value },
    Read { method: &'static str, params: Value },
    Startup { enable: bool },
}

pub(super) struct Reply {
    pub action: &'static str,
    pub result: Result<Value>,
}

pub(super) struct AppState {
    pub status: Value,
    pub language: Value,
    pub screen: Screen,
    pub setup_tab: SetupTab,
    pub provider: &'static str,
    pub repo_name: String,
    pub existing_remote: String,
    pub review_account: String,
    pub allow_all: bool,
    pub consent: bool,
    pub sync_now_on_enable: bool,
    pub remote_check: Option<Value>,
    pub restore_remote: String,
    pub restore_password: Zeroizing<String>,
    pub merge_local: bool,
    pub editing_password: bool,
    pub new_password: Zeroizing<String>,
    pub repeat_password: Zeroizing<String>,
    pub search: Search,
    pub busy: bool,
    pub background_failed: bool,
    pub progress: String,
    pub error: String,
    pub toast: String,
    pub startup_enabled: Option<bool>,
    job_tx: Sender<Job>,
    reply_rx: Receiver<Reply>,
}

// The worker waits until either a UI request or the next scheduled scan.
// Running both on this queue prevents competing for the archive lock. Keep
// scans in a child so large parser / database buffers are freed on exit.
fn scheduled(root: &Path) -> Result<Value> {
    if root.join("config.json").try_exists()? && !crate::config::Config::load(root)?.download_only {
        let mut worker = Command::new(std::env::current_exe()?);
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
            worker.creation_flags(0x0800_0000);
        }
        anyhow::ensure!(worker.status()?.success(), "Scheduled sync failed");
    }
    repository::status(root)
}

fn next_run(result: &Result<Value>) -> Instant {
    let seconds = result
        .as_ref()
        .ok()
        .and_then(|data| data["interval"].as_u64())
        .unwrap_or(300)
        .clamp(30, 86_400);
    Instant::now() + Duration::from_secs(seconds)
}

impl AppState {
    pub fn new(root: PathBuf, ctx: eframe::egui::Context) -> Self {
        Self::with_scheduler(root, ctx, scheduled)
    }

    pub(super) fn with_scheduler(
        root: PathBuf,
        ctx: eframe::egui::Context,
        scan: impl Fn(&Path) -> Result<Value> + Send + 'static,
    ) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<Job>();
        let (reply_tx, reply_rx) = mpsc::channel::<Reply>();
        let language = crate::i18n::refresh(&root);
        let worker_root = root;
        thread::Builder::new()
            .name("gui-worker".into())
            .spawn(move || {
                let mut due: Option<Instant> = None;
                loop {
                    let job = if let Some(deadline) = due {
                        match job_rx
                            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        {
                            Ok(job) => job,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                let result = scan(&worker_root);
                                due = Some(next_run(&result));
                                if reply_tx
                                    .send(Reply {
                                        action: "scheduled",
                                        result,
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                                ctx.request_repaint();
                                continue;
                            }
                        }
                    } else {
                        let Ok(job) = job_rx.recv() else { break };
                        job
                    };
                    let (action, result) = match job {
                        Job::Request { action, params } => {
                            (action, repository::request(&worker_root, action, params))
                        }
                        Job::Read { method, params } => {
                            (method, reader::call(&worker_root, None, method, &params))
                        }
                        Job::Startup { enable } => (
                            "startup",
                            startup::configure(&worker_root, enable)
                                .map(|msg| json!({"enabled": enable, "message": msg})),
                        ),
                    };
                    // Load initial state first, render it, then check for a due scan.
                    if due.is_none() {
                        due = Some(Instant::now());
                    } else if matches!(action, "init" | "enable" | "sync" | "restore") {
                        due = Some(next_run(&result));
                    }
                    if reply_tx.send(Reply { action, result }).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .expect("spawn gui worker");

        let mut state = Self {
            status: json!({"state": "uninitialized", "repository": null}),
            language,
            screen: Screen::Main,
            setup_tab: SetupTab::NewRepo,
            provider: "gitee",
            repo_name: "ai-chat-history".to_owned(),
            existing_remote: String::new(),
            review_account: String::new(),
            allow_all: false,
            consent: false,
            sync_now_on_enable: true,
            remote_check: None,
            restore_remote: String::new(),
            restore_password: Zeroizing::new(String::new()),
            merge_local: false,
            editing_password: false,
            new_password: Zeroizing::new(String::new()),
            repeat_password: Zeroizing::new(String::new()),
            search: Search::default(),
            busy: false,
            background_failed: false,
            progress: String::new(),
            error: String::new(),
            toast: String::new(),
            startup_enabled: None,
            job_tx,
            reply_rx,
        };
        state.refresh_status();
        state
    }

    pub fn clear_secrets(&mut self) {
        self.restore_password.zeroize();
        self.new_password.zeroize();
        self.repeat_password.zeroize();
    }

    pub fn state_name(&self) -> &str {
        self.status["state"].as_str().unwrap_or("uninitialized")
    }

    pub fn sessions(&self) -> u64 {
        self.status["sessions"].as_u64().unwrap_or(0)
    }

    pub fn submit(&mut self, action: &'static str, params: Value, progress: &str) {
        if self.busy {
            return;
        }
        self.error.clear();
        self.toast.clear();
        self.busy = true;
        self.progress = progress.to_owned();
        if self.job_tx.send(Job::Request { action, params }).is_err() {
            self.worker_stopped();
        }
    }

    fn worker_stopped(&mut self) {
        self.busy = false;
        self.progress.clear();
        self.error = crate::i18n::tr(
            "后台任务已停止，请重启客户端。",
            "The worker stopped. Restart the app.",
        )
        .to_owned();
    }

    pub fn submit_search(&mut self) {
        if !self.busy {
            let params = self.search.start();
            self.submit_read("search_sessions", params);
        }
    }

    pub(super) fn submit_read(&mut self, method: &'static str, params: Value) {
        if self.busy {
            return;
        }
        self.error.clear();
        self.toast.clear();
        self.busy = true;
        self.progress = if method == "search_sessions" {
            crate::i18n::tr("正在搜索会话…", "Searching chats…")
        } else {
            crate::i18n::tr("正在读取会话…", "Reading chat…")
        }
        .to_owned();
        if self.job_tx.send(Job::Read { method, params }).is_err() {
            self.busy = false;
            self.progress.clear();
            self.error = crate::i18n::tr(
                "读取服务已停止，请重启客户端。",
                "The reader stopped. Restart the app.",
            )
            .to_owned();
        }
    }

    pub fn submit_startup(&mut self, enable: bool) {
        if self.busy {
            return;
        }
        self.error.clear();
        self.busy = true;
        self.progress = crate::i18n::tr("正在更新开机自启…", "Updating startup item…").to_owned();
        if self.job_tx.send(Job::Startup { enable }).is_err() {
            self.worker_stopped();
        }
    }

    pub fn refresh_status(&mut self) {
        self.submit(
            "status",
            json!({}),
            crate::i18n::tr("正在读取本机状态…", "Reading local status…"),
        );
    }

    pub fn trigger_sync(&mut self) {
        if self.state_name() == "configured" {
            self.submit(
                "sync",
                json!({}),
                crate::i18n::tr("正在同步本机和私有仓库…", "Syncing local and remote chats…"),
            );
        }
    }

    pub fn set_language(&mut self, mode: Mode) {
        self.submit(
            "language",
            json!({"mode": mode.to_string()}),
            crate::i18n::tr("正在保存语言设置…", "Saving language…"),
        );
    }

    pub fn open_restore(&mut self) {
        self.clear_secrets();
        self.error.clear();
        let staged = self.state_name() == "staged";
        self.restore_remote = if staged {
            self.status["repository"]["remote"]
                .as_str()
                .unwrap_or("")
                .to_owned()
        } else if self.setup_tab == SetupTab::ExistingRepo {
            self.existing_remote.trim().to_owned()
        } else {
            String::new()
        };
        // Uploading local history requires a fresh, explicit choice on each restore.
        self.merge_local = false;
        self.screen = Screen::Restore;
    }

    pub fn poll(&mut self) {
        while let Ok(reply) = self.reply_rx.try_recv() {
            if reply.action == "scheduled" {
                self.background_failed = reply.result.is_err();
                if let Ok(status) = reply.result {
                    self.handle_ok("scheduled", status);
                }
                // A foreground request may already be queued. Only its own
                // reply should clear the busy flag and release form controls.
                continue;
            }
            self.busy = false;
            self.progress.clear();
            match reply.result {
                Ok(data) => self.handle_ok(reply.action, data),
                Err(err) => {
                    let msg = err.to_string();
                    if reply.action == "enable"
                        && (msg.contains("密钥不匹配")
                            || msg.to_ascii_lowercase().contains("different key"))
                    {
                        self.remote_check = Some(json!({
                            "archive": "mismatch",
                            "recovery_enabled": self.status["recovery_enabled"] == true
                        }));
                        self.open_restore();
                    }
                    self.error = msg;
                }
            }
        }
    }

    fn handle_ok(&mut self, action: &'static str, data: Value) {
        match action {
            "language" => {
                self.language = data;
            }
            "account" => {
                let acct = data["account"].as_str().unwrap_or("").to_owned();
                if self.screen == Screen::Restore {
                    self.restore_remote = format!("https://gitee.com/{acct}/ai-chat-history.git");
                } else {
                    self.review_account = acct;
                    self.screen = Screen::Review;
                }
            }
            "recovery-info" => {
                let enabled = data["enabled"] == true;
                self.status["recovery_enabled"] = json!(enabled);
                self.toast = if enabled {
                    crate::i18n::tr("仓库中已有加密密钥备份", "Encrypted key backup found")
                } else {
                    crate::i18n::tr(
                        "仓库中暂无密钥备份，可稍后设置或导出离线密钥",
                        "No key backup found yet. You can set one later or export an offline key.",
                    )
                }
                .to_owned();
            }
            "search_sessions" => self.search.receive_results(data),
            "read_session" => self.search.receive_page(data),
            "startup" => {
                self.startup_enabled = data["enabled"].as_bool();
                self.toast = data["message"].as_str().unwrap_or("").to_owned();
            }
            _ => {
                if let Some(lang) = data.get("language").cloned() {
                    self.language = lang;
                }
                if let Some(check) = data.get("remote_check").cloned() {
                    self.remote_check = Some(check);
                } else if action == "discard"
                    || action == "restore"
                    || data["state"].as_str() != Some("staged")
                {
                    self.remote_check = None;
                }
                self.status = data;
                match action {
                    "create" => {
                        self.screen = Screen::Main;
                        self.consent = false;
                        self.toast =
                            crate::i18n::tr("私有仓库已创建", "Private repository created")
                                .to_owned();
                    }
                    "connect" => {
                        self.existing_remote.clear();
                        self.consent = false;
                        if self
                            .remote_check
                            .as_ref()
                            .is_some_and(|c| c["archive"] == "mismatch")
                        {
                            self.open_restore();
                        } else {
                            self.screen = Screen::Main;
                        }
                    }
                    "discard" => {
                        self.screen = Screen::Main;
                        self.consent = false;
                        self.toast =
                            crate::i18n::tr("已移除待启用地址", "Removed saved URL").to_owned();
                    }
                    "enable" => {
                        self.screen = Screen::Main;
                        self.consent = false;
                        self.toast = crate::i18n::tr("已启用同步", "Sync enabled").to_owned();
                    }
                    "sync" => {
                        self.background_failed = false;
                        let sent = self.status["transfer"]["sent"].as_u64().unwrap_or(0);
                        let recv = self.status["transfer"]["received"].as_u64().unwrap_or(0);
                        self.toast = if crate::i18n::is_zh() {
                            format!("同步完成：下载 {recv} 条 · 上传 {sent} 条")
                        } else {
                            format!("Sync complete: {recv} downloaded · {sent} uploaded")
                        };
                    }
                    "set-recovery" => {
                        self.editing_password = false;
                        self.clear_secrets();
                        self.toast =
                            crate::i18n::tr("已保存加密密钥备份", "Encrypted key backup saved")
                                .to_owned();
                    }
                    "restore" => {
                        self.clear_secrets();
                        self.search = Search::default();
                        self.screen = Screen::Main;
                        self.toast = crate::i18n::tr("恢复完成", "Restore complete").to_owned();
                    }
                    _ => {}
                }
            }
        }
    }
}

pub(super) fn password_problem(value: &str) -> Option<&'static str> {
    if value.trim() != value {
        return Some(crate::i18n::tr(
            "密码开头和末尾不能有空白。",
            "Remove spaces from the start and end of the password.",
        ));
    }
    if value.len() > 256 {
        return Some(crate::i18n::tr(
            "密码过长，请控制在 256 个 UTF-8 字节以内。",
            "Use no more than 256 UTF-8 bytes.",
        ));
    }
    let mut chars = value.chars();
    let count = chars.clone().count();
    if count < 15 {
        return Some(crate::i18n::tr(
            "至少需要 15 个字符。",
            "Use at least 15 characters.",
        ));
    }
    let first = chars.next();
    if first.is_some_and(|c| chars.all(|other| other == c)) {
        return Some(crate::i18n::tr(
            "不能只使用同一个字符，请混合不同的字词。",
            "Use more than one distinct character.",
        ));
    }
    None
}

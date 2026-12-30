//! Native egui views mirroring the streamlined setup, restore, recovery, and search workflows.
use super::state::{AppState, Screen, SetupTab, password_problem};
use crate::i18n::{Mode, tr};
use eframe::egui::{self, Color32, RichText, TextEdit, ViewportCommand};
use serde_json::json;

const ACCENT: Color32 = Color32::from_rgb(0x09, 0x69, 0x52);
const MUTED: Color32 = Color32::from_rgb(0x59, 0x6E, 0x76);
const ERROR_COLOR: Color32 = Color32::from_rgb(0x9B, 0x36, 0x1F);

pub(super) fn render(app: &mut AppState, parent: &mut egui::Ui, has_tray: bool) {
    render_top_bar(app, parent, has_tray);
    render_side_panel(app, parent, has_tray);
    egui::CentralPanel::default().show(parent, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.set_max_width(760.0);
            if app.busy && !app.progress.is_empty() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.colored_label(ACCENT, &app.progress);
                });
                ui.add_space(6.0);
            }
            if !app.error.is_empty() {
                egui::Frame::group(ui.style())
                    .fill(Color32::from_rgb(0xFF, 0xF4, 0xF0))
                    .show(ui, |ui| {
                        ui.colored_label(ERROR_COLOR, &app.error);
                    });
                ui.add_space(6.0);
            }
            if !app.toast.is_empty() {
                egui::Frame::group(ui.style())
                    .fill(Color32::from_rgb(0xEF, 0xF9, 0xF4))
                    .show(ui, |ui| {
                        ui.colored_label(ACCENT, &app.toast);
                    });
                ui.add_space(6.0);
            }

            ui.add_enabled_ui(!app.busy, |ui| match app.screen {
                Screen::Review => render_review(app, ui),
                Screen::Restore => render_restore(app, ui),
                Screen::Search => super::search::render(app, ui),
                Screen::Main => match app.state_name() {
                    "uninitialized" => render_init(app, ui),
                    "local" => render_setup(app, ui),
                    _ => render_saved(app, ui),
                },
            });
        });
    });
}

fn render_top_bar(app: &mut AppState, parent: &mut egui::Ui, has_tray: bool) {
    egui::Panel::top("top_bar")
        .resizable(false)
        .show(parent, |ui| {
            ui.horizontal(|ui| {
                ui.heading(RichText::new("AI Chat Sync").color(ACCENT).strong());
                ui.separator();
                let badge = match app.state_name() {
                    "uninitialized" => tr("尚未初始化", "Setup needed"),
                    "local" => tr("仅本机保存", "Local only"),
                    "staged" => tr("地址已保存 · 待启用", "URL saved · Sync off"),
                    _ => tr("已配置同步", "Sync configured"),
                };
                ui.label(RichText::new(badge).color(MUTED));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if has_tray && ui.button(tr("隐藏到托盘", "Hide to tray")).clicked() {
                        app.clear_secrets();
                        ui.ctx().send_viewport_cmd(ViewportCommand::Visible(false));
                    }
                    if app.busy {
                        ui.disable();
                    }
                    let current_mode = match app.language["mode"].as_str() {
                        Some("en") => "en",
                        Some("zh") => "zh",
                        _ => "auto",
                    };
                    egui::ComboBox::from_id_salt("lang_selector")
                        .selected_text(match current_mode {
                            "zh" => "简体中文",
                            "en" => "English",
                            _ => tr("跟随系统", "System default"),
                        })
                        .show_ui(ui, |ui| {
                            for (code, label, mode) in [
                                ("auto", tr("跟随系统", "System default"), Mode::Auto),
                                ("zh", "简体中文", Mode::Zh),
                                ("en", "English", Mode::En),
                            ] {
                                if ui.selectable_label(current_mode == code, label).clicked() {
                                    app.set_language(mode);
                                }
                            }
                        });
                    if app.state_name() != "uninitialized" {
                        let in_search = app.screen == Screen::Search;
                        if ui
                            .selectable_label(in_search, tr("搜索历史", "Search chats"))
                            .clicked()
                        {
                            app.screen = if in_search {
                                Screen::Main
                            } else {
                                Screen::Search
                            };
                            if !in_search && app.search.results.is_empty() {
                                app.submit_search();
                            }
                        }
                    }
                });
            });
        });
}

fn render_side_panel(app: &mut AppState, parent: &mut egui::Ui, has_tray: bool) {
    egui::Panel::right("archive_rail")
        .default_size(240.0)
        .resizable(false)
        .show(parent, |ui| {
            ui.horizontal(|ui| {
                ui.heading(tr("本机归档", "Local archive"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("刷新", "Refresh")).clicked() {
                        app.refresh_status();
                    }
                });
            });
            ui.separator();
            let count = app.sessions();
            ui.label(RichText::new(count.to_string()).size(30.0).strong());
            ui.label(
                RichText::new(tr("条会话", if count == 1 { "chat" } else { "chats" })).color(MUTED),
            );
            ui.add_space(10.0);
            egui::Grid::new("stats_grid")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label(tr("待同步", "Pending"));
                    ui.label(
                        app.status["pending"]
                            .as_u64()
                            .map_or_else(|| "—".to_owned(), |n| n.to_string()),
                    );
                    ui.end_row();
                    ui.label(tr("项目范围", "Projects"));
                    let scope = if app.state_name() == "uninitialized" {
                        tr("尚未设置", "Not set").to_owned()
                    } else if app.status["all_projects"] == true {
                        tr("全部已授权项目", "All authorized").to_owned()
                    } else {
                        format!("{}", app.status["project_count"].as_u64().unwrap_or(0))
                    };
                    ui.label(scope);
                    ui.end_row();
                    if let Some(count) = app.status["excluded_count"].as_u64().filter(|n| *n != 0) {
                        ui.label(tr("排除项目", "Excluded projects"));
                        ui.label(count.to_string());
                        ui.end_row();
                    }
                    ui.label(tr("最近扫描", "Last scan"));
                    ui.label(short_time(
                        app.status["last_scan"].as_str(),
                        tr("尚未扫描", "Never"),
                    ));
                    ui.end_row();
                    ui.label(tr("远端同步", "Last sync"));
                    ui.label(short_time(
                        app.status["last_remote"].as_str(),
                        tr("未启用", "Off"),
                    ));
                    ui.end_row();
                });
            ui.add_space(12.0);
            ui.separator();
            if app.status["sync_error"] == true || app.background_failed {
                ui.colored_label(
                    ERROR_COLOR,
                    tr(
                        "上次同步未完成。请检查配置和网络后重试。",
                        "Last sync failed. Check your settings and connection, then retry.",
                    ),
                );
            }
            if app.status["download_only"] == true {
                ui.label(tr(
                    "仅下载。启用双向同步前不会自动扫描本机。",
                    "Download only. Local scans are paused until you enable sync.",
                ));
            }
            let close_hint = if has_tray {
                tr(
                    "关闭窗口会隐藏到托盘。选择托盘菜单中的“退出”可关闭客户端。",
                    "Closing hides the window. Choose Quit in the tray menu to exit.",
                )
            } else {
                tr(
                    "系统托盘不可用，关闭窗口将退出客户端。",
                    "No system tray is available. Closing the window exits the client.",
                )
            };
            ui.label(RichText::new(close_hint).small().color(MUTED));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(tr("启用开机自启", "Enable autostart")).clicked() {
                    app.submit_startup(true);
                }
                if ui.button(tr("停用", "Disable")).clicked() {
                    app.submit_startup(false);
                }
            });
            if let Some(enabled) = app.startup_enabled {
                ui.label(
                    RichText::new(if enabled {
                        tr("登录自启已启用", "Autostart enabled")
                    } else {
                        tr("登录自启已移除", "Autostart removed")
                    })
                    .small()
                    .color(ACCENT),
                );
            }
        });
}

fn short_time(raw: Option<&str>, fallback: &str) -> String {
    let Some(s) = raw else {
        return fallback.to_owned();
    };
    if s.len() >= 16 && s.is_char_boundary(5) && s.is_char_boundary(16) {
        s[5..16].replace('T', " ")
    } else {
        s.to_owned()
    }
}

fn render_init(app: &mut AppState, ui: &mut egui::Ui) {
    ui.heading(tr("新建本机资料库", "Create a local archive"));
    ui.add_space(6.0);
    ui.label(tr(
        "首次使用会在本机生成独立加密密钥。初始化不会扫描会话或连接任何 Git 平台。",
        "AI Chat Sync generates a unique key locally. This step does not scan chats or contact a Git provider.",
    ));
    ui.add_space(10.0);
    ui.checkbox(
        &mut app.allow_all,
        tr(
            "允许归档本机所有已授权项目，包括未归类会话。",
            "Allow archiving all authorized projects on this device, including uncategorized chats.",
        ),
    );
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                app.allow_all,
                egui::Button::new(tr("初始化本机资料库", "Initialize local archive")),
            )
            .clicked()
        {
            app.submit(
                "init",
                json!({"all_projects": true}),
                tr("正在建立本机资料库…", "Creating the local archive…"),
            );
        }
        if ui
            .button(tr("换了电脑？从仓库恢复", "New computer? Restore"))
            .clicked()
        {
            app.open_restore();
        }
    });
}

fn render_setup(app: &mut AppState, ui: &mut egui::Ui) {
    if app.status["download_only"] == true {
        ui.heading(tr("仅恢复到本机", "Restored to this device"));
        ui.label(tr("可以搜索下载的会话。如需双向同步，请重新连接原仓库并确认授权。", "You can search downloaded chats. To sync both ways, reconnect the original repository and confirm access."));
        if let Some(remote) = app.status["bound_remote"].as_str() {
            ui.monospace(remote);
            if ui
                .button(tr("重新连接原仓库", "Reconnect original repository"))
                .clicked()
            {
                app.submit(
                    "connect",
                    json!({"remote":remote}),
                    tr("正在核对仓库…", "Checking repository…"),
                );
            }
        } else {
            ui.colored_label(
                ERROR_COLOR,
                tr(
                    "无法读取绑定的仓库地址，请检查本机资料库。",
                    "Cannot read the linked URL. Check your local archive.",
                ),
            );
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.selectable_value(
            &mut app.setup_tab,
            SetupTab::NewRepo,
            tr("新建私有仓库", "New private repository"),
        );
        ui.selectable_value(
            &mut app.setup_tab,
            SetupTab::ExistingRepo,
            tr("连接已有仓库", "Connect existing repository"),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button(tr("从仓库恢复", "Restore from repository"))
                .clicked()
            {
                app.open_restore();
            }
        });
    });
    ui.separator();
    ui.add_space(6.0);

    match app.setup_tab {
        SetupTab::NewRepo => {
            ui.label(tr("Git 平台", "Git provider"));
            ui.horizontal(|ui| {
                for (id, label) in [
                    ("gitee", "Gitee"),
                    ("github", "GitHub"),
                    ("gitlab", "GitLab"),
                ] {
                    ui.selectable_value(&mut app.provider, id, label);
                }
            });
            ui.add_space(6.0);
            ui.label(tr("仓库名称", "Repository name"));
            ui.add(TextEdit::singleline(&mut app.repo_name).desired_width(380.0));
            ui.add_space(6.0);
            ui.label(
                RichText::new(tr(
                    "程序仅读取本机 Git 凭据管理器或对应平台的 *_TOKEN 环境变量，绝不收集令牌。",
                    "Credentials come strictly from the local Git credential manager or *_TOKEN environment variables.",
                ))
                .small()
                .color(MUTED),
            );
            ui.add_space(10.0);
            if ui.button(tr("核对创建账号", "Check account")).clicked() {
                let provider = app.provider;
                app.submit(
                    "account",
                    json!({"provider": provider}),
                    tr("正在核对平台账号…", "Checking your account…"),
                );
            }
        }
        SetupTab::ExistingRepo => {
            ui.label(tr("仓库网页或 Git 地址", "Repository URL or Git address"));
            ui.add(
                TextEdit::singleline(&mut app.existing_remote)
                    .hint_text("https://gitee.com/owner/ai-chat-history.git")
                    .desired_width(480.0),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(tr(
                    "验证私有权限时会同时检查远端是否已有其他设备的归档，如有会直接引导至恢复页。",
                    "Connecting verifies private access and detects existing archives from another device automatically.",
                ))
                .small()
                .color(MUTED),
            );
            ui.add_space(10.0);
            if ui
                .button(tr("验证并连接仓库", "Verify and connect"))
                .clicked()
            {
                let remote = app.existing_remote.trim().to_owned();
                if remote.is_empty() {
                    app.error = tr("请填写仓库地址。", "Enter a repository URL.").to_owned();
                } else {
                    app.submit(
                        "connect",
                        json!({"remote": remote}),
                        tr(
                            "正在验证私有权限与已有归档…",
                            "Checking private access and existing archive…",
                        ),
                    );
                }
            }
        }
    }
}

fn render_review(app: &mut AppState, ui: &mut egui::Ui) {
    ui.heading(tr("确认新建私有仓库", "Confirm private repository"));
    ui.add_space(6.0);
    let url = format!(
        "https://{}.com/{}/{}",
        app.provider,
        app.review_account,
        app.repo_name.trim()
    );
    ui.label(format!("{} / {}", app.provider, app.review_account));
    ui.monospace(&url);
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.button(tr("返回修改", "Edit details")).clicked() {
            app.screen = Screen::Main;
        }
        if ui
            .button(tr("确认创建私有仓库", "Create private repository"))
            .clicked()
        {
            let params = json!({
                "provider": app.provider,
                "name": app.repo_name.trim(),
                "account": app.review_account,
                "confirm": true
            });
            app.submit(
                "create",
                params,
                tr(
                    "正在创建并验证私有仓库…",
                    "Creating and checking the private repository…",
                ),
            );
        }
    });
}

fn render_saved(app: &mut AppState, ui: &mut egui::Ui) {
    let staged = app.state_name() == "staged";
    let mismatch = staged
        && app
            .remote_check
            .as_ref()
            .is_some_and(|c| c["archive"] == "mismatch");
    let web_url = app.status["repository"]["web_url"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let clone_url = app.status["repository"]["remote"]
        .as_str()
        .unwrap_or("")
        .to_owned();

    if let Some(transfer) = app.status.get("transfer").and_then(|v| v.as_object()) {
        let recv = transfer
            .get("received")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let sent = transfer.get("sent").and_then(|v| v.as_u64()).unwrap_or(0);
        let retry = transfer
            .get("retry")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        egui::Frame::group(ui.style())
            .fill(Color32::from_rgb(0xEF, 0xF9, 0xF4))
            .show(ui, |ui| {
                ui.strong(if retry {
                    tr(
                        "操作完成，但同步尚未成功（可点击立即同步重试）",
                        "Completed, sync pending (click Sync now to retry)",
                    )
                } else {
                    tr("同步结果", "Transfer summary")
                });
                ui.label(if crate::i18n::is_zh() {
                    format!(
                        "下载 {recv} 条 · 上传 {sent} 条 · 本机共 {} 条",
                        app.sessions()
                    )
                } else {
                    format!(
                        "{recv} downloaded · {sent} uploaded · {} on this device",
                        app.sessions()
                    )
                });
            });
        ui.add_space(8.0);
    }

    ui.heading(if staged {
        tr("已保存私有仓库地址", "Private repository URL saved")
    } else {
        tr("会话仓库", "Chat repository")
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(tr("网页地址:", "Web URL:"));
        ui.monospace(&web_url);
        if ui.button(tr("复制", "Copy")).clicked() {
            ui.ctx().copy_text(web_url.clone());
            app.toast = tr("已复制网页地址", "Web URL copied").to_owned();
        }
        if !web_url.is_empty() && ui.button(tr("打开", "Open")).clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(web_url.clone()));
        }
    });
    ui.horizontal(|ui| {
        ui.label(tr("Git 地址:", "Git URL:"));
        ui.monospace(&clone_url);
        if ui.button(tr("复制", "Copy")).clicked() {
            ui.ctx().copy_text(clone_url.clone());
            app.toast = tr("已复制 Git 地址", "Git URL copied").to_owned();
        }
    });
    ui.add_space(10.0);

    if staged {
        if mismatch {
            ui.colored_label(
                ACCENT,
                tr(
                    "检测到该仓库已有其他设备的加密归档，请使用「从仓库恢复」。",
                    "This repository already contains an archive from another device. Use Restore from repository.",
                ),
            );
            ui.add_space(6.0);
        } else {
            ui.separator();
            ui.label(RichText::new(tr("启用跨设备同步", "Enable cross-device sync")).strong());
            ui.checkbox(
                &mut app.consent,
                tr(
                    "我已核对仓库和授权范围，允许将加密会话发送到此私有仓库。",
                    "I checked the repository and scope. Allow sending encrypted chats to this private repository.",
                ),
            );
            ui.checkbox(
                &mut app.sync_now_on_enable,
                tr(
                    "启用后立即扫描并同步一次（完成后即可设置恢复密码）。",
                    "Scan locally and sync once right after enabling (lets you set a recovery password right away).",
                ),
            );
            ui.add_space(6.0);
        }
        ui.horizontal(|ui| {
            if app.status["download_only"] != true
                && ui
                    .button(tr("从仓库恢复", "Restore from repository"))
                    .clicked()
            {
                app.open_restore();
            }
            if !mismatch
                && ui
                    .add_enabled(
                        app.consent,
                        egui::Button::new(tr("验证并启用同步", "Verify and enable sync")),
                    )
                    .clicked()
            {
                let mut params = json!({"remote": clone_url, "confirm": true});
                if app.sync_now_on_enable {
                    params["sync"] = json!(true);
                }
                app.submit("enable", params, tr("正在启用同步…", "Enabling sync…"));
            }
            if ui
                .button(tr("移除待启用地址", "Remove saved URL"))
                .clicked()
            {
                app.submit(
                    "discard",
                    json!({"remote": clone_url}),
                    tr("正在移除本机地址…", "Removing saved URL…"),
                );
            }
        });
    } else {
        ui.horizontal(|ui| {
            if ui.button(tr("立即同步", "Sync now")).clicked() {
                app.trigger_sync();
            }
            if ui.button(tr("检查恢复备份", "Check backup")).clicked() {
                app.submit(
                    "recovery-info",
                    json!({"remote": clone_url}),
                    tr(
                        "正在检查仓库中的加密备份…",
                        "Checking for an encrypted backup…",
                    ),
                );
            }
        });
        ui.add_space(10.0);
        ui.separator();
        ui.label(RichText::new(tr("恢复密码（可选）", "Recovery password (optional)")).strong());
        if app.status["recovery_enabled"] == true {
            ui.colored_label(
                ACCENT,
                tr(
                    "仓库中已有加密密钥备份。",
                    "The repository already has an encrypted key backup.",
                ),
            );
        } else if !app.editing_password {
            ui.label(tr(
                "设置后，换电脑时可用密码代替离线密钥文件恢复会话。",
                "Set one to restore chats on another computer without copying a key file.",
            ));
            if ui
                .button(tr("设置恢复密码", "Set recovery password"))
                .clicked()
            {
                app.clear_secrets();
                app.editing_password = true;
            }
        } else {
            ui.label(tr("新恢复密码", "New recovery password"));
            ui.add(
                TextEdit::singleline(&mut *app.new_password)
                    .password(true)
                    .desired_width(360.0),
            );
            let problem = password_problem(&app.new_password);
            if !app.new_password.is_empty() {
                match problem {
                    Some(msg) => ui.colored_label(ERROR_COLOR, msg),
                    None => ui.colored_label(
                        ACCENT,
                        tr("已达到长度要求。", "Password length looks good."),
                    ),
                };
            }
            ui.label(tr("再次输入恢复密码", "Confirm recovery password"));
            ui.add(
                TextEdit::singleline(&mut *app.repeat_password)
                    .password(true)
                    .desired_width(360.0),
            );
            let matches =
                !app.repeat_password.is_empty() && *app.new_password == *app.repeat_password;
            if !app.repeat_password.is_empty() && !matches {
                ui.colored_label(
                    ERROR_COLOR,
                    tr("两次输入不一致。", "Passwords do not match."),
                );
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .button(tr("暂不设置，继续使用", "Skip and continue"))
                    .clicked()
                {
                    app.clear_secrets();
                    app.editing_password = false;
                }
                if ui
                    .add_enabled(
                        problem.is_none() && matches,
                        egui::Button::new(tr("加密并保存到仓库", "Encrypt and save")),
                    )
                    .clicked()
                {
                    let pw = std::mem::take(&mut *app.new_password);
                    app.clear_secrets();
                    app.submit(
                        "set-recovery",
                        json!({"remote": clone_url, "password": pw, "confirm": true}),
                        tr(
                            "正在本机加密密钥并保存到私有仓库…",
                            "Encrypting the key and saving it to your private repository…",
                        ),
                    );
                }
            });
        }
    }
}

fn render_restore(app: &mut AppState, ui: &mut egui::Ui) {
    ui.heading(tr("从仓库恢复", "Restore from repository"));
    if let Some(check) = &app.remote_check
        && check["archive"] == "mismatch"
    {
        let has_backup = check["recovery_enabled"] == true;
        egui::Frame::group(ui.style())
            .fill(Color32::from_rgb(0xEF, 0xF9, 0xF4))
            .show(ui, |ui| {
                ui.colored_label(
                    ACCENT,
                    if has_backup {
                        tr(
                            "检测到已有归档和密钥备份。输入恢复密码后可选择仅下载或合并。",
                            "Archive and key backup found. Enter your recovery password and choose whether to merge.",
                        )
                    } else {
                        tr(
                            "检测到已有归档，但暂未发现恢复密码备份。请先在原设备补设恢复密码，或改用离线密钥文件恢复。",
                            "Existing encrypted archive found, but no recovery backup was detected. Set a password on the first device or use an offline key file.",
                        )
                    },
                );
            });
        ui.add_space(6.0);
    }
    let staged = app.state_name() == "staged";
    ui.horizontal(|ui| {
        ui.label(tr("会话仓库地址", "Chat repository URL"));
        if !staged
            && ui
                .button(tr("用 Gitee 账号填入默认地址", "Use my Gitee account"))
                .clicked()
        {
            app.submit(
                "account",
                json!({"provider": "gitee"}),
                tr("正在核对本机 Gitee 账号…", "Checking Gitee account…"),
            );
        }
    });
    ui.add_enabled(
        !staged,
        TextEdit::singleline(&mut app.restore_remote).desired_width(480.0),
    );
    ui.add_space(6.0);
    ui.label(tr("恢复密码", "Recovery password"));
    ui.add(
        TextEdit::singleline(&mut *app.restore_password)
            .password(true)
            .desired_width(360.0),
    );
    ui.add_space(6.0);
    let has_local = app.sessions() > 0;
    if has_local {
        ui.label(tr("本机已有会话。请明确选择合并，或用空资料库仅下载。", "This archive already contains chats. Select merge or use an empty archive for download only."));
    }
    ui.label(tr("合并将扫描并立即上传已授权的本地会话。新资料库会包含本机所有受支持来源的全部项目。","Merging scans and uploads authorized local chats immediately. For a new archive this includes all projects from every supported source."));
    ui.checkbox(
        &mut app.merge_local,
        tr(
            "合并本机会话并启用双向同步",
            "Merge local chats and enable two-way sync",
        ),
    );
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.button(tr("返回", "Back")).clicked() {
            app.clear_secrets();
            app.merge_local = false;
            app.screen = Screen::Main;
        }
        let label = if app.merge_local {
            tr("恢复并合并", "Restore and merge")
        } else {
            tr("仅恢复到本机", "Restore to this device")
        };
        if ui
            .add_enabled(!has_local || app.merge_local, egui::Button::new(label))
            .clicked()
        {
            let remote = app.restore_remote.trim().to_owned();
            if remote.is_empty() {
                app.error = tr("请先填写仓库地址。", "Enter the repository URL first.").to_owned();
            } else if app.restore_password.is_empty() {
                app.error = tr("请输入恢复密码。", "Enter your recovery password.").to_owned();
            } else {
                let pw = std::mem::take(&mut *app.restore_password);
                let merge = app.merge_local;
                app.clear_secrets();
                app.submit(
                    "restore",
                    json!({"remote": remote, "password": pw, "merge": merge, "confirm": true}),
                    if merge {
                        tr(
                            "正在解锁密钥、恢复会话并合并本机历史…",
                            "Unlocking key, restoring chats and merging local history…",
                        )
                    } else {
                        tr(
                            "正在解锁密钥并下载会话…",
                            "Unlocking key and downloading chats…",
                        )
                    },
                );
            }
        }
    });
}

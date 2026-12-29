//! Native desktop client with system tray and background scheduled sync.
//! No HTTP server, loopback URL, or browser is used.
mod fonts;
mod icon;
mod state;
mod views;

use crate::{config::Config, i18n::tr};
use anyhow::{Context, Result};
use eframe::egui::{self, ViewportBuilder, ViewportCommand};
use state::AppState;
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem},
};

struct TrayHandle {
    _icon: TrayIcon,
    open_id: MenuId,
    sync_id: MenuId,
    quit_id: MenuId,
    tray_rx: mpsc::Receiver<TrayIconEvent>,
    menu_rx: mpsc::Receiver<MenuEvent>,
}

fn build_tray(ctx: &egui::Context) -> Result<TrayHandle> {
    let menu = Menu::new();
    let open = MenuItem::new(tr("打开窗口", "Open window"), true, None);
    let sync = MenuItem::new(tr("立即同步", "Sync now"), true, None);
    let quit = MenuItem::new(tr("退出", "Quit"), true, None);
    menu.append(&open)?;
    menu.append(&sync)?;
    menu.append(&PredefinedMenuItem::separator())?;
    menu.append(&quit)?;

    let (rgba, width, height) = icon::icon_rgba();
    let tray_icon = tray_icon::Icon::from_rgba(rgba, width, height)?;
    let built = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("AI Chat Sync")
        .with_icon(tray_icon)
        .build()?;

    let (tray_tx, tray_rx) = mpsc::channel();
    let tray_tx = std::sync::Mutex::new(tray_tx);
    let wakeup = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let Ok(tx) = tray_tx.lock() {
            let _ = tx.send(event);
        }
        wakeup.request_repaint();
    }));
    let (menu_tx, menu_rx) = mpsc::channel();
    let menu_tx = std::sync::Mutex::new(menu_tx);
    let wakeup_menu = ctx.clone();
    MenuEvent::set_event_handler(Some(move |event| {
        if let Ok(tx) = menu_tx.lock() {
            let _ = tx.send(event);
        }
        wakeup_menu.request_repaint();
    }));

    Ok(TrayHandle {
        _icon: built,
        open_id: open.id().clone(),
        sync_id: sync.id().clone(),
        quit_id: quit.id().clone(),
        tray_rx,
        menu_rx,
    })
}

fn spawn_scheduler(root: PathBuf, stop: Arc<AtomicBool>, wake_rx: mpsc::Receiver<()>) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let _ = thread::Builder::new().name("gui-sync-timer".into()).spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            let interval = Config::load(&root).map(|c| c.interval).unwrap_or(300);
            if root.join("config.json").is_file() {
                let mut worker = Command::new(&exe);
                worker
                    .current_dir(&root)
                    .arg("--root")
                    .arg(&root)
                    .args(["sync", "--scheduled"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    worker.creation_flags(0x0800_0000);
                }
                let _ = worker.status();
            }
            let _ = wake_rx.recv_timeout(Duration::from_secs(interval));
        }
    });
}

struct ChatSyncApp {
    state: AppState,
    tray: Option<TrayHandle>,
    quitting: bool,
    stop_scheduler: Arc<AtomicBool>,
    wake_scheduler: mpsc::Sender<()>,
    start_hidden: bool,
}

impl Drop for ChatSyncApp {
    fn drop(&mut self) {
        self.stop_scheduler.store(true, Ordering::Relaxed);
        let _ = self.wake_scheduler.send(());
        self.state.clear_secrets();
    }
}

impl ChatSyncApp {
    fn handle_tray(&mut self, ctx: &egui::Context) {
        let Some(tray) = &self.tray else {
            return;
        };
        while let Ok(event) = tray.tray_rx.try_recv() {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        }
        while let Ok(event) = tray.menu_rx.try_recv() {
            if event.id == tray.open_id {
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            } else if event.id == tray.sync_id {
                let _ = self.wake_scheduler.send(());
                self.state.trigger_sync();
            } else if event.id == tray.quit_id {
                self.quitting = true;
                self.stop_scheduler.store(true, Ordering::Relaxed);
                let _ = self.wake_scheduler.send(());
                self.state.clear_secrets();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
}

impl eframe::App for ChatSyncApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.start_hidden {
            self.start_hidden = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        self.handle_tray(ctx);
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.tray.is_some() {
            // Keep running scheduled sync in the system tray until Quit is chosen.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.state.clear_secrets();
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        self.state.poll();
        views::render(&mut self.state, ctx);
        if self.state.busy {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }
}

pub fn run(root: PathBuf, start_hidden: bool) -> Result<()> {
    let (rgba, width, height) = icon::icon_rgba();
    let app_icon = egui::IconData {
        rgba,
        width,
        height,
    };
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: ViewportBuilder::default()
            .with_title("AI Chat Sync")
            .with_inner_size([1020.0, 680.0])
            .with_min_inner_size([720.0, 500.0])
            .with_icon(app_icon),
        ..Default::default()
    };
    let stop = Arc::new(AtomicBool::new(false));
    let (wake_tx, wake_rx) = mpsc::channel();
    spawn_scheduler(root.clone(), Arc::clone(&stop), wake_rx);

    eframe::run_native(
        "AI Chat Sync",
        options,
        Box::new(move |cc| {
            fonts::install(&cc.egui_ctx);
            let tray = build_tray(&cc.egui_ctx).ok();
            Ok(Box::new(ChatSyncApp {
                state: AppState::new(root, cc.egui_ctx.clone()),
                tray,
                quitting: false,
                stop_scheduler: stop,
                wake_scheduler: wake_tx,
                start_hidden: start_hidden && tray.is_some(),
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
    .context(tr(
        "无法启动原生客户端界面。",
        "Could not start the native desktop client.",
    ))
}

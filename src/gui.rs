//! Native desktop client. Hidden windows still receive events via App::logic.
mod fonts;
mod icon;
mod search;
mod state;
mod tray;
mod views;

use crate::i18n::tr;
use anyhow::{Context, Result};
use eframe::egui::{self, ViewportBuilder, ViewportCommand};
use state::AppState;
use std::path::PathBuf;
use tray::{Tray, TrayAction};

struct ChatSyncApp {
    state: AppState,
    tray: Option<Tray>,
    quitting: bool,
    start_hidden: bool,
}

impl ChatSyncApp {
    fn show(ctx: &egui::Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    fn handle_tray(&mut self, ctx: &egui::Context) {
        let Some(tray) = &mut self.tray else { return };
        while let Ok(action) = tray.events.try_recv() {
            match action {
                TrayAction::Show => Self::show(ctx),
                TrayAction::Sync => self.state.trigger_sync(),
                TrayAction::Quit => {
                    self.quitting = true;
                    self.state.clear_secrets();
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
            }
        }
        tray.update(self.state.state_name() == "configured" && !self.state.busy);
    }

    fn logic(&mut self, ctx: &egui::Context) {
        self.state.poll();
        if std::mem::take(&mut self.start_hidden) && self.tray.is_some() {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
        self.handle_tray(ctx);
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.tray.is_some() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.state.clear_secrets();
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }
}

impl eframe::App for ChatSyncApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.logic(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        views::render(&mut self.state, ui, self.tray.is_some());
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
    eframe::run_native(
        "AI Chat Sync",
        options,
        Box::new(move |cc| {
            fonts::install(&cc.egui_ctx);
            Ok(Box::new(ChatSyncApp {
                state: AppState::new(root, cc.egui_ctx.clone()),
                tray: Tray::new(&cc.egui_ctx).ok(),
                quitting: false,
                start_hidden,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
    .context(tr(
        "无法启动原生客户端界面。",
        "Could not start the native desktop client.",
    ))
}

#[cfg(test)]
mod tests;

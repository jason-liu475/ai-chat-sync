//! Render real egui views without opening a window or using a live archive.
use super::*;
use crate::i18n::tr;
use egui::{Context, FullOutput, RawInput, Rect, ViewportId, pos2, vec2};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

fn screen(ctx: &Context, app: &mut ChatSyncApp) -> FullOutput {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1020., 680.))),
        ..Default::default()
    };
    let mut frame = ctx.run_ui(input, |ui| {
        app.logic(ui.ctx());
        views::render(&mut app.state, ui, app.tray.is_some());
    });
    // There is no GPU renderer in this headless test.
    frame.textures_delta.clear();
    frame
}

fn text(frame: &FullOutput) -> String {
    frame
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t.galley.text()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn wait_for(state: &mut AppState, done: impl Fn(&AppState) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        state.poll();
        if done(state) {
            break;
        }
        assert!(Instant::now() < deadline, "GUI worker did not respond");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn restore_is_opt_in_and_unavailable_tray_never_hides_the_window() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = ChatSyncApp {
        state: AppState::with_scheduler(tmp.path().join("demo"), ctx.clone(), |_| {
            Ok(json!({"state":"local","sessions":3}))
        }),
        tray: None,
        quitting: false,
        start_hidden: true,
    };
    wait_for(&mut app.state, |s| !s.busy && s.sessions() == 3);
    app.state.merge_local = true;
    app.state.open_restore();
    assert!(!app.state.merge_local);
    let first = screen(&ctx, &mut app);
    assert!(
        !first.viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .any(|cmd| matches!(
                cmd,
                ViewportCommand::Visible(false) | ViewportCommand::CancelClose
            ))
    );
    let labels = text(&screen(&ctx, &mut app));
    assert!(!labels.contains(tr("隐藏到托盘", "Hide to tray")));
    assert!(
        labels.contains(tr("仅恢复到本机", "Restore to this device")),
        "{labels}"
    );
    app.state.merge_local = true;
    assert!(text(&screen(&ctx, &mut app)).contains(tr("恢复并合并", "Restore and merge")));
    app.state.open_restore();
    assert!(!app.state.merge_local);
    app.state.screen = state::Screen::Main;
    app.state.status = json!({"state":"staged","download_only":true, "sync_error":true,
        "all_projects":true, "excluded_count":2,
        "repository":{"remote":"https://github.com/example/archive.git"}});
    let labels = text(&screen(&ctx, &mut app));
    assert!(!labels.contains(tr("从仓库恢复", "Restore from repository")));
    assert!(
        labels.contains(tr("上次同步未完成", "Last sync failed")),
        "{labels}"
    );
    assert!(labels.contains(tr("排除项目", "Excluded projects")));
    Ok(())
}

#[test]
fn scheduled_failure_does_not_finish_or_duplicate_a_queued_manual_sync() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let ctx = Context::default();
    let scans = Arc::new(AtomicUsize::new(0));
    let counter = scans.clone();
    let (release, wait) = mpsc::channel();
    let mut state = AppState::with_scheduler(tmp.path().join("demo"), ctx, move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
        wait.recv_timeout(Duration::from_secs(10))?;
        anyhow::bail!("simulated failure");
    });
    wait_for(&mut state, |s| !s.busy && scans.load(Ordering::SeqCst) == 1);
    // No config exists in this temporary archive, so the queued manual sync
    // will report a foreground error without reaching Git or any chat source.
    state.status = json!({"state":"configured"});
    state.trigger_sync();
    state.trigger_sync();
    assert!(state.busy);
    release.send(())?;
    wait_for(&mut state, |s| !s.busy);
    assert!(state.background_failed);
    assert!(!state.error.is_empty());
    assert_eq!(scans.load(Ordering::SeqCst), 1);
    Ok(())
}

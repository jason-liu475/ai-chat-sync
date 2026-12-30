//! Keep platform menu objects on the event loop that created them.
use crate::i18n::is_zh;
use anyhow::Result;
use eframe::egui::Context;
use std::sync::{Arc, mpsc};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum TrayAction {
    Show,
    Sync,
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct MenuState {
    chinese: bool,
    can_sync: bool,
}

impl MenuState {
    fn labels(self) -> [&'static str; 3] {
        if self.chinese {
            ["打开窗口", "立即同步", "退出"]
        } else {
            ["Open window", "Sync now", "Quit"]
        }
    }

    fn apply(self, items: &[MenuItem; 3]) {
        for (item, label) in items.iter().zip(self.labels()) {
            item.set_text(label);
        }
        items[1].set_enabled(self.can_sync);
    }
}

struct NativeMenu {
    _icon: TrayIcon,
    items: [MenuItem; 3],
}

impl NativeMenu {
    fn new(ctx: Context, tx: mpsc::Sender<TrayAction>, state: MenuState) -> Result<Self> {
        let menu = Menu::new();
        let [a, b, c] = state.labels();
        let open = MenuItem::new(a, true, None);
        let sync = MenuItem::new(b, state.can_sync, None);
        let quit = MenuItem::new(c, true, None);
        menu.append(&open)?;
        menu.append(&sync)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&quit)?;
        let (rgba, w, h) = super::icon::icon_rgba();
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("AI Chat Sync")
            .with_icon(tray_icon::Icon::from_rgba(rgba, w, h)?)
            .build()?;

        let post = move |action| {
            if tx.send(action).is_ok() {
                ctx.request_repaint();
            }
        };
        let show = post.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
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
                show(TrayAction::Show);
            }
        }));
        let ids = [open.id().clone(), sync.id().clone(), quit.id().clone()];
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id == ids[0] {
                post(TrayAction::Show);
            } else if event.id == ids[1] {
                post(TrayAction::Sync);
            } else if event.id == ids[2] {
                post(TrayAction::Quit);
            }
        })));
        Ok(Self {
            _icon: icon,
            items: [open, sync, quit],
        })
    }

    fn update(&self, state: MenuState) {
        state.apply(&self.items);
    }
}

pub(super) struct Tray {
    pub events: mpsc::Receiver<TrayAction>,
    state: MenuState,
    #[cfg(not(target_os = "linux"))]
    menu: NativeMenu,
    #[cfg(target_os = "linux")]
    menu: mpsc::Sender<MenuState>,
}

impl Tray {
    pub fn new(ctx: &Context) -> Result<Self> {
        let (tx, events) = mpsc::channel();
        let state = MenuState {
            chinese: is_zh(),
            can_sync: false,
        };
        #[cfg(not(target_os = "linux"))]
        let menu = NativeMenu::new(ctx.clone(), tx, state)?;
        #[cfg(target_os = "linux")]
        let menu = linux_menu(ctx.clone(), tx, state)?;
        Ok(Self {
            events,
            state,
            menu,
        })
    }

    pub fn update(&mut self, can_sync: bool) {
        let state = MenuState {
            chinese: is_zh(),
            can_sync,
        };
        if self.state != state {
            #[cfg(not(target_os = "linux"))]
            self.menu.update(state);
            #[cfg(target_os = "linux")]
            let _ = self.menu.send(state);
            self.state = state;
        }
    }
}

// AppIndicator can successfully create an icon even when no desktop panel
// displays it. Do not offer a hide action unless a tray host is registered.
#[cfg(target_os = "linux")]
fn has_indicator_host() -> bool {
    use gtk::{
        gio,
        glib::{Variant, variant::ToVariant},
    };
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) else {
        return false;
    };
    let watcher = "org.kde.StatusNotifierWatcher";
    bus.call_sync(
        Some(watcher),
        "/StatusNotifierWatcher",
        "org.freedesktop.DBus.Properties",
        "Get",
        Some(&(watcher, "IsStatusNotifierHostRegistered").to_variant()),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        750,
        None::<&gio::Cancellable>,
    )
    .ok()
    .and_then(|reply| reply.get::<(Variant,)>())
    .and_then(|(registered,)| registered.get::<bool>())
    .unwrap_or(false)
}

// AppIndicator needs GTK to process events. winit alone does not run its loop.
// Creation errors (including a missing native library) leave a normal window.
#[cfg(target_os = "linux")]
fn linux_menu(
    ctx: Context,
    tx: mpsc::Sender<TrayAction>,
    state: MenuState,
) -> Result<mpsc::Sender<MenuState>> {
    use std::{thread, time::Duration};
    let (ready, result) = mpsc::sync_channel(1);
    let (updates, rx) = mpsc::channel();
    thread::Builder::new()
        .name("gtk-tray".into())
        .spawn(move || {
            if !has_indicator_host() || gtk::init().is_err() {
                return;
            }
            let Ok(menu) = NativeMenu::new(ctx, tx, state) else {
                return;
            };
            if ready.send(()).is_err() {
                return;
            }
            gtk::glib::timeout_add_local(Duration::from_millis(300), move || {
                loop {
                    match rx.try_recv() {
                        Ok(next) => menu.update(next),
                        Err(mpsc::TryRecvError::Empty) => return gtk::glib::ControlFlow::Continue,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            gtk::main_quit();
                            return gtk::glib::ControlFlow::Break;
                        }
                    }
                }
            });
            gtk::main();
        })?;
    result.recv_timeout(Duration::from_secs(2))?;
    Ok(updates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_labels_follow_the_effective_language() {
        let mut state = MenuState {
            chinese: false,
            can_sync: true,
        };
        assert_eq!(state.labels(), ["Open window", "Sync now", "Quit"]);
        state.chinese = true;
        assert_eq!(state.labels(), ["打开窗口", "立即同步", "退出"]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_menu_updates_in_place() {
        let items = ["Open", "Sync", "Exit"].map(|text| MenuItem::new(text, true, None));
        let menu = Menu::new();
        for item in &items {
            menu.append(item).unwrap();
        }
        let original_id = items[1].id().clone();
        for chinese in [true, false] {
            let state = MenuState {
                chinese,
                can_sync: !chinese,
            };
            state.apply(&items);
            for (item, label) in items.iter().zip(state.labels()) {
                assert_eq!(item.text(), label);
            }
            assert_eq!(items[1].is_enabled(), state.can_sync);
            assert_eq!(items[1].id(), &original_id);
        }
    }
}

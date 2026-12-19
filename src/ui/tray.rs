//! Windows System Tray integration using `tray-icon` and `muda`.

use crossbeam_channel::{Receiver, Sender, unbounded};
use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::ui::theme::load_embedded_icon_rgba;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ShowWindow,
    ToggleRecording,
    OpenSettings,
    Quit,
}

pub struct SystemTrayController {
    _tray_icon: TrayIcon,
    record_item: MenuItem,
    pub rx: Receiver<TrayCommand>,
}

impl SystemTrayController {
    /// Initialize the tray icon on the GUI thread and attach wake-up handlers so
    /// clicking the tray icon restores the `eframe` window even while hidden.
    pub fn new(egui_ctx: egui::Context) -> Result<Self, String> {
        let (rgba, w, h) = load_embedded_icon_rgba()
            .ok_or_else(|| "Failed to decode embedded tray icon PNG".to_string())?;
        let icon = tray_icon::Icon::from_rgba(rgba, w, h)
            .map_err(|e| format!("Failed to construct tray icon: {e}"))?;

        let menu = Menu::new();
        let open_item = MenuItem::new("Open Transcripter", true, None);
        let record_item = MenuItem::new("Start Recording", true, None);
        let settings_item = MenuItem::new("Settings...", true, None);
        let quit_item = MenuItem::new("Exit Transcripter", true, None);

        let open_id: MenuId = open_item.id().clone();
        let record_id: MenuId = record_item.id().clone();
        let settings_id: MenuId = settings_item.id().clone();
        let quit_id: MenuId = quit_item.id().clone();

        let _ = menu.append_items(&[
            &open_item,
            &PredefinedMenuItem::separator(),
            &record_item,
            &settings_item,
            &PredefinedMenuItem::separator(),
            &quit_item,
        ]);

        let tray_icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Transcripter — Meeting Detector Active")
            .with_icon(icon)
            .build()
            .map_err(|e| format!("Failed to build system tray icon: {e}"))?;

        let (tx, rx): (Sender<TrayCommand>, Receiver<TrayCommand>) = unbounded();

        // Wake the GUI immediately on left-click / double-click on the tray icon
        let tx_click = tx.clone();
        let ctx_click = egui_ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            let should_show = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if should_show {
                let _ = tx_click.send(TrayCommand::ShowWindow);
                wake_window(&ctx_click);
            }
        }));

        // Wake the GUI immediately on any tray menu selection
        let tx_menu = tx;
        let ctx_menu = egui_ctx;
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let cmd = if event.id == open_id {
                Some(TrayCommand::ShowWindow)
            } else if event.id == record_id {
                Some(TrayCommand::ToggleRecording)
            } else if event.id == settings_id {
                Some(TrayCommand::OpenSettings)
            } else if event.id == quit_id {
                Some(TrayCommand::Quit)
            } else {
                None
            };
            if let Some(c) = cmd {
                let _ = tx_menu.send(c);
                if matches!(c, TrayCommand::ShowWindow | TrayCommand::OpenSettings | TrayCommand::Quit) {
                    wake_window(&ctx_menu);
                } else {
                    ctx_menu.request_repaint();
                }
            }
        }));

        Ok(Self {
            _tray_icon: tray_icon,
            record_item,
            rx,
        })
    }

    pub fn update_recording_state(&self, is_recording: bool, is_paused: bool) {
        if is_recording {
            self.record_item.set_text("Pause Recording");
            let _ = self
                ._tray_icon
                .set_tooltip(Some("Transcripter — Recording Active"));
        } else if is_paused {
            self.record_item.set_text("Resume Recording");
            let _ = self
                ._tray_icon
                .set_tooltip(Some("Transcripter — Recording Paused"));
        } else {
            self.record_item.set_text("Start Recording");
            let _ = self
                ._tray_icon
                .set_tooltip(Some("Transcripter — Meeting Detector Active"));
        }
    }
}

fn wake_window(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

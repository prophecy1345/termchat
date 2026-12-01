//! Native tray integration. The desktop shell only receives window actions.
use std::sync::mpsc;

use eframe::egui::{self, ViewportCommand};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::Platform;
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos;
#[cfg(target_os = "macos")]
use macos::Platform;
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod windows;
#[cfg(target_os = "windows")]
use windows::Platform;

#[cfg(target_os = "windows")]
pub fn alert() {
    windows::alert();
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
const TITLE: &str = "termchat.app";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const OPEN: &str = "Open";
#[cfg(any(target_os = "macos", target_os = "linux"))]
const QUIT: &str = "Quit";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Open,
    Quit,
}

struct Events {
    tx: mpsc::SyncSender<Action>,
    ctx: egui::Context,
}

impl Events {
    fn send(&self, action: Action) {
        if self.tx.try_send(action).is_ok() {
            self.ctx.request_repaint();
        }
    }
}

pub struct Tray {
    platform: Option<Platform>,
    events: mpsc::Receiver<Action>,
    window: Window,
}

impl Tray {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (tx, events) = mpsc::sync_channel(8);
        let platform = Platform::new(
            Events {
                tx,
                ctx: cc.egui_ctx.clone(),
            },
            cc,
        );
        Self {
            platform,
            events,
            window: Window::default(),
        }
    }

    pub fn show(&mut self, unread: u64) {
        if let Some(platform) = &mut self.platform {
            platform.show(unread > 0);
        }
    }

    pub fn update_window(&mut self, ctx: &egui::Context, keep: bool) -> bool {
        let can_hide = self.platform.as_ref().is_some_and(Platform::can_hide);
        self.window.update(ctx, keep && can_hide, &self.events);
        self.window.hidden
    }
}

#[derive(Default)]
struct Window {
    hidden: bool,
    quitting: bool,
}

impl Window {
    fn update(
        &mut self,
        ctx: &egui::Context,
        hide_on_close: bool,
        events: &mpsc::Receiver<Action>,
    ) {
        let close = ctx.input(|input| input.viewport().close_requested());
        let mut open = false;
        for event in events.try_iter().take(8) {
            match event {
                Action::Open => open = true,
                Action::Quit => {
                    self.quitting = true;
                    if !close {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                    return;
                }
            }
        }
        if self.quitting {
            return;
        }
        if close && hide_on_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !open {
                self.hidden = true;
                ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            }
        }
        if open || (self.hidden && !hide_on_close) {
            self.hidden = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn icon(unread: bool) -> egui::IconData {
    let mut icon = crate::logo::icon();
    if unread {
        for (i, px) in icon.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (i % icon.width as usize) as i32 - 51;
            let y = (i / icon.width as usize) as i32 - 13;
            match x * x + y * y {
                0..=49 => px.copy_from_slice(&[0xf3, 0x8b, 0xa8, 0xff]),
                50..=81 => px.copy_from_slice(&[0x1e, 0x1e, 0x2e, 0xff]),
                _ => {}
            }
        }
    }
    icon
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
struct Platform;

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
impl Platform {
    fn new(_: Events, _: &eframe::CreationContext<'_>) -> Option<Self> {
        None
    }

    fn can_hide(&self) -> bool {
        false
    }

    fn show(&mut self, _: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_hides_only_when_enabled_and_tray_quit_still_closes() {
        let ctx = egui::Context::default();
        let mut window = Window::default();
        let (tx, rx) = mpsc::sync_channel(8);
        let frame = |window: &mut Window, hide, close| {
            let mut input = egui::RawInput::default();
            if close {
                input
                    .viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .events
                    .push(egui::ViewportEvent::Close);
            }
            ctx.run_logic(&input, |ctx| window.update(ctx, hide, &rx))
                .viewport_commands
                .remove(&egui::ViewportId::ROOT)
                .unwrap_or_default()
        };

        assert!(frame(&mut window, false, true).is_empty());
        assert_eq!(
            frame(&mut window, true, true),
            [
                ViewportCommand::CancelClose,
                ViewportCommand::Visible(false)
            ]
        );
        assert!(window.hidden);
        assert!(tx.send(Action::Open).is_ok());
        assert!(frame(&mut window, true, false).contains(&ViewportCommand::Focus));
        assert!(!window.hidden);
        frame(&mut window, true, true);
        assert!(tx.send(Action::Quit).is_ok());
        assert_eq!(frame(&mut window, true, false), [ViewportCommand::Close]);
        assert!(frame(&mut window, true, true).is_empty());
    }
}

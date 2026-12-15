//! The tray icon (the menu bar on a Mac, the notification area on Windows)
//! with its menu: Show desk, Lock, Settings and Quit.
//!
//! GPUI has no tray of its own, so this uses the `tray-icon` crate. On
//! macOS and Windows its icon lives on the main thread, inside the event
//! loop GPUI already runs. On Linux it uses the StatusNotifierItem protocol
//! over D-Bus from a worker thread, with no GTK and no system library.
//! Clicks arrive on a channel, which the desk drains every
//! [`POLL`].
//!
//! A Linux desktop shows the icon only when a status-notifier host runs
//! (KDE, Xfce, Cinnamon, or GNOME with the AppIndicator extension), so
//! [`host_present`] asks the session bus for one. Without it the desk does
//! not hide to an icon nobody can see: closing the window asks to quit.

use std::time::Duration;

use flinttrade_view::{
    theme::{DayResult, ThemeId, palette, rgb},
    words::desk,
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem},
};

/// How often tray clicks are collected.
pub const POLL: Duration = Duration::from_millis(150);

/// The tray icon's size in pixels.
pub const ICON_SIZE: u32 = 32;

/// What a tray click asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    /// Bring the desk's window back.
    ShowDesk,
    /// Lock the desk.
    Lock,
    /// Open Settings.
    Settings,
    /// Ask whether to quit.
    Quit,
}

/// The menu item ids, fixed so a click maps back to its command.
const ITEMS: [(&str, TrayCommand); 4] = [
    ("desk-show", TrayCommand::ShowDesk),
    ("desk-lock", TrayCommand::Lock),
    ("desk-settings", TrayCommand::Settings),
    ("desk-quit", TrayCommand::Quit),
];

/// The command for a menu item's id.
#[must_use]
pub fn command_for(id: &str) -> Option<TrayCommand> {
    ITEMS.iter().find(|(i, _)| *i == id).map(|(_, c)| *c)
}

/// The tray icon and its Lock item.
pub struct Tray {
    _icon: TrayIcon,
    lock: MenuItem,
}

impl Tray {
    /// Puts the icon in the tray. `has_pin` enables the Lock item.
    ///
    /// # Errors
    ///
    /// Why the icon could not be made, as a line for the log.
    pub fn start(has_pin: bool) -> Result<Self, String> {
        let item = |(id, command): (&str, TrayCommand)| {
            let text = match command {
                TrayCommand::ShowDesk => desk::SHOW_DESK,
                TrayCommand::Lock => desk::LOCK,
                TrayCommand::Settings => desk::SETTINGS,
                TrayCommand::Quit => desk::QUIT,
            };
            let enabled = command != TrayCommand::Lock || has_pin;
            MenuItem::with_id(MenuId::new(id), text, enabled, None)
        };
        let [show, lock, settings, quit] = ITEMS.map(item);
        let menu = Menu::new();
        menu.append_items(&[
            &show,
            &PredefinedMenuItem::separator(),
            &lock,
            &settings,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|e| format!("tray: no menu ({e})"))?;
        let icon = Icon::from_rgba(icon_rgba(ICON_SIZE), ICON_SIZE, ICON_SIZE)
            .map_err(|e| format!("tray: no icon ({e})"))?;
        let tray = TrayIconBuilder::new()
            .with_id("flinttrade-desk")
            .with_tooltip(desk::TRAY_TOOLTIP)
            .with_title(desk::APP_NAME)
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| format!("tray: no icon in the tray ({e})"))?;
        Ok(Self { _icon: tray, lock })
    }

    /// Enables or greys out the Lock item.
    pub fn set_lock_enabled(&self, enabled: bool) {
        self.lock.set_enabled(enabled);
    }

    /// The commands clicked since the last call.
    #[must_use]
    pub fn take_commands(&self) -> Vec<TrayCommand> {
        let mut commands = Vec::new();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if let Some(command) = command_for(event.id().as_ref()) {
                commands.push(command);
            }
        }
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            let show = matches!(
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
            if show {
                commands.push(TrayCommand::ShowDesk);
            }
        }
        commands
    }
}

/// Whether something will show the tray icon. On Linux, whether a
/// status-notifier host is on the session bus; elsewhere the system always
/// has a tray.
pub async fn host_present() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_host_present().await.unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

#[cfg(target_os = "linux")]
async fn linux_host_present() -> zbus::Result<bool> {
    let bus = zbus::Connection::session().await?;
    let dbus = zbus::fdo::DBusProxy::new(&bus).await?;
    let watcher = zbus::names::BusName::try_from("org.kde.StatusNotifierWatcher")?;
    Ok(dbus.name_has_owner(watcher).await?)
}

/// The tray icon's pixels, `size` by `size` RGBA: an opaque disc in the
/// Matte theme's accent with a light ring inside, smoothed at the edges.
#[must_use]
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let p = palette(ThemeId::Matte, DayResult::None);
    let (accent, ink) = (p.accent, rgb(0x00fa_fafa));
    let n = size as usize;
    let mut out = vec![0u8; n * n * 4];
    let centre = size as f32 / 2.0;
    let outer = centre - 0.5;
    let ring = (outer * 0.55, outer * 0.75);
    for y in 0..n {
        for x in 0..n {
            let dx = x as f32 + 0.5 - centre;
            let dy = y as f32 + 0.5 - centre;
            let d = (dx * dx + dy * dy).sqrt();
            // Coverage of the disc, smoothed over one pixel.
            let cover = (outer - d + 0.5).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let in_ring = d >= ring.0 && d <= ring.1;
            let c = if in_ring { ink } else { accent };
            let i = (y * n + x) * 4;
            out[i] = c.r;
            out[i + 1] = c.g;
            out[i + 2] = c.b;
            // Opaque inside, whatever the theme's own alpha.
            out[i + 3] = (255.0 * cover).round() as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn every_menu_item_maps_to_its_command() {
        assert_eq!(command_for("desk-show"), Some(TrayCommand::ShowDesk));
        assert_eq!(command_for("desk-lock"), Some(TrayCommand::Lock));
        assert_eq!(command_for("desk-settings"), Some(TrayCommand::Settings));
        assert_eq!(command_for("desk-quit"), Some(TrayCommand::Quit));
        assert_eq!(command_for("something-else"), None);
        let ids: Vec<&str> = ITEMS.iter().map(|(i, _)| *i).collect();
        assert!(
            ids.iter()
                .enumerate()
                .all(|(i, a)| !ids[i + 1..].contains(a))
        );
    }

    #[::core::prelude::v1::test]
    fn the_icon_is_a_round_mark_with_clear_corners() {
        let px = icon_rgba(ICON_SIZE);
        assert_eq!(px.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        let alpha = |x: usize, y: usize| px[(y * ICON_SIZE as usize + x) * 4 + 3];
        // Corners are clear, the middle and the edge midpoints are solid.
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(31, 31), 0);
        assert_eq!(alpha(16, 16), 255);
        assert_eq!(alpha(16, 1), 255);
        // The centre is the accent colour.
        let accent = palette(ThemeId::Matte, DayResult::None).accent;
        let i = (16 * ICON_SIZE as usize + 16) * 4;
        assert_eq!(
            (px[i], px[i + 1], px[i + 2]),
            (accent.r, accent.g, accent.b)
        );
        assert!(Icon::from_rgba(px, ICON_SIZE, ICON_SIZE).is_ok());
    }
}

//! Tyts's icon by the clock and its menu.

use std::sync::Arc;

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use tyts_core::Lang;

use crate::window::say;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Open,
    Pause,
    Quit,
}

impl Pick {
    const ALL: [Pick; 3] = [Pick::Open, Pick::Pause, Pick::Quit];

    fn id(self) -> &'static str {
        match self {
            Pick::Open => "open",
            Pick::Pause => "pause",
            Pick::Quit => "quit",
        }
    }

    fn of(id: &MenuId) -> Option<Pick> {
        Pick::ALL.into_iter().find(|p| p.id() == id.0)
    }
}

pub struct Tray {
    icon: TrayIcon,
    open: MenuItem,
    pause: MenuItem,
    quit: MenuItem,
}

type Failed = Box<dyn std::error::Error>;

impl Tray {
    /// On the main thread, once the event loop runs: a Mac shows no icon made earlier.
    pub fn new(picked: impl Fn(Pick) + Send + Sync + 'static) -> Result<Tray, Failed> {
        let item = |pick: Pick| MenuItem::with_id(pick.id(), "", true, None);
        let (open, pause, quit) = (item(Pick::Open), item(Pick::Pause), item(Pick::Quit));
        let menu = Menu::with_items(&[&open, &pause, &PredefinedMenuItem::separator(), &quit])?;
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if let Some(pick) = Pick::of(e.id()) {
                picked(pick);
            }
        })));
        let icon = TrayIconBuilder::new().with_menu(Box::new(menu)).build()?;
        Ok(Tray {
            icon,
            open,
            pause,
            quit,
        })
    }

    pub fn show(&self, paused: bool, lang: Lang) {
        self.open.set_text(say("tray.open", lang));
        self.pause.set_text(if paused {
            say("tray.resume", lang)
        } else {
            say("tray.pause", lang)
        });
        self.quit.set_text(say("tray.quit", lang));
        let tip = if paused {
            say("tray.tipPaused", lang)
        } else {
            say("app.name", lang)
        };
        // Without its picture or its tip the menu still works.
        let _ = self.icon.set_tooltip(Some(tip));
        if let Some(picture) = picture(paused, dark_taskbar()) {
            // A Mac paints a template itself, to suit the menu bar over any wallpaper.
            #[cfg(target_os = "macos")]
            let _ = self.icon.set_icon_templated(Some(picture));
            #[cfg(not(target_os = "macos"))]
            let _ = self.icon.set_icon(Some(picture));
        }
    }
}

fn picture(paused: bool, dark: bool) -> Option<Icon> {
    let png: &[u8] = match (dark, paused) {
        (true, false) => include_bytes!("../assets/tray/tray-dark.png"),
        (true, true) => include_bytes!("../assets/tray/tray-dark-paused.png"),
        (false, false) => include_bytes!("../assets/tray/tray-light.png"),
        (false, true) => include_bytes!("../assets/tray/tray-light-paused.png"),
    };
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .ok()?;
    let mut rgba = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut rgba).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    Icon::from_rgba(rgba, info.width, info.height).ok()
}

#[cfg(windows)]
fn dark_taskbar() -> bool {
    const THEMES: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    let light = windows_registry::CURRENT_USER
        .open(THEMES)
        .and_then(|key| key.get_u32("SystemUsesLightTheme"));
    light.unwrap_or(0) == 0
}

#[cfg(not(windows))]
fn dark_taskbar() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_picture_can_be_drawn() {
        for paused in [false, true] {
            for dark in [false, true] {
                assert!(picture(paused, dark).is_some());
            }
        }
    }

    #[test]
    fn a_menu_line_leads_back_to_its_pick() {
        for pick in Pick::ALL {
            assert_eq!(Pick::of(&MenuId::new(pick.id())), Some(pick));
        }
        assert_eq!(Pick::of(&MenuId::new("else")), None);
    }
}

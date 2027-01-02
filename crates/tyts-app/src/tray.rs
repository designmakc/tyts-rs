//! Tyts's icon by the clock and its menu.

use std::sync::Arc;

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use tyts_calls::Kind;
use tyts_core::Lang;

use crate::window::say;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Open,
    Call,
    Pause,
    Quit,
}

impl Pick {
    const ALL: [Pick; 4] = [Pick::Open, Pick::Call, Pick::Pause, Pick::Quit];

    fn id(self) -> &'static str {
        match self {
            Pick::Open => "open",
            Pick::Call => "call",
            Pick::Pause => "pause",
            Pick::Quit => "quit",
        }
    }

    fn of(id: &MenuId) -> Option<Pick> {
        Pick::ALL.into_iter().find(|p| p.id() == id.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Usual,
    Paused,
    /// A red dot.
    Recording,
}

impl Look {
    #[cfg(target_os = "macos")]
    fn is_template(self) -> bool {
        self != Look::Recording
    }
}

pub struct Tray {
    icon: TrayIcon,
    open: MenuItem,
    call: MenuItem,
    pause: MenuItem,
    quit: MenuItem,
}

type Failed = Box<dyn std::error::Error>;

impl Tray {
    /// On the main thread, once the event loop runs: a Mac shows no icon made earlier.
    pub fn new(picked: impl Fn(Pick) + Send + Sync + 'static) -> Result<Tray, Failed> {
        let item = |pick: Pick| MenuItem::with_id(pick.id(), "", true, None);
        let [open, call, pause, quit] = Pick::ALL.map(item);
        let line = PredefinedMenuItem::separator();
        let menu = Menu::with_items(&[&open, &call, &pause, &line, &quit])?;
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if let Some(pick) = Pick::of(e.id()) {
                picked(pick);
            }
        })));
        let icon = TrayIconBuilder::new().with_menu(Box::new(menu)).build()?;
        Ok(Tray {
            icon,
            open,
            call,
            pause,
            quit,
        })
    }

    /// `calling`: what is recorded, a call or a note.
    pub fn show(&self, look: Look, paused: bool, calling: Option<Kind>, lang: Lang) {
        self.open.set_text(say("tray.open", lang));
        self.call.set_text(say(call_line(calling), lang));
        self.pause.set_text(if paused {
            say("tray.resume", lang)
        } else {
            say("tray.pause", lang)
        });
        self.quit.set_text(say("tray.quit", lang));
        let tip = match look {
            Look::Usual => say("app.name", lang),
            Look::Paused => say("tray.tipPaused", lang),
            Look::Recording => say("tray.tipRecording", lang),
        };
        // Without its picture or its tip the menu still works.
        let _ = self.icon.set_tooltip(Some(tip));
        if let Some(picture) = picture(look, dark_taskbar()) {
            // A Mac paints a template itself, to suit the menu bar over any wallpaper.
            #[cfg(target_os = "macos")]
            if look.is_template() {
                let _ = self.icon.set_icon_templated(Some(picture));
                return;
            }
            let _ = self.icon.set_icon(Some(picture));
        }
    }
}

/// What the line of the calls does now: a phrase.
fn call_line(calling: Option<Kind>) -> &'static str {
    match calling {
        None => "call.record",
        Some(Kind::Note) => "note.stop",
        Some(_) => "call.stop",
    }
}

fn picture(look: Look, dark: bool) -> Option<Icon> {
    let png: &[u8] = match (look, dark) {
        (Look::Usual, true) => include_bytes!("../assets/tray/tray-dark.png"),
        (Look::Paused, true) => include_bytes!("../assets/tray/tray-dark-paused.png"),
        (Look::Usual, false) => include_bytes!("../assets/tray/tray-light.png"),
        (Look::Paused, false) => include_bytes!("../assets/tray/tray-light-paused.png"),
        (Look::Recording, _) => include_bytes!("../assets/tray/tray-recording.png"),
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
        for look in [Look::Usual, Look::Paused, Look::Recording] {
            for dark in [false, true] {
                assert!(picture(look, dark).is_some());
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_the_red_dot_keeps_its_color_on_a_mac() {
        assert!(Look::Usual.is_template() && Look::Paused.is_template());
        assert!(!Look::Recording.is_template());
    }

    #[test]
    fn the_line_of_the_calls_stops_what_is_recorded() {
        assert_eq!(call_line(None), "call.record");
        assert_eq!(call_line(Some(Kind::Call)), "call.stop");
        assert_eq!(call_line(Some(Kind::Note)), "note.stop");
    }

    #[test]
    fn a_menu_line_leads_back_to_its_pick() {
        for pick in Pick::ALL {
            assert_eq!(Pick::of(&MenuId::new(pick.id())), Some(pick));
        }
        assert_eq!(Pick::of(&MenuId::new("else")), None);
    }
}

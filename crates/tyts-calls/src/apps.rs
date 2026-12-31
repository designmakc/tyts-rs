//! The call programs Tyts knows by their process, and the title a recording gets from one.

use jiff::Zoned;
use tyts_core::{Lang, phrase};

use crate::export::words;

/// What the person unticks from: each is neither asked about nor recorded by itself then.
pub const CALL_PROGRAMS: [&str; 9] = [
    "Zoom",
    "Microsoft Teams",
    "Slack",
    "Telegram",
    "Discord",
    "FaceTime",
    "Skype",
    "Webex",
    "Google Meet",
];

/// The call program a process is, by its path or name. A helper ("Discord Helper") is not the program.
pub fn app_of(process: &str) -> Option<&'static str> {
    Some(match own_name(process).as_str() {
        "zoom.us" | "zoom" => "Zoom",
        "ms-teams" | "msteams" | "teams" | "microsoft teams" => "Microsoft Teams",
        "telegram" => "Telegram",
        "discord" => "Discord",
        "slack" => "Slack",
        "facetime" => "FaceTime",
        "skype" => "Skype",
        "webex" | "ciscowebex" | "ciscocollabhost" | "cisco webex meetings" => "Webex",
        _ => return None,
    })
}

/// The one call program among the processes; none is guessed when there are two.
pub fn only_app<'a>(processes: impl IntoIterator<Item = &'a str>) -> Option<&'static str> {
    let mut apps = processes.into_iter().filter_map(app_of);
    let first = apps.next()?;
    apps.all(|app| app == first).then_some(first)
}

/// "Call 6 November 14:30", or "Zoom · 6 November 14:30".
pub fn call_title(app: Option<&str>, at: &Zoned, lang: Lang) -> String {
    match app {
        Some(app) => format!("{app} · {}", when(at, lang)),
        None => titled("call.title", at, lang),
    }
}

/// "Note 6 November 14:30".
pub fn note_title(at: &Zoned, lang: Lang) -> String {
    titled("note.title", at, lang)
}

fn titled(key: &str, at: &Zoned, lang: Lang) -> String {
    let title = phrase(key, lang).unwrap_or("{when}");
    title.replace("{when}", &when(at, lang))
}

fn when(at: &Zoned, lang: Lang) -> String {
    let month = words(lang).months[usize::from(at.month().unsigned_abs()) - 1];
    format!("{} {month} {:02}:{:02}", at.day(), at.hour(), at.minute())
}

/// The file of a process without its folder and ".exe", in lower case.
pub(crate) fn own_name(process: &str) -> String {
    let name = process
        .trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default();
    let name = name.to_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    #[test]
    fn every_program_known_by_its_process_can_be_unticked() {
        for name in [
            "zoom.us", "ms-teams", "telegram", "discord", "slack", "facetime", "skype", "webex",
        ] {
            assert!(CALL_PROGRAMS.contains(&app_of(name).unwrap()), "{name}");
        }
    }

    #[test]
    fn one_known_program_by_its_process() {
        for (processes, app) in [
            (
                &[
                    "/sbin/launchd",
                    "/Applications/zoom.us.app/Contents/MacOS/zoom.us",
                    "/usr/bin/ssh",
                ][..],
                "Zoom",
            ),
            (&["explorer.exe", "Zoom.exe", "svchost.exe"], "Zoom"),
            (&["ms-teams.exe"], "Microsoft Teams"),
            (
                &["/Applications/Microsoft Teams.app/Contents/MacOS/MSTeams"],
                "Microsoft Teams",
            ),
            (&["Telegram.exe"], "Telegram"),
            (
                &["/Applications/FaceTime.app/Contents/MacOS/FaceTime"],
                "FaceTime",
            ),
            (&["Discord.exe", "Discord.exe", "Discord.exe"], "Discord"),
            (&["slack.exe"], "Slack"),
            (&["Skype.exe"], "Skype"),
            (&["CiscoCollabHost.exe"], "Webex"),
        ] {
            assert_eq!(only_app(processes.iter().copied()), Some(app));
        }
    }

    #[test]
    fn none_or_two_of_them_and_no_name_is_guessed() {
        assert_eq!(only_app([]), None);
        assert_eq!(only_app(["chrome.exe", "Code.exe"]), None);
        assert_eq!(only_app(["Zoom.exe", "Telegram.exe"]), None);
    }

    #[test]
    fn a_helper_or_a_lookalike_is_not_the_program() {
        for name in [
            "/Applications/Discord.app/Contents/Frameworks/Discord Helper (Renderer).app/Contents/MacOS/Discord Helper (Renderer)",
            "zoomit.exe",
            "slackware",
            "",
            "/",
        ] {
            assert_eq!(app_of(name), None, "{name}");
        }
    }

    #[test]
    fn a_title_is_in_the_language_of_the_interface() {
        let at = date(2026, 11, 6)
            .at(14, 30, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap();
        assert_eq!(call_title(None, &at, Lang::En), "Call 6 November 14:30");
        assert_eq!(call_title(None, &at, Lang::Uk), "Дзвінок 6 листопада 14:30");
        assert_eq!(call_title(None, &at, Lang::Ru), "Созвон 6 ноября 14:30");
        assert_eq!(
            call_title(Some("Zoom"), &at, Lang::Ru),
            "Zoom · 6 ноября 14:30"
        );
        assert_eq!(note_title(&at, Lang::En), "Note 6 November 14:30");
        assert_eq!(note_title(&at, Lang::Uk), "Нотатка 6 листопада 14:30");
        assert_eq!(note_title(&at, Lang::Ru), "Заметка 6 ноября 14:30");
    }

    #[test]
    fn the_sides_are_named_alike_on_the_page_and_in_a_file() {
        for lang in Lang::ALL {
            let sides = ["calls.me", "calls.others"].map(|key| phrase(key, lang).unwrap());
            assert_eq!(words(lang).sides, sides);
        }
    }
}

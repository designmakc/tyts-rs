//! A recording that starts by itself: what to do, by who holds the microphone.
//!
//! The app looks every few seconds. A call program on the microphone for `START` in a row starts a recording or
//! a question; the microphone free for `STOP` ends what started by itself. While such a recording runs the app
//! goes on looking, paused or turned off: nobody else would stop it.
//! The windows' titles are read for the call's name only: no type here that holds one has `Debug`.

use std::time::{Duration, Instant};

use tyts_core::CallAuto;

use crate::apps::{app_of, own_name};

const START: Duration = Duration::from_secs(10);
const STOP: Duration = Duration::from_secs(20);
/// A recording that started by itself and is shorter is deleted: a voice message, a call cut short.
pub const KEEP: Duration = Duration::from_secs(60);

/// A program that takes sound from the microphone.
#[derive(Clone)]
pub struct MicUser {
    /// 0 when it is not known, as on Windows.
    pub pid: u32,
    /// The name or the path of its file.
    pub name: String,
    pub titles: Vec<String>,
}

/// One look.
pub struct Seen<'a> {
    /// None when the system does not say: nothing starts or stops by such a look.
    pub users: Option<&'a [MicUser]>,
    pub now: Instant,
    pub mode: CallAuto,
    /// The programs of `CALL_PROGRAMS` the person unticked.
    pub skip: &'a [String],
    /// Why nothing may start now, for the log.
    pub blocked: Option<&'static str>,
    /// The recording that runs.
    pub recording: Option<Began>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Began {
    /// By `Act::Start`.
    Itself,
    Person,
}

pub enum Act {
    Nothing,
    /// Without a title the recording is named by `call_title`.
    Start {
        app: &'static str,
        title: Option<String>,
    },
    Ask {
        app: &'static str,
        title: Option<String>,
    },
    Stop,
    /// The question is no longer needed.
    Unask,
    /// A call that is not recorded, once for each: for the log, so no title is in it.
    Missed {
        app: &'static str,
        why: String,
    },
}

#[derive(Default)]
pub struct Watch {
    /// The call on the microphone, and since when.
    app: Option<&'static str>,
    since: Option<Instant>,
    /// Since when nobody is on it.
    free: Option<Instant>,
    /// Started, asked about or refused: nothing more until the call ends.
    handled: bool,
    asking: bool,
    /// A recording ran at the last look at this call.
    recorded: bool,
    title: Option<String>,
    web: Option<Web>,
    missed: Option<Missed>,
}

/// The call seen in a browser's title. It stays that browser's whatever tab is in front, until the browser lets
/// the microphone go.
struct Web {
    pid: u32,
    name: String,
    call: Call,
}

impl Web {
    fn is(&self, user: &MicUser) -> bool {
        self.pid == user.pid && self.name == user.name
    }
}

struct Missed {
    app: &'static str,
    since: Instant,
    said: bool,
}

#[derive(Clone)]
struct Call {
    app: &'static str,
    topic: Option<String>,
}

impl Watch {
    pub fn step(&mut self, seen: &Seen) -> Act {
        // Whoever is on the microphone, and also when the system does not say.
        if self.asking && (seen.recording.is_some() || seen.mode == CallAuto::Off) {
            self.asking = false;
            return Act::Unask;
        }
        let Some(users) = seen.users else {
            self.free = None;
            if !self.handled {
                self.forget();
            }
            return Act::Nothing;
        };
        if let Some((user, call)) = users
            .iter()
            .filter(|user| browser(user).is_some())
            .find_map(|user| Some((user, call_of(user)?)))
        {
            self.web = Some(Web {
                pid: user.pid,
                name: user.name.clone(),
                call,
            });
        }
        let calls: Vec<Option<Call>> = users.iter().map(|user| self.call_now(user)).collect();
        let mut wanted = calls
            .iter()
            .flatten()
            .filter(|call| !seen.skip.iter().any(|name| name == call.app));
        // Of two programs, the one already watched.
        let held = wanted
            .clone()
            .find(|call| Some(call.app) == self.app)
            .or_else(|| wanted.next());

        let act = self.decide(seen, held);

        // Kept over a gap in a call already handled: a headset was changed.
        let (handled, app) = (self.handled, self.app);
        self.web.take_if(|web| {
            !users.iter().any(|user| web.is(user)) && !(handled && app == Some(web.call.app))
        });
        if !matches!(act, Act::Nothing) {
            return act;
        }
        let other = users
            .iter()
            .zip(&calls)
            .filter(|(_, call)| held.is_none() && call.is_none())
            .find_map(|(user, _)| Some((browser(user)?, user.titles.len())));
        self.missed(seen, held, other)
    }

    /// The person answered the question. A recording that starts so ends with the call, as one that started by
    /// itself; a refusal holds until the call ends.
    pub fn answer(&mut self, record: bool, now: Instant) -> Act {
        let asked = std::mem::take(&mut self.asking);
        match self.app {
            Some(app) if asked && record => {
                // The microphone may have been let go while the question stood.
                self.free = self.free.map(|_| now);
                Act::Start {
                    app,
                    title: self.title.clone(),
                }
            }
            _ => Act::Nothing,
        }
    }

    fn decide(&mut self, seen: &Seen, held: Option<&Call>) -> Act {
        let now = seen.now;
        let Some(call) = held else {
            let itself = seen.recording == Some(Began::Itself);
            // Let go before `START`, as after a voice message: forgotten at once.
            if !self.handled && !itself {
                self.forget();
                return Act::Nothing;
            }
            if now.duration_since(*self.free.get_or_insert(now)) < STOP {
                return Act::Nothing;
            }
            let asking = self.asking;
            self.forget();
            return match (itself, asking) {
                (true, _) => Act::Stop,
                (_, true) => Act::Unask,
                _ => Act::Nothing,
            };
        };

        if self.app != Some(call.app) && !self.handled {
            self.forget();
            self.app = Some(call.app);
        }
        self.free = None;
        let since = *self.since.get_or_insert(now);
        if self.app == Some(call.app) && call.topic.is_some() {
            self.title = call.title();
        }
        // Whoever stopped a recording during the call does not want another.
        self.handled |= self.recorded && seen.recording.is_none();
        self.recorded = seen.recording.is_some();

        let may = !self.handled && seen.blocked.is_none() && seen.recording.is_none();
        if !may || now.duration_since(since) < START {
            return Act::Nothing;
        }
        let (app, title) = (call.app, self.title.clone());
        match seen.mode {
            CallAuto::Off => return Act::Nothing,
            CallAuto::Ask => self.asking = true,
            CallAuto::Record => {}
        }
        self.handled = true;
        if self.asking {
            Act::Ask { app, title }
        } else {
            Act::Start { app, title }
        }
    }

    /// A call, or a browser with no call known in it, that is not recorded. `browser` is its name and how many
    /// windows it has.
    fn missed(
        &mut self,
        seen: &Seen,
        held: Option<&Call>,
        browser: Option<(&'static str, usize)>,
    ) -> Act {
        let running = seen.recording.map(|_| "a recording runs already");
        let missed = match (held, browser, seen.blocked.or(running)) {
            _ if seen.mode == CallAuto::Off => None,
            (Some(call), _, Some(why)) if !self.handled => Some((call.app, why.to_owned())),
            (None, Some((app, 0)), _) => Some((app, "its window titles are not known".to_owned())),
            (None, Some((app, windows)), _) => Some((
                app,
                format!("no known call in its window titles ({windows})"),
            )),
            _ => None,
        };
        let Some((app, why)) = missed else {
            self.missed = None;
            return Act::Nothing;
        };
        self.missed.take_if(|before| before.app != app);
        let missed = self.missed.get_or_insert(Missed {
            app,
            since: seen.now,
            said: false,
        });
        if missed.said || seen.now.duration_since(missed.since) < START {
            return Act::Nothing;
        }
        missed.said = true;
        Act::Missed { app, why }
    }

    /// The call is over. What is known of the browser and what is said stay.
    fn forget(&mut self) {
        *self = Watch {
            web: self.web.take(),
            missed: self.missed.take(),
            ..Watch::default()
        };
    }

    fn call_now(&self, user: &MicUser) -> Option<Call> {
        let web = self.web.as_ref().filter(|web| web.is(user));
        call_of(user).or_else(|| web.map(|web| web.call.clone()))
    }
}

impl Call {
    /// "Slack · #design".
    fn title(&self) -> Option<String> {
        let topic = self.topic.as_ref()?;
        Some(format!("{} · {topic}", self.app))
    }
}

/// The call a program on the microphone is. A browser is one only with a call in a title.
fn call_of(user: &MicUser) -> Option<Call> {
    let name = own_name(&user.name);
    // A program from the Store is named by its package: "MSTeams_8wekyb3d8bbwe".
    let package = name.split('_').next().unwrap_or_default();
    let titles = &user.titles;
    if let Some(app) = app_of(&name).or_else(|| app_of(package)) {
        let topic = titles.iter().find_map(|title| app_topic(app, title));
        return Some(Call { app, topic });
    }
    browser(user)?;
    titles.iter().find_map(|title| web_call(title))
}

const BROWSERS: [&str; 13] = [
    "google chrome",
    "chrome",
    "microsoft edge",
    "msedge",
    "arc",
    "safari",
    "firefox",
    "brave browser",
    "brave",
    "opera",
    "vivaldi",
    "chromium",
    "yandex",
];

/// The browser a program is, or whose helper: the system does not always tell whose it is.
fn browser(user: &MicUser) -> Option<&'static str> {
    let name = own_name(&user.name);
    let name = name.split(" helper").next().unwrap_or_default();
    BROWSERS.into_iter().find(|browser| *browser == name)
}

/// What a browser puts after the page's title.
const BROWSER_ENDS: [&str; 10] = [
    "Google Chrome",
    "Microsoft Edge",
    "Brave",
    "Arc",
    "Safari",
    "Mozilla Firefox",
    "Opera",
    "Vivaldi",
    "Chromium",
    "Yandex",
];

/// Google Meet, Zoom or Teams in a browser, by the title of its window.
fn web_call(title: &str) -> Option<Call> {
    // Chrome on a Mac adds a mark while a tab plays sound.
    let title = title.trim().trim_end_matches(['🔊', '🔇']).trim_end();
    let title = BROWSER_ENDS
        .iter()
        .find_map(|end| {
            let page = without_end(title, end)?.strip_suffix(char::is_whitespace)?;
            let page = page.trim_end().strip_suffix(DASHES)?;
            page.ends_with(char::is_whitespace).then(|| page.trim())
        })
        .unwrap_or(title);

    let meet = without_start(title, "Google ").unwrap_or(title).trim();
    if let Some(topic) = without_start(meet, "Meet").and_then(after_mark) {
        return Some(Call {
            app: "Google Meet",
            topic: topic_of(topic),
        });
    }
    if let Some(topic) = before_teams(title) {
        return Some(Call {
            app: "Microsoft Teams",
            topic: topic_of(topic),
        });
    }
    let zoom = without_start(title, "Zoom")?;
    let zoom = without_start(zoom, " Meeting").unwrap_or(zoom);
    after_mark(zoom).map(|_| Call {
        app: "Zoom",
        topic: None,
    })
}

/// What a call program's window says the call is about.
fn app_topic(app: &str, title: &str) -> Option<String> {
    let title = title.trim();
    match app {
        "Slack" => {
            let at = title.to_ascii_lowercase().find("huddle")?;
            let rest = &title[at + "huddle".len()..];
            let mark = |c: char| c == ':' || c.is_whitespace();
            let rest = without_start(rest.trim_start(), "in")
                .filter(|topic| topic.starts_with(mark))
                .unwrap_or(rest);
            let topic = rest.strip_prefix(mark)?.trim_start();
            topic_of(before_dash(topic))
        }
        "Microsoft Teams" => {
            let topic = before_teams(title).unwrap_or(title);
            topic_of(topic.split('|').next().unwrap_or_default())
        }
        "Zoom" => {
            let meeting = ["Zoom", "Zoom Meeting", "Zoom Workplace"]
                .iter()
                .find_map(|end| {
                    let topic = without_end(title, end)?.trim_end();
                    topic.strip_suffix(DASHES).or(topic.strip_suffix('|'))
                });
            topic_of(meeting.unwrap_or(title))
        }
        _ => None,
    }
}

const DASHES: [char; 3] = ['-', '–', '—'];

/// "Design sync" of "Design sync | Microsoft Teams".
fn before_teams(title: &str) -> Option<&str> {
    let topic = without_end(title, "Microsoft Teams")?.trim_end();
    topic.strip_suffix('|')
}

/// The text after a name and a mark: empty when there is only the name, None when the word goes on
/// ("Meetup", "Meet-up").
fn after_mark(rest: &str) -> Option<&str> {
    let text = rest.trim_start();
    if text.is_empty() {
        return Some(text);
    }
    let dash = text.len() < rest.len() && text.starts_with(DASHES);
    let mark = |c: char| [':', '|'].contains(&c) || dash && DASHES.contains(&c);
    text.strip_prefix(mark).map(str::trim)
}

/// "#design" of "#design – Acme".
fn before_dash(text: &str) -> &str {
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        let after = &text[at + c.len_utf8()..];
        let mark = c == '|' || DASHES.contains(&c);
        if mark && at > 0 && before.is_whitespace() && after.starts_with(char::is_whitespace) {
            return &text[..at];
        }
        before = c;
    }
    text
}

/// A topic, unless it is the program's own words.
fn topic_of(text: &str) -> Option<String> {
    const OWN: [&str; 15] = [
        "zoom",
        "zoom meeting",
        "microsoft teams",
        "teams",
        "slack",
        "telegram",
        "discord",
        "facetime",
        "skype",
        "webex",
        "meeting",
        "calendar",
        "chat",
        "chats",
        "activity",
    ];
    let topic = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = topic.to_lowercase();
    let own = OWN.contains(&lower.as_str()) || lower.starts_with("zoom workplace");
    (!topic.is_empty() && !own).then(|| topic.chars().take(80).collect())
}

/// `text` after `start`, whatever the case of its Latin letters.
fn without_start<'a>(text: &'a str, start: &str) -> Option<&'a str> {
    let (head, rest) = text.split_at_checked(start.len())?;
    head.eq_ignore_ascii_case(start).then_some(rest)
}

fn without_end<'a>(text: &'a str, end: &str) -> Option<&'a str> {
    let (rest, tail) = text.split_at_checked(text.len().checked_sub(end.len())?)?;
    tail.eq_ignore_ascii_case(end).then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Quiet, quiet};

    fn user(pid: u32, name: &str, titles: &[&str]) -> MicUser {
        MicUser {
            pid,
            name: name.into(),
            titles: titles.iter().map(|title| title.to_string()).collect(),
        }
    }

    fn zoom() -> Vec<MicUser> {
        vec![user(7, "zoom.us", &["Zoom Meeting"])]
    }

    fn chrome(titles: &[&str]) -> Vec<MicUser> {
        vec![user(5, "Google Chrome", titles)]
    }

    /// The app looks at the microphone from second to second, `every` so many.
    struct Looks {
        watch: Watch,
        began: Instant,
        every: usize,
        mode: CallAuto,
        skip: Vec<String>,
        blocked: Option<&'static str>,
        recording: Option<Began>,
        /// The last title given.
        title: Option<String>,
    }

    fn looks(mode: CallAuto) -> Looks {
        Looks {
            watch: Watch::default(),
            began: Instant::now(),
            every: 2,
            mode,
            skip: Vec::new(),
            blocked: None,
            recording: None,
            title: None,
        }
    }

    impl Looks {
        fn at(&self, second: u64) -> Instant {
            self.began + Duration::from_secs(second)
        }

        fn said(&mut self, act: Act) -> Option<String> {
            Some(match act {
                Act::Nothing => return None,
                Act::Start { app, title } => {
                    self.title = title;
                    format!("start {app}")
                }
                Act::Ask { app, title } => {
                    self.title = title;
                    format!("ask {app}")
                }
                Act::Stop => "stop".into(),
                Act::Unask => "unask".into(),
                Act::Missed { app, why } => format!("missed {app}: {why}"),
            })
        }

        /// What came of it, with the seconds.
        fn all(&mut self, from: u64, to: u64, users: Option<&[MicUser]>) -> Vec<String> {
            let mut acts = Vec::new();
            for second in (from..=to).step_by(self.every) {
                let act = self.watch.step(&Seen {
                    users,
                    now: self.began + Duration::from_secs(second),
                    mode: self.mode,
                    skip: &self.skip,
                    blocked: self.blocked,
                    recording: self.recording,
                });
                acts.extend(self.said(act).map(|act| format!("{second} {act}")));
            }
            acts
        }

        /// The same without what is for the log.
        fn look(&mut self, from: u64, to: u64, users: &[MicUser]) -> Vec<String> {
            let mut acts = self.all(from, to, Some(users));
            acts.retain(|act| !act.contains(" missed "));
            acts
        }

        fn answer(&mut self, record: bool, second: u64) -> Option<String> {
            let act = self.watch.answer(record, self.at(second));
            self.said(act)
        }
    }

    const NOTHING: [&str; 0] = [];

    #[test]
    fn an_unticked_program_neither_starts_nor_asks_and_the_others_do() {
        for mode in [CallAuto::Record, CallAuto::Ask] {
            let mut l = looks(mode);
            l.skip = vec!["Zoom".into(), "A program of a newer Tyts".into()];
            assert_eq!(l.look(0, 30, &zoom()), NOTHING);
        }
        let mut l = looks(CallAuto::Record);
        l.skip = vec!["Zoom".into()];
        let both = [zoom(), vec![user(8, "Slack", &[])]].concat();
        assert_eq!(l.look(0, 14, &both), ["10 start Slack"]);
    }

    #[test]
    fn it_starts_after_10_seconds_and_stops_20_after_the_call() {
        let mut l = looks(CallAuto::Record);
        assert_eq!(l.look(0, 14, &zoom()), ["10 start Zoom"]);
        assert_eq!(l.title, None);
        l.recording = Some(Began::Itself);
        assert_eq!(l.look(16, 30, &zoom()), NOTHING);
        assert_eq!(l.look(32, 52, &[]), ["52 stop"]);
        l.recording = None;
        // The next call is another one.
        assert_eq!(l.look(54, 66, &zoom()), ["64 start Zoom"]);
    }

    #[test]
    fn looks_every_five_seconds_do_as_well() {
        let mut l = looks(CallAuto::Record);
        l.every = 5;
        assert_eq!(l.look(0, 10, &zoom()), ["10 start Zoom"]);
        l.recording = Some(Began::Itself);
        assert_eq!(l.look(15, 60, &zoom()), NOTHING);
        assert_eq!(l.look(65, 85, &[]), ["85 stop"]);
    }

    #[test]
    fn a_voice_message_under_10_seconds_starts_nothing() {
        let mut l = looks(CallAuto::Record);
        assert_eq!(l.look(0, 8, &[user(9, "Telegram", &[])]), NOTHING);
        assert_eq!(l.look(10, 40, &[]), NOTHING);
    }

    #[test]
    fn let_go_a_moment_the_10_seconds_begin_again() {
        let mut l = looks(CallAuto::Record);
        l.look(0, 6, &zoom());
        l.look(8, 8, &[]);
        assert_eq!(l.look(10, 18, &zoom()), NOTHING);
        assert_eq!(l.look(20, 20, &zoom()), ["20 start Zoom"]);
    }

    #[test]
    fn no_call_turned_off_blocked_or_a_recording_running_and_nothing_starts() {
        let silent = |change: fn(&mut Looks), users: &[MicUser]| {
            let mut l = looks(CallAuto::Record);
            change(&mut l);
            assert_eq!(l.look(0, 30, users), NOTHING);
        };
        silent(|_| (), &[user(3, "Tyts", &[])]);
        silent(|_| (), &[user(3, "QuickTime Player", &[])]);
        silent(|l| l.mode = CallAuto::Off, &zoom());
        silent(|l| l.blocked = Some("dictation is on"), &zoom());
        silent(|l| l.recording = Some(Began::Person), &zoom());
        assert_eq!(looks(CallAuto::Record).all(0, 30, None), NOTHING);
    }

    #[test]
    fn a_call_held_back_starts_once_nothing_is_in_the_way() {
        let mut l = looks(CallAuto::Record);
        l.blocked = Some("dictation is on");
        l.look(0, 30, &zoom());
        l.blocked = None;
        assert_eq!(l.look(32, 40, &zoom()), ["32 start Zoom"]);
    }

    #[test]
    fn a_recording_of_the_persons_is_never_stopped_by_the_call() {
        let mut l = looks(CallAuto::Record);
        l.recording = Some(Began::Person);
        assert_eq!(l.look(0, 30, &zoom()), NOTHING);
        assert_eq!(l.look(32, 80, &[]), NOTHING);
    }

    #[test]
    fn stopped_by_the_person_it_does_not_start_again_in_the_same_call() {
        for began in [Began::Itself, Began::Person] {
            let mut l = looks(CallAuto::Record);
            l.look(0, 8, &zoom());
            if began == Began::Itself {
                assert_eq!(l.look(10, 10, &zoom()), ["10 start Zoom"]);
            }
            l.recording = Some(began);
            assert_eq!(l.look(12, 20, &zoom()), NOTHING);
            l.recording = None;
            assert_eq!(l.look(22, 60, &zoom()), NOTHING);
            assert_eq!(l.look(62, 100, &[]), NOTHING);
            assert_eq!(l.look(102, 112, &zoom()), ["112 start Zoom"]);
        }
    }

    #[test]
    fn a_recording_begun_by_the_person_in_place_of_the_stopped_one_is_theirs() {
        let mut l = looks(CallAuto::Record);
        l.look(0, 10, &zoom());
        l.recording = Some(Began::Itself);
        l.look(12, 12, &zoom());
        l.recording = Some(Began::Person);
        l.look(14, 20, &zoom());
        assert_eq!(l.look(22, 80, &[]), NOTHING);
    }

    #[test]
    fn a_recording_that_began_after_the_call_ended_is_stopped_too() {
        let mut l = looks(CallAuto::Record);
        assert_eq!(l.look(0, 10, &zoom()), ["10 start Zoom"]);
        // The system asked for a permission all this time.
        assert_eq!(l.look(12, 60, &[]), NOTHING);
        l.recording = Some(Began::Itself);
        assert_eq!(l.look(62, 82, &[]), ["82 stop"]);
    }

    #[test]
    fn turned_off_or_blocked_what_started_by_itself_still_stops() {
        let mut l = looks(CallAuto::Record);
        l.look(0, 10, &zoom());
        l.recording = Some(Began::Itself);
        l.mode = CallAuto::Off;
        l.blocked = Some("Tyts is paused");
        assert_eq!(l.look(12, 30, &zoom()), NOTHING);
        assert_eq!(l.look(32, 52, &[]), ["52 stop"]);
    }

    #[test]
    fn a_system_that_does_not_answer_starts_and_stops_nothing() {
        let mut l = looks(CallAuto::Record);
        l.look(0, 6, &zoom());
        assert_eq!(l.all(8, 8, None), NOTHING);
        assert_eq!(l.look(10, 20, &zoom()), ["20 start Zoom"]);
        l.recording = Some(Began::Itself);
        l.look(22, 40, &[]);
        assert_eq!(l.all(42, 100, None), NOTHING);
        // The 20 s are in a row.
        assert_eq!(l.look(102, 122, &[]), ["122 stop"]);
    }

    #[test]
    fn a_system_silent_for_good_leaves_the_end_to_the_quiet() {
        let mut l = looks(CallAuto::Record);
        l.look(0, 10, &zoom());
        l.recording = Some(Began::Itself);
        // The last word is heard at 60 s; the system says nothing from then on.
        l.look(12, 60, &zoom());
        assert_eq!(l.all(62, 720, None), NOTHING);
        let heard = l.at(60);
        assert_eq!(quiet(heard, l.at(659)), Quiet::Fine);
        assert_eq!(quiet(heard, l.at(660)), Quiet::Asks { left: 60 });
        assert_eq!(quiet(heard, l.at(720)), Quiet::Stop);
    }

    #[test]
    fn not_now_holds_for_the_call() {
        let mut l = looks(CallAuto::Ask);
        assert_eq!(l.look(0, 30, &zoom()), ["10 ask Zoom"]);
        assert_eq!(l.answer(false, 31), None);
        assert_eq!(l.look(32, 60, &zoom()), NOTHING);
        assert_eq!(l.answer(true, 61), None);
    }

    #[test]
    fn record_starts_what_stops_with_the_call() {
        let mut l = looks(CallAuto::Ask);
        l.look(0, 10, &zoom());
        assert_eq!(l.answer(true, 11).unwrap(), "start Zoom");
        l.recording = Some(Began::Itself);
        assert_eq!(l.look(12, 32, &[]), ["32 stop"]);
    }

    #[test]
    fn a_question_nobody_needs_goes_away() {
        let mut l = looks(CallAuto::Ask);
        l.look(0, 10, &zoom());
        assert_eq!(l.look(12, 40, &[]), ["32 unask"]);

        for change in [
            (|l| l.recording = Some(Began::Person)) as fn(&mut Looks),
            |l| l.mode = CallAuto::Off,
        ] {
            let mut l = looks(CallAuto::Ask);
            l.look(0, 10, &zoom());
            change(&mut l);
            assert_eq!(l.look(12, 60, &zoom()), ["12 unask"]);
            assert_eq!(l.answer(true, 61), None);
        }
    }

    #[test]
    fn a_question_goes_away_though_the_system_does_not_answer() {
        for change in [
            (|l| l.recording = Some(Began::Person)) as fn(&mut Looks),
            |l| l.mode = CallAuto::Off,
        ] {
            let mut l = looks(CallAuto::Ask);
            l.look(0, 10, &zoom());
            // By itself such a look takes no question back.
            assert_eq!(l.all(12, 60, None), NOTHING);
            change(&mut l);
            assert_eq!(l.all(62, 80, None), ["62 unask"]);
            assert_eq!(l.answer(true, 81), None);
        }
    }

    #[test]
    fn meet_stays_the_call_when_another_tab_is_in_front() {
        let mail = chrome(&["Inbox - Gmail 🔊"]);
        let mut l = looks(CallAuto::Record);
        l.look(0, 2, &chrome(&["Meet – Daily"]));
        assert_eq!(l.look(4, 12, &mail), ["10 start Google Meet"]);
        assert_eq!(l.title.as_deref(), Some("Google Meet · Daily"));
        // Minutes on the other tab, with a headset changed meanwhile.
        l.recording = Some(Began::Itself);
        assert_eq!(l.look(14, 200, &mail), NOTHING);
        assert_eq!(l.look(202, 206, &[]), NOTHING);
        assert_eq!(l.look(208, 260, &mail), NOTHING);
        // The call over, the browser is only a browser again.
        assert_eq!(l.look(262, 282, &[]), ["282 stop"]);
        l.recording = None;
        assert_eq!(l.look(284, 340, &mail), NOTHING);
    }

    #[test]
    fn dictation_in_a_browser_starts_nothing() {
        let report = chrome(&["Report - Google Docs"]);
        let mut l = looks(CallAuto::Record);
        assert_eq!(l.look(0, 60, &report), NOTHING);
        // Even right after a look at Meet without the microphone.
        let mut l = looks(CallAuto::Record);
        l.look(0, 4, &chrome(&["Meet"]));
        l.look(6, 6, &[]);
        assert_eq!(l.look(8, 60, &report), NOTHING);
    }

    #[test]
    fn a_meet_of_one_browser_is_not_anothers() {
        // On Windows no pid is known.
        for pids in [(5, 6), (0, 0)] {
            let mut l = looks(CallAuto::Record);
            l.look(0, 4, &[user(pids.0, "chrome.exe", &["Meet"])]);
            let other = [user(pids.1, "firefox.exe", &["Report"])];
            assert_eq!(l.look(6, 60, &other), NOTHING);
        }
    }

    #[test]
    fn of_two_calls_the_first_is_watched_with_its_own_title() {
        let zoom = user(7, "zoom.us", &["Quarterly review - Zoom"]);
        let slack = user(8, "Slack", &["Huddle: #design – Acme"]);
        let mut l = looks(CallAuto::Ask);
        l.look(0, 2, std::slice::from_ref(&zoom));
        assert_eq!(l.look(4, 12, &[slack.clone(), zoom]), ["10 ask Zoom"]);
        l.look(14, 14, &[slack]);
        assert_eq!(l.answer(true, 15).unwrap(), "start Zoom");
        assert_eq!(l.title.as_deref(), Some("Zoom · Quarterly review"));
    }

    #[test]
    fn a_call_not_recorded_is_said_once_without_its_title() {
        let missed = |change: fn(&mut Looks), to: u64, users: &[MicUser]| {
            let mut l = looks(CallAuto::Record);
            change(&mut l);
            let mut acts = l.all(0, to, Some(users));
            acts.retain(|act| act.contains(" missed "));
            acts
        };
        assert_eq!(
            missed(|_| (), 60, &chrome(&["Secret plan - Google Docs"])),
            ["10 missed google chrome: no known call in its window titles (1)"]
        );
        for name in ["Google Chrome", "Google Chrome Helper (Renderer)"] {
            assert_eq!(
                missed(|_| (), 60, &[user(5, name, &[])]),
                ["10 missed google chrome: its window titles are not known"]
            );
        }
        let meet = chrome(&["Meet – Secret plan"]);
        assert_eq!(
            missed(|l| l.blocked = Some("dictation is on"), 60, &meet),
            ["10 missed Google Meet: dictation is on"]
        );
        assert_eq!(
            missed(|l| l.recording = Some(Began::Person), 60, &meet),
            ["10 missed Google Meet: a recording runs already"]
        );
        // Under 10 s, recorded, unticked, turned off: nothing to say.
        let inbox = chrome(&["Inbox"]);
        assert_eq!(missed(|_| (), 8, &inbox), NOTHING);
        assert_eq!(missed(|_| (), 60, &meet), NOTHING);
        assert_eq!(
            missed(|l| l.skip = vec!["Google Meet".into()], 60, &meet),
            NOTHING
        );
        assert_eq!(missed(|l| l.mode = CallAuto::Off, 60, &inbox), NOTHING);
    }

    /// The title of a call, or its program.
    fn title(name: &str, titles: &[&str]) -> Option<String> {
        let call = call_of(&user(1, name, titles))?;
        Some(call.title().unwrap_or(call.app.into()))
    }

    #[test]
    fn call_programs_are_named_by_their_windows() {
        for (name, titles, named) in [
            (
                "Slack",
                &["general (Channel) - Acme - Slack", "Huddle: #design – Acme"][..],
                "Slack · #design",
            ),
            ("Slack", &["Huddle in #design | Acme"], "Slack · #design"),
            ("Slack", &["Huddle with Olena"], "Slack · with Olena"),
            ("Slack", &["Huddles"], "Slack"),
            (
                "zoom.us",
                &["Zoom Meeting", "Quarterly review - Zoom"],
                "Zoom · Quarterly review",
            ),
            ("zoom.us", &["Zoom Meeting", "Zoom Workplace"], "Zoom"),
            (
                "MSTeams",
                &["Design sync | Microsoft Teams"],
                "Microsoft Teams · Design sync",
            ),
            (
                "MSTeams",
                &[
                    "Chat | Olena | Microsoft Teams",
                    "Design | Acme | Microsoft Teams",
                ],
                "Microsoft Teams · Design",
            ),
            ("Telegram", &["Anna"], "Telegram"),
            (r"C:\Users\x\AppData\Roaming\Zoom\bin\Zoom.exe", &[], "Zoom"),
            ("MSTeams_8wekyb3d8bbwe", &[], "Microsoft Teams"),
        ] {
            assert_eq!(title(name, titles).as_deref(), Some(named));
        }
    }

    #[test]
    fn a_browser_counts_only_on_meet_zoom_or_teams() {
        for (titles, named) in [
            (&["Meet – Планёрка"][..], Some("Google Meet · Планёрка")),
            (
                &["Meet - abc-defg-hij - Microsoft Edge"],
                Some("Google Meet · abc-defg-hij"),
            ),
            (&["Inbox (3) - Gmail", "Meet"], Some("Google Meet")),
            (&["google meet: Daily"], Some("Google Meet · Daily")),
            (
                &["Standup | Microsoft Teams"],
                Some("Microsoft Teams · Standup"),
            ),
            (&["Zoom"], Some("Zoom")),
            (&["Zoom Meeting - Google Chrome"], Some("Zoom")),
            // As Chrome titles its windows on a Mac while a tab plays sound.
            (&["Meet 🔊"], Some("Google Meet")),
            (&["Meet – Планёрка 🔊"], Some("Google Meet · Планёрка")),
            (
                &["Meet - abc-defg-hij 🔇"],
                Some("Google Meet · abc-defg-hij"),
            ),
            (&["Zoom Meeting 🔊"], Some("Zoom")),
            (
                &["Standup | Microsoft Teams 🔊"],
                Some("Microsoft Teams · Standup"),
            ),
            (&["Meetup in Kyiv 🔊"], None),
            (&["Meet-up in Kyiv", "Zoom-in techniques", "Zoomer"], None),
            (&["YouTube", "Meeting notes - Google Docs"], None),
            (&["Їжа", "é", "🔊", ""], None),
            (&[], None),
        ] {
            assert_eq!(title("Google Chrome", titles).as_deref(), named);
        }
        assert_eq!(title("Arc", &["Zoom"]).as_deref(), Some("Zoom"));
    }

    #[test]
    fn a_topic_is_one_line_and_not_long() {
        let long = format!("Meet – a\n b {}", "ї".repeat(200));
        let title = title("Safari", &[&long]).unwrap();
        assert!(title.starts_with("Google Meet · a b ї"));
        assert_eq!(title.chars().count(), "Google Meet · ".chars().count() + 80);
    }
}

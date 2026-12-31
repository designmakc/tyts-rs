//! What Tyts knows while it runs: the settings, the pause, the key being recorded.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tyts_core::{Binding, Hotkey, Lang, LoadProblem, Mod, Settings, add_word, word_entries};

use crate::dictation::{Dictation, Do, put_right};
use crate::keys::{Action, Bound, ESC, Heard, Order};
use crate::translate::Want;
use crate::worker::Told;

/// How long a recording may last: it keeps every key from the programs.
pub const RECORDING: Duration = Duration::from_secs(10);

pub struct State {
    pub settings: Settings,
    /// None: there is no place to save to.
    file: Option<PathBuf>,
    pub first_run: bool,
    pub problem: Option<Problem>,
    /// The last change is not on the disk.
    pub save_failed: bool,
    /// Not kept between runs.
    pub paused: bool,
    /// The system's layouts, by their ids: `Action::Layout` counts in these.
    pub layouts: Vec<String>,
    pub dictation: Dictation,
    pub recording: Option<Recording>,
    /// The key just recorded and what it is already for; nothing was changed.
    pub taken: Option<Taken>,
}

#[derive(Debug, PartialEq)]
pub enum Problem {
    Broken {
        kept: PathBuf,
    },
    /// The file may be good: it is never written to.
    Unreadable,
}

#[derive(Debug, PartialEq)]
pub struct Recording {
    pub action: Action,
    /// A tap that may yet become a double.
    pub tap: Option<Hotkey>,
    /// A modifier is down: a second tap may have begun.
    pressing: bool,
    /// When Ctrl+C came once: a second one makes it a key.
    pub copied: Option<u64>,
    until: Instant,
}

#[derive(Debug, PartialEq)]
pub struct Taken {
    pub action: Action,
    pub hotkey: Hotkey,
    pub by: Action,
}

/// The person's own words, in the order of the settings, and what each is heard as.
pub fn own_words(settings: &Settings) -> impl Iterator<Item = (String, String)> {
    // Those that come from corrections follow; they are shown as corrections.
    let own = settings.vocabulary.len();
    let entries = word_entries(settings).into_iter().take(own);
    entries.map(|e| (e.word, e.heard.join(", ")))
}

/// None: Shift is in it, or it is no key with modifiers.
fn with_shift(hotkey: Hotkey) -> Option<Hotkey> {
    match hotkey {
        Hotkey::Key { mut mods, vk } if !mods.contains(&Mod::Shift) => {
            mods.push(Mod::Shift);
            mods.sort_unstable();
            Some(Hotkey::Key { mods, vk })
        }
        _ => None,
    }
}

#[derive(Debug, PartialEq)]
pub enum Added {
    Yes,
    /// There was no word.
    Nothing,
    Full,
}

impl State {
    pub fn load(file: Option<&Path>) -> State {
        let first_run = file.is_some_and(|f| matches!(f.try_exists(), Ok(false)));
        let (settings, problem) = file.map(Settings::load).unwrap_or_default();
        State {
            settings,
            file: file.map(Path::to_owned),
            first_run,
            problem: problem.map(|p| match p {
                LoadProblem::Broken { kept } => Problem::Broken { kept },
                LoadProblem::Unreadable(_) => Problem::Unreadable,
            }),
            save_failed: false,
            paused: false,
            layouts: Vec::new(),
            dictation: Dictation::new(),
            recording: None,
            taken: None,
        }
    }

    /// Changes the settings and saves them at once. The change works even when it cannot be saved.
    pub fn change(&mut self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        if self.problem == Some(Problem::Unreadable) {
            return;
        }
        let saved = self.file.as_ref().map(|f| self.settings.save(f));
        self.save_failed = !matches!(saved, Some(Ok(())));
    }

    /// Where the settings may be written. None: nowhere, or the file may be good and is to stay.
    pub fn file(&self) -> Option<&Path> {
        let file = self.file.as_deref();
        file.filter(|_| self.problem != Some(Problem::Unreadable))
    }

    /// Where the settings of before a replacing are.
    pub fn earlier(&self) -> Option<PathBuf> {
        let mut name = self.file.clone()?.into_os_string();
        name.push(".earlier");
        Some(name.into())
    }

    pub fn set_native(&mut self, code: &str) {
        self.change(|s| {
            s.native = code.to_owned();
            if !s.languages.iter().any(|l| l == code) {
                s.languages.push(code.to_owned());
            }
        });
    }

    pub fn add_word(&mut self, word: &str, heard: &str) -> Added {
        // The word alone, in a list with room.
        if !add_word(&mut vec![], word, heard) {
            return Added::Nothing;
        }
        let mut added = false;
        self.change(|s| added = add_word(&mut s.vocabulary, word, heard));
        if added { Added::Yes } else { Added::Full }
    }

    pub fn remove_word(&mut self, word: &str) {
        let at = own_words(&self.settings).position(|own| own.0 == word);
        if let Some(i) = at {
            self.change(|s| {
                s.vocabulary.remove(i);
            });
        }
    }

    pub fn hotkey(&self, action: Action) -> Option<Hotkey> {
        Hotkey::parse(match action {
            Action::OpenWindow => &self.settings.window_key,
            Action::Pause => &self.settings.pause_key,
            Action::Dictate => &self.settings.dictate_key,
            Action::Again => &self.settings.again_key,
            Action::Switch => &self.settings.switch_key,
            Action::Fix => &self.settings.fix_key,
            Action::Translate(Want::Translate) => &self.settings.translate_key,
            Action::Translate(Want::InPlace) => &self.settings.in_place_key,
            Action::Translate(Want::Screen) => &self.settings.text_key,
            Action::Translate(Want::Type) => &self.settings.type_key,
            Action::Call => &self.settings.call_key,
            Action::Layout(i) => {
                let id = self.layouts.get(usize::from(i))?;
                self.settings.layout_keys.get(id)?
            }
        })
    }

    pub fn set_key(&mut self, action: Action, key: String) {
        let layout = match action {
            Action::Layout(i) => self.layouts.get(usize::from(i)).cloned(),
            _ => None,
        };
        self.change(|s| match action {
            Action::OpenWindow => s.window_key = key,
            Action::Pause => s.pause_key = key,
            Action::Dictate => s.dictate_key = key,
            Action::Again => s.again_key = key,
            Action::Switch => s.switch_key = key,
            Action::Fix => s.fix_key = key,
            Action::Translate(Want::Translate) => s.translate_key = key,
            Action::Translate(Want::InPlace) => s.in_place_key = key,
            Action::Translate(Want::Screen) => s.text_key = key,
            Action::Translate(Want::Type) => s.type_key = key,
            Action::Call => s.call_key = key,
            Action::Layout(_) => {
                if let Some(id) = layout {
                    if key.is_empty() {
                        s.layout_keys.remove(&id);
                    } else {
                        s.layout_keys.insert(id, key);
                    }
                }
            }
        });
    }

    /// All that may have a key, whether or not it has one.
    pub fn actions(&self) -> impl Iterator<Item = Action> + use<> {
        Action::all(self.layouts.len())
    }

    /// Whether any key switches or fixes the layout.
    pub fn has_layout_key(&self) -> bool {
        self.actions()
            .any(|a| a.act().is_some() && self.hotkey(a).is_some())
    }

    pub fn clear_key(&mut self, action: Action) {
        self.taken = None;
        self.set_key(action, String::new());
    }

    /// What becomes of the phrase. `Again` is not here: it needs the log.
    pub fn dictate(&mut self, heard: Heard) -> Vec<Do> {
        let d = &mut self.dictation;
        match heard {
            Heard::Pressed(Action::Dictate, at_ms) => d.pressed(at_ms),
            Heard::Released(Action::Dictate, at_ms) => d.released(at_ms),
            Heard::Cancelled(Action::Dictate) => d.cancelled(),
            Heard::Escape => d.give_up(),
            Heard::Missed => d.missed(),
            Heard::Told(_, told) => match told {
                Told::Opened => d.opened(Instant::now()),
                Told::Ended => d.finish(),
                Told::Heard(heard) => {
                    let text = put_right(&heard, &self.settings);
                    d.recognized(text, heard)
                }
                Told::Failed(why) => d.failed(why),
                Told::Typed(landed) => d.typed(landed),
                // Of the clipboard or a call, not of a phrase.
                Told::Copied(_)
                | Told::GivenBack
                | Told::Progress(_)
                | Told::Transcribed(_)
                | Told::Converted(_)
                | Told::Selected(_)
                | Told::Replaced(_) => vec![],
            },
            _ => vec![],
        }
    }

    /// Tyts is to end: from now on no key is its own.
    pub fn leave(&mut self) -> Vec<Do> {
        self.recording = None;
        self.dictation.leave()
    }

    /// The languages a phrase may be in: the person's among those Tyts recognizes, their own first.
    pub fn languages(&self) -> Vec<Lang> {
        let own = Lang::from_code(&self.settings.native);
        let others = self.settings.languages.iter();
        let mut among: Vec<Lang> = own.into_iter().collect();
        for lang in others.filter_map(|l| Lang::from_code(l)) {
            if !among.contains(&lang) {
                among.push(lang);
            }
        }
        if among.is_empty() {
            among.push(self.settings.ui_language);
        }
        among
    }

    /// What the hook should do now.
    pub fn order(&self) -> Order {
        if self.dictation.leaving() {
            return Order::Match(vec![]);
        }
        if let Some(Recording { until, .. }) = self.recording {
            return Order::Record { until };
        }
        let keys = || {
            self.actions()
                .filter(|a| !self.paused || *a == Action::Pause)
                .filter_map(|a| Some((a, self.hotkey(a)?)))
        };
        let switches = |vk| {
            keys().any(|(a, key)| {
                matches!(a, Action::Switch | Action::Layout(_)) && key == Hotkey::Tap(vk)
            })
        };
        let bind = |(action, hotkey)| Binding {
            action: match hotkey {
                Hotkey::Double(vk) if switches(vk) => Bound::Twice(action),
                _ => Bound::Does(action),
            },
            hotkey,
            hold: action == Action::Dictate,
        };
        // First: it wins over any other use of Esc.
        let esc = self.dictation.takes_esc().then(|| Binding {
            action: Bound::Escape,
            hotkey: Hotkey::Key {
                mods: vec![],
                vk: ESC,
            },
            hold: false,
        });
        // Shift is held still after a selection made with it. Last: any other key wins.
        let fix = keys().find(|(action, _)| *action == Action::Fix);
        let shifted = fix.and_then(|(action, hotkey)| {
            Some(Binding {
                action: Bound::Does(action),
                hotkey: with_shift(hotkey)?,
                hold: false,
            })
        });
        let own = esc.into_iter().chain(keys().map(bind));
        Order::Match(own.chain(shifted).collect())
    }

    pub fn record(&mut self, action: Action) {
        self.taken = None;
        self.recording = Some(Recording {
            action,
            tap: None,
            pressing: false,
            copied: None,
            until: Instant::now() + RECORDING,
        });
    }

    /// A key came while recording. False: it is a tap, and a second one may follow.
    pub fn recorded(&mut self, hotkey: Hotkey) -> bool {
        let Some(recording) = &mut self.recording else {
            return true;
        };
        if matches!(hotkey, Hotkey::Tap(_)) {
            recording.tap = Some(hotkey);
            recording.pressing = false;
            recording.copied = None;
            return false;
        }
        let action = recording.action;
        self.recording = None;
        self.keep(action, hotkey);
        true
    }

    /// A modifier went down: only its end tells whether it is a second tap.
    pub fn pressing(&mut self) {
        if let Some(recording) = &mut self.recording {
            recording.pressing = true;
        }
    }

    /// The modifier is up and made no key. True: that ended the recording.
    pub fn let_go(&mut self) -> bool {
        if let Some(recording) = &mut self.recording {
            recording.pressing = false;
        }
        self.tap_over()
    }

    /// No second tap began in time. True: that ended the recording.
    pub fn tap_over(&mut self) -> bool {
        let over = self
            .recording
            .as_ref()
            .is_some_and(|r| r.tap.is_some() && !r.pressing);
        if over {
            self.stop_recording();
        }
        over
    }

    /// Ctrl+C came once, or something else came after it.
    pub fn copied(&mut self, at_ms: Option<u64>) {
        if let Some(recording) = &mut self.recording {
            recording.copied = at_ms;
        }
    }

    /// The time for a second C is over. A later first one waits for its own.
    pub fn copy_over(&mut self, at_ms: u64) {
        if let Some(recording) = &mut self.recording
            && recording.copied == Some(at_ms)
        {
            recording.copied = None;
        }
    }

    /// The recording is over: a tap no second one followed is the key.
    pub fn stop_recording(&mut self) {
        if let Some(Recording {
            action,
            tap: Some(tap),
            ..
        }) = self.recording.take()
        {
            self.keep(action, tap);
        }
    }

    pub fn give_up_recording(&mut self) {
        self.recording = None;
    }

    fn keep(&mut self, action: Action, hotkey: Hotkey) {
        let by = self
            .actions()
            .find(|&a| a != action && self.hotkey(a).as_ref() == Some(&hotkey));
        match by {
            Some(by) => self.taken = Some(Taken { action, hotkey, by }),
            None => self.set_key(action, hotkey.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Listener;
    use std::fs;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use tempfile::TempDir;
    use tyts_core::{Lang, Theme};
    use tyts_platform::{HookEvent, Input, Verdict};

    fn fresh() -> (TempDir, PathBuf, State) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let state = State::load(Some(&file));
        (dir, file, state)
    }

    fn key(s: &str) -> Hotkey {
        Hotkey::parse(s).unwrap()
    }

    fn bound(state: &State) -> Vec<Action> {
        match state.order() {
            Order::Match(keys) => keys
                .into_iter()
                .filter_map(|k| match k.action {
                    Bound::Does(action) | Bound::Twice(action) => Some(action),
                    Bound::Escape => None,
                })
                .collect(),
            Order::Record { .. } | Order::Layout(..) => panic!("no keys"),
        }
    }

    #[test]
    fn a_change_is_on_the_disk_at_once() {
        let (_dir, file, mut state) = fresh();
        assert!(state.first_run);
        state.change(|s| s.theme = Theme::Dark);
        assert!(!state.save_failed);
        let again = State::load(Some(&file));
        assert_eq!(again.settings.theme, Theme::Dark);
        assert!(!again.first_run);
    }

    #[test]
    fn a_change_that_cannot_be_saved_works_and_is_told() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("settings.json.new")).unwrap();
        for file in [None, Some(dir.path().join("settings.json"))] {
            let mut state = State::load(file.as_deref());
            state.change(|s| s.ui_language = Lang::Uk);
            assert_eq!(state.settings.ui_language, Lang::Uk);
            assert!(state.save_failed);
        }
    }

    #[test]
    fn an_unreadable_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        // A folder in the file's place cannot be read as a file.
        fs::create_dir(&file).unwrap();
        let mut state = State::load(Some(&file));
        assert_eq!(state.problem, Some(Problem::Unreadable));
        state.change(|s| s.ui_language = Lang::Uk);
        assert_eq!(state.settings.ui_language, Lang::Uk);
        assert!(file.is_dir());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_broken_file_is_told_with_its_copy() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        fs::write(&file, "{").unwrap();
        let state = State::load(Some(&file));
        assert!(matches!(&state.problem, Some(Problem::Broken { kept }) if kept.exists()));
        assert!(!state.first_run);
    }

    #[test]
    fn the_person_s_own_language_is_among_their_languages() {
        let (_dir, _file, mut state) = fresh();
        state.set_native("pl");
        state.set_native("pl");
        assert_eq!(state.settings.native, "pl");
        assert_eq!(state.settings.languages, ["en", "ru", "uk", "pl"]);
    }

    #[test]
    fn a_word_is_added_changed_and_removed() {
        let (_dir, file, mut state) = fresh();
        assert_eq!(state.add_word("Slint", ""), Added::Yes);
        assert_eq!(state.add_word("Tyts", "tits"), Added::Yes);
        assert_eq!(state.add_word("slint", "sleet, slim"), Added::Yes);
        for nothing in ["", "  ", "()"] {
            assert_eq!(state.add_word(nothing, "tits"), Added::Nothing);
        }
        let words = |s: &State| own_words(&s.settings).collect::<Vec<_>>();
        let slint = ("slint".to_owned(), "sleet, slim".to_owned());
        let tyts = ("Tyts".to_owned(), "tits".to_owned());
        assert_eq!(words(&state), [slint, tyts.clone()]);
        state.remove_word("nothing");
        state.remove_word("slint");
        assert_eq!(words(&State::load(Some(&file))), [tyts]);
    }

    #[test]
    fn a_word_too_many_is_not_added_but_an_old_one_may_change() {
        let (_dir, _file, mut state) = fresh();
        state.settings.vocabulary = (0..200).map(|i| format!("Word{i}")).collect();
        assert_eq!(state.add_word("New", ""), Added::Full);
        assert_eq!(state.add_word("Word7", "seven"), Added::Yes);
        assert_eq!(state.settings.vocabulary.len(), 200);
    }

    #[test]
    fn a_name_learned_from_a_correction_is_not_the_person_s_own_word() {
        let (_dir, _file, mut state) = fresh();
        state.settings.corrections = vec![tyts_core::Correction {
            heard: "tits".into(),
            right: "Tyts".into(),
        }];
        assert_eq!(own_words(&state.settings).count(), 0);
        state.remove_word("Tyts");
        assert_eq!(state.settings.corrections.len(), 1);
    }

    #[test]
    fn the_fix_key_works_with_shift_too_unless_another_has_it() {
        let (_dir, _file, mut state) = fresh();
        let keys = |s: &State| match s.order() {
            Order::Match(keys) => keys
                .into_iter()
                .map(|k| (k.action, k.hotkey.to_string()))
                .collect::<Vec<_>>(),
            _ => panic!("no keys"),
        };
        state.set_key(Action::Fix, "Control+F9".into());
        state.set_key(Action::Pause, "Control+Shift+F9".into());
        let fix = Bound::Does(Action::Fix);
        assert_eq!(
            keys(&state),
            [
                (Bound::Does(Action::Pause), "Control+Shift+F9".into()),
                (fix, "Control+F9".into()),
                (fix, "Control+Shift+F9".into()),
            ]
        );
        for alone in ["Shift+F9", "RightAlt", "Control+C*2"] {
            state.set_key(Action::Fix, alone.into());
            assert_eq!(keys(&state).len(), 2, "{alone}");
        }
    }

    #[test]
    fn a_double_of_the_key_that_switches_takes_the_switch_back() {
        let (_dir, _file, mut state) = fresh();
        let window = |s: &State| match s.order() {
            Order::Match(keys) => keys[0].action,
            _ => panic!("no keys"),
        };
        state.layouts = vec!["us".into()];
        state.set_key(Action::OpenWindow, "LeftControl*2".into());
        assert_eq!(window(&state), Bound::Does(Action::OpenWindow));
        for action in [Action::Switch, Action::Layout(0)] {
            state.set_key(action, "LeftControl".into());
            assert_eq!(window(&state), Bound::Twice(Action::OpenWindow));
            state.set_key(action, "RightControl".into());
            assert_eq!(window(&state), Bound::Does(Action::OpenWindow));
        }
    }

    #[test]
    fn a_layout_that_is_gone_keeps_its_key() {
        let (_dir, file, mut state) = fresh();
        state.layouts = vec!["us".into(), "russian".into()];
        state.set_key(Action::Layout(1), "F8".into());
        assert!(state.has_layout_key());
        state.layouts = vec!["us".into()];
        assert!(!state.has_layout_key());
        assert_eq!(state.hotkey(Action::Layout(1)), None);
        // Of a layout that is not there: nothing is written.
        state.set_key(Action::Layout(1), "F7".into());
        let mut state = State::load(Some(&file));
        // In another place, but the same layout.
        state.layouts = vec!["russian".into(), "us".into()];
        assert_eq!(state.hotkey(Action::Layout(0)), Some(key("F8")));
        // Its key is busy, and the key says by what.
        state.record(Action::Switch);
        assert!(state.recorded(key("F8")));
        let by = state.taken.as_ref().map(|t| t.by);
        assert_eq!(by, Some(Action::Layout(0)));
        state.clear_key(Action::Layout(0));
        assert!(state.settings.layout_keys.is_empty());
    }

    #[test]
    fn a_pause_leaves_only_its_own_key() {
        let (_dir, _file, mut state) = fresh();
        assert!(bound(&state).is_empty());
        state.set_key(Action::OpenWindow, "F8".into());
        state.set_key(Action::Pause, "F9".into());
        state.set_key(Action::Dictate, "F10".into());
        state.set_key(Action::Again, "F11".into());
        state.layouts = vec!["us".into(), "russian".into()];
        state.set_key(Action::Switch, "LeftControl".into());
        state.set_key(Action::Fix, "Shift+F6".into());
        for (want, key) in [
            (Want::Translate, "F1"),
            (Want::InPlace, "F2"),
            (Want::Screen, "F3"),
            (Want::Type, "F7"),
        ] {
            state.set_key(Action::Translate(want), key.into());
        }
        state.set_key(Action::Call, "F12".into());
        state.set_key(Action::Layout(0), "F5".into());
        state.set_key(Action::Layout(1), "F4".into());
        assert_eq!(bound(&state), Action::all(2).collect::<Vec<_>>());
        state.paused = true;
        assert_eq!(bound(&state), [Action::Pause]);
    }

    #[test]
    fn a_recorded_key_is_saved_as_it_is_read() {
        let (_dir, file, mut state) = fresh();
        state.record(Action::OpenWindow);
        assert!(matches!(state.order(), Order::Record { .. }));
        assert!(state.recorded(key("Control+Alt+T")));
        assert_eq!(state.recording, None);
        let again = State::load(Some(&file));
        assert_eq!(again.hotkey(Action::OpenWindow), Some(key("Control+Alt+T")));
    }

    #[test]
    fn a_tap_waits_for_a_second_one() {
        let (_dir, _file, mut state) = fresh();
        state.record(Action::Pause);
        assert!(!state.recorded(key("LeftControl")));
        assert_eq!(state.hotkey(Action::Pause), None);
        assert!(state.recorded(key("LeftControl*2")));
        assert_eq!(state.hotkey(Action::Pause), Some(key("LeftControl*2")));

        state.record(Action::Pause);
        state.recorded(key("RightAlt"));
        state.stop_recording();
        assert_eq!(state.hotkey(Action::Pause), Some(key("RightAlt")));
    }

    #[test]
    fn giving_up_changes_nothing() {
        let (_dir, file, mut state) = fresh();
        state.record(Action::Pause);
        state.recorded(key("LeftControl"));
        state.give_up_recording();
        assert_eq!(state.hotkey(Action::Pause), None);
        assert!(!file.exists());
        assert!(state.recorded(key("F9")), "told too late");
        assert_eq!(state.hotkey(Action::Pause), None);
    }

    #[test]
    fn a_key_in_use_is_refused_and_its_owner_named() {
        let (_dir, _file, mut state) = fresh();
        state.set_key(Action::OpenWindow, "F8".into());
        state.record(Action::Pause);
        state.recorded(key("F8"));
        assert_eq!(state.hotkey(Action::Pause), None);
        let taken = state.taken.take().unwrap();
        assert_eq!(
            (taken.action, taken.by),
            (Action::Pause, Action::OpenWindow)
        );
        // The same key again for its own action is fine.
        state.record(Action::OpenWindow);
        state.recorded(key("F8"));
        assert_eq!(state.taken, None);
    }

    const CTRL: u16 = 0xa2;
    const K: u16 = 0x4b;

    /// A recording with the hook's own listener. Times are the hook's, in milliseconds.
    struct Desk {
        state: State,
        listener: Listener,
        heard: Receiver<Heard>,
        sender: Sender<Heard>,
        _dir: TempDir,
    }

    impl Desk {
        fn recording() -> Desk {
            let (_dir, _, mut state) = fresh();
            let (orders, receiver) = channel();
            let (sender, heard) = channel();
            state.record(Action::Pause);
            orders.send(state.order()).unwrap();
            Desk {
                state,
                listener: Listener::new(receiver, sender.clone()),
                heard,
                sender,
                _dir,
            }
        }

        /// Recording, with one tap of Ctrl that ended at 1000.
        fn tapped() -> Desk {
            let mut desk = Desk::recording();
            desk.key(CTRL, true, 900);
            desk.key(CTRL, false, 1000);
            desk
        }

        fn key(&mut self, vk: u16, down: bool, at_ms: u64) {
            let input = Input::Key { vk, down };
            self.listener.hear(HookEvent::Input { input, at_ms });
        }

        fn click(&mut self, at_ms: u64) {
            let input = Input::OtherMouse;
            self.listener.hear(HookEvent::Input { input, at_ms });
        }

        fn time_is_over(&self) {
            self.sender.send(Heard::TapOver).unwrap();
        }

        /// The window's thread hears what was said so far. The key saved, once there is one.
        fn catch_up(&mut self) -> Option<Hotkey> {
            for heard in self.heard.try_iter() {
                match heard {
                    Heard::Recorded(key) => _ = self.state.recorded(key),
                    Heard::Pressing => self.state.pressing(),
                    Heard::LetGo => _ = self.state.let_go(),
                    Heard::TapOver => _ = self.state.tap_over(),
                    Heard::Copied(at) => self.state.copied(at),
                    Heard::CopyOver(at) => self.state.copy_over(at),
                    Heard::GaveUp => self.state.give_up_recording(),
                    other => panic!("{other:?}"),
                }
            }
            self.state.hotkey(Action::Pause)
        }
    }

    #[test]
    fn a_second_tap_begun_in_time_may_end_late() {
        for busy in [false, true] {
            let mut d = Desk::tapped();
            d.key(CTRL, true, 1350);
            d.time_is_over();
            if !busy {
                assert_eq!(d.catch_up(), None);
            }
            d.key(CTRL, false, 1500);
            assert_eq!(d.catch_up(), Some(key("LeftControl*2")));
            assert_eq!(d.state.recording, None);
        }
    }

    const C: u16 = 0x43;

    impl Desk {
        /// Recording, with Ctrl held and C pressed once at 1000.
        fn copied() -> Desk {
            let mut d = Desk::recording();
            d.key(CTRL, true, 900);
            d.press(C, 1000);
            assert_eq!(d.waits(), Some(1000));
            d
        }

        fn press(&mut self, vk: u16, at_ms: u64) {
            self.key(vk, true, at_ms);
            self.key(vk, false, at_ms + 50);
        }

        fn copy_time_is_over(&self, at_ms: u64) {
            self.sender.send(Heard::CopyOver(at_ms)).unwrap();
        }

        /// The first C the window shows.
        fn waits(&mut self) -> Option<u64> {
            self.catch_up();
            self.state.recording.as_ref().and_then(|r| r.copied)
        }
    }

    #[test]
    fn copying_twice_in_time_is_the_key() {
        let mut d = Desk::copied();
        d.press(C, 1300);
        // Too late to matter.
        d.copy_time_is_over(1000);
        assert_eq!(d.catch_up(), Some(key("Control+C*2")));
        assert_eq!(d.state.recording, None);
    }

    #[test]
    fn a_copy_without_a_second_is_forgotten_and_the_recording_goes_on() {
        let mut d = Desk::copied();
        let until = d.state.recording.as_ref().unwrap().until;
        d.copy_time_is_over(1000);
        assert_eq!(d.waits(), None);
        assert_eq!(d.state.recording.as_ref().unwrap().until, until);
        assert_eq!(d.catch_up(), None);
        d.press(K, 3000);
        assert_eq!(d.catch_up(), Some(key("Control+K")));
    }

    #[test]
    fn a_slow_second_copy_is_a_first_one_and_waits_its_own_time() {
        let mut d = Desk::copied();
        d.press(C, 1420);
        d.copy_time_is_over(1000);
        assert_eq!(d.waits(), Some(1420));
        d.copy_time_is_over(1420);
        assert_eq!(d.waits(), None);
    }

    #[test]
    fn a_copy_held_down_waits_no_longer() {
        let mut d = Desk::recording();
        d.key(CTRL, true, 900);
        for at_ms in [1000, 1200, 1400] {
            d.key(C, true, at_ms);
            assert_eq!(d.waits(), Some(1000));
        }
        d.copy_time_is_over(1000);
        d.key(C, true, 1500);
        assert_eq!(d.waits(), None);
    }

    #[test]
    fn anything_else_ends_the_wait_for_a_second_copy() {
        // A click and Ctrl+Esc make no key, so the recording goes on.
        let mut d = Desk::copied();
        d.click(1100);
        assert_eq!(d.waits(), None);
        assert!(d.state.recording.is_some());

        let mut d = Desk::copied();
        d.press(0x1b, 1100);
        assert_eq!(d.waits(), None);

        let mut d = Desk::copied();
        d.press(K, 1100);
        assert_eq!(d.waits(), None);
        assert_eq!(d.catch_up(), Some(key("Control+K")));

        // Esc alone gives up, and the next recording starts clean.
        let mut d = Desk::copied();
        d.key(CTRL, false, 1100);
        assert_eq!(d.waits(), Some(1000), "Ctrl may be let go in between");
        d.press(0x1b, 1200);
        d.catch_up();
        assert_eq!(d.state.recording, None);
        d.state.record(Action::Pause);
        d.copy_time_is_over(1000);
        assert_eq!(d.waits(), None);
    }

    #[test]
    fn a_tap_after_a_copy_is_shown_as_no_copy() {
        let mut d = Desk::copied();
        d.key(CTRL, false, 1100);
        d.press(0xa0, 1200);
        assert_eq!(d.waits(), None);
        d.time_is_over();
        assert_eq!(d.catch_up(), Some(key("LeftShift")));
    }

    #[test]
    fn a_second_tap_begun_late_is_none() {
        let mut d = Desk::tapped();
        d.time_is_over();
        d.key(CTRL, true, 1460);
        d.key(CTRL, false, 1500);
        assert_eq!(d.catch_up(), Some(key("LeftControl")));
        assert_eq!(d.state.recording, None);
    }

    #[test]
    fn a_second_press_may_turn_into_another_key_or_nothing() {
        let mut d = Desk::tapped();
        d.key(CTRL, true, 1300);
        d.time_is_over();
        d.key(K, true, 1600);
        assert_eq!(d.catch_up(), Some(key("Control+K")));

        let mut d = Desk::tapped();
        d.key(CTRL, true, 1300);
        d.time_is_over();
        assert_eq!(d.catch_up(), None);
        // A click in between: no tap.
        d.click(1500);
        d.key(CTRL, false, 1600);
        assert_eq!(d.catch_up(), Some(key("LeftControl")));
        assert_eq!(d.state.recording, None);
    }

    #[test]
    fn a_phrase_is_in_a_language_of_the_person_s_their_own_first() {
        let (_dir, _file, mut state) = fresh();
        let mut among = |native: &str, languages: &[&str]| {
            state.settings.native = native.into();
            state.settings.languages = languages.iter().map(|l| l.to_string()).collect();
            state.languages()
        };
        assert_eq!(
            among("uk", &["en", "ru", "uk"]),
            [Lang::Uk, Lang::En, Lang::Ru]
        );
        assert_eq!(among("ru", &["en", "pl"]), [Lang::Ru, Lang::En]);
        assert_eq!(among("pl", &["en", "ru"]), [Lang::En, Lang::Ru]);
        // None that Tyts recognizes: the one it speaks with the person.
        assert_eq!(among("pl", &["pl"]), [Lang::En]);
    }

    const F9: u16 = 0x78;
    const RALT: u16 = 0xa5;

    /// Dictation with the hook's own listener: every change of the state is an order, as in the program.
    struct Voice {
        state: State,
        listener: Listener,
        heard: Receiver<Heard>,
        tells: Sender<Heard>,
        orders: Sender<Order>,
        now: u64,
        does: Vec<Do>,
        _dir: TempDir,
    }

    impl Voice {
        fn on(key: &str) -> Voice {
            let (_dir, _, mut state) = fresh();
            state.set_key(Action::Dictate, key.into());
            let (orders, receiver) = channel();
            let (sender, heard) = channel();
            orders.send(state.order()).unwrap();
            Voice {
                state,
                listener: Listener::new(receiver, sender.clone()),
                heard,
                tells: sender,
                orders,
                now: 1000,
                does: vec![],
                _dir,
            }
        }

        fn event(&mut self, event: HookEvent) -> Verdict {
            let verdict = self.listener.hear(event);
            self.settle();
            verdict
        }

        /// The window's thread takes what is told, the microphone opening at once.
        fn settle(&mut self) {
            while let Ok(heard) = self.heard.try_recv() {
                let opens = matches!(heard, Heard::Pressed(Action::Dictate, _));
                self.does.extend(self.state.dictate(heard));
                if opens {
                    self.does
                        .extend(self.state.dictate(Heard::Told(1, Told::Opened)));
                }
                self.orders.send(self.state.order()).unwrap();
            }
        }

        fn feed(&mut self, input: Input, after_ms: u64) -> Verdict {
            self.now += after_ms;
            let at_ms = self.now;
            self.event(HookEvent::Input { input, at_ms })
        }

        fn key(&mut self, vk: u16, down: bool, after_ms: u64) -> Verdict {
            self.feed(Input::Key { vk, down }, after_ms)
        }

        fn does(&mut self) -> Vec<Do> {
            std::mem::take(&mut self.does)
        }
    }

    #[test]
    fn a_key_held_ends_the_phrase_though_esc_joined_the_keys() {
        type Way = (&'static str, fn(bool) -> Input);
        let ways: [Way; 3] = [
            ("F9", |down| Input::Key { vk: F9, down }),
            ("RightAlt", |down| Input::Key { vk: RALT, down }),
            ("MouseBack", |down| Input::Mouse {
                button: tyts_core::Side::Back,
                down,
            }),
        ];
        for (name, input) in ways {
            let mut v = Voice::on(name);
            v.feed(input(true), 20);
            assert_eq!(v.does(), [Do::Open], "{name}");
            v.feed(input(false), 300);
            assert_eq!(v.does(), [Do::Finish], "{name}");

            let mut v = Voice::on(name);
            v.feed(input(true), 20);
            v.feed(input(false), 100);
            assert_eq!(v.does(), [Do::Open], "{name}");
            v.feed(input(true), 5000);
            v.feed(input(false), 900);
            assert_eq!(v.does(), [Do::Finish], "{name}");
        }
    }

    #[test]
    fn alt_with_a_letter_is_no_phrase() {
        let mut v = Voice::on("RightAlt");
        v.key(RALT, true, 20);
        assert_eq!(v.key(K, true, 400), Verdict::Pass);
        assert_eq!(v.does(), [Do::Open, Do::Drop]);
        v.key(K, false, 20);
        v.key(RALT, false, 20);
        assert_eq!(v.does(), []);
    }

    #[test]
    fn esc_is_kept_from_the_programs_only_while_dictating() {
        let mut v = Voice::on("F9");
        assert_eq!(v.key(ESC, true, 20), Verdict::Pass);
        assert_eq!(v.key(ESC, false, 20), Verdict::Pass);
        v.key(F9, true, 20);
        v.key(F9, false, 100);
        assert_eq!(v.key(ESC, true, 500), Verdict::Take);
        assert_eq!(v.does(), [Do::Open, Do::Drop]);
        // Esc is no key of Tyts's any more, but this press was.
        assert_eq!(v.key(ESC, false, 20), Verdict::Take);
        assert_eq!(v.key(ESC, true, 20), Verdict::Pass);
        assert_eq!(v.key(ESC, false, 20), Verdict::Pass);
        assert_eq!(v.does(), []);
    }

    #[test]
    fn a_hook_begun_anew_ends_a_phrase_whose_key_was_held() {
        let mut v = Voice::on("F9");
        v.key(F9, true, 20);
        v.event(HookEvent::Restarted);
        assert_eq!(v.does(), [Do::Open, Do::Finish]);
        let mut v = Voice::on("F9");
        v.key(F9, true, 20);
        v.key(F9, false, 100);
        v.event(HookEvent::Restarted);
        assert_eq!(v.does(), [Do::Open]);
    }

    fn words() -> Heard {
        Heard::Told(1, Told::Heard("words".into()))
    }

    #[test]
    fn esc_kept_from_the_programs_is_heard_before_the_words_after_it() {
        let mut v = Voice::on("F9");
        v.key(F9, true, 20);
        v.key(F9, false, 400);
        assert_eq!(v.does(), [Do::Open, Do::Finish]);
        // The window's thread is busy meanwhile.
        let input = Input::Key {
            vk: ESC,
            down: true,
        };
        let taken = v.listener.hear(HookEvent::Input { input, at_ms: 2000 });
        assert_eq!(taken, Verdict::Take);
        v.tells.send(words()).unwrap();
        v.settle();
        assert_eq!(v.does(), [Do::Drop]);
    }

    #[test]
    fn a_chord_that_begins_with_the_dictation_key_still_works() {
        let mut v = Voice::on("RightAlt");
        v.state.set_key(Action::Pause, "Alt+Shift".into());
        v.orders.send(v.state.order()).unwrap();
        v.key(RALT, true, 20);
        v.key(0xa0, true, 20);
        v.key(0xa0, false, 20);
        assert_eq!(v.does(), [Do::Open, Do::Drop]);
        let input = Input::Key {
            vk: RALT,
            down: false,
        };
        v.listener.hear(HookEvent::Input { input, at_ms: 1100 });
        assert_eq!(v.heard.try_recv(), Ok(Heard::Pressed(Action::Pause, 1100)));
    }

    #[test]
    fn while_leaving_no_key_is_tyts_s_and_the_phrase_is_kept() {
        let mut v = Voice::on("F9");
        v.key(F9, true, 20);
        v.key(F9, false, 400);
        v.does();
        assert_eq!(v.state.leave(), []);
        v.orders.send(v.state.order()).unwrap();
        for vk in [ESC, F9] {
            assert_eq!(v.key(vk, true, 20), Verdict::Pass);
            assert_eq!(v.key(vk, false, 20), Verdict::Pass);
        }
        // Told before Tyts was asked to quit, heard after.
        v.tells.send(Heard::Escape).unwrap();
        v.tells.send(words()).unwrap();
        v.settle();
        let (text, heard) = ("words".into(), "words".into());
        assert_eq!(v.does(), [Do::Keep { text, heard }, Do::Quit]);
    }

    #[test]
    fn leaving_ends_the_recording_of_a_key() {
        let (_dir, _file, mut state) = fresh();
        state.set_key(Action::OpenWindow, "F9".into());
        state.record(Action::Pause);
        state.leave();
        assert_eq!(state.recording, None);
        assert!(bound(&state).is_empty());
    }
}

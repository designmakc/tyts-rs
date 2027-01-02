//! The page "General": a backup of what the person has, the settings as they came, and the report
//! of a problem. Each is a file the person picks; nothing is sent.
//!
//! Nothing here is told to the log but kinds of errors: the texts and the paths are the person's.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;

use jiff::{Timestamp, Zoned};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, SharedString};
use tyts_core::{
    Backup, BackupError, BackupHolds, BackupParts, Facts, Lang, Names, Report, Settings,
    backup_name, make_backup, make_report, read_backup, report_name, write_picked,
};
use tyts_platform::{AboutSystem, Permission, about_system, access};

use crate::jobs::Going;
use crate::layout::Layouts;
use crate::login::{Login, Told};
use crate::phrases::Phrases;
use crate::state::{Problem, State};
use crate::window::{self, Asked, View, fill, say};
use crate::{
    App, AppWindow, GeneralAsks, GeneralGoing, GeneralView, GeneralWish, later, models, old,
};
use replace::{Came, Here, With, replace};

mod replace;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
pub struct General {
    /// None: there is no place for the settings and the rest.
    dir: Option<PathBuf>,
    /// The number of what was begun last; what ends under another number comes too late.
    turn: u64,
    /// The system's window is open, or a file is being read.
    busy: bool,
    /// Of the two, the file.
    reading: bool,
    question: Option<Question>,
    backup: Option<BackupTold>,
    reset: Option<ResetTold>,
    report: Option<ReportTold>,
    /// What the person wrote for the report, while the window is closed. Only here.
    message: SharedString,
    pub login: Login,
    pub updates: crate::updates::Updates,
}

enum Question {
    Restore(Box<Backup>),
    Reset,
}

/// What came of a backup.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Failed {
    Save,
    TooLarge,
    Read(BackupError),
    /// The settings could not be put aside, and stay.
    NotKept,
    /// Something could not be written, and everything stays.
    NotReplaced,
}

#[derive(Debug, PartialEq)]
enum BackupTold {
    Saved(PathBuf),
    Restored(BackupHolds),
    Failed(Failed),
    /// The files are neither the old ones nor the new; with where the settings of before are.
    Partly(PathBuf),
}

#[derive(Debug, PartialEq)]
enum ResetTold {
    Done,
    NotKept,
    NotReplaced,
    Partly(PathBuf),
}

#[derive(Debug, PartialEq)]
enum ReportTold {
    Saved(PathBuf),
    Failed,
}

/// All that a backup holds but the translations: the disk lends them. See `Disk`.
pub struct Kept<'a> {
    pub state: &'a mut State,
    pub layouts: &'a mut Layouts,
    pub phrases: &'a mut Phrases,
}

impl Kept<'_> {
    pub fn here(&self) -> Here {
        Here {
            settings: self.state.settings.clone(),
            settings_file: self.state.file().map(Path::to_owned),
            settings_unsaved: self.state.save_failed,
            learning: self.layouts.learning.clone(),
            learning_unsaved: self.layouts.save_failed,
            phrases: self.phrases.has_file().then(|| self.phrases.log.clone()),
            translations: None,
        }
    }

    pub fn put(&mut self, here: Here) {
        self.state.settings = here.settings;
        self.state.save_failed = here.settings_unsaved;
        self.layouts.learning = here.learning;
        self.layouts.save_failed = here.learning_unsaved;
        self.layouts.tell_anew();
        if let Some(log) = here.phrases {
            self.phrases.log = log;
        }
    }
}

/// The file a system's window is open for.
#[derive(Clone, Copy)]
enum Pick {
    SaveBackup,
    OpenBackup,
    SaveReport,
}

impl General {
    pub fn busy_for_update(&self) -> bool {
        self.busy || self.question.is_some()
    }

    pub fn new(dir: Option<PathBuf>) -> General {
        General {
            dir,
            ..General::default()
        }
    }

    /// None: something begun before has not ended.
    fn begin(&mut self) -> Option<u64> {
        if self.busy {
            return None;
        }
        self.busy = true;
        self.turn += 1;
        Some(self.turn)
    }

    /// False: nobody waits for it any more.
    fn end(&mut self, turn: u64) -> bool {
        let waited = self.waits(turn);
        if waited {
            self.busy = false;
            self.reading = false;
        }
        waited
    }

    fn waits(&self, turn: u64) -> bool {
        self.busy && turn == self.turn
    }

    /// A file is picked: what was told of earlier ones is past.
    fn forget(&mut self) {
        self.question = None;
        self.backup = None;
        self.reset = None;
        self.report = None;
    }

    fn read(&mut self, turn: u64, read: Result<Backup, BackupError>) {
        if !self.end(turn) {
            return;
        }
        self.forget();
        match read {
            Ok(backup) => self.question = Some(Question::Restore(Box::new(backup))),
            Err(why) => self.backup = Some(BackupTold::Failed(Failed::Read(why))),
        }
    }

    fn backup_saved(&mut self, file: PathBuf, saved: Option<io::Result<()>>) {
        let saved = saved.unwrap_or(Err(io::ErrorKind::Other.into()));
        if let Err(e) = &saved {
            tyts_core::log!("the backup is not saved: {}", e.kind());
        }
        self.forget();
        self.backup = Some(match saved {
            Ok(()) => BackupTold::Saved(file),
            Err(e) if e.kind() == io::ErrorKind::FileTooLarge => {
                BackupTold::Failed(Failed::TooLarge)
            }
            Err(_) => BackupTold::Failed(Failed::Save),
        });
    }

    fn report_saved(&mut self, file: PathBuf, saved: Option<io::Result<()>>) {
        let saved = saved.unwrap_or(Err(io::ErrorKind::Other.into()));
        if let Err(e) = &saved {
            tyts_core::log!("the report is not saved: {}", e.kind());
        }
        self.forget();
        self.report = Some(match saved {
            Ok(()) => ReportTold::Saved(file),
            Err(_) => ReportTold::Failed,
        });
    }

    /// What came of a yes. `earlier`: where the settings of before are.
    fn replaced(&mut self, going: Going, came: Came, earlier: PathBuf) {
        self.forget();
        if going == Going::Reset {
            self.reset = Some(match came {
                Came::Done(_) => ResetTold::Done,
                Came::NotKept => ResetTold::NotKept,
                Came::NotReplaced => ResetTold::NotReplaced,
                Came::Partly => ResetTold::Partly(earlier),
            });
        } else {
            self.backup = Some(match came {
                Came::Done(added) => BackupTold::Restored(added),
                Came::NotKept => BackupTold::Failed(Failed::NotKept),
                Came::NotReplaced => BackupTold::Failed(Failed::NotReplaced),
                Came::Partly => BackupTold::Partly(earlier),
            });
        }
    }

    /// Nobody waits for the system's window or for what is read any more. What is written goes on.
    fn leave(&mut self) {
        self.turn += 1;
        self.busy = false;
        self.reading = false;
        self.forget();
    }

    pub fn open(&mut self, ui: &AppWindow) {
        ui.global::<GeneralView>()
            .set_message(std::mem::take(&mut self.message));
    }

    /// The window closes: only what the person wrote stays.
    pub fn close(&mut self, ui: &AppWindow) {
        self.message = ui.global::<GeneralView>().get_message();
        self.login.forget();
        self.leave();
    }
}

/// The bytes of a backup. An error: there is too much, or no place the phrases are in.
fn backup_of(here: &Here) -> io::Result<Vec<u8>> {
    let (Some(phrases), Some(translations)) = (&here.phrases, &here.translations) else {
        return Err(io::ErrorKind::NotFound.into());
    };
    let parts = BackupParts {
        settings: &here.settings,
        learned: here.learning.for_backup(),
        phrases,
        translations,
    };
    make_backup(parts, VERSION, Timestamp::now())
}

fn write_report(
    message: &str,
    settings: &Settings,
    status: &[String],
    about: AboutSystem,
    dir: &Path,
    out: &Path,
) -> io::Result<()> {
    let facts = Facts {
        version: VERSION.into(),
        system: about.system,
        arch: std::env::consts::ARCH.into(),
    };
    let names = Names {
        you: about.you,
        computer: about.computer,
    };
    let report = Report {
        message,
        facts: &facts,
        status,
        settings,
        names: &names,
        at: &Zoned::now(),
    };
    make_report(&report, dir, out)
}

/// How the file manager is asked to show a file, or to open a folder.
fn show_command(path: &Path) -> Option<Command> {
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("/usr/bin/open");
        if !path.is_dir() {
            command.arg("-R");
        }
        command.arg(path);
        Some(command)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command =
            Command::new(Path::new(&std::env::var_os("SystemRoot")?).join("explorer.exe"));
        if path.is_dir() {
            command.arg(path);
        } else {
            // It takes the quotes only here, and no file's name has one.
            let mut select = std::ffi::OsString::from("/select,\"");
            select.push(path);
            select.push("\"");
            command.raw_arg(select);
        }
        Some(command)
    }
}

/// Explorer says it failed even when it did not, so nobody is told.
pub fn show_in_folder(path: PathBuf) {
    thread::spawn(move || {
        if let Some(Err(e)) = show_command(&path).map(|mut command| command.status()) {
            tyts_core::log!("the folder is not shown: {}", e.kind());
        }
    });
}

/// Opens the system's window over Tyts's and tells the file picked: one to be made, called `name`
/// at first, or without a name one that is there. It waits for nobody: the keys and the badge go on
/// meanwhile.
pub fn pick(
    ui: &AppWindow,
    kind: String,
    ending: &str,
    name: Option<String>,
    done: impl FnOnce(Option<PathBuf>) + 'static,
) {
    let dialog = rfd::AsyncFileDialog::new().add_filter(kind, &[ending]);
    let made = name.is_some();
    let dialog = match name {
        Some(name) => dialog.set_file_name(name),
        None => dialog,
    };
    let window = ui.window();
    let Some(dialog) = window.with_winit_window(|w| dialog.set_parent(w)) else {
        return done(None);
    };
    let opened = slint::spawn_local(async move {
        let file = if made {
            dialog.save_file().await
        } else {
            dialog.pick_file().await
        };
        done(file.map(|file| file.path().to_owned()));
    });
    // Only without a loop, and then Tyts ends.
    drop(opened);
}

impl App {
    pub fn general_asked(&mut self, wish: GeneralWish, message: String) {
        match wish {
            GeneralWish::AtLogin => self.general.login.press(),
            GeneralWish::AutoUpdates => self.when_free(|app| {
                app.state.change(|s| s.auto_updates = !s.auto_updates);
                app.show();
            }),
            GeneralWish::CheckUpdates => self.check_updates(false),
            GeneralWish::InstallUpdate => self.install_update(),
            GeneralWish::Later => self.general.updates.dismiss(),
            GeneralWish::SaveBackup => self.pick(Pick::SaveBackup, message),
            GeneralWish::OpenBackup => self.pick(Pick::OpenBackup, message),
            GeneralWish::SaveReport => self.pick(Pick::SaveReport, message),
            GeneralWish::ShowReport => {
                if let Some(ReportTold::Saved(file)) = &self.general.report {
                    show_in_folder(file.clone());
                }
            }
            GeneralWish::ShowFolder => {
                if let Some(dir) = &self.general.dir {
                    show_in_folder(dir.clone());
                }
            }
            // What is being read may ask something itself.
            GeneralWish::AskReset if self.general.busy || self.jobs.going.is_some() => {}
            GeneralWish::AskReset => {
                self.general.forget();
                self.general.question = Some(Question::Reset);
            }
            GeneralWish::Cancel => self.general.question = None,
            GeneralWish::Agree => self.agree(),
        }
        self.show();
    }

    pub fn login_told(&mut self, number: u64, told: Told) {
        if self.general.login.told(number, told) {
            self.show();
        }
    }

    /// Everything that goes by the settings will go by the new ones.
    fn agree(&mut self) {
        if self.general.busy || self.jobs.going.is_some() {
            return;
        }
        let (going, with) = match self.general.question.take() {
            None => return,
            Some(Question::Restore(backup)) => (Going::Restore, With::Backup(backup)),
            Some(Question::Reset) => (Going::Reset, With::Reset),
        };
        self.general.forget();
        // The keys may be others: none could end the phrase.
        let does = self.state.dictation.finish();
        self.perform(does);
        self.state.give_up_recording();
        self.state.taken = None;
        self.words_full = false;
        self.layouts.kept_there = false;
        let mut here = self.kept().here();
        let lent = self.disk.lend_out();
        self.start_job(
            going,
            true,
            move || {
                lent.with(|log| {
                    let was = log.clone();
                    here.translations = Some(log);
                    let (mut here, came) = replace(with, here);
                    (here.translations.take().unwrap_or(was), (here, came))
                })
            },
            move |app, replaced| {
                // It breaks nowhere but where nothing is written.
                let came = replaced
                    .flatten()
                    .map_or(Came::NotReplaced, |(here, came)| {
                        app.kept().put(here);
                        came
                    });
                let earlier = app.state.earlier().unwrap_or_default();
                app.general.replaced(going, came, earlier);
                if let Some(ui) = &app.window {
                    window::dress(ui, app.state.settings.theme);
                }
            },
        );
    }

    pub fn kept(&mut self) -> Kept<'_> {
        Kept {
            state: &mut self.state,
            layouts: &mut self.layouts,
            phrases: &mut self.phrases,
        }
    }

    fn pick(&mut self, what: Pick, message: String) {
        let Some(ui) = &self.window else { return };
        if self.jobs.going.is_some() {
            return;
        }
        let Some(turn) = self.general.begin() else {
            return;
        };
        let backup = say("backup.file", self.state.settings.ui_language);
        let (kind, ending, name) = match what {
            Pick::SaveBackup => (backup, "json", Some(backup_name(&Zoned::now()))),
            Pick::OpenBackup => (backup, "json", None),
            Pick::SaveReport => ("ZIP".into(), "zip", Some(report_name(&Zoned::now()))),
        };
        pick(ui, kind, ending, name, move |file| {
            later(move |app| app.picked_file(turn, what, file, message));
        });
    }

    fn picked_file(&mut self, turn: u64, what: Pick, file: Option<PathBuf>, message: String) {
        let Some(file) = file else {
            self.general.end(turn);
            return;
        };
        if !self.general.waits(turn) {
            return;
        }
        // The disk may be slow, and Windows may ask the network for the person's name.
        match what {
            Pick::SaveBackup => {
                self.general.end(turn);
                self.save_backup(file);
            }
            Pick::OpenBackup => {
                self.general.reading = true;
                thread::spawn(move || {
                    let read = read_backup(&file);
                    later(move |app| {
                        app.general.read(turn, read);
                        app.show();
                    });
                });
            }
            Pick::SaveReport => {
                let settings = self.state.settings.clone();
                let status = self.status();
                // No system opens such a folder: then the report says that there is no log.
                let dir = self.general.dir.clone().unwrap_or("\0".into());
                self.general.end(turn);
                let out = file.clone();
                self.start_job(
                    Going::Report,
                    false,
                    move || {
                        let about = about_system();
                        write_report(&message, &settings, &status, about, &dir, &out)
                    },
                    |app, saved| app.general.report_saved(file, saved),
                );
            }
        }
        self.show();
    }

    pub fn save_backup(&mut self, file: PathBuf) {
        let mut here = self.kept().here();
        let translations = self.disk.copy();
        let out = file.clone();
        self.start_job(
            Going::Backup,
            false,
            move || {
                here.translations = translations.recv().ok();
                backup_of(&here).and_then(|bytes| write_picked(&out, &bytes))
            },
            |app, saved| app.general.backup_saved(file, saved),
        );
    }

    /// For the report, so in English.
    fn status(&self) -> Vec<String> {
        let there = |dir: Option<PathBuf>| if dir.is_some() { "there" } else { "missing" };
        let problem = |problem: &Option<Problem>| match problem {
            None => "read",
            Some(Problem::Broken { .. }) => "broken, begun anew",
            Some(Problem::Unreadable) => "could not be read",
        };
        vec![
            format!("Keys: {:?}", self.keys.hearing()),
            format!("Microphone: {:?}", access(Permission::Microphone)),
            format!("Fixing of layouts: {:?}", self.layouts.fixing),
            format!("Speech models: {}", there(models::models_dir())),
            format!("Word lists: {}", there(models::lists_dir())),
            format!("Settings: {}", problem(&self.state.problem)),
            format!("What was learned: {}", problem(&self.layouts.problem)),
            format!("Layouts of the system: {}", self.layouts.keyboards.len()),
            format!("Paused: {}", self.state.paused),
            format!("Old Tyts runs: {}", old::running()),
        ]
    }
}

pub fn listen(ui: &AppWindow, ask: impl Fn(Asked) + 'static) {
    ui.global::<GeneralView>()
        .on_asked(move |wish, message| ask(Asked::General(wish, message.into())));
}

pub fn show(ui: &AppWindow, view: &View) {
    let page = ui.global::<GeneralView>();
    let general = view.general;
    let lang = view.state.settings.ui_language;
    let going = view.going.or(general.reading.then_some(Going::Restore));
    page.set_going(match going {
        None | Some(Going::Again) => GeneralGoing::Nothing,
        Some(Going::Backup) => GeneralGoing::Backup,
        Some(Going::Restore) => GeneralGoing::Restore,
        Some(Going::Reset) => GeneralGoing::Reset,
        Some(Going::Report) => GeneralGoing::Report,
    });
    page.set_waits(general.busy || going.is_some());
    let login = general.login.row();
    page.set_at_login(login.on);
    page.set_login_known(login.known);
    page.set_login_waits(login.waits);
    page.set_login_about(match login.about {
        "" => "".into(),
        about => say(about, lang).into(),
    });
    page.set_login_wrong(if login.failed {
        say("settings.atLoginFailed", lang).into()
    } else {
        "".into()
    });
    page.set_has_folder(general.dir.is_some());
    page.set_version(fill(&say("about.version", lang), VERSION).into());
    page.set_auto_updates(view.state.settings.auto_updates);
    general.updates.show(&page, lang);
    let (asks, holds) = match &general.question {
        None => (GeneralAsks::Nothing, String::new()),
        Some(Question::Reset) => (GeneralAsks::Reset, String::new()),
        Some(Question::Restore(backup)) => {
            let holds = counts(&say("backup.holds", lang), backup.holds());
            (GeneralAsks::Restore, holds)
        }
    };
    page.set_holds(holds.into());
    page.set_asks(asks);

    let saved = |phrase: String, file: &Path| {
        let name = file.file_name().unwrap_or(file.as_os_str());
        fill(&phrase, &name.to_string_lossy())
    };
    let none = String::new;
    let (done, wrong) = match &general.backup {
        None => (none(), none()),
        Some(BackupTold::Saved(file)) => (saved(say("backup.saved", lang), file), none()),
        Some(BackupTold::Restored(added)) => {
            (counts(&say("backup.restored", lang), *added), none())
        }
        Some(BackupTold::Partly(earlier)) => (none(), partly(earlier, lang)),
        Some(BackupTold::Failed(why)) => (none(), why_not(*why, lang)),
    };
    page.set_backup_done(done.into());
    page.set_backup_wrong(wrong.into());

    let (done, wrong) = match &general.reset {
        None => (none(), none()),
        Some(ResetTold::Done) => (say("reset.done", lang), none()),
        Some(ResetTold::NotKept) => (none(), say("settings.notKept", lang)),
        Some(ResetTold::NotReplaced) => (none(), say("settings.notReplaced", lang)),
        Some(ResetTold::Partly(earlier)) => (none(), partly(earlier, lang)),
    };
    page.set_reset_done(done.into());
    page.set_reset_wrong(wrong.into());

    let (done, wrong) = match &general.report {
        None => (none(), none()),
        Some(ReportTold::Saved(file)) => (saved(say("report.saved", lang), file), none()),
        Some(ReportTold::Failed) => (none(), say("report.failed", lang)),
    };
    page.set_report_done(done.into());
    page.set_report_wrong(wrong.into());
}

fn partly(earlier: &Path, lang: Lang) -> String {
    fill(
        &say("settings.partly", lang),
        &earlier.display().to_string(),
    )
}

fn why_not(why: Failed, lang: Lang) -> String {
    match why {
        Failed::Save => say("backup.saveFailed", lang),
        Failed::TooLarge => say("backup.tooLarge", lang),
        Failed::NotKept => say("settings.notKept", lang),
        Failed::NotReplaced => say("settings.notReplaced", lang),
        Failed::Read(BackupError::Unreadable) => say("backup.unreadable", lang),
        Failed::Read(BackupError::Broken) => say("backup.broken", lang),
        Failed::Read(BackupError::NotBackup) => say("backup.notBackup", lang),
        Failed::Read(BackupError::Newer) => say("backup.newer", lang),
    }
}

fn counts(phrase: &str, holds: BackupHolds) -> String {
    phrase
        .replace("{learned}", &holds.learned.to_string())
        .replace("{phrases}", &holds.phrases.to_string())
        .replace("{translations}", &holds.translations.to_string())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;
    use std::rc::Rc;

    use serde_json::json;
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    use slint::{LogicalPosition, Rgba8Pixel, SharedPixelBuffer};
    use tempfile::TempDir;
    use tyts_core::{Theme, TranslationLog};
    use tyts_layout::LearnedList;
    use tyts_platform::{Access, AtLogin};

    use crate::Page;
    use crate::calls::{CallsPage, play::no_player};
    use crate::keys::Hearing;
    use crate::login::tests::{by_hand, known, says};
    use crate::login::{Told, Want};
    use crate::window::{create, draw_to_memory, save_picture, size_in_memory};

    /// One Tyts's folder and what is in it, all invented.
    struct Tyts {
        dir: TempDir,
        state: State,
        layouts: Layouts,
        phrases: Phrases,
        translations: Option<TranslationLog>,
        going: Option<Going>,
        general: General,
        calls: CallsPage,
        translation: crate::translate::Hands,
    }

    impl Tyts {
        fn new() -> Tyts {
            Tyts::at(tempfile::tempdir().unwrap())
        }

        fn at(dir: TempDir) -> Tyts {
            let file = |name| dir.path().join(name);
            Tyts {
                state: State::load(Some(&file("settings.json"))),
                layouts: Layouts::load(Some(dir.path())),
                phrases: Phrases::new(Some(&file("dictation.json"))),
                translations: Some(TranslationLog::load(&file("translations.json"))),
                going: None,
                general: General::new(Some(dir.path().into())),
                calls: CallsPage::new(no_player),
                translation: crate::translate::Hands::with("no models here".into()),
                dir,
            }
        }

        /// With something of every kind.
        fn full() -> Tyts {
            let mut tyts = Tyts::new();
            tyts.state.change(|s| {
                s.dictate_key = "F9".into();
                s.ui_language = Lang::Uk;
                s.languages = vec!["uk".into()];
                s.native = "uk".into();
                s.vocabulary = vec!["Heron (hiron)".into()];
                s.auto_fix = !s.auto_fix;
            });
            let words = json!({ "alwaysFix": [{ "word": "xfgkz", "lang": "uk" }] });
            let words = words.as_object().unwrap().clone();
            assert_eq!(tyts.layouts.learning.add_backup(words), 1);
            tyts.layouts.save();
            let log = &mut tyts.phrases.log;
            log.add("the heron waits".into(), None).unwrap();
            log.add("the fog lifts".into(), None).unwrap();
            let translations = tyts.translations.as_mut().unwrap();
            translations.add("en", "uk", "heron", "чапля").unwrap();
            tyts
        }

        fn kept(&mut self) -> Kept<'_> {
            Kept {
                state: &mut self.state,
                layouts: &mut self.layouts,
                phrases: &mut self.phrases,
            }
        }

        fn here(&mut self) -> Here {
            let mut here = self.kept().here();
            here.translations = self.translations.clone();
            here
        }

        fn backup(&mut self) -> PathBuf {
            let file = self.dir.path().join("backup.json");
            fs::write(&file, backup_of(&self.here()).unwrap()).unwrap();
            file
        }

        /// As after the system's window.
        fn pick(&mut self, file: &Path) {
            let turn = self.general.begin().unwrap();
            self.general.read(turn, read_backup(file));
        }

        /// The person says yes, and it is done at once. True: something is replaced.
        fn agree(&mut self) -> bool {
            let (going, with) = match self.general.question.take() {
                None => return false,
                Some(Question::Restore(backup)) => (Going::Restore, With::Backup(backup)),
                Some(Question::Reset) => (Going::Reset, With::Reset),
            };
            let (mut here, came) = replace(with, self.here());
            self.translations = here.translations.take();
            self.kept().put(here);
            let earlier = self.state.earlier().unwrap();
            self.general.replaced(going, came, earlier);
            matches!(came, Came::Done(_))
        }

        fn view(&self) -> View<'_> {
            View {
                state: &self.state,
                hearing: Hearing::Works,
                old_tyts: false,
                phrases: &self.phrases,
                microphone: Access::Allowed,
                words_full: false,
                layouts: &self.layouts,
                translation: &self.translation,
                translations: &[],
                translations_not_saved: false,
                screen: Access::Allowed,
                copied: None,
                call_untold: false,
                general: &self.general,
                going: self.going,
                calls: &self.calls,
                quit_loses: false,
            }
        }

        /// The files of the settings, the phrases and the rest, as they are on the disk.
        fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
            let files = fs::read_dir(self.dir.path()).unwrap();
            let files = files.map(|f| f.unwrap().path()).filter(|f| f.is_file());
            let mut files: Vec<_> = files.map(|f| (f.clone(), fs::read(f).unwrap())).collect();
            files.sort();
            files
        }

        fn on_disk(&self, name: &str) -> String {
            fs::read_to_string(self.dir.path().join(name)).unwrap()
        }
    }

    pub fn ask_reset(general: &mut General) {
        general.question = Some(Question::Reset);
    }

    /// Of another computer, with two phrases and a translation.
    pub fn ask_restore(general: &mut General) {
        let backup = read_backup(Tyts::full().backup_kept().path()).ok().unwrap();
        general.question = Some(Question::Restore(Box::new(backup)));
    }

    pub fn has_told(general: &General) -> bool {
        general.backup.is_some()
    }

    #[test]
    fn a_backup_goes_to_another_computer_whole() {
        let file = Tyts::full().backup_kept();
        let mut other = Tyts::new();
        other.pick(file.path());
        let Some(Question::Restore(backup)) = &other.general.question else {
            panic!("no question");
        };
        let holds = backup.holds();
        assert_eq!(
            (holds.learned, holds.phrases, holds.translations),
            (1, 2, 1)
        );
        assert!(other.agree());

        assert_eq!(
            other.general.backup,
            Some(BackupTold::Restored(BackupHolds {
                learned: 1,
                phrases: 2,
                translations: 1,
            }))
        );
        assert!(other.general.question.is_none());
        // Where the keys, the badge, the layouts and the recognition take them from.
        let settings = &other.state.settings;
        assert_eq!(settings.dictate_key, "F9");
        assert_ne!(settings.auto_fix, Settings::default().auto_fix);
        assert_eq!(settings.vocabulary, ["Heron (hiron)"]);
        assert_eq!(other.state.languages(), [Lang::Uk]);
        // And after the next start.
        let again = Tyts::at(other.dir);
        assert_eq!(again.state.settings, other.state.settings);
        assert_eq!(again.phrases.list().len(), 2);
        assert_eq!(again.translations.unwrap().list().len(), 1);
        let learned = again.layouts.learning.list(LearnedList::AlwaysFix);
        assert_eq!(learned.len(), 1);
    }

    impl Tyts {
        /// A backup that outlives the Tyts it is of.
        fn backup_kept(mut self) -> tempfile::NamedTempFile {
            let file = tempfile::NamedTempFile::new().unwrap();
            fs::copy(self.backup(), file.path()).unwrap();
            file
        }
    }

    #[test]
    fn the_settings_of_before_are_put_aside_first() {
        let file = Tyts::full().backup_kept();
        let mut other = Tyts::new();
        other.state.change(|s| s.dictate_key = "F7".into());
        let before = other.on_disk("settings.json");
        other.pick(file.path());
        assert!(other.agree());
        assert_eq!(other.on_disk("settings.json.earlier"), before);
        assert!(other.on_disk("settings.json").contains("\"F9\""));
    }

    #[test]
    fn no_restores_nothing() {
        let file = Tyts::full().backup_kept();
        let mut other = Tyts::full();
        let (before, settings) = (other.files(), other.state.settings.clone());
        other.pick(file.path());
        other.general.question = None;
        assert!(!other.agree(), "nothing is asked");
        assert!(other.files() == before);
        assert_eq!(other.state.settings, settings);
    }

    /// Neither the settings nor the lists change while the settings are not put aside.
    #[test]
    fn with_nowhere_to_put_the_settings_nothing_changes() {
        let file = Tyts::full().backup_kept();
        let mut other = Tyts::new();
        other.state.change(|s| s.dictate_key = "F7".into());
        // A folder with something in it stands in the way.
        let way = other.dir.path().join("settings.json.earlier");
        fs::create_dir_all(way.join("full")).unwrap();
        let (before, settings) = (other.files(), other.state.settings.clone());
        other.pick(file.path());
        assert!(!other.agree());
        let not_kept = Some(BackupTold::Failed(Failed::NotKept));
        assert_eq!(other.general.backup, not_kept);

        other.general.question = Some(Question::Reset);
        assert!(!other.agree());
        assert_eq!(other.general.reset, Some(ResetTold::NotKept));
        assert!(other.files() == before);
        assert_eq!(other.state.settings, settings);
        assert_eq!(other.phrases.list().len(), 0);
        assert!(other.translations.as_ref().unwrap().list().is_empty());
        assert!(
            other
                .layouts
                .learning
                .list(LearnedList::AlwaysFix)
                .is_empty()
        );
    }

    #[test]
    fn settings_that_could_not_be_read_are_never_replaced() {
        let file = Tyts::full().backup_kept();
        let mut other = Tyts::full();
        other.state.problem = Some(Problem::Unreadable);
        let before = other.files();
        other.pick(file.path());
        assert!(!other.agree());
        other.general.question = Some(Question::Reset);
        assert!(!other.agree());
        assert!(other.files() == before);
        assert_eq!(other.state.settings.dictate_key, "F9");
    }

    #[test]
    fn a_wrong_file_says_what_it_is_and_asks_nothing() {
        let mut tyts = Tyts::new();
        let file = tyts.dir.path().join("picked.json");
        let newer = json!({ "kind": "tyts-rs-backup", "format": 99 }).to_string();
        for (text, why) in [
            ("{\"kind\": \"tyts-rs-ba", BackupError::Broken),
            ("[1, 2]", BackupError::NotBackup),
            (&newer, BackupError::Newer),
        ] {
            fs::write(&file, text).unwrap();
            tyts.pick(&file);
            assert!(tyts.general.question.is_none());
            let told = Some(BackupTold::Failed(Failed::Read(why)));
            assert_eq!(tyts.general.backup, told);
        }
        tyts.pick(&tyts.dir.path().join("none.json"));
        let told = Some(BackupTold::Failed(Failed::Read(BackupError::Unreadable)));
        assert_eq!(tyts.general.backup, told);
    }

    #[test]
    fn a_reset_leaves_the_words_and_the_languages() {
        let mut tyts = Tyts::full();
        tyts.state.change(|s| s.call_key = "F8".into());
        let before = tyts.on_disk("settings.json");
        tyts.general.question = Some(Question::Reset);
        assert!(tyts.agree());
        assert_eq!(tyts.general.reset, Some(ResetTold::Done));
        assert_eq!(tyts.state.settings.call_key, Settings::default().call_key);
        let settings = &tyts.state.settings;
        assert_eq!(settings.dictate_key, Settings::default().dictate_key);
        assert_eq!(settings.auto_fix, Settings::default().auto_fix);
        assert_eq!(settings.ui_language, Lang::Uk);
        assert_eq!(settings.vocabulary, ["Heron (hiron)"]);
        assert_eq!(tyts.phrases.list().len(), 2);
        assert_eq!(tyts.on_disk("settings.json.earlier"), before);
        assert!(!tyts.on_disk("settings.json").contains("\"F9\""));
    }

    #[test]
    fn without_a_folder_there_is_no_backup() {
        let mut tyts = Tyts::full();
        tyts.phrases = Phrases::new(None);
        assert!(backup_of(&tyts.here()).is_err());
    }

    #[test]
    fn one_thing_at_a_time_and_nothing_read_after_the_window_is_closed() {
        let mut general = General::default();
        let turn = general.begin().unwrap();
        assert_eq!(general.begin(), None);
        general.backup_saved("a.json".into(), Some(Ok(())));
        assert_eq!(general.backup, Some(BackupTold::Saved("a.json".into())));
        // The system's window is closed with nothing picked: what was told stays.
        assert!(general.end(turn));
        assert!(general.backup.is_some());

        let turn = general.begin().unwrap();
        general.leave();
        assert_eq!(general.backup, None);
        let next = general.begin().unwrap();
        general.read(turn, Err(BackupError::Broken));
        assert_eq!(general.backup, None);
        assert!(general.end(next), "the late one ends nothing");
    }

    #[test]
    fn a_failure_is_told_by_its_kind() {
        let mut general = General::default();
        for (kind, why) in [
            (io::ErrorKind::FileTooLarge, Failed::TooLarge),
            (io::ErrorKind::PermissionDenied, Failed::Save),
        ] {
            general.backup_saved("a.json".into(), Some(Err(kind.into())));
            assert_eq!(general.backup, Some(BackupTold::Failed(why)));
        }
        // None: the work broke.
        general.report_saved("a.zip".into(), None);
        assert_eq!(general.report, Some(ReportTold::Failed));
    }

    fn invented() -> AboutSystem {
        AboutSystem {
            you: vec!["olena".into()],
            computer: vec!["Olena-PC".into()],
            system: "macOS 15.2".into(),
        }
    }

    #[test]
    fn a_report_has_the_persons_words_and_the_log_has_none() {
        let tyts = Tyts::full();
        let dir = tyts.dir.path();
        tyts_core::start_log(dir);
        tyts_core::log!("the folder of olena on Olena-PC");
        let wrote = "The heron did not fly.\nThen the fog came.";
        let status = ["Microphone: Allowed".to_owned()];
        let settings = &tyts.state.settings;
        let out = dir.join("report.zip");
        write_report(wrote, settings, &status, invented(), dir, &out).unwrap();
        // The zip is not packed.
        let report = String::from_utf8_lossy(&fs::read(&out).unwrap()).into_owned();
        for there in [
            wrote,
            "macOS 15.2",
            "Microphone: Allowed",
            VERSION,
            "the folder of",
        ] {
            assert!(report.contains(there), "{there}");
        }
        for not in [
            "olena",
            "Olena-PC",
            "hiron",
            "xfgkz",
            "heron waits",
            "чапля",
        ] {
            assert!(!report.contains(not), "{not}");
        }

        let nowhere = dir.join("report.zip").join("below.zip");
        write_report(wrote, settings, &status, invented(), dir, &nowhere).unwrap_err();
        let mut general = General::default();
        general.report_saved(nowhere, Some(Err(io::ErrorKind::NotADirectory.into())));
        tyts_core::flush_log();
        let log = tyts.on_disk("tyts.log");
        assert!(log.contains("report"), "the failure is there");
        for not in ["did not fly", "fog", "below.zip", "heron"] {
            assert!(!log.contains(not), "{not}");
        }
    }

    #[test]
    fn a_file_is_shown_in_its_folder_and_a_folder_is_opened() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Tyts report, a b.zip");
        fs::write(&file, "").unwrap();
        let args = |path: &Path| {
            let command = show_command(path).unwrap();
            let args = command.get_args().map(|a| a.to_owned());
            args.collect::<Vec<_>>()
        };
        assert_eq!(args(dir.path()), [dir.path().as_os_str()]);
        #[cfg(target_os = "macos")]
        assert_eq!(args(&file), ["-R".as_ref(), file.as_os_str()]);
        #[cfg(windows)]
        assert_eq!(
            args(&file),
            [std::ffi::OsString::from(format!(
                "/select,\"{}\"",
                file.display()
            ))]
        );
    }

    /// The window drawn to memory, on the page.
    struct Desk {
        ui: AppWindow,
        asked: Rc<RefCell<Vec<Asked>>>,
    }

    impl Desk {
        fn new(tyts: &Tyts, width: u32, height: u32) -> Desk {
            draw_to_memory();
            let asked = Rc::new(RefCell::new(Vec::new()));
            let asks = asked.clone();
            let ui = create(move |a| asks.borrow_mut().push(a)).unwrap();
            size_in_memory(ui.window(), width, height);
            ui.window()
                .dispatch_event(WindowEvent::WindowActiveChanged(true));
            ui.show().unwrap();
            let desk = Desk { ui, asked };
            desk.show(tyts);
            desk
        }

        fn show(&self, tyts: &Tyts) {
            window::show(&self.ui, &tyts.view());
            slint::platform::update_timers_and_animations();
        }

        fn picture(&self, tyts: &Tyts) -> SharedPixelBuffer<Rgba8Pixel> {
            self.show(tyts);
            self.ui.window().take_snapshot().unwrap()
        }

        fn page(&self) -> GeneralView<'_> {
            self.ui.global::<GeneralView>()
        }

        fn press(&self, key: impl Into<SharedString>) {
            let text = key.into();
            let window = self.ui.window();
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
        }

        fn wishes(&self) -> Vec<GeneralWish> {
            let wish = |asked| match asked {
                Asked::General(wish, _) => Some(wish),
                _ => None,
            };
            self.asked.take().into_iter().filter_map(wish).collect()
        }

        /// What Tab and Enter ask for all over the page, each once.
        fn by_keyboard(&self) -> Vec<GeneralWish> {
            let mut all = Vec::new();
            for _ in 0..24 {
                self.press(Key::Tab);
                self.press(Key::Return);
                // The list of languages, when that opened it.
                self.press(Key::Escape);
                self.ui.set_page(Page::General);
                for wish in self.wishes() {
                    if !all.contains(&wish) {
                        all.push(wish);
                    }
                }
            }
            // From wherever the keyboard was: the order of reading is the order of the wishes.
            all.sort_by_key(|wish| *wish as i32);
            all
        }

        fn by_mouse(&self, height: u32) -> Vec<GeneralWish> {
            let mut all = Vec::new();
            for y in (270..height).step_by(12) {
                for x in (230..860).step_by(24) {
                    let position = LogicalPosition::new(x as f32, y as f32);
                    let button = PointerEventButton::Left;
                    let window = self.ui.window();
                    window.dispatch_event(WindowEvent::PointerMoved { position });
                    window.dispatch_event(WindowEvent::PointerPressed { position, button });
                    window.dispatch_event(WindowEvent::PointerReleased { position, button });
                    for wish in self.wishes() {
                        if !all.contains(&wish) {
                            all.push(wish);
                        }
                    }
                }
            }
            all
        }
    }

    #[test]
    fn everything_on_the_page_works_by_the_mouse_and_by_the_keyboard() {
        use GeneralWish::*;
        let mut tyts = Tyts::full();
        let height = 1700;
        let desk = Desk::new(&tyts, 860, height);
        let usual = [
            AutoUpdates,
            CheckUpdates,
            SaveBackup,
            OpenBackup,
            AskReset,
            SaveReport,
            ShowFolder,
        ];
        assert_eq!(desk.by_mouse(height), usual);
        assert_eq!(desk.by_keyboard(), usual);

        tyts.general.question = Some(Question::Reset);
        tyts.general.report = Some(ReportTold::Saved("a.zip".into()));
        desk.show(&tyts);
        let asked = [
            AutoUpdates,
            CheckUpdates,
            SaveBackup,
            OpenBackup,
            AskReset,
            Agree,
            Cancel,
            SaveReport,
            ShowReport,
            ShowFolder,
        ];
        assert_eq!(desk.by_mouse(height), asked);
        assert_eq!(desk.by_keyboard(), asked);
    }

    #[test]
    fn an_update_names_the_version_and_size_and_can_be_postponed() {
        let mut tyts = Tyts::full();
        crate::updates::tests::offer(&mut tyts.general.updates);
        let desk = Desk::new(&tyts, 860, 1700);
        for lang in Lang::ALL {
            tyts.state.settings.ui_language = lang;
            desk.show(&tyts);
            let status = desk.page().get_update_status();
            assert!(status.contains("1.2.3") && status.contains("51"));
            for wish in [GeneralWish::InstallUpdate, GeneralWish::Later] {
                assert!(desk.by_keyboard().contains(&wish));
                assert!(desk.by_mouse(1700).contains(&wish));
            }
        }
    }

    #[test]
    fn the_switch_of_the_login_works_only_when_it_can() {
        let mut tyts = Tyts::full();
        let height = 1700;
        let desk = Desk::new(&tyts, 860, height);
        let at_login = GeneralWish::AtLogin;
        // Not known yet.
        assert!(!desk.by_mouse(height).contains(&at_login));
        assert!(!desk.by_keyboard().contains(&at_login));
        for (state, windows, works) in [
            (Some(AtLogin::Off), false, true),
            (Some(AtLogin::On), false, true),
            (Some(AtLogin::Blocked), true, true),
            (Some(AtLogin::Blocked), false, false),
            (None, false, false),
        ] {
            tyts.general.login = known(state, windows);
            desk.show(&tyts);
            let page = desk.page();
            assert_eq!(page.get_at_login(), state == Some(AtLogin::On));
            assert_eq!(
                page.get_login_about() != "",
                !matches!(state, Some(AtLogin::On | AtLogin::Off))
            );
            assert_eq!(
                desk.by_mouse(height).contains(&at_login),
                works,
                "{state:?}"
            );
            assert_eq!(desk.by_keyboard().contains(&at_login), works, "{state:?}");
        }
    }

    #[test]
    fn the_page_shows_what_the_system_made_of_the_press() {
        let mut tyts = Tyts::full();
        tyts.state.settings.ui_language = Lang::En;
        let desk = Desk::new(&tyts, 860, 1700);
        let page = desk.page();
        let (login, asked) = by_hand();
        tyts.general.login = login;
        tyts.general.login.look();
        tyts.general.login.told(1, says(Some(AtLogin::Off)));
        tyts.general.login.press();
        assert_eq!(asked.take(), [(1, Want::Look), (2, Want::Turn(true))]);
        desk.show(&tyts);
        assert!(page.get_at_login() && page.get_login_waits());
        let state = Some(AtLogin::Off);
        tyts.general.login.told(2, Told { state, done: false });
        desk.show(&tyts);
        assert!(!page.get_at_login() && !page.get_login_waits());
        assert_eq!(
            page.get_login_wrong(),
            "The system did not let this be changed. Try again."
        );
        tyts.general.close(&desk.ui);
        desk.show(&tyts);
        assert_eq!(page.get_login_wrong(), "");
    }

    #[test]
    fn while_something_goes_on_nothing_begins_and_it_is_said() {
        use GeneralWish::*;
        let mut tyts = Tyts::full();
        tyts.state.settings.ui_language = Lang::En;
        let height = 1700;
        let desk = Desk::new(&tyts, 860, height);
        let quiet = desk.picture(&tyts);
        for going in [Going::Backup, Going::Restore, Going::Reset, Going::Report] {
            tyts.going = Some(going);
            desk.show(&tyts);
            assert_eq!(desk.by_mouse(height), [ShowFolder], "{going:?}");
            assert_eq!(desk.by_keyboard(), [ShowFolder], "{going:?}");
            assert!(desk.picture(&tyts).as_bytes() != quiet.as_bytes());
        }
        // A question asked before stays, but no yes is taken.
        tyts.going = None;
        tyts.general.question = Some(Question::Reset);
        tyts.general.busy = true;
        desk.show(&tyts);
        assert_eq!(desk.by_mouse(height), [Cancel, ShowFolder]);
    }

    /// The button pressed keeps the keyboard, so the person goes on from where they were.
    #[test]
    fn the_keyboard_stays_on_the_button_that_waits() {
        let mut tyts = Tyts::full();
        let desk = Desk::new(&tyts, 860, 1700);
        for _ in 0..12 {
            desk.press(Key::Tab);
        }
        desk.press(Key::Return);
        assert_eq!(desk.wishes(), [GeneralWish::SaveBackup]);
        tyts.going = Some(Going::Backup);
        desk.show(&tyts);
        desk.press(Key::Return);
        assert_eq!(desk.wishes(), []);
        tyts.going = None;
        desk.show(&tyts);
        desk.press(Key::Return);
        assert_eq!(desk.wishes(), [GeneralWish::SaveBackup]);
    }

    #[test]
    fn the_page_says_what_came_of_it() {
        let mut tyts = Tyts::full();
        let file = tyts.backup();
        let desk = Desk::new(&tyts, 860, 1700);
        let page = desk.page();
        assert_eq!(page.get_asks(), GeneralAsks::Nothing);
        assert!(page.get_version().contains(VERSION));

        tyts.state.settings.ui_language = Lang::En;
        tyts.pick(&file);
        desk.show(&tyts);
        assert_eq!(page.get_asks(), GeneralAsks::Restore);
        assert_eq!(
            page.get_holds(),
            "In it besides the settings: learned words 1, phrases 2, translations 1"
        );
        tyts.agree();
        tyts.state.settings.ui_language = Lang::En;
        desk.show(&tyts);
        assert_eq!(page.get_asks(), GeneralAsks::Nothing);
        assert_eq!(
            page.get_backup_done(),
            "Restored. Added: learned words 0, phrases 0, translations 0"
        );
        let earlier = PathBuf::from("/home/olena/settings.json.earlier");
        tyts.general.backup = Some(BackupTold::Partly(earlier.clone()));
        tyts.general.reset = Some(ResetTold::Partly(earlier));
        desk.show(&tyts);
        assert_eq!(page.get_backup_done(), "");
        for wrong in [page.get_backup_wrong(), page.get_reset_wrong()] {
            assert!(wrong.contains("/home/olena/settings.json.earlier"));
        }

        // The name is enough: the person has just picked the folder.
        tyts.general.backup = Some(BackupTold::Saved("/home/olena/my.json".into()));
        tyts.general.report = Some(ReportTold::Saved("/home/olena/my.zip".into()));
        desk.show(&tyts);
        assert_eq!(page.get_backup_done(), "Saved: my.json");
        assert_eq!(page.get_report_done(), "Saved: my.zip");
        assert_eq!(page.get_backup_wrong(), "");

        let mut told = Vec::new();
        for why in [
            Failed::Save,
            Failed::TooLarge,
            Failed::NotKept,
            Failed::NotReplaced,
            Failed::Read(BackupError::Unreadable),
            Failed::Read(BackupError::Broken),
            Failed::Read(BackupError::NotBackup),
            Failed::Read(BackupError::Newer),
        ] {
            tyts.general.backup = Some(BackupTold::Failed(why));
            desk.show(&tyts);
            assert_eq!(page.get_backup_done(), "");
            told.push(page.get_backup_wrong());
        }
        told.sort_unstable();
        told.dedup();
        assert_eq!(told.len(), 8);
    }

    /// The narrowest window is too low for the page: what is asked must come into sight.
    #[test]
    fn a_question_below_the_window_is_scrolled_to() {
        let mut tyts = Tyts::full();
        let desk = Desk::new(&tyts, 720, 440);
        let before = desk.picture(&tyts);
        tyts.general.question = Some(Question::Reset);
        let after = desk.picture(&tyts);
        assert!(before.as_bytes() != after.as_bytes());
    }

    #[test]
    fn what_is_written_outlives_the_window_and_goes_with_the_wish() {
        let mut tyts = Tyts::full();
        let desk = Desk::new(&tyts, 860, 1700);
        // After the pages, language and theme controls, updates and three file buttons.
        for _ in 0..15 {
            desk.press(Key::Tab);
        }
        desk.press("a");
        desk.press(Key::Return);
        desk.press("b");
        assert_eq!(desk.page().get_message(), "a\nb");
        desk.press(Key::Tab);
        desk.press(Key::Return);
        assert_eq!(
            desk.asked.take(),
            [Asked::General(GeneralWish::SaveReport, "a\nb".into())]
        );
        tyts.general.close(&desk.ui);
        desk.page().set_message("".into());
        tyts.general.open(&desk.ui);
        assert_eq!(desk.page().get_message(), "a\nb");
    }

    /// TYTS_SHOTS=<folder> cargo test -p tyts-app general_pictures -- --ignored
    #[test]
    #[ignore = "draws the page for a person to look at"]
    fn general_pictures() {
        let folder = PathBuf::from(std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>"));
        let mut tyts = Tyts::full();
        let file = tyts.backup();
        let desk = Desk::new(&tyts, 720, 1560);
        for lang in Lang::ALL {
            for (theme, name) in [(Theme::Light, "light"), (Theme::Dark, "dark")] {
                tyts.general = General::new(Some(tyts.dir.path().into()));
                tyts.state.settings.ui_language = lang;
                tyts.state.settings.theme = theme;
                let save = |tyts: &Tyts, what: &str| {
                    let file = format!("general-{what}-{name}-{}.png", lang.code());
                    save_picture(&desk.picture(tyts), &folder.join(file));
                };
                save(&tyts, "usual");
                for (state, windows, what) in [
                    (Some(AtLogin::On), false, "login-on"),
                    (Some(AtLogin::Blocked), false, "login-mac"),
                    (Some(AtLogin::Blocked), true, "login-windows"),
                    (None, false, "login-none"),
                ] {
                    tyts.general.login = known(state, windows);
                    save(&tyts, what);
                }
                tyts.general.login = known(Some(AtLogin::Off), false);
                tyts.general.login.press();
                let state = Some(AtLogin::Off);
                tyts.general.login.told(2, Told { state, done: false });
                save(&tyts, "login-failed");
                tyts.general.login.forget();
                tyts.pick(&file);
                save(&tyts, "restore");
                tyts.general.forget();
                tyts.general.question = Some(Question::Reset);
                tyts.general.backup = Some(BackupTold::Restored(BackupHolds {
                    learned: 12,
                    phrases: 148,
                    translations: 37,
                }));
                tyts.general.report = Some(ReportTold::Saved(report_name(&Zoned::now()).into()));
                desk.page()
                    .set_message("The heron did not fly.\nThen the fog came.".into());
                save(&tyts, "answers");
                desk.page().set_message("".into());
                tyts.general.forget();
                tyts.general.backup = Some(BackupTold::Failed(Failed::TooLarge));
                tyts.general.reset = Some(ResetTold::NotKept);
                tyts.general.report = Some(ReportTold::Failed);
                save(&tyts, "wrong");
                tyts.general.forget();
                let earlier = "/Users/olena/Library/Application Support/Tyts RS/settings.json";
                let earlier = PathBuf::from(format!("{earlier}.earlier"));
                tyts.general.backup = Some(BackupTold::Failed(Failed::NotReplaced));
                tyts.general.reset = Some(ResetTold::Partly(earlier));
                save(&tyts, "partly");
                tyts.general.forget();
                for (going, what) in [
                    (Going::Backup, "saving"),
                    (Going::Restore, "restoring"),
                    (Going::Reset, "resetting"),
                    (Going::Report, "reporting"),
                ] {
                    tyts.going = Some(going);
                    save(&tyts, what);
                }
                tyts.going = None;
            }
        }
        // The lowest window scrolls to the question.
        size_in_memory(desk.ui.window(), 720, 440);
        tyts.general.forget();
        desk.show(&tyts);
        tyts.general.question = Some(Question::Reset);
        desk.show(&tyts);
        save_picture(&desk.picture(&tyts), &folder.join("general-low.png"));
    }
}

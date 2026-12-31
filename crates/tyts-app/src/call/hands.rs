//! What the recording of calls does in the system: the devices, the disk, the panel and the timers.
//! Everything here is the main thread's, and nothing waits.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::thread;
use std::time::{Duration, Instant};

use slint::{Timer, TimerMode};
use tyts_calls::{
    CallError, Calls, End, Ended, Kind, MicUser, NoSource, Queue, Recorded, Recorder, Track,
};
use tyts_core::{hints, word_entries};
use tyts_platform::{
    Access, Awake, InFront, Listener, MicError, Permission, Sound, Source, access,
    ask_for_microphone, free_space, microphone_users, open_access_settings,
};

use super::{Caller, Does};
use crate::callpanel::{Asked, Frame, permission};
use crate::calls::{Work, disk::Do};
use crate::dictation::Phase;
use crate::jobs::Quits;
use crate::models::models_dir;
use crate::window::{self, say};
use crate::worker::{Call, Wanted};
use crate::{App, CallWish, Copying, later};

/// How often to look who holds the microphone.
const WATCH: Duration = Duration::from_secs(5);
/// How long a recording by the key waits for the name of its program.
const NAME: Duration = Duration::from_secs(1);
/// How long Tyts, asked to quit, waits for the last word of a recording.
const LAST_WORD: Duration = Duration::from_secs(10);
/// How long a panel that must be seen may take to come on the screen.
const APPEARS: Duration = Duration::from_secs(2);
/// How soon the window of the panel is looked for again.
const AGAIN: Duration = Duration::from_millis(10);

pub struct Hands {
    pub caller: Caller,
    /// The one there is, for the page of the calls too.
    pub calls: Arc<Calls>,
    pub folder: PathBuf,
    recorder: Option<Recorder>,
    awake: Option<Awake>,
    pub frame: Option<Frame>,
    /// The program that had the keyboard before a click on the panel.
    front: Option<InFront>,
    /// The system is being asked who holds the microphone.
    asks: bool,
    /// What the icon by the clock says is recorded.
    pub told: Option<Kind>,
    tick: Timer,
    stand: Timer,
    watch: Timer,
    name: Timer,
    last_word: Timer,
    unseen: Timer,
}

impl Hands {
    /// `folder`: where the `calls` are.
    pub fn new(calls: Arc<Calls>, folder: PathBuf, consent_seen: bool) -> Hands {
        Hands {
            caller: Caller::new(consent_seen),
            calls,
            folder,
            recorder: None,
            awake: None,
            frame: None,
            front: None,
            asks: false,
            told: None,
            tick: Timer::default(),
            stand: Timer::default(),
            watch: Timer::default(),
            name: Timer::default(),
            last_word: Timer::default(),
            unseen: Timer::default(),
        }
    }

    /// The panel is not on the screen, and has `time` left to come there if it must.
    fn unseen(&self, time: Duration) {
        let needed = self.caller.needs_panel(Instant::now());
        if needed && !(self.unseen.running() && time > Duration::ZERO) {
            self.unseen.start(TimerMode::SingleShot, time, || {
                later(App::call_unseen);
            });
        }
    }

    /// Tyts ends: a recording is saved, and the rest goes on at the next start.
    pub fn leave(&mut self) {
        self.caller.leave();
        self.recorder = None;
        self.frame = None;
    }
}

impl App {
    /// Once, when Tyts starts.
    pub fn begin_calls(&mut self) {
        self.calling.caller.has_icon = self.tray.is_some();
        let calls = Arc::clone(&self.calling.calls);
        thread::spawn(move || {
            let queue = Queue::start(&calls);
            later(move |app| {
                let does = app.calling.caller.ready(queue, Instant::now());
                app.do_calls(does);
                app.read_next();
            });
        });
        self.tune_calls();
    }

    /// The settings may have changed.
    pub fn tune_calls(&mut self) {
        let s = &self.state.settings;
        let caller = &mut self.calling.caller;
        let does = caller.settings(s.call_auto, &s.call_auto_skip, Instant::now());
        self.do_calls(does);
    }

    /// The key, or the line of the tray.
    pub fn call_key(&mut self) {
        if !self.may_begin_call() {
            return;
        }
        let does = self.calling.caller.key(Instant::now());
        self.do_calls(does);
    }

    pub fn record_note(&mut self) {
        if self.may_begin_call() {
            let does = self.calling.caller.note(Instant::now());
            self.do_calls(does);
        }
    }

    /// `keep`: it is transcribed. Else nothing of it stays.
    pub fn end_note(&mut self, keep: bool) {
        let (caller, now) = (&mut self.calling.caller, Instant::now());
        if caller
            .recorded(now)
            .is_none_or(|(p, _)| p.kind != Kind::Note)
        {
            return;
        }
        let does = if keep {
            caller.stop(now)
        } else {
            caller.discard(now)
        };
        self.do_calls(does);
    }

    /// Not while Tyts waits for the disk to quit. Told that it cannot save everything, the person goes
    /// on with their work instead.
    fn may_begin_call(&mut self) -> bool {
        self.calling.caller.busy() || self.may_begin()
    }

    pub fn may_begin(&mut self) -> bool {
        if self.jobs.quits == Quits::No {
            return true;
        }
        self.stay();
        self.show();
        self.jobs.quits == Quits::No
    }

    /// Whether a recording keeps Tyts from quitting: it asks then, and `ask_quit` is called again when
    /// nothing is in the way any more.
    pub fn call_keeps_open(&mut self) -> bool {
        let does = self.calling.caller.may_quit(Instant::now());
        let keeps = does.is_some();
        if keeps && !self.calling.caller.waits_to_quit() && self.jobs.agreed.take().is_some() {
            // Another recording has begun since, and the person is asked anew.
            self.update();
        }
        self.quit_agreed();
        self.do_calls(does.unwrap_or_default());
        keeps
    }

    /// The person has agreed to quit, and only the recording is being saved. By the time it is they may
    /// be in another program. While they are only asked, nothing changes.
    fn quit_agreed(&mut self) {
        if self.calling.caller.waits_to_quit() {
            self.type_nothing_more();
        }
    }

    fn type_nothing_more(&mut self) {
        let first = self.jobs.agreed.is_none();
        self.jobs.agreed.get_or_insert_with(Instant::now);
        self.type_no_more();
        self.stop_translating();
        if self.state.dictation.phase() != Phase::Working {
            let does = self.state.dictation.give_up();
            self.perform(does);
        }
        if first {
            self.update();
        }
    }

    /// The only place that tells of a call: it began, is transcribed further, or is gone.
    pub fn call_changed(&mut self, id: &str) {
        let caller = &self.calling.caller;
        let now = caller.transcribing();
        // Then only more of it is done, and there is nothing new on the disk.
        let goes_on =
            now.is_some_and(|(now, _)| now == id) && self.calls.page.transcribed() == Some(id);
        let work = Work {
            recording: caller.recording().map(str::to_owned),
            now: now.map(|(id, share)| (id.to_owned(), share)),
        };
        self.calls_work(work, (!goes_on).then_some(id));
    }

    /// Once the disk knows that the call waits for it.
    pub fn again_call(&mut self, id: &str) {
        let does = self.calling.caller.again(id);
        self.do_calls(does);
    }

    pub fn delete_call(&mut self, id: &str) {
        let does = self.calling.caller.delete(id, Instant::now());
        self.do_calls(does);
    }

    pub fn call_progress(&mut self, share: f64) {
        let does = self.calling.caller.progress(share);
        self.do_calls(does);
    }

    pub fn call_transcribed(&mut self, ended: Result<End, CallError>) {
        match ended {
            Ok(End::Done { skipped: 0 } | End::Stopped) => {}
            Ok(End::Done { skipped }) => tyts_core::log!("not transcribed in a call: {skipped}"),
            Err(e) => tyts_core::log!("a call is not transcribed: {e}"),
        }
        self.calls.shrinking.left = true;
        let does = self.calling.caller.transcribed();
        self.do_calls(does);
    }

    pub fn show_call_panel(&mut self) {
        self.calling.caller.show();
        self.show_call();
    }

    /// The last word of the recording did not come.
    pub fn call_waited(&mut self) {
        let does = self.calling.caller.waited();
        self.do_calls(does);
    }

    fn do_calls(&mut self, does: Vec<Does>) {
        for what in does {
            self.do_call(what);
        }
        let calling = &mut self.calling;
        let caller = &calling.caller;
        if caller.awake() != calling.awake.is_some() {
            calling.awake = caller.awake().then(Awake::keep).flatten();
        }
        match caller.wake() {
            None => calling.tick.stop(),
            Some(at) => {
                let after = at.saturating_duration_since(Instant::now());
                calling.tick.start(TimerMode::SingleShot, after, || {
                    later(|app| {
                        let does = app.calling.caller.tick(Instant::now());
                        app.do_calls(does);
                    });
                });
            }
        }
        if !caller.watches() {
            calling.watch.stop();
        } else if !calling.watch.running() {
            calling
                .watch
                .start(TimerMode::Repeated, WATCH, || later(App::watch_calls));
        }
        if !caller.waits_to_quit() {
            calling.last_word.stop();
        } else if !calling.last_word.running() {
            calling
                .last_word
                .start(TimerMode::SingleShot, LAST_WORD, || {
                    later(App::call_waited);
                });
        }
        let recorded = caller.recorded(Instant::now());
        let kind = recorded.as_ref().map(|(panel, _)| panel.kind);
        if kind != calling.told {
            calling.told = kind;
            self.show_tray();
        }
        self.calls_recorded(recorded);
        self.show_call();
        self.shrink_calls();
    }

    fn do_call(&mut self, what: Does) {
        let calling = &mut self.calling;
        match what {
            Does::AskMicrophone(number) => {
                let answered = move || later(move |app| app.start_call(number));
                if access(Permission::Microphone) == Access::NotAsked {
                    ask_for_microphone(move |_| answered());
                } else {
                    answered();
                }
            }
            Does::Start(wanted) => {
                let folder = calling.folder.clone();
                calling.recorder = Some(Recorder::start(
                    Arc::clone(&calling.calls),
                    wanted,
                    self.state.settings.ui_language,
                    open,
                    heard,
                    move || free_space(&folder),
                    |number, what| later(move |app| app.recorded_call(number, what)),
                ));
            }
            Does::Pause => self.order_recorder(Recorder::pause),
            Does::Resume => self.order_recorder(Recorder::resume),
            Does::Stop => self.order_recorder(Recorder::stop),
            Does::Discard => self.order_recorder(Recorder::discard),
            Does::LookForProgram(number) => {
                thread::spawn(move || {
                    let users = users().unwrap_or_default();
                    later(move |app| app.name_call(number, &users));
                });
                calling.name.start(TimerMode::SingleShot, NAME, move || {
                    later(move |app| app.name_call(number, &[]));
                });
            }
            Does::ConsentSeen => {
                self.when_free(|app| {
                    app.state.change(|s| s.call_consent_seen = true);
                    app.show();
                });
            }
            Does::Transcribe(job) => {
                let settings = self.state.settings.clone();
                let words = word_entries(&settings);
                self.worker.transcribe(Call {
                    calls: Arc::clone(&calling.calls),
                    job,
                    wanted: Wanted {
                        among: self.state.languages(),
                        hints: hints(&words).into_iter().map(str::to_owned).collect(),
                    },
                    settings,
                });
            }
            // The page is told of it.
            Does::Remove(id) => self.calls.ask(Do::Delete { id }),
            Does::Missed(why) => tyts_core::log!("a call is not recorded: {why}"),
            Does::Changed(id) => self.call_changed(&id),
            Does::Quit => {
                // One that has not begun is over at once: nobody has waited for it.
                self.type_nothing_more();
                // After what is still to be done here.
                later(App::ask_quit);
            }
        }
    }

    fn order_recorder(&self, order: fn(&Recorder)) {
        self.calling.recorder.as_ref().inspect(|r| order(r));
    }

    fn start_call(&mut self, number: u64) {
        let does = self.calling.caller.may_start(number);
        self.do_calls(does);
    }

    fn name_call(&mut self, number: u64, users: &[MicUser]) {
        let does = self.calling.caller.programs(number, users, Instant::now());
        self.do_calls(does);
    }

    pub fn recorded_call(&mut self, number: u64, what: Recorded) {
        if let Recorded::Ended(ended) = &what {
            self.calling.recorder = None;
            if let Some(why) = trouble(ended) {
                tyts_core::log!("a recording ended: {why}");
            }
        }
        let does = self.calling.caller.told(number, what, Instant::now());
        self.do_calls(does);
    }

    /// Who holds the microphone: on a thread, one question at a time.
    fn watch_calls(&mut self) {
        if std::mem::replace(&mut self.calling.asks, true) {
            return;
        }
        thread::spawn(|| {
            let (users, model) = (users(), models_dir().is_some());
            later(move |app| {
                app.calling.asks = false;
                let blocked = if app.jobs.quits != Quits::No {
                    Some("Tyts is quitting")
                } else if app.state.paused {
                    Some("Tyts is paused")
                } else if !model {
                    Some("there is no speech model")
                } else if app.state.dictation.phase() != Phase::Idle {
                    Some("a phrase is dictated")
                } else {
                    None
                };
                let caller = &mut app.calling.caller;
                let does = caller.look(users.as_deref(), blocked, Instant::now());
                app.do_calls(does);
            });
        });
    }

    /// The panel, as it should be now.
    pub fn show_call(&mut self) {
        let calling = &mut self.calling;
        let shown = calling.caller.shown(Instant::now());
        let Some(shown) = shown.filter(|_| !self.state.dictation.leaving()) else {
            calling.frame = None;
            calling.caller.gone();
            calling.unseen.stop();
            return calling.stand.stop();
        };
        if calling.frame.is_none() {
            // It may appear right under the mouse, which then does not come over it.
            calling.front = InFront::now();
            calling.frame = Frame::new(|asked| later(move |app| app.call_asked(asked)))
                .inspect_err(|e| tyts_core::log!("the panel of the call did not open: {e}"))
                .ok();
        }
        let Some(frame) = &mut calling.frame else {
            return calling.unseen(Duration::ZERO);
        };
        let copied = match self.copied_now {
            Some((Copying::CallPhrase, well)) => Some(well),
            _ => None,
        };
        frame.show(&shown, &self.state.settings, copied);
        let settings = self.window.as_ref().filter(|ui| window::has_keyboard(*ui));
        let stands = frame.stand(|| {
            // As with the badge.
            settings.inspect(|ui| window::take_keyboard(*ui));
        });
        match stands {
            Ok(true) => {
                calling.unseen.stop();
                let was_untold = calling.caller.untold;
                let does = calling.caller.appeared();
                if was_untold {
                    self.show();
                }
                // Not without need: it comes back here.
                if !does.is_empty() {
                    self.do_calls(does);
                }
            }
            Ok(false) => {
                calling
                    .stand
                    .start(TimerMode::SingleShot, AGAIN, || later(App::show_call));
                calling.unseen(APPEARS);
            }
            Err(e) => {
                tyts_core::log!("the panel of the call did not open: {e}");
                // Another one is made the next time there is something new to show.
                calling.frame = None;
                calling.unseen(Duration::ZERO);
            }
        }
    }

    /// The panel had to be seen, and its time is over.
    pub fn call_unseen(&mut self) {
        let frame = &self.calling.frame;
        if frame.as_ref().is_some_and(Frame::stands) {
            return;
        }
        let does = self.calling.caller.unseen(Instant::now());
        if self.calling.caller.untold {
            tyts_core::log!("a call is not recorded: nothing on the screen would tell of it");
            self.show();
        }
        self.quit_agreed();
        self.do_calls(does);
    }

    pub fn call_asked(&mut self, asked: Asked) {
        let wish = match asked {
            Asked::Near => {
                self.calling.front = InFront::now();
                return;
            }
            Asked::Outgrown => {
                self.calling.frame.as_ref().inspect(|frame| frame.fit());
                return;
            }
            Asked::Wish(wish) => wish,
        };
        if wish == CallWish::Record && !self.may_begin_call() {
            return;
        }
        let now = Instant::now();
        let caller = &mut self.calling.caller;
        let does = match wish {
            CallWish::Settings => {
                let shown = caller.shown(now);
                if let Some(permission) = shown.as_ref().and_then(permission) {
                    open_access_settings(permission);
                }
                return;
            }
            CallWish::CopyPhrase => {
                let phrase = say("call.phrase", self.state.settings.ui_language);
                self.copy_text(Copying::CallPhrase, phrase);
                vec![]
            }
            CallWish::Pause => caller.pause(now),
            CallWish::Resume => caller.resume(now),
            CallWish::Stop => caller.stop(now),
            CallWish::Discard => caller.discard(now),
            CallWish::Record => caller.answer(true, now),
            CallWish::Later => caller.answer(false, now),
            CallWish::Quit => caller.quit(true, now),
            CallWish::Stay => caller.quit(false, now),
            CallWish::GoOn => {
                caller.go_on(now);
                vec![]
            }
            CallWish::Hide => {
                caller.hide(now);
                vec![]
            }
        };
        self.quit_agreed();
        // Before the panel goes: see `give_back`. The click has made Tyts the program in front.
        match &self.calling.front {
            Some(front) => {
                front.give_back();
            }
            // The mouse came from a window of Tyts's own.
            None => {
                self.window
                    .as_ref()
                    .inspect(|ui| window::take_keyboard(*ui));
            }
        }
        self.do_calls(does);
    }
}

fn users() -> Option<Vec<MicUser>> {
    let user = |(pid, name, titles)| MicUser { pid, name, titles };
    Some(microphone_users()?.into_iter().map(user).collect())
}

/// On the recorder's thread of this side.
fn open(track: Track, to: SyncSender<Sound>) -> Result<Listener, NoSource> {
    let source = match track {
        Track::Microphone => Source::Microphone,
        Track::Computer => Source::Computer,
    };
    Listener::start(source, to).map_err(|e| {
        tyts_core::log!("{track:?} is not recorded: {e:?}");
        no_source(&e)
    })
}

fn no_source(e: &MicError) -> NoSource {
    match e {
        MicError::NotAllowed => NoSource::NotAllowed,
        MicError::NoDevice | MicError::Silent | MicError::System(_) => NoSource::Failed,
    }
}

fn heard(sound: Sound) -> tyts_calls::Sound {
    match sound {
        Sound::Heard { at, samples } => tyts_calls::Sound::Heard { at, samples },
        Sound::Lost => tyts_calls::Sound::Lost,
    }
}

/// For the log: which call it was is not said.
fn trouble(ended: &Ended) -> Option<String> {
    match ended {
        Ended::Saved { why, .. } if *why == tyts_calls::Why::Asked => None,
        Ended::Saved { why, .. } => Some(format!("{why:?}")),
        Ended::Nothing => None,
        Ended::NoSources(why) => Some(format!("{why:?}")),
        Ended::NoSpace => Some("too little space".into()),
        Ended::Disk(why) => Some(why.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::mpsc::{Receiver, channel};
    use tyts_calls::{State, Wanted};
    use tyts_core::Lang;

    const WAIT: Duration = Duration::from_secs(20);

    fn hands_at(dir: &Path) -> Hands {
        let folder = dir.join("calls");
        Hands::new(Arc::new(Calls::new(folder.clone())), folder, true)
    }

    #[test]
    fn why_a_side_is_not_recorded() {
        assert_eq!(no_source(&MicError::NotAllowed), NoSource::NotAllowed);
        for e in [
            MicError::NoDevice,
            MicError::Silent,
            MicError::System("broken".into()),
        ] {
            assert_eq!(no_source(&e), NoSource::Failed);
        }
    }

    /// A recorder with devices of the test's: the sound goes the whole way, and no device is opened.
    fn recorder(calls: &Arc<Calls>, number: u64, sides: usize) -> (Recorder, Receiver<Recorded>) {
        let (tell, told) = channel();
        let open = move |track: Track, to: SyncSender<Sound>| {
            if track as usize >= sides {
                return Err(NoSource::Failed);
            }
            let sound = Sound::Heard {
                at: Instant::now(),
                samples: vec![0.1; 16_000],
            };
            to.send(sound).unwrap();
            Ok(to)
        };
        let wanted = Wanted {
            number,
            kind: Kind::Call,
            title: None,
            app: None,
        };
        let recorder = Recorder::start(
            Arc::clone(calls),
            wanted,
            Lang::En,
            open,
            heard,
            || None,
            move |_, what| {
                let _ = tell.send(what);
            },
        );
        (recorder, told)
    }

    #[test]
    fn from_the_key_to_the_queue() {
        let folder = tempfile::tempdir().unwrap();
        let mut hands = hands_at(folder.path());
        let now = Instant::now();
        hands.caller.ready(Queue::start(&hands.calls), now);
        hands.caller.key(now);
        hands.caller.programs(1, &[], now);
        let does = hands.caller.may_start(1);
        let [Does::Start(wanted)] = &does[..] else {
            panic!("it does not start");
        };
        let (recorder, told) = recorder(&hands.calls, wanted.number, 2);
        let mut does = vec![];
        let mut stopped = false;
        while !matches!(does.last(), Some(Does::Changed(_))) || hands.caller.busy() {
            let what = told.recv_timeout(WAIT).unwrap();
            // Both sides are there and somebody is heard: enough of a call.
            if matches!(what, Recorded::Heard(_)) && !stopped {
                stopped = true;
                let stop = hands.caller.key(Instant::now());
                assert!(matches!(&stop[..], [Does::Stop]));
                recorder.stop();
            }
            does = hands.caller.told(wanted.number, what, Instant::now());
        }
        let [Does::Transcribe(job), Does::Changed(_)] = &does[..] else {
            panic!("it is not in the queue");
        };
        let saved = hands.calls.list();
        assert_eq!(saved.len(), 1);
        assert!(saved[0].id == job.id && saved[0].state == State::Waiting);
        assert!(saved[0].seconds > 0.5);
    }

    #[test]
    fn a_recording_broken_off_is_transcribed_at_the_next_start() {
        let folder = tempfile::tempdir().unwrap();
        let hands = hands_at(folder.path());
        let (recorder, told) = recorder(&hands.calls, 1, 1);
        while !matches!(told.recv_timeout(WAIT).unwrap(), Recorded::Heard(_)) {}
        // The files as they are at this moment are all that a Tyts that was killed leaves.
        let left = tempfile::tempdir().unwrap();
        let id = hands.calls.list()[0].id.clone();
        let (from, to) = (hands.folder.join(&id), left.path().join("calls").join(&id));
        std::fs::create_dir_all(&to).unwrap();
        for file in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
            std::fs::copy(file.path(), to.join(file.file_name())).unwrap();
        }
        recorder.stop();

        let mut next = hands_at(left.path());
        let queue = Queue::start(&next.calls);
        let does = next.caller.ready(queue, Instant::now());
        assert!(matches!(&does[..], [Does::Transcribe(job)] if job.id == id));
        assert!(next.calls.list()[0].seconds > 0.5);
    }

    #[test]
    fn leaving_saves_the_recording() {
        let folder = tempfile::tempdir().unwrap();
        let mut hands = hands_at(folder.path());
        let (recorder, told) = recorder(&hands.calls, 1, 2);
        hands.recorder = Some(recorder);
        while !matches!(told.recv_timeout(WAIT).unwrap(), Recorded::Heard(_)) {}
        hands.leave();
        let ended = loop {
            if let Recorded::Ended(ended) = told.recv_timeout(WAIT).unwrap() {
                break ended;
            }
        };
        assert!(matches!(ended, Ended::Saved { .. }));
    }

    #[test]
    fn the_log_tells_what_went_wrong_and_of_no_call() {
        let saved = |why| Ended::Saved {
            id: "2026-12-31_101112".into(),
            why,
        };
        assert_eq!(trouble(&saved(tyts_calls::Why::Asked)), None);
        assert_eq!(trouble(&Ended::Nothing), None);
        let over = trouble(&saved(tyts_calls::Why::SpaceOver)).unwrap();
        assert!(!over.contains("2026"), "{over}");
    }
}

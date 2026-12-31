//! What happens with recordings and what their panel shows, without devices, files and windows. The time comes as
//! `now`.
//!
//! One recording at a time: from its beginning until its last word nothing else begins.

use std::fmt;
use std::time::{Duration, Instant};

use tyts_core::CallAuto;

use crate::recorder::{Ended, NoSource, Recorded, Wanted, Why};
use crate::{Act, Began, KEEP, Kind, MicUser, Quiet, Seen, Track, Watch, quiet};

/// The computer gives no sound for this long at the start: the panel says so. A Mac without the permission gives
/// silence and no error.
const SILENT: Duration = Duration::from_secs(60);
const SECOND: Duration = Duration::from_secs(1);

/// What the program does after a call, in this order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallDo {
    /// Start a `Recorder`; what it tells goes to `told`.
    Start(Wanted),
    Pause,
    Resume,
    Stop,
    Discard,
    /// The person was reminded of the others' consent: not to be asked again.
    ConsentSeen,
    /// A call is saved and joins the queue.
    Transcribe(String),
    /// Delete a call: it is not being recorded.
    Delete(String),
    /// For the log: a call is not recorded by itself, and why. No name is in it.
    Missed(String),
}

/// The window at the bottom of the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panel {
    /// `Kind::Note` when it is a voice note that is recorded.
    pub kind: Kind,
    pub stage: PanelStage,
    /// Recorded so far, without the pauses.
    pub seconds: u64,
    /// The dot is alive: the sound goes to the disk now.
    pub live: bool,
    pub note: Note,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PanelStage {
    /// The first recording: the others' consent. `answer`.
    Consent,
    /// "Record the call?" `answer`. With `consent`, that reminder too.
    Asks {
        app: &'static str,
        consent: bool,
    },
    Starting,
    Recording,
    Paused,
    Saving,
    /// It has ended, and the note says what went wrong.
    Over,
}

// The program is not printed.
impl fmt::Debug for PanelStage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PanelStage::Consent => "Consent",
            PanelStage::Asks { consent: false, .. } => "Asks",
            PanelStage::Asks { consent: true, .. } => "Asks with the consent",
            PanelStage::Starting => "Starting",
            PanelStage::Recording => "Recording",
            PanelStage::Paused => "Paused",
            PanelStage::Saving => "Saving",
            PanelStage::Over => "Over",
        })
    }
}

/// The line under the time: the most important one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    Nothing,
    /// Nobody was heard for ten minutes: it stops in `left` seconds, unless `go_on`.
    StillThere {
        left: u32,
    },
    /// Only I am recorded.
    NoComputer(NoSource),
    /// The others are not heard since the start.
    Silent,
    /// Only the others are recorded.
    NoMicrophone(NoSource),
    /// It began with a call; `discard` for "Don't record".
    StartedItself,
    // With `PanelStage::Over`.
    /// The microphone and the computer.
    NoSources([NoSource; 2]),
    /// Too little space to begin.
    NoSpace,
    /// The disk filled up; the call is saved.
    SpaceOver,
    /// Both sides are gone; the call is saved.
    SourcesLost,
    /// The disk did not take it.
    Disk,
}

enum Now {
    Idle,
    /// What went wrong with the last recording, until the person has seen it.
    Over(Note, Kind),
    Consent(Option<&'static str>),
    Asks(&'static str),
    Running(Run),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Starting,
    Recording,
    Paused,
    Saving,
}

struct Run {
    kind: Kind,
    began: Began,
    step: Step,
    id: Option<String>,
    /// Recorded before the last pause, and since when the time runs again.
    before: Duration,
    since: Option<Instant>,
    missing: [Option<NoSource>; 2],
    last_heard: Instant,
    /// Until when the others may be silent before the panel says so; None once they were heard.
    silent_at: Option<Instant>,
    silent: bool,
    /// Of a note: how loud it is.
    level: f32,
    /// Seconds left to answer "still there?".
    left: Option<u32>,
    /// The person deletes the call while it is recorded.
    delete: bool,
}

impl Run {
    fn length(&self, now: Instant) -> Duration {
        let runs = self.since.map(|since| now.saturating_duration_since(since));
        self.before + runs.unwrap_or_default()
    }

    /// The time stands from now on.
    fn halt(&mut self, now: Instant, step: Step) {
        self.before = self.length(now);
        self.since = None;
        self.left = None;
        self.level = 0.0;
        self.step = step;
    }

    fn note(&self) -> Note {
        let [mine, theirs] = self.missing;
        match (self.step, self.left) {
            (Step::Saving, _) => Note::Nothing,
            (_, Some(left)) => Note::StillThere { left },
            _ => {
                if let Some(why) = theirs {
                    Note::NoComputer(why)
                } else if self.silent {
                    Note::Silent
                } else if let Some(why) = mine {
                    Note::NoMicrophone(why)
                } else if self.began == Began::Itself {
                    Note::StartedItself
                } else {
                    Note::Nothing
                }
            }
        }
    }
}

pub struct CallDesk {
    watch: Watch,
    mode: CallAuto,
    skip: Vec<String>,
    consent_seen: bool,
    now: Now,
    number: u64,
    hidden: bool,
    ticked: Option<Instant>,
}

impl CallDesk {
    /// `consent_seen`: `callConsentSeen` of the settings.
    pub fn new(consent_seen: bool) -> CallDesk {
        CallDesk {
            watch: Watch::default(),
            mode: CallAuto::Off,
            skip: Vec::new(),
            consent_seen,
            now: Now::Idle,
            number: 0,
            hidden: false,
            ticked: None,
        }
    }

    // What the program looks at after every call.

    /// None: there is no window.
    pub fn panel(&self, now: Instant) -> Option<Panel> {
        if self.hidden { None } else { self.state(now) }
    }

    /// What the panel would show if the person had hidden none of it.
    pub fn state(&self, now: Instant) -> Option<Panel> {
        let still = |stage, note| {
            Some(Panel {
                kind: match self.now {
                    Now::Over(_, kind) => kind,
                    _ => Kind::Call,
                },
                stage,
                seconds: 0,
                live: false,
                note,
            })
        };
        match &self.now {
            Now::Idle => None,
            Now::Over(note, _) => still(PanelStage::Over, *note),
            Now::Consent(_) => still(PanelStage::Consent, Note::Nothing),
            Now::Asks(app) => {
                let (app, consent) = (*app, !self.consent_seen);
                still(PanelStage::Asks { app, consent }, Note::Nothing)
            }
            Now::Running(run) => Some(Panel {
                kind: run.kind,
                stage: match run.step {
                    Step::Starting => PanelStage::Starting,
                    Step::Recording => PanelStage::Recording,
                    Step::Paused => PanelStage::Paused,
                    Step::Saving => PanelStage::Saving,
                },
                seconds: run.length(now).as_secs(),
                live: run.step == Step::Recording,
                note: run.note(),
            }),
        }
    }

    /// From the beginning of a recording to its last word: the tray shows it, and leaving Tyts asks.
    pub fn busy(&self) -> bool {
        matches!(self.now, Now::Running(_))
    }

    /// The call that is recorded, once it is on the disk.
    pub fn recording(&self) -> Option<&str> {
        match &self.now {
            Now::Running(run) => run.id.as_deref(),
            _ => None,
        }
    }

    /// How loud the note being recorded is (RMS); 0 when none is, and in a pause.
    pub fn level(&self) -> f32 {
        match &self.now {
            Now::Running(run) => run.level,
            _ => 0.0,
        }
    }

    /// Whether the computer is to be kept from falling asleep.
    pub fn awake(&self) -> bool {
        matches!(&self.now, Now::Running(run) if run.step != Step::Paused)
    }

    /// Whether to ask the system who holds the microphone, every few seconds, for `look`.
    pub fn looks(&self) -> bool {
        self.mode != CallAuto::Off
            || matches!(&self.now, Now::Running(run)
                if run.began == Began::Itself && run.step != Step::Saving)
    }

    /// When to call `tick`: the time on the panel changes then.
    pub fn wake(&self) -> Option<Instant> {
        match &self.now {
            Now::Running(run) if run.step == Step::Recording => {
                let ticked = self.ticked?;
                let part = run.length(ticked).subsec_nanos();
                Some(ticked + SECOND - Duration::from_nanos(part.into()))
            }
            _ => None,
        }
    }

    // What the person does.

    /// The key and the tray: starts a recording or stops it. `app`: the call program that runs (`only_app`).
    pub fn toggle(&mut self, app: Option<&'static str>, now: Instant) -> Vec<CallDo> {
        match self.now {
            Now::Running(_) => self.stop(now),
            Now::Consent(_) => {
                self.hidden = false;
                Vec::new()
            }
            // The panel reminds of the consent, and the key is an answer to it.
            Now::Asks(asked) => self.agreed(Began::Person, app.or(Some(asked)), None, now),
            Now::Idle | Now::Over(..) if self.consent_seen => {
                self.begin(Kind::Call, Began::Person, app, None, now)
            }
            Now::Idle | Now::Over(..) => {
                self.now = Now::Consent(app);
                self.hidden = false;
                Vec::new()
            }
        }
    }

    /// Records a voice note: only the person is in it, so there is nobody to ask. Nothing while something is
    /// recorded.
    pub fn note(&mut self, now: Instant) -> Vec<CallDo> {
        if self.busy() {
            return Vec::new();
        }
        self.begin(Kind::Note, Began::Person, None, None, now)
    }

    /// The answer to the question on the panel.
    pub fn answer(&mut self, record: bool, now: Instant) -> Vec<CallDo> {
        match self.now {
            Now::Consent(app) => {
                self.now = Now::Idle;
                if record {
                    return self.agreed(Began::Person, app, None, now);
                }
            }
            Now::Asks(_) => {
                self.now = Now::Idle;
                if let Act::Start { app, title } = self.watch.answer(record, now) {
                    return self.agreed(Began::Itself, Some(app), title, now);
                }
            }
            _ => {}
        }
        Vec::new()
    }

    pub fn pause(&mut self, now: Instant) -> Vec<CallDo> {
        match &mut self.now {
            Now::Running(run) if run.step == Step::Recording => {
                run.halt(now, Step::Paused);
                vec![CallDo::Pause]
            }
            _ => Vec::new(),
        }
    }

    pub fn resume(&mut self, now: Instant) -> Vec<CallDo> {
        match &mut self.now {
            Now::Running(run) if run.step == Step::Paused => {
                run.step = Step::Recording;
                run.since = Some(now);
                run.last_heard = now;
                self.ticked = Some(now);
                vec![CallDo::Resume]
            }
            _ => Vec::new(),
        }
    }

    pub fn stop(&mut self, now: Instant) -> Vec<CallDo> {
        self.end(CallDo::Stop, now)
    }

    /// "Don't record": what there is is deleted.
    pub fn discard(&mut self, now: Instant) -> Vec<CallDo> {
        self.end(CallDo::Discard, now)
    }

    /// "Keep recording": the quiet minutes are counted anew.
    pub fn go_on(&mut self, now: Instant) {
        if let Now::Running(run) = &mut self.now {
            run.last_heard = now;
            run.left = None;
        }
    }

    /// The recording goes on, a question stays unanswered. It shows itself again when there is something to say.
    pub fn hide(&mut self) {
        match self.now {
            Now::Over(..) | Now::Consent(_) => self.now = Now::Idle,
            _ => self.hidden = true,
        }
    }

    pub fn show(&mut self) {
        self.hidden = false;
    }

    /// The person deletes a call. One that is recorded stops first.
    pub fn delete(&mut self, id: &str, now: Instant) -> Vec<CallDo> {
        match &mut self.now {
            Now::Running(run) if run.id.as_deref() == Some(id) => {
                run.delete = true;
                self.discard(now)
            }
            _ => vec![CallDo::Delete(id.to_string())],
        }
    }

    // What the program tells.

    /// `callAuto` and `callAutoSkip`, at the start and when they change.
    pub fn settings(&mut self, mode: CallAuto, skip: &[String], now: Instant) -> Vec<CallDo> {
        if self.mode == mode && self.skip == skip {
            return Vec::new();
        }
        self.mode = mode;
        self.skip = skip.to_vec();
        // At once: an old question must not be answered.
        self.look(None, None, now)
    }

    /// Who holds the microphone; None when the system does not say. `blocked`: why nothing may begin by itself
    /// now, for the log.
    pub fn look(
        &mut self,
        users: Option<&[MicUser]>,
        blocked: Option<&'static str>,
        now: Instant,
    ) -> Vec<CallDo> {
        let recording = match &self.now {
            Now::Running(run) => Some(run.began),
            _ => None,
        };
        let consent = matches!(self.now, Now::Consent(_)).then_some("the consent is asked for");
        let act = self.watch.step(&Seen {
            users,
            now,
            mode: match self.mode {
                // The first time nothing begins without a word.
                CallAuto::Record if !self.consent_seen => CallAuto::Ask,
                mode => mode,
            },
            skip: &self.skip,
            blocked: blocked.or(consent),
            recording,
        });
        match act {
            Act::Nothing => Vec::new(),
            Act::Start { app, title } => {
                self.begin(Kind::Call, Began::Itself, Some(app), title, now)
            }
            Act::Ask { app, .. } => {
                self.now = Now::Asks(app);
                self.hidden = false;
                Vec::new()
            }
            Act::Unask => {
                if matches!(self.now, Now::Asks(_)) {
                    self.now = Now::Idle;
                }
                Vec::new()
            }
            Act::Stop => match &self.now {
                Now::Running(run) if run.length(now) < KEEP => self.discard(now),
                _ => self.stop(now),
            },
            Act::Missed { why, .. } => vec![CallDo::Missed(why)],
        }
    }

    /// What a recorder tells, with the number it was started with.
    pub fn told(&mut self, number: u64, what: Recorded, now: Instant) -> Vec<CallDo> {
        let Now::Running(run) = &mut self.now else {
            return Vec::new();
        };
        if number != self.number {
            return Vec::new();
        }
        match what {
            Recorded::Began { id } => {
                run.id = Some(id);
                // It may be stopped already.
                if run.step == Step::Starting {
                    run.step = Step::Recording;
                    run.since = Some(now);
                    run.last_heard = now;
                    run.silent_at = (run.kind == Kind::Call).then_some(now + SILENT);
                    self.ticked = Some(now);
                }
            }
            Recorded::Heard(track) => {
                run.last_heard = now;
                run.left = None;
                if track == Track::Computer {
                    run.silent_at = None;
                    run.silent = false;
                }
            }
            Recorded::Level(level) if run.step == Step::Recording => run.level = level,
            Recorded::Level(_) => {}
            Recorded::Missing(track, why) => {
                run.missing[track as usize] = Some(why);
                self.hidden = false;
            }
            Recorded::Lost(track) => {
                run.missing[track as usize] = Some(NoSource::Failed);
                self.hidden = false;
            }
            Recorded::Ended(ended) => return self.ended(ended),
        }
        Vec::new()
    }

    /// The time of `wake` has come.
    pub fn tick(&mut self, now: Instant) -> Vec<CallDo> {
        let Now::Running(run) = &mut self.now else {
            return Vec::new();
        };
        if run.step != Step::Recording {
            return Vec::new();
        }
        self.ticked = Some(now);
        let asked = run.left.is_some();
        match quiet(run.last_heard, now) {
            Quiet::Fine => run.left = None,
            Quiet::Asks { left } => run.left = Some(left),
            Quiet::Stop => return self.stop(now),
        }
        let told = run.silent;
        run.silent = run.missing[Track::Computer as usize].is_none()
            && run.silent_at.is_some_and(|at| at <= now);
        if (run.left.is_some() && !asked) || (run.silent && !told) {
            self.hidden = false;
        }
        Vec::new()
    }

    // Inside.

    fn agreed(
        &mut self,
        began: Began,
        app: Option<&'static str>,
        title: Option<String>,
        now: Instant,
    ) -> Vec<CallDo> {
        let mut todo = Vec::new();
        if !std::mem::replace(&mut self.consent_seen, true) {
            todo.push(CallDo::ConsentSeen);
        }
        todo.extend(self.begin(Kind::Call, began, app, title, now));
        todo
    }

    fn begin(
        &mut self,
        kind: Kind,
        began: Began,
        app: Option<&'static str>,
        title: Option<String>,
        now: Instant,
    ) -> Vec<CallDo> {
        self.number += 1;
        self.hidden = false;
        self.now = Now::Running(Run {
            kind,
            began,
            step: Step::Starting,
            id: None,
            before: Duration::ZERO,
            since: None,
            missing: [None, None],
            last_heard: now,
            silent_at: None,
            silent: false,
            level: 0.0,
            left: None,
            delete: false,
        });
        let mut todo = vec![CallDo::Start(Wanted {
            number: self.number,
            kind,
            title,
            app,
        })];
        // At once: a question that stands must not start another one.
        todo.extend(self.look(None, None, now));
        todo
    }

    fn end(&mut self, how: CallDo, now: Instant) -> Vec<CallDo> {
        match &mut self.now {
            Now::Running(run) if run.step != Step::Saving => {
                run.halt(now, Step::Saving);
                vec![how]
            }
            _ => Vec::new(),
        }
    }

    fn ended(&mut self, ended: Ended) -> Vec<CallDo> {
        let Now::Running(run) = std::mem::replace(&mut self.now, Now::Idle) else {
            return Vec::new();
        };
        let mut todo = Vec::new();
        let trouble = match ended {
            Ended::Nothing => None,
            Ended::Saved { id, why } => {
                todo.push(if run.delete {
                    CallDo::Delete(id)
                } else {
                    CallDo::Transcribe(id)
                });
                match why {
                    Why::Asked => None,
                    Why::SpaceOver => Some(Note::SpaceOver),
                    Why::SourcesLost => Some(Note::SourcesLost),
                    Why::Disk(_) => Some(Note::Disk),
                }
            }
            Ended::NoSources(why) => Some(Note::NoSources(why)),
            Ended::NoSpace => Some(Note::NoSpace),
            Ended::Disk(_) => Some(Note::Disk),
        };
        if let Some(note) = trouble {
            self.now = Now::Over(note, run.kind);
            self.hidden = false;
        }
        todo
    }
}

#[cfg(test)]
mod tests;

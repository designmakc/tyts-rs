//! The recording of calls inside Tyts: when one may begin, what waits for it, and how Tyts quits
//! while it goes on. What happens comes in, what to do comes out: no device, window or clock in it.

pub mod hands;

use std::mem::discriminant;
use std::time::Instant;

use tyts_calls::{
    CallDesk, CallDo, Ended, Job, Kind, MicUser, Note, Panel, PanelStage, Queue, Recorded, Wanted,
    only_app,
};
use tyts_core::CallAuto;

/// What to do after a call, in this order.
#[derive(Clone)]
pub enum Does {
    /// The microphone may still have to be asked for; then `may_start`.
    /// The number comes back.
    AskMicrophone(u64),
    Start(Wanted),
    Pause,
    Resume,
    Stop,
    Discard,
    /// Who holds the microphone, for the title of a recording: `programs` gets it with the number.
    LookForProgram(u64),
    /// The person was reminded of the others' consent.
    ConsentSeen,
    Transcribe(Job),
    /// From the disk.
    Remove(String),
    /// For the log. No name is in it.
    Missed(String),
    /// Something of this call is not as it was: for the page of the calls.
    Changed(String),
    /// Tyts goes on quitting.
    Quit,
}

/// What the panel shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// "Stop and save it?" before Tyts quits.
    MayQuit,
    Call {
        panel: Panel,
        /// Whether there is anything to hide: without the icon by the clock the line of a recording
        /// stays, and nothing else would say that one goes on.
        hides: bool,
    },
}

/// Tyts was asked to quit while a call is recorded.
#[derive(Clone, Copy, PartialEq)]
enum Quitting {
    No,
    Asks,
    /// For the last word of the recording.
    Waits,
    /// It has waited long enough.
    Over,
}

pub struct Caller {
    /// There is an icon by the clock, which shows that something is recorded.
    pub has_icon: bool,
    /// The panel is on the screen.
    seen: bool,
    /// There was neither an icon nor a panel to tell of a recording, so there is none.
    pub untold: bool,
    /// Without the icon: what the person has hidden of the panel, all but the line.
    hidden: Option<Note>,
    desk: CallDesk,
    /// None until what was left at the last end of Tyts is put in order: a recording begun before
    /// that would be taken for a broken one.
    queue: Option<Queue>,
    /// A recording that waits for the queue, the panel or the microphone.
    start: Option<Wanted>,
    /// What the person wanted of these calls before there was a queue.
    removed: Vec<String>,
    again: Vec<String>,
    /// How many times the program was looked for, and whether an answer is awaited.
    looked: u64,
    looks: bool,
    quitting: Quitting,
    left: bool,
}

impl Caller {
    pub fn new(consent_seen: bool) -> Caller {
        Caller {
            has_icon: true,
            seen: false,
            untold: false,
            hidden: None,
            desk: CallDesk::new(consent_seen),
            queue: None,
            start: None,
            removed: Vec::new(),
            again: Vec::new(),
            looked: 0,
            looks: false,
            quitting: Quitting::No,
            left: false,
        }
    }

    // What is looked at after every call.

    pub fn shown(&self, now: Instant) -> Option<Shown> {
        if self.quitting == Quitting::Asks {
            return Some(Shown::MayQuit);
        }
        let mut panel = self.desk.panel(now)?;
        // The seconds left in it change.
        let same = |hidden: Note| discriminant(&hidden) == discriminant(&panel.note);
        if self.desk.busy() && self.hidden.is_some_and(same) {
            panel.note = Note::Nothing;
        }
        let quiet = panel.stage != PanelStage::Over && panel.note == Note::Nothing;
        if panel.kind == Kind::Note && self.has_icon && quiet {
            // The icon tells of it, and the page has the buttons.
            return None;
        }
        let hides = self.has_icon || !self.desk.busy() || panel.note != Note::Nothing;
        Some(Shown::Call { panel, hides })
    }

    /// Whether the panel must come to the screen: it asks before Tyts quits, or nothing else would
    /// tell of a recording. If it does not: `unseen`.
    pub fn needs_panel(&self, now: Instant) -> bool {
        match self.shown(now) {
            None => false,
            Some(Shown::MayQuit) => true,
            Some(Shown::Call { panel, .. }) => {
                !self.has_icon && !matches!(panel.stage, PanelStage::Saving | PanelStage::Over)
            }
        }
    }

    /// From the beginning of a recording to its last word.
    pub fn busy(&self) -> bool {
        self.desk.busy()
    }

    /// What is recorded, whatever of its panel the person has hidden, and how loud a note is.
    pub fn recorded(&self, now: Instant) -> Option<(Panel, f32)> {
        let panel = self.desk.state(now).filter(|_| self.desk.busy())?;
        Some((panel, self.desk.level()))
    }

    /// What was left at the last end of Tyts is in order: something new may be put beside it.
    pub fn is_ready(&self) -> bool {
        self.queue.is_some() && !self.left
    }

    pub fn awake(&self) -> bool {
        self.desk.awake()
    }

    /// Whether to look who holds the microphone, from time to time.
    pub fn watches(&self) -> bool {
        self.desk.looks()
    }

    /// When to `tick`.
    pub fn wake(&self) -> Option<Instant> {
        self.desk.wake()
    }

    /// The call being recorded.
    pub fn recording(&self) -> Option<&str> {
        self.desk.recording()
    }

    /// The call being transcribed, and how much of it is done.
    pub fn transcribing(&self) -> Option<(&str, f64)> {
        self.queue.as_ref()?.now()
    }

    // What the person does.

    /// The key, or the line of the tray.
    pub fn key(&mut self, now: Instant) -> Vec<Does> {
        if self.desk.busy() {
            let does = self.desk.toggle(None, now);
            return self.carry_out(does, now);
        }
        // Pressed again before anything began.
        if std::mem::take(&mut self.looks) {
            return vec![];
        }
        self.looks = true;
        self.looked += 1;
        vec![Does::LookForProgram(self.looked)]
    }

    /// Records a voice note, unless something is recorded.
    pub fn note(&mut self, now: Instant) -> Vec<Does> {
        // The key was pressed a moment ago, but the note is what the person wants now.
        self.looks = false;
        let does = self.desk.note(now);
        self.carry_out(does, now)
    }

    /// Who holds the microphone, for the key; none also when no one answered in time.
    pub fn programs(&mut self, number: u64, users: &[MicUser], now: Instant) -> Vec<Does> {
        if number != self.looked || !std::mem::take(&mut self.looks) || self.desk.busy() {
            return vec![];
        }
        let app = only_app(users.iter().map(|user| user.name.as_str()));
        let does = self.desk.toggle(app, now);
        self.carry_out(does, now)
    }

    pub fn answer(&mut self, record: bool, now: Instant) -> Vec<Does> {
        let does = self.desk.answer(record, now);
        self.carry_out(does, now)
    }

    pub fn pause(&mut self, now: Instant) -> Vec<Does> {
        let does = self.desk.pause(now);
        self.carry_out(does, now)
    }

    pub fn resume(&mut self, now: Instant) -> Vec<Does> {
        let does = self.desk.resume(now);
        self.carry_out(does, now)
    }

    pub fn stop(&mut self, now: Instant) -> Vec<Does> {
        let does = self.desk.stop(now);
        self.carry_out(does, now)
    }

    pub fn discard(&mut self, now: Instant) -> Vec<Does> {
        let does = self.desk.discard(now);
        self.carry_out(does, now)
    }

    pub fn go_on(&mut self, now: Instant) {
        self.desk.go_on(now);
    }

    pub fn hide(&mut self, now: Instant) {
        if self.has_icon || !self.desk.busy() {
            return self.desk.hide();
        }
        self.hidden = self.desk.panel(now).map(|panel| panel.note);
    }

    pub fn show(&mut self) {
        self.hidden = None;
        self.desk.show();
    }

    /// Deletes a call. One that is recorded or transcribed stops first.
    pub fn delete(&mut self, id: &str, now: Instant) -> Vec<Does> {
        let does = self.desk.delete(id, now);
        self.carry_out(does, now)
    }

    /// Transcribes a call once more. On the disk it waits for that already.
    pub fn again(&mut self, id: &str) -> Vec<Does> {
        let Some(queue) = &mut self.queue else {
            self.again.push(id.into());
            return vec![];
        };
        queue.add(id);
        let mut does = vec![Does::Changed(id.into())];
        does.extend(self.next());
        does
    }

    /// Tyts is asked to quit. None: no recording is in the way. Else `Does::Quit` comes when it no
    /// longer is. Asked once more, while the question stands, it is answered: stop and save.
    pub fn may_quit(&mut self, now: Instant) -> Option<Vec<Does>> {
        self.looks = false;
        if !self.desk.busy() || self.quitting == Quitting::Over {
            return None;
        }
        if self.quitting == Quitting::Asks {
            return Some(self.quit(true, now));
        }
        if self.quitting == Quitting::No {
            let saving = |panel: Panel| panel.stage == PanelStage::Saving;
            self.desk.show();
            let is_saved = self.desk.panel(now).is_some_and(saving);
            // There is nothing to ask about.
            self.quitting = if is_saved {
                Quitting::Waits
            } else {
                Quitting::Asks
            };
        }
        Some(vec![])
    }

    /// Tyts quits after the last word of the recording. Not for long: see `waited`.
    pub fn waits_to_quit(&self) -> bool {
        self.quitting == Quitting::Waits
    }

    /// "Stop and save", or not to quit.
    pub fn quit(&mut self, stop: bool, now: Instant) -> Vec<Does> {
        if self.quitting != Quitting::Asks {
            return vec![];
        }
        if !stop {
            self.quitting = Quitting::No;
            return vec![];
        }
        self.quitting = Quitting::Waits;
        self.stop(now)
    }

    /// The last word of the recording did not come in time. Its sound is on the disk, and the next
    /// start finds it.
    pub fn waited(&mut self) -> Vec<Does> {
        if self.quitting != Quitting::Waits {
            return vec![];
        }
        self.quitting = Quitting::Over;
        vec![Does::Quit]
    }

    /// Tyts ends now.
    pub fn leave(&mut self) {
        self.left = true;
        self.looks = false;
        self.start = None;
        if let Some(queue) = &mut self.queue {
            queue.leave();
        }
    }

    // What is told.

    /// The queue as the last end of Tyts left it.
    pub fn ready(&mut self, queue: Queue, now: Instant) -> Vec<Does> {
        self.queue = Some(queue);
        if self.left {
            self.leave();
            return vec![];
        }
        let mut does = Vec::new();
        for id in std::mem::take(&mut self.removed) {
            does.extend(self.carry_out(vec![CallDo::Delete(id)], now));
        }
        for id in std::mem::take(&mut self.again) {
            does.extend(self.again(&id));
        }
        does.extend(self.ask());
        does.extend(self.next());
        does
    }

    /// The panel is on the screen: a recording that waited for it goes on.
    pub fn appeared(&mut self) -> Vec<Does> {
        self.untold = false;
        let had_sign = self.has_icon || self.seen;
        self.seen = true;
        if had_sign {
            return vec![];
        }
        self.ask().into_iter().collect()
    }

    /// The panel is no longer on the screen.
    pub fn gone(&mut self) {
        self.seen = false;
    }

    /// The panel did not come to the screen. If it had to, a recording is stopped and saved: none goes on
    /// without a sign, and Tyts can always be left.
    pub fn unseen(&mut self, now: Instant) -> Vec<Does> {
        if !self.needs_panel(now) {
            return vec![];
        }
        self.untold = !self.has_icon;
        if self.quitting == Quitting::Asks {
            return self.quit(true, now);
        }
        if self.desk.busy() {
            return self.stop(now);
        }
        // A question nobody sees.
        self.desk.hide();
        vec![]
    }

    /// The person was asked for the microphone, whatever they said: the others are recorded without it.
    /// `number`: of the recording it was asked for; that one may be stopped by now, and another wait.
    pub fn may_start(&mut self, number: u64) -> Vec<Does> {
        let start = self.start.take_if(|wanted| wanted.number == number);
        start.map(Does::Start).into_iter().collect()
    }

    pub fn settings(&mut self, mode: CallAuto, skip: &[String], now: Instant) -> Vec<Does> {
        let does = self.desk.settings(mode, skip, now);
        self.carry_out(does, now)
    }

    /// As `CallDesk::look`.
    pub fn look(
        &mut self,
        users: Option<&[MicUser]>,
        blocked: Option<&'static str>,
        now: Instant,
    ) -> Vec<Does> {
        let leaves = (self.left || self.quitting != Quitting::No).then_some("Tyts is quitting");
        let does = self.desk.look(users, blocked.or(leaves), now);
        self.carry_out(does, now)
    }

    pub fn told(&mut self, number: u64, what: Recorded, now: Instant) -> Vec<Does> {
        let changed = match &what {
            Recorded::Began { id } | Recorded::Ended(Ended::Saved { id, .. }) => Some(id.clone()),
            // It may have been there, and is deleted.
            Recorded::Ended(_) => self.desk.recording().map(str::to_owned),
            _ => None,
        };
        let does = self.desk.told(number, what, now);
        let mut does = self.carry_out(does, now);
        does.extend(changed.map(Does::Changed));
        does
    }

    pub fn tick(&mut self, now: Instant) -> Vec<Does> {
        let does = self.desk.tick(now);
        self.carry_out(does, now)
    }

    pub fn progress(&mut self, share: f64) -> Vec<Does> {
        if let Some(queue) = &mut self.queue {
            queue.progress(share);
        }
        let now = self.transcribing();
        now.map(|(id, _)| Does::Changed(id.into()))
            .into_iter()
            .collect()
    }

    /// The transcribing is over, one way or another.
    pub fn transcribed(&mut self) -> Vec<Does> {
        let Some(queue) = &mut self.queue else {
            return vec![];
        };
        let id = queue.now().map(|(id, _)| Does::Changed(id.into()));
        let delete = queue.ended().map(Does::Remove);
        let mut does: Vec<Does> = delete.or(id).into_iter().collect();
        does.extend(self.next());
        does
    }

    // Inside.

    /// For the microphone, once the queue is there and something tells of the recording.
    fn ask(&self) -> Option<Does> {
        let may = self.queue.is_some() && (self.has_icon || self.seen);
        let start = self.start.as_ref().filter(|_| may)?;
        Some(Does::AskMicrophone(start.number))
    }

    fn next(&mut self) -> Option<Does> {
        self.queue.as_mut()?.take().map(Does::Transcribe)
    }

    fn carry_out(&mut self, todo: Vec<CallDo>, now: Instant) -> Vec<Does> {
        let mut does = Vec::new();
        for what in todo {
            match what {
                CallDo::Start(wanted) => {
                    self.start = Some(wanted);
                    does.extend(self.ask());
                }
                CallDo::Pause => does.push(Does::Pause),
                CallDo::Resume => does.push(Does::Resume),
                CallDo::Stop | CallDo::Discard if self.start.is_some() => {
                    // Nothing has begun.
                    if let Some(Wanted { number, .. }) = self.start.take() {
                        let nothing = Recorded::Ended(Ended::Nothing);
                        self.desk.told(number, nothing, now);
                    }
                }
                CallDo::Stop => does.push(Does::Stop),
                CallDo::Discard => does.push(Does::Discard),
                CallDo::ConsentSeen => does.push(Does::ConsentSeen),
                CallDo::Transcribe(id) => {
                    if let Some(queue) = &mut self.queue {
                        queue.add(&id);
                    }
                    does.extend(self.next());
                }
                CallDo::Delete(id) => match &mut self.queue {
                    None => self.removed.push(id),
                    Some(queue) => {
                        if queue.remove(&id) {
                            does.push(Does::Remove(id));
                        }
                    }
                },
                CallDo::Missed(why) => does.push(Does::Missed(why)),
            }
        }
        if !self.desk.busy() {
            self.hidden = None;
            match std::mem::replace(&mut self.quitting, Quitting::No) {
                Quitting::Waits => does.push(Does::Quit),
                // It ended by itself: there is nothing to ask about any more.
                Quitting::Asks | Quitting::Over | Quitting::No => {}
            }
        }
        does
    }
}

#[cfg(test)]
mod tests;

mod own;

use super::play::tests::{SILENT, hear as hear_sound, plays, quiet_player, track};
use super::*;
use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;

use slint::platform::software_renderer::{PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{LogicalPosition, Rgba8Pixel, SharedPixelBuffer};
use tempfile::TempDir;
use tyts_calls::{Ended, Line, Recorded, Why};
use tyts_core::Theme;
use tyts_platform::Access;

use crate::Page;
use crate::general::General;
use crate::keys::{Action, Hearing};
use crate::layout::Layouts;
use crate::phrases::Phrases;
use crate::state::{Problem, State as TytsState};
use crate::window::{
    View, create, draw_as, draw_to_memory, save_picture, show as show_window, size_in_memory,
};

const SAID: [&str; 4] = [
    "the reeds are high this year",
    "and the fog stays till noon",
    "then we count the herons later",
    "I will bring the boat",
];

/// The page over a folder of invented calls. What it asks of the disk is done at once.
struct Place {
    dir: TempDir,
    calls: Calls,
    page: CallsPage,
}

impl Place {
    fn new() -> Place {
        let dir = tempfile::tempdir().unwrap();
        Place {
            calls: Calls::new(dir.path().join("calls")),
            page: CallsPage::new(quiet_player),
            dir,
        }
    }

    /// With one call of four lines and three seconds of sound.
    fn with_call() -> (Place, String) {
        let place = Place::new();
        let id = place.add("Herons", &SAID);
        for (side, name) in [(Track::Microphone, "a"), (Track::Computer, "b")] {
            let from = track(place.dir.path(), name, &[0.25, 0.25, 0.25]);
            fs::rename(from, place.calls.track(&id, side).unwrap()).unwrap();
        }
        (place, id)
    }

    fn add(&self, title: &str, said: &[&str]) -> String {
        let id = self
            .calls
            .create(Kind::Call, title, Some("Zoom"))
            .unwrap()
            .id;
        let lines: Vec<Line> = said
            .iter()
            .enumerate()
            .map(|(i, text)| Line {
                who: [Track::Microphone, Track::Computer][i % 2],
                start: i as f64 * 0.75,
                end: i as f64 * 0.75 + 0.7,
                text: (*text).into(),
                edited: false,
            })
            .collect();
        self.calls.save_lines(&id, &lines).unwrap();
        self.change(&id, |call| {
            call.state = State::Done;
            call.seconds = 3.0;
        });
        id
    }

    fn change(&self, id: &str, how: impl FnOnce(&mut Call)) {
        self.calls.change(id, how).unwrap();
    }

    fn finish(&mut self, does: Vec<Do>) {
        let mut does = std::collections::VecDeque::from(does);
        while let Some(what) = does.pop_front() {
            does.extend(self.page.hear(disk::carry_out(&self.calls, what)));
        }
    }

    fn ask(&mut self, what: CallsWish, number: i32, text: &str) {
        let does = self.page.carry_out(wish(what, number, text));
        self.finish(does);
    }

    fn wish(&mut self, what: CallsWish) {
        self.ask(what, 0, "");
    }

    fn open(&mut self, id: &str) {
        self.wish(CallsWish::Arrived);
        self.ask(CallsWish::Open, 0, id);
    }

    fn save(&mut self) {
        let does = self.page.save();
        self.finish(does);
    }

    fn there(&self) -> &Opened {
        let open = self.page.open.as_ref().expect("a call is open");
        let there = open.there.as_ref().expect("it was read");
        there.as_ref().unwrap_or_else(|why| panic!("{why}"))
    }

    fn titles(&self) -> Vec<&str> {
        let list = self.page.list.as_ref().expect("the list was read");
        list.iter().map(|(call, _)| call.title.as_str()).collect()
    }

    /// The texts of the lines, on the disk.
    fn said(&self, id: &str) -> Vec<String> {
        let lines = self.calls.lines(id).unwrap();
        lines.into_iter().map(|line| line.text).collect()
    }

    /// Nothing of this call can be written: a folder stands where its files are to be.
    fn block(&self, id: &str, name: &str) {
        let file = self.calls.folder(id).unwrap().join(name);
        fs::rename(&file, self.dir.path().join("aside")).unwrap();
        fs::create_dir_all(file.join("full")).unwrap();
    }

    /// The file can be read, and not written.
    fn refuse(&self, id: &str, name: &str) {
        let folder = self.calls.folder(id).unwrap();
        fs::create_dir_all(folder.join(format!("{name}.new")).join("full")).unwrap();
    }

    fn accept(&self, id: &str, name: &str) {
        let folder = self.calls.folder(id).unwrap();
        fs::remove_dir_all(folder.join(format!("{name}.new"))).unwrap();
    }

    fn unblock(&self, id: &str, name: &str) {
        let file = self.calls.folder(id).unwrap().join(name);
        fs::remove_dir_all(&file).unwrap();
        fs::rename(self.dir.path().join("aside"), &file).unwrap();
    }
}

fn wish(what: CallsWish, number: i32, text: &str) -> Wish {
    Wish {
        what,
        number,
        text: text.into(),
    }
}

#[test]
fn the_calls_are_listed_and_looked_for() {
    let (mut place, _) = Place::with_call();
    place.add("Boats", &["the oars are wet"]);
    place.wish(CallsWish::Arrived);
    let mut titles = place.titles();
    titles.sort_unstable();
    assert_eq!(titles, ["Boats", "Herons"]);

    place.ask(CallsWish::Search, 0, "oars");
    assert_eq!(place.titles(), ["Boats"]);
    let list = place.page.list.as_ref().unwrap();
    assert!(list[0].1.contains("oars"));
    // Still so when the page is left and come back to.
    place.wish(CallsWish::Left);
    place.wish(CallsWish::Arrived);
    assert_eq!(place.titles(), ["Boats"]);
}

#[test]
fn an_answer_that_is_late_changes_nothing() {
    let (mut place, id) = Place::with_call();
    let other = place.add("Boats", &["the oars are wet"]);
    let first = place.page.carry_out(wish(CallsWish::Search, 0, "oars"));
    let second = place.page.carry_out(wish(CallsWish::Search, 0, "reeds"));
    place.finish(second);
    place.finish(first);
    assert_eq!(place.titles(), ["Herons"]);

    let first = place.page.carry_out(wish(CallsWish::Open, 0, &id));
    let back = place.page.carry_out(wish(CallsWish::Back, 0, ""));
    let second = place.page.carry_out(wish(CallsWish::Open, 0, &other));
    place.finish(second);
    place.finish(back);
    place.finish(first);
    assert_eq!(place.there().call.title, "Boats");
}

#[test]
fn what_is_written_is_saved_by_itself_and_leaving_does_not_wait() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::WriteTitle, 0, "Cr");
    place.ask(CallsWish::WriteTitle, 0, "Cranes");
    place.ask(CallsWish::WriteName, 1, "Olena");
    assert_eq!(place.calls.list()[0].title, "Herons", "too early");
    place.save();
    let call = &place.calls.list()[0];
    assert_eq!(call.title, "Cranes");
    assert_eq!(call.names, [None, Some("Olena".into())]);
    assert!(place.page.edits.is_empty());
    assert_eq!(place.there().call.title, "Cranes");
    assert_eq!(place.titles(), ["Cranes"]);

    for (leave, notes) in [(CallsWish::Back, "one"), (CallsWish::Left, "two")] {
        place.open(&id);
        place.ask(CallsWish::WriteNotes, 0, notes);
        place.wish(leave);
        assert_eq!(place.calls.notes(&id).unwrap(), notes);
    }
    place.open(&id);
    place.ask(CallsWish::WriteNotes, 0, "three");
    let does = place.page.close();
    place.finish(does);
    assert_eq!(place.calls.notes(&id).unwrap(), "three");
    assert!(place.page.list.is_none() && place.page.open.is_none());
}

/// The person writes on while the disk is at the earlier text.
#[test]
fn what_is_written_meanwhile_is_not_taken_for_saved() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::WriteNotes, 0, "the");
    let first = place.page.save();
    assert_eq!(first.len(), 1);
    assert!(place.page.save().is_empty(), "it is on its way");
    place.ask(CallsWish::WriteNotes, 0, "the lake");
    place.finish(first);
    assert_eq!(place.page.text(Field::Notes), "the lake");
    place.save();
    assert_eq!(place.calls.notes(&id).unwrap(), "the lake");
}

#[test]
fn what_cannot_be_saved_stays_and_is_tried_again() {
    let (mut place, id) = Place::with_call();
    place.calls.save_notes(&id, "old").unwrap();
    place.open(&id);
    place.block(&id, "notes.txt");
    place.ask(CallsWish::WriteNotes, 0, "new");
    place.save();
    assert!(place.page.trouble().is_some());
    assert_eq!(place.page.text(Field::Notes), "new");
    // Also when the call is opened again.
    place.unblock(&id, "notes.txt");
    place.wish(CallsWish::Back);
    assert_eq!(place.calls.notes(&id).unwrap(), "new");
    place.open(&id);
    assert_eq!(place.page.text(Field::Notes), "new");
    assert!(place.page.trouble().is_none());
}

#[test]
fn a_line_is_corrected() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::Fix, 1, "");
    assert_eq!(place.page.begun, Some(1));
    place.ask(CallsWish::WriteLine, 1, "and the fog  stays\ntill two");
    assert_eq!(place.page.begun, None);
    place.save();
    assert_eq!(place.said(&id), SAID, "only when the person says so");
    place.ask(CallsWish::SaveLine, 1, "and the fog  stays\ntill two");
    assert_eq!(place.said(&id)[1], "and the fog stays till two");
    let line = &place.there().lines[1];
    assert!(line.edited && line.text == "and the fog stays till two");
    assert!(place.page.edits.is_empty());

    // Nothing written, or the same: the line stays as it was, not edited.
    for text in ["", "  ", SAID[2]] {
        place.ask(CallsWish::Fix, 2, "");
        place.ask(CallsWish::SaveLine, 2, text);
    }
    place.ask(CallsWish::Fix, 2, "");
    place.ask(CallsWish::WriteLine, 2, "no");
    place.ask(CallsWish::StopFix, 2, "");
    assert!(place.page.edits.is_empty());
    let lines = place.calls.lines(&id).unwrap();
    assert!(lines[2].text == SAID[2] && !lines[2].edited);
}

#[test]
fn a_correction_not_finished_outlives_the_page_and_the_window() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::Fix, 3, "");
    place.ask(CallsWish::WriteLine, 3, "I will bring both boats");
    place.wish(CallsWish::Back);
    let does = place.page.close();
    place.finish(does);
    assert_eq!(place.said(&id), SAID);
    place.open(&id);
    assert_eq!(place.page.text(Field::Line(3)), "I will bring both boats");
    assert_eq!(place.page.begun, None, "nobody asked for the keyboard");
    place.ask(CallsWish::SaveLine, 3, "I will bring both boats");
    assert_eq!(place.said(&id)[3], "I will bring both boats");
}

#[test]
fn before_quitting_everything_written_is_saved() {
    let mut whole = Whole::new();
    let id = whole.id.clone();
    whole.ask(CallsWish::WriteTitle, 0, "Cranes");
    whole.ask(CallsWish::Fix, 0, "");
    whole.ask(CallsWish::Fix, 3, "");
    whole.ask(CallsWish::WriteLine, 3, "I will bring both boats");
    whole.quit();
    assert_eq!(whole.app.jobs.quits, Quits::Waits);
    whole.finish();
    assert_eq!(whole.app.jobs.quits, Quits::Now);
    assert_eq!(whole.place.calls.list()[0].title, "Cranes");
    assert_eq!(whole.place.said(&id)[3], "I will bring both boats");
    let lines = whole.place.calls.lines(&id).unwrap();
    assert!(!lines[0].edited, "nothing was written there");

    let mut whole = Whole::new();
    whole.quit();
    assert_eq!(whole.app.jobs.quits, Quits::Now, "nothing is written");
}

#[test]
fn what_cannot_be_saved_is_told_before_quitting() {
    draw_to_memory();
    let mut whole = Whole::new();
    let id = whole.id.clone();
    whole.ask(CallsWish::Fix, 3, "");
    whole.ask(CallsWish::WriteLine, 3, "I will bring both boats");
    whole.place.block(&id, "text.json");
    whole.quit();
    whole.finish();
    assert_eq!(whole.app.jobs.quits, Quits::Told);
    let ui = whole.app.window.as_ref().unwrap();
    assert!(ui.get_page() == Page::Calls);
    assert_eq!(whole.loses(), 1);
    assert_eq!(
        whole.app.calls.page.text(Field::Line(3)),
        "I will bring both boats"
    );
    // Written on, it is another wish.
    whole.ask(CallsWish::WriteLine, 3, "I will bring a boat");
    assert_eq!(whole.app.jobs.quits, Quits::No);
    assert_eq!(whole.loses(), 0);
    whole.quit();
    assert_eq!(whole.app.jobs.quits, Quits::Waits);
    // The disk does not answer.
    whole.app.waited();
    assert_eq!(whole.app.jobs.quits, Quits::Told);
    whole.quit();
    assert_eq!(whole.app.jobs.quits, Quits::Now, "the person knows");
}

/// One wait, one warning, one more asking, whatever is not saved.
#[test]
fn the_end_waits_for_the_calls_and_the_files_together() {
    draw_to_memory();
    for calls_first in [true, false] {
        for asks_again in [true, false] {
            let mut whole = Whole::new();
            let id = whole.id.clone();
            let run = || crate::jobs::Going::Restore;
            whole.app.start_job(run(), true, || (), |_, _| {});
            whole
                .app
                .when_free(|app| app.state.change(|s| s.dictate_key = "F9".into()));
            whole.ask(CallsWish::WriteNotes, 0, "two boats");
            whole.quit();
            whole.app.waited();
            assert_eq!(whole.app.jobs.quits, Quits::Told);
            assert_eq!(whole.loses(), 1);
            if asks_again {
                whole.quit();
                assert_eq!(whole.app.jobs.quits, Quits::Now);
                continue;
            }
            for calls in [calls_first, !calls_first] {
                assert_eq!(whole.app.jobs.quits, Quits::Told);
                if calls {
                    whole.finish();
                } else {
                    let job = whole.jobs.borrow_mut().pop().unwrap();
                    job()(&mut whole.app);
                }
            }
            whole.log_is_read();
            assert_eq!(whole.app.jobs.quits, Quits::Now);
            assert_eq!(whole.place.calls.notes(&id).unwrap(), "two boats");
            assert_eq!(whole.app.state.settings.dictate_key, "F9");
        }
    }
}

#[test]
fn while_the_text_is_being_made_the_lines_are_not_corrected() {
    let (mut place, id) = Place::with_call();
    for state in [State::Recording, State::Waiting, State::Transcribing] {
        place.change(&id, |call| call.state = state);
        place.open(&id);
        place.ask(CallsWish::Fix, 1, "");
        assert!(place.page.edits.is_empty());
        for not in [CallsWish::Again, CallsWish::DeleteSound] {
            assert!(!place.page.menu().contains(&not));
            place.wish(not);
            assert_eq!(place.page.asks(), CallsAsks::Nothing);
        }
        // The rest is the person's at any time.
        place.ask(CallsWish::WriteTitle, 0, "Cranes");
        place.save();
        assert_eq!(place.calls.list()[0].title, "Cranes");
        place.wish(CallsWish::Back);
    }
    assert!(place.page.menu().is_empty(), "no call is open");
}

#[test]
fn transcribing_again_asks_only_when_edits_would_be_lost() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.wish(CallsWish::Again);
    assert_eq!(place.page.asks(), CallsAsks::Nothing);
    assert!(place.there().call.state == State::Waiting);

    place.change(&id, |call| call.state = State::Done);
    place.open(&id);
    place.ask(CallsWish::Fix, 0, "");
    place.ask(CallsWish::WriteLine, 0, "the reeds are low");
    place.wish(CallsWish::Again);
    assert_eq!(place.page.asks(), CallsAsks::Again);
    place.wish(CallsWish::Cancel);
    assert_eq!(place.page.asks(), CallsAsks::Nothing);
    place.wish(CallsWish::Agree);
    assert!(
        place.calls.list()[0].state == State::Done,
        "nothing is asked"
    );
    place.ask(CallsWish::SaveLine, 0, "the reeds are low");
    place.wish(CallsWish::Again);
    assert_eq!(place.page.asks(), CallsAsks::Again);
    place.ask(CallsWish::Fix, 1, "");
    place.ask(CallsWish::WriteLine, 1, "no fog");
    place.wish(CallsWish::Agree);
    assert!(place.calls.list()[0].state == State::Waiting);
    assert!(
        place.page.edits.is_empty(),
        "of lines that will not be there"
    );
}

#[test]
fn a_call_is_deleted_when_the_person_says_yes() {
    let (mut place, id) = Place::with_call();
    place.add("Boats", &["the oars are wet"]);
    place.open(&id);
    place.ask(CallsWish::Fix, 0, "");
    place.ask(CallsWish::Play, 0, "");
    assert!(plays());
    place.wish(CallsWish::Delete);
    assert_eq!(place.page.asks(), CallsAsks::Delete);
    place.wish(CallsWish::Cancel);
    assert_eq!(place.calls.list().len(), 2);
    assert!(plays());

    place.wish(CallsWish::Delete);
    place.wish(CallsWish::Agree);
    assert!(!plays());
    assert_eq!(place.calls.list().len(), 1);
    assert!(place.page.open.is_none() && place.page.edits.is_empty());
    assert_eq!(place.titles(), ["Boats"]);
}

#[test]
fn a_call_that_cannot_be_deleted_stays_and_that_is_told() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    let file = place.calls.folder(&id).unwrap().join("call.json");
    let newer = fs::read_to_string(&file)
        .unwrap()
        .replace("\"done\"", "\"dreamt\"");
    fs::write(&file, newer).unwrap();
    place.wish(CallsWish::Delete);
    place.wish(CallsWish::Agree);
    assert!(place.page.outcome == Some(Outcome::NotDeleted(Trouble::Newer)));
    assert!(place.page.open.is_some());
    // What is written of it is not lost either.
    place.ask(CallsWish::WriteTitle, 0, "Cranes");
    place.save();
    assert_eq!(place.page.trouble(), Some(Trouble::Newer));
    assert_eq!(place.page.text(Field::Title), "Cranes");
}

#[test]
fn the_sound_alone_is_deleted() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.wish(CallsWish::Play);
    place.wish(CallsWish::DeleteSound);
    assert_eq!(place.page.asks(), CallsAsks::DeleteSound);
    place.wish(CallsWish::Agree);
    assert!(!plays());
    assert!(matches!(place.page.outcome, Some(Outcome::SoundDeleted(size)) if size > 90_000));
    assert!(place.there().tracks.is_empty());
    assert_eq!(place.said(&id), SAID);
    for not in [CallsWish::Again, CallsWish::DeleteSound] {
        assert!(!place.page.menu().contains(&not));
    }
    place.wish(CallsWish::Play);
    assert!(!plays());
}

#[test]
fn a_line_is_heard_from_its_beginning() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::PlayLine, 2, "");
    assert!(plays());
    assert_eq!(place.page.at(), 1.5);
    assert_eq!(place.page.now_line(), Some(2));
    hear_sound(place.page.playing.as_ref().unwrap(), 12_800);
    assert!(place.page.tick());
    assert_eq!(place.page.at(), 2.3);
    assert_eq!(place.page.now_line(), Some(3));

    // Stopped, it goes on from there.
    place.wish(CallsWish::Play);
    assert!(!plays());
    assert_eq!(place.page.at(), 2.3);
    place.wish(CallsWish::Play);
    assert!(plays());
    assert_eq!(place.page.at(), 2.3);

    // The place is chosen, playing or not. In thousandths.
    place.ask(CallsWish::Seek, 500, "");
    assert!(plays());
    assert_eq!(place.page.at(), 0.5);
    place.wish(CallsWish::Play);
    place.ask(CallsWish::Seek, 99_000, "");
    assert!(!plays());
    assert_eq!(place.page.at(), 3.0);

    // At the end it begins anew.
    place.wish(CallsWish::Play);
    assert_eq!(place.page.at(), 0.0);
    hear_sound(place.page.playing.as_ref().unwrap(), 99_999);
    assert!(place.page.tick());
    assert!(!plays() && place.page.at() == 0.0);
    assert!(!place.page.tick(), "nothing plays");
}

#[test]
fn nothing_plays_when_the_page_is_left_or_a_call_is_recorded() {
    let (mut place, id) = Place::with_call();
    for leave in [CallsWish::Back, CallsWish::Left] {
        place.open(&id);
        place.wish(CallsWish::Play);
        assert!(plays());
        place.wish(leave);
        assert!(!plays());
    }
    place.open(&id);
    place.wish(CallsWish::Play);
    let does = place.page.close();
    place.finish(does);
    assert!(!plays());

    place.open(&id);
    place.wish(CallsWish::Play);
    let recording = |id: Option<&str>| Work {
        recording: id.map(String::from),
        now: None,
    };
    place.page.work(recording(Some("another")));
    assert!(!plays());
    place.wish(CallsWish::Play);
    place.ask(CallsWish::PlayLine, 1, "");
    assert!(!plays());
    place.page.work(recording(None));
    place.wish(CallsWish::Play);
    assert!(plays());
}

#[test]
fn without_a_player_the_person_is_told() {
    let (mut place, id) = Place::with_call();
    place.page.player = play::no_player;
    place.open(&id);
    place.wish(CallsWish::Play);
    assert!(place.page.outcome == Some(Outcome::NotPlayed));
    assert!(place.page.playing.is_none());
}

#[test]
fn a_call_changed_by_others_is_read_again() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::WriteTitle, 0, "Cranes");
    place.change(&id, |call| call.state = State::Failed);
    let does = place.page.calls_changed(&id);
    place.finish(does);
    assert!(place.there().call.state == State::Failed);
    assert_eq!(place.page.text(Field::Title), "Cranes", "still written");
}

/// What the disk does and what it says of it, apart: an answer may come at any moment later.
fn answers(place: &Place, does: Vec<Do>) -> Vec<Told> {
    let done = does
        .into_iter()
        .map(|what| disk::carry_out(&place.calls, what));
    done.collect()
}

fn hear_all(place: &mut Place, told: Vec<Told>) {
    for told in told {
        let does = place.page.hear(told);
        place.finish(does);
    }
}

fn on_disk(place: &Place, id: &str, field: Field) -> String {
    let call = &place.calls.list()[0];
    match field {
        Field::Title => call.title.clone(),
        Field::Name(side) => call.names[side].clone().unwrap_or_default(),
        Field::Notes => place.calls.notes(id).unwrap(),
        Field::Line(i) => place.said(id)[i].clone(),
    }
}

/// The person writes one text, then another, then the first again. Whenever the disk answers, the
/// last one is what stays.
#[test]
fn the_last_text_gets_to_the_disk_whenever_the_answers_come() {
    for field in [Field::Title, Field::Name(1), Field::Notes, Field::Line(1)] {
        // Of the answers, how many come before the first text is written again.
        for early in 0..3 {
            let (mut place, id) = Place::with_call();
            place.open(&id);
            let first = "the first".to_owned();
            let write = |place: &mut Place, text: &str| {
                let (what, number) = match field {
                    Field::Title => (CallsWish::WriteTitle, 0),
                    Field::Name(side) => (CallsWish::WriteName, side as i32),
                    Field::Notes => (CallsWish::WriteNotes, 0),
                    Field::Line(i) => (CallsWish::SaveLine, i as i32),
                };
                if let Field::Line(i) = field {
                    place.ask(CallsWish::Fix, i as i32, "");
                }
                let mut does = place.page.carry_out(wish(what, number, text));
                does.extend(place.page.save());
                does
            };
            let mut told = Vec::new();
            for text in [first.as_str(), "B"] {
                let does = write(&mut place, text);
                told.extend(answers(&place, does));
            }
            assert_eq!(told.len(), 2);
            let late = told.split_off(early);
            hear_all(&mut place, told);
            let does = write(&mut place, &first);
            // It is done, but nobody has heard so.
            hear_all(&mut place, late);
            assert_eq!(place.page.text(field), first, "{early}");
            place.finish(does);
            place.save();
            assert_eq!(on_disk(&place, &id, field), first, "{early}");
            assert_eq!(place.page.text(field), first);
            assert!(place.page.edits.is_empty());
            assert!(!place.page.is_busy() && place.page.unsaved() == 0);
        }
    }
}

/// The text of before is an edit too, when another is on its way.
#[test]
fn a_line_written_back_while_the_other_is_on_its_way_is_as_it_was() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::Fix, 1, "");
    let does = place.page.carry_out(wish(CallsWish::SaveLine, 1, "no fog"));
    let told = answers(&place, does);
    place.ask(CallsWish::Fix, 1, "");
    let back = place.page.carry_out(wish(CallsWish::SaveLine, 1, SAID[1]));
    hear_all(&mut place, told);
    place.finish(back);
    assert_eq!(place.said(&id)[1], SAID[1]);
    assert_eq!(place.page.text(Field::Line(1)), SAID[1]);
}

#[test]
fn a_late_failure_does_not_touch_the_newer_text() {
    let (mut place, id) = Place::with_call();
    place.calls.save_notes(&id, "old").unwrap();
    place.open(&id);
    place.block(&id, "notes.txt");
    place.ask(CallsWish::WriteNotes, 0, "A");
    let does = place.page.save();
    let failed = answers(&place, does);
    place.unblock(&id, "notes.txt");
    place.ask(CallsWish::WriteNotes, 0, "B");
    place.ask(CallsWish::WriteNotes, 0, "A");
    hear_all(&mut place, failed);
    assert_eq!(place.page.trouble(), None);
    place.save();
    assert_eq!(place.calls.notes(&id).unwrap(), "A");
    assert!(place.page.edits.is_empty());
}

#[test]
fn the_end_waits_for_the_edit_that_is_on_its_way() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::Fix, 1, "");
    let does = place.page.carry_out(wish(CallsWish::SaveLine, 1, "no fog"));
    // Given up, but the disk has been asked already.
    place.ask(CallsWish::StopFix, 1, "");
    assert!(place.page.finish().is_empty());
    assert!(place.page.is_busy() && place.page.unsaved() == 1);
    place.finish(does);
    assert!(!place.page.is_busy() && place.page.unsaved() == 0);
}

/// The lines cannot be saved before it is known what becomes of them.
#[test]
fn the_end_waits_for_what_becomes_of_the_lines() {
    for refused in [true, false] {
        let (mut place, id) = Place::with_call();
        place.open(&id);
        place.ask(CallsWish::Fix, 1, "");
        place.ask(CallsWish::WriteLine, 1, "no fog");
        place.wish(CallsWish::Again);
        let does = place.page.carry_out(wish(CallsWish::Agree, 0, ""));
        assert!(place.page.finish().is_empty());
        assert!(place.page.is_busy() && place.page.unsaved() == 1);
        if refused {
            place.change(&id, |call| call.state = State::Recording);
        }
        let told = answers(&place, does);
        if refused {
            place.change(&id, |call| call.state = State::Done);
        }
        hear_all(&mut place, told);
        assert!(!place.page.is_busy() && place.page.unsaved() == 0);
        let kept = if refused { "no fog" } else { SAID[1] };
        assert_eq!(place.said(&id)[1], kept);
    }
}

#[test]
fn an_earlier_failure_does_not_stop_a_copy_of_what_was_saved_after() {
    let mut whole = Whole::new();
    let id = whole.id.clone();
    whole.place.refuse(&id, "notes.txt");
    let write = |whole: &mut Whole, text: &str| {
        whole.app.calls_asked(wish(CallsWish::WriteNotes, 0, text));
    };
    write(&mut whole, "one");
    let does = whole.app.calls.page.save();
    whole.app.ask_calls(does);
    let failed = whole.done();
    whole.place.accept(&id, "notes.txt");
    write(&mut whole, "two");
    whole.app.calls_asked(wish(CallsWish::Copy, 0, ""));
    whole.hear(failed);
    whole.finish();
    let copied = whole.copied();
    assert!(copied.len() == 1 && copied[0].contains("two"));
}

#[test]
fn no_line_is_corrected_from_the_asking_until_the_call_is_read_again() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    let does = place.page.carry_out(wish(CallsWish::Again, 0, ""));
    assert_eq!(does.len(), 1);
    assert!(!place.page.editable());
    place.ask(CallsWish::Fix, 1, "");
    assert!(place.page.edits.is_empty());
    // Asked once is enough.
    assert!(
        place
            .page
            .carry_out(wish(CallsWish::Again, 0, ""))
            .is_empty()
    );
    let mut reads = Vec::new();
    for told in answers(&place, does) {
        reads.extend(place.page.hear(told));
    }
    assert!(!place.page.editable(), "what is here is of before");
    place.ask(CallsWish::Fix, 1, "");
    assert!(place.page.edits.is_empty());
    place.finish(reads);
    assert!(place.there().call.state == State::Waiting);

    place.change(&id, |call| call.state = State::Done);
    let does = place.page.calls_changed(&id);
    place.finish(does);
    assert!(place.page.editable());
}

#[test]
fn a_correction_is_there_again_when_the_call_is_not_transcribed() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::Fix, 1, "");
    place.ask(CallsWish::WriteLine, 1, "no fog");
    place.wish(CallsWish::Again);
    let does = place.page.carry_out(wish(CallsWish::Agree, 0, ""));
    // The disk knows better.
    place.change(&id, |call| call.state = State::Transcribing);
    // Not sent while nobody knows what becomes of the lines.
    let line = place.page.carry_out(wish(CallsWish::SaveLine, 1, "no fog"));
    assert!(line.is_empty());
    let told = answers(&place, does);
    assert!(place.calls.list()[0].state == State::Transcribing);
    place.change(&id, |call| call.state = State::Done);
    hear_all(&mut place, told);
    assert!(matches!(place.page.outcome, Some(Outcome::NotAgain(_))));
    assert!(place.page.editable());
    assert_eq!(place.page.text(Field::Line(1)), "no fog");
    place.ask(CallsWish::SaveLine, 1, "no fog");
    assert_eq!(place.said(&id)[1], "no fog");
}

#[test]
fn a_line_is_not_written_into_a_call_that_is_being_transcribed() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::Fix, 1, "");
    place.change(&id, |call| call.state = State::Transcribing);
    place.ask(CallsWish::SaveLine, 1, "no fog");
    assert_eq!(place.said(&id), SAID);
    assert!(place.page.trouble().is_some());
    assert_eq!(place.page.text(Field::Line(1)), "no fog");
}

/// One call is asked about, and another is open when the person says yes.
#[test]
fn only_the_call_that_was_asked_about_is_deleted() {
    for what in [CallsWish::Delete, CallsWish::DeleteSound] {
        let (mut place, id) = Place::with_call();
        let other = place.add("Boats", &["the oars are wet"]);
        let from = track(place.dir.path(), "c", &[0.25]);
        let sound = place.calls.track(&other, Track::Microphone).unwrap();
        fs::rename(from, &sound).unwrap();
        place.open(&id);
        place.wish(what);
        let first = place.page.carry_out(wish(CallsWish::Agree, 0, ""));
        assert_eq!(first.len(), 1);
        // The disk is slow, and the person asks again.
        place.wish(what);
        let second = place.page.carry_out(wish(CallsWish::Agree, 0, ""));
        assert!(second.is_empty(), "it is being done");
        place.wish(what);
        let told = answers(&place, first);
        place.ask(CallsWish::Open, 0, &other);
        hear_all(&mut place, told);
        place.wish(CallsWish::Agree);
        assert!(place.calls.list().iter().any(|call| call.id == other));
        assert!(sound.exists());
        assert_eq!(place.there().call.title, "Boats");
        assert!(place.page.outcome.is_none(), "it is not of this call");
        // This one can be asked about.
        place.wish(what);
        place.wish(CallsWish::Agree);
        assert!(!sound.exists());
    }
}

#[test]
fn a_question_goes_with_its_call() {
    let (mut place, id) = Place::with_call();
    let other = place.add("Boats", &["the oars are wet"]);
    place.open(&id);
    place.wish(CallsWish::Delete);
    place.ask(CallsWish::Open, 0, &other);
    place.wish(CallsWish::Agree);
    assert_eq!(place.calls.list().len(), 2);
    // Not deleted, it can be tried again.
    place.open(&id);
    place.wish(CallsWish::Delete);
    let does = place.page.carry_out(wish(CallsWish::Agree, 0, ""));
    let failed = does.into_iter().map(|_| Told::Deleted {
        id: id.clone(),
        done: Err(Trouble::Newer),
    });
    let failed = failed.collect();
    hear_all(&mut place, failed);
    assert!(place.page.outcome.is_some());
    assert!(place.page.menu().contains(&CallsWish::Delete));
}

/// The person said yes to the deleting, and the disk is slow. What it is to do.
fn delete_slowly(place: &mut Place) -> Vec<Do> {
    place.wish(CallsWish::Delete);
    let does = place.page.carry_out(wish(CallsWish::Agree, 0, ""));
    assert_eq!(does.len(), 1);
    does
}

fn write_in(place: &mut Place, field: Field, text: &str) {
    match field {
        Field::Title => place.ask(CallsWish::WriteTitle, 0, text),
        Field::Name(side) => place.ask(CallsWish::WriteName, side as i32, text),
        Field::Notes => place.ask(CallsWish::WriteNotes, 0, text),
        Field::Line(i) => {
            place.ask(CallsWish::Fix, i as i32, "");
            place.ask(CallsWish::WriteLine, i as i32, text);
        }
    }
}

#[test]
fn a_call_being_deleted_takes_nothing_and_another_does() {
    for field in [Field::Title, Field::Name(1), Field::Notes, Field::Line(1)] {
        for refused in [false, true] {
            let (mut place, id) = Place::with_call();
            let other = place.add("Boats", &["the oars are wet", "so is the rope"]);
            place.open(&id);
            write_in(&mut place, field, "before");
            let does = delete_slowly(&mut place);
            write_in(&mut place, field, "after");
            assert_eq!(place.page.text(field), "before", "{field:?}");
            if let Field::Line(i) = field {
                place.ask(CallsWish::SaveLine, i as i32, "after");
                place.ask(CallsWish::StopFix, i as i32, "");
                assert_eq!(place.page.text(field), "before");
            }
            // It does not go to the disk, where the call is about to be no more.
            assert!(place.page.save().is_empty() && place.page.flying.is_empty());

            place.ask(CallsWish::Open, 0, &other);
            write_in(&mut place, field, "after");
            assert_eq!(place.page.text(field), "after", "of another call");
            let sent = place.page.send_all(|_| true);
            place.finish(sent);
            place.open(&id);

            let told = if refused {
                let done = Err(Trouble::Newer);
                vec![Told::Deleted {
                    id: id.clone(),
                    done,
                }]
            } else {
                answers(&place, does)
            };
            hear_all(&mut place, told);
            let left = place.calls.list().into_iter().any(|call| call.id == id);
            assert_eq!(left, refused);
            if !refused {
                assert!(place.page.edits.is_empty() && place.page.open.is_none());
                continue;
            }
            assert_eq!(place.page.text(field), "before", "{field:?}");
            if !matches!(field, Field::Line(_)) {
                assert!(place.page.edits.is_empty(), "saved by itself: {field:?}");
            }
            write_in(&mut place, field, "after");
            assert_eq!(place.page.text(field), "after", "{field:?}");
        }
    }
}

#[test]
fn a_call_being_deleted_is_not_copied_as_it_was_before_the_edits() {
    let mut whole = Whole::new();
    whole.ask(CallsWish::WriteNotes, 0, "new notes");
    whole.ask(CallsWish::Delete, 0, "");
    whole.ask(CallsWish::Agree, 0, "");
    let deleting = whole.asked.try_iter().count();
    assert_eq!(deleting, 1);
    whole.ask(CallsWish::Copy, 0, "");
    let id = whole.id.clone();
    let done = Err(Trouble::Newer);
    whole.hear(vec![Told::Deleted { id, done }]);
    whole.finish();
    assert!(whole.copied().iter().all(|text| text.contains("new notes")));
}

/// The disk is full: neither the edit of a call nor the phrase is on it.
#[test]
fn a_phrase_and_an_edit_not_written_are_told_of_once() {
    draw_to_memory();
    let mut whole = Whole::new();
    let id = whole.id.clone();
    whole.place.block(&id, "notes.txt");
    let phrases = whole.place.dir.path().join("tyts/dictation.json.new");
    fs::create_dir_all(phrases.join("full")).unwrap();
    whole
        .app
        .keep_phrase("the last".into(), "the last".into(), false);
    whole.ask(CallsWish::WriteNotes, 0, "two boats");
    whole.quit();
    whole.finish();
    // Both are tried once more.
    whole.disk_answers();
    assert_eq!(whole.app.jobs.quits, Quits::Told);
    assert_eq!((whole.loses(), whole.app.unsaved()), (1, 2));
    let ui = whole.app.window.as_ref().unwrap();
    assert!(ui.get_page() == Page::Dictation, "it is copied there");
    whole.quit();
    whole.disk_answers();
    assert_eq!(whole.app.jobs.quits, Quits::Now);
}

/// The person has left Tyts, and may have copied something in another program.
#[test]
fn a_copy_of_a_call_does_not_come_after_tyts_is_asked_to_quit() {
    // A phrase is still being recognized, so Tyts is there for a while.
    let say = |whole: &mut Whole| {
        // A window of its own.
        whole.app.state.settings.dictation_badge = false;
        whole.app.state.dictation.pressed(1);
        whole.app.state.dictation.opened(Instant::now());
        whole.app.state.dictation.finish();
    };
    let job = |whole: &mut Whole| {
        let going = crate::jobs::Going::Restore;
        whole.app.start_job(going, true, || (), |_, _| {});
    };
    let copy = |whole: &mut Whole| {
        whole.ask(CallsWish::Copy, 0, "");
        let late = whole.done();
        assert_eq!(late.len(), 1);
        late
    };

    let mut whole = Whole::new();
    say(&mut whole);
    let late = copy(&mut whole);
    whole.quit();
    whole.hear(late);
    assert_eq!(whole.app.jobs.quits, Quits::Waits);
    assert!(whole.copied().is_empty(), "waiting for a phrase");

    let mut whole = Whole::new();
    job(&mut whole);
    let late = copy(&mut whole);
    whole.quit();
    whole.hear(late);
    assert_eq!(whole.app.jobs.quits, Quits::Waits);
    assert!(whole.copied().is_empty(), "waiting for the files");

    // Its edits are not even on the disk yet.
    let mut whole = Whole::new();
    say(&mut whole);
    whole.ask(CallsWish::WriteNotes, 0, "new notes");
    whole.ask(CallsWish::Copy, 0, "");
    whole.quit();
    whole.finish();
    assert!(whole.copied().is_empty(), "waiting for the edits");
    assert_eq!(whole.place.calls.notes(&whole.id).unwrap(), "new notes");

    // Asked for while Tyts waits, it is wanted until Tyts leaves.
    let mut whole = Whole::new();
    job(&mut whole);
    say(&mut whole);
    whole.quit();
    let late = copy(&mut whole);
    let job = whole.jobs.borrow_mut().pop().unwrap();
    job()(&mut whole.app);
    assert_eq!(whole.app.jobs.quits, Quits::Waits, "for the phrase");
    let words = crate::worker::Told::Heard("the reeds bend".into());
    whole.app.heard(crate::keys::Heard::Told(0, words));
    assert!(whole.app.state.dictation.leaving());
    whole.hear(late);
    assert!(whole.copied().is_empty(), "copied while it waits");
}

/// The person asked Tyts to quit and then writes on. Where they are by now nobody knows: in another
/// program, or in the notes.
#[test]
fn a_phrase_said_before_quitting_is_never_typed() {
    draw_to_memory();
    for recognized in [true, false] {
        for in_window in [true, false] {
            let mut whole = Whole::new();
            whole.app.state.settings.dictation_badge = false;
            let going = crate::jobs::Going::Restore;
            whole.app.start_job(going, true, || (), |_, _| {});
            let recognize = |whole: &mut Whole, text: &str| {
                let does = whole
                    .app
                    .state
                    .dictation
                    .recognized(text.into(), text.into());
                whole.app.perform(does);
            };
            let say = |whole: &mut Whole| {
                whole.app.state.dictation.pressed(1);
                whole.app.state.dictation.opened(Instant::now());
                whole.app.state.dictation.finish();
            };
            say(&mut whole);
            if recognized {
                recognize(&mut whole, "the reeds bend");
            }
            if in_window {
                whole.app.open_window();
                whole.app.window.as_ref().unwrap().set_page(Page::Calls);
            }
            whole.quit();
            whole.ask(CallsWish::WriteNotes, 0, "two boats");
            assert_eq!(whole.app.jobs.quits, Quits::No, "the person writes on");
            if !recognized {
                recognize(&mut whole, "the reeds bend");
            }
            let job = whole.jobs.borrow_mut().pop().unwrap();
            job()(&mut whole.app);
            let case = format!("{recognized} {in_window}");
            assert!(whole.copied().is_empty(), "{case}");
            assert_eq!(whole.app.calls.page.text(Field::Notes), "two boats");
            assert_eq!(whole.app.phrases.list()[0].text, "the reeds bend");
            assert!(!whole.app.phrases.is_unsaved());
            let phase = whole.app.state.dictation.phase();
            assert_eq!(phase, crate::dictation::Phase::Idle, "{case}");

            // The next one is typed as ever.
            whole.typed.lock().unwrap().clear();
            say(&mut whole);
            recognize(&mut whole, "the fog lifts");
            assert_eq!(whole.copied(), ["the fog lifts "], "{case}");
        }
    }
}

/// Quitting may be asked for not only by the icon.
#[test]
fn asked_to_quit_while_it_leaves_tyts_goes_on_leaving() {
    let mut whole = Whole::new();
    whole.app.state.dictation.pressed(1);
    whole.app.state.dictation.opened(Instant::now());
    whole.app.state.dictation.finish();
    // On its way into the program: the log has it.
    let text = String::from("the reeds bend");
    whole.app.state.dictation.recognized(text.clone(), text);
    whole.app.ask_quit();
    assert!(whole.app.state.dictation.leaving());
    whole.app.leaving.stop();
    whole.app.ask_quit();
    assert!(!whole.app.leaving.running(), "it began anew");
    assert_eq!(whole.app.jobs.quits, Quits::No);
}

/// The whole program over the calls, without a window. The test is the disk.
struct Whole {
    app: App,
    place: Place,
    id: String,
    asked: std::sync::mpsc::Receiver<Do>,
    typed: Arc<std::sync::Mutex<Vec<String>>>,
    /// What the disk is to do for the rest of Tyts.
    jobs: Rc<RefCell<Vec<crate::jobs::Job>>>,
    /// What the disk has said, and Tyts has not heard yet.
    late: Vec<Told>,
}

impl Whole {
    /// The call is open.
    fn new() -> Whole {
        let (place, id) = Place::with_call();
        place.calls.save_notes(&id, "old notes").unwrap();
        let (worker, typed) = crate::worker::silent();
        let keys = crate::keys::Keys::new(std::sync::mpsc::channel().0);
        let dir = place.dir.path().join("tyts");
        let calls = Some(place.dir.path().join("calls"));
        let jobs = Rc::<RefCell<Vec<_>>>::default();
        let line = jobs.clone();
        let run = move |job| line.borrow_mut().push(job);
        let mut app = App::new(Some(dir), calls, worker, keys, None, quiet_player, run);
        let (asks, asked) = std::sync::mpsc::channel();
        app.calls.disk = Some(Disk::to(asks));
        let queue = tyts_calls::Queue::start(&app.calls.calls);
        let _ = app.calling.caller.ready(queue, Instant::now());
        let mut whole = Whole {
            app,
            place,
            id,
            asked,
            typed,
            jobs,
            late: vec![],
        };
        whole.open(&whole.id.clone());
        whole
    }

    /// The call is open, and its tracks are as they were recorded.
    fn with_plain_tracks() -> Whole {
        let mut whole = Whole::new();
        for (side, name) in [(Track::Microphone, "a"), (Track::Computer, "b")] {
            let from = track(whole.place.dir.path(), name, &[0.25; 3]);
            fs::rename(from, whole.place.calls.track(&whole.id, side).unwrap()).unwrap();
        }
        whole.app.calls.shrinking.left = true;
        whole
    }

    fn hears_late(&mut self) {
        let told = std::mem::take(&mut self.late);
        self.hear(told);
    }

    fn open(&mut self, id: &str) {
        self.app.calls_asked(wish(CallsWish::Open, 0, id));
        self.finish();
    }

    fn ask(&mut self, what: CallsWish, number: i32, text: &str) {
        self.app.asked(Asked::Calls(wish(what, number, text)));
    }

    fn quit(&mut self) {
        self.log_is_read();
        self.app.picked(crate::tray::Pick::Quit);
    }

    /// An open window has read the translations by now, unless a job has them.
    fn log_is_read(&mut self) {
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            self.app.disk_told();
            if !self.app.disk.is_busy() || !self.jobs.borrow().is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the disk does not answer");
    }

    /// How many times the window tells that quitting loses something.
    fn loses(&self) -> usize {
        let ui = self.app.window.as_ref().unwrap();
        let text = say("app.quitLoses", self.app.state.settings.ui_language);
        ui.get_notices().iter().filter(|n| n.text == text).count()
    }

    /// What the disk says of all that it was asked.
    fn done(&self) -> Vec<Told> {
        answers(&self.place, self.asked.try_iter().collect())
    }

    fn finish(&mut self) {
        loop {
            let told = self.done();
            if told.is_empty() {
                return;
            }
            self.hear(told);
        }
    }

    fn hear(&mut self, told: Vec<Told>) {
        for told in told {
            self.app.calls_told(told);
        }
    }

    /// One that is done after all the others, so that they are done too.
    fn copied(&self) -> Vec<String> {
        self.app.worker.paste("last".into());
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            let mut typed = self.typed.lock().unwrap().clone();
            if typed.pop_if(|text| text == "last").is_some() {
                return typed;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the worker is silent");
    }

    fn told_wrong(&self) -> bool {
        let outcome = self.app.calls.page.outcome.as_ref();
        outcome.is_some_and(|outcome| tell(outcome, Lang::En).1)
    }
}

#[test]
fn a_copy_and_a_file_have_what_was_just_written() {
    let mut whole = Whole::new();
    whole
        .app
        .calls_asked(wish(CallsWish::WriteNotes, 0, "new notes"));
    whole.app.calls_asked(wish(CallsWish::Copy, 0, ""));
    // Written after that: it is of the next copy.
    whole.finish();
    let copied = whole.copied();
    assert_eq!(copied.len(), 1);
    assert!(copied[0].starts_with("copy ") && copied[0].contains("new notes"));

    let file = whole.place.dir.path().join("a.txt");
    let theirs = whole.place.dir.path().join("a.txt.new");
    fs::write(&theirs, "theirs").unwrap();
    whole
        .app
        .calls_asked(wish(CallsWish::WriteNotes, 0, "newer notes"));
    let id = whole.id.clone();
    whole.app.export_to(id, Format::Txt, Lang::En, file.clone());
    // The window is closed meanwhile: the file is wanted all the same.
    whole.app.close_calls();
    whole.finish();
    assert!(fs::read_to_string(&file).unwrap().contains("newer notes"));
    assert_eq!(fs::read(&theirs).unwrap(), b"theirs");
}

#[test]
fn what_is_not_saved_is_neither_copied_nor_exported_as_it_was() {
    let mut whole = Whole::new();
    let id = whole.id.clone();
    whole.place.refuse(&id, "notes.txt");
    whole
        .app
        .calls_asked(wish(CallsWish::WriteNotes, 0, "new notes"));
    let file = whole.place.dir.path().join("a.txt");
    whole.app.calls_asked(wish(CallsWish::Copy, 0, ""));
    let first = whole.done();
    whole.place.accept(&id, "notes.txt");
    whole.hear(first);
    whole.finish();
    assert!(whole.told_wrong());
    assert!(whole.copied().is_empty());

    whole.place.refuse(&id, "notes.txt");
    let format = Format::Txt;
    whole
        .app
        .export_to(id.clone(), format, Lang::En, file.clone());
    let first = whole.done();
    whole.place.accept(&id, "notes.txt");
    whole.hear(first);
    whole.finish();
    assert!(whole.told_wrong());
    assert!(!file.exists());

    // Nor when a line could not be saved.
    whole.app.calls_asked(wish(CallsWish::Fix, 1, ""));
    whole.place.refuse(&id, "text.json");
    whole
        .app
        .calls_asked(wish(CallsWish::SaveLine, 1, "no fog"));
    let first = whole.done();
    whole.place.accept(&id, "text.json");
    whole.hear(first);
    whole.app.calls_asked(wish(CallsWish::Copy, 0, ""));
    whole.finish();
    assert!(whole.told_wrong());
    assert!(whole.copied().is_empty());
}

#[test]
fn a_copy_that_comes_late_is_nobodys() {
    let phrase = |whole: &mut Whole| {
        let log = &mut whole.app.phrases.log;
        log.add("the fog lifts".into(), None).unwrap();
        let at = whole.app.phrases.list()[0].at;
        whole.app.asked(Asked::Copy(at));
    };
    let closed = |whole: &mut Whole| whole.app.close_calls();
    let other = |whole: &mut Whole| {
        let id = whole.place.add("Boats", &["the oars are wet"]);
        whole.app.calls_asked(wish(CallsWish::Open, 0, &id));
    };
    let field = |whole: &mut Whole| {
        // No window has it, and it is the person's all the same.
        whole
            .app
            .asked(Asked::Clipboard(crate::window::Clip::Copy, 1));
    };
    type Meanwhile<'a> = (&'a dyn Fn(&mut Whole), usize);
    let meanwhile: [Meanwhile; 4] = [(&phrase, 1), (&closed, 0), (&other, 0), (&field, 0)];
    for (i, (meanwhile, copies)) in meanwhile.into_iter().enumerate() {
        let mut whole = Whole::new();
        whole.app.calls_asked(wish(CallsWish::Copy, 0, ""));
        let late = whole.done();
        assert_eq!(late.len(), 1);
        meanwhile(&mut whole);
        whole.hear(late);
        whole.finish();
        assert_eq!(whole.copied().len(), copies, "{i}");
        assert!(whole.app.calls.page.outcome.is_none(), "{i}");
    }
    // Asked twice, it is copied once.
    let mut whole = Whole::new();
    whole.app.calls_asked(wish(CallsWish::Copy, 0, ""));
    let late = whole.done();
    whole.app.calls_asked(wish(CallsWish::Copy, 0, ""));
    whole.hear(late);
    whole.finish();
    assert_eq!(whole.copied().len(), 1);
}

#[test]
fn a_file_is_offered_under_the_title() {
    for (title, name) in [
        ("Herons", "Herons.txt"),
        ("Zoom · 6 November 14:30", "Zoom · 6 November 14.30.txt"),
        ("a/b\\c<d>\"e\"|f?*\n", "a.b.c.d..e..f.txt"),
        ("..", "Call.txt"),
        ("", "Call.txt"),
        ("con", "con_.txt"),
        ("чапля. ", "чапля.txt"),
    ] {
        assert_eq!(file_name(title, "txt", "Call"), name);
    }
    let long = file_name(&"ч".repeat(300), "json", "Call");
    assert!(long.len() < 200 && long.ends_with("ч.json"));
}

#[test]
fn how_calls_are_recorded_is_set() {
    let mut settings = Settings::default();
    for (i, auto) in AUTO.into_iter().enumerate() {
        set_auto(&mut settings, i as i32);
        assert_eq!(settings.call_auto, auto);
    }
    set_auto(&mut settings, 9);
    settings.call_auto_skip = vec!["Some Newer One".into()];
    toggle_program(&mut settings, 1);
    assert_eq!(
        settings.call_auto_skip,
        ["Some Newer One", CALL_PROGRAMS[1]]
    );
    toggle_program(&mut settings, 1);
    toggle_program(&mut settings, -1);
    assert_eq!(settings.call_auto_skip, ["Some Newer One"]);
}

#[test]
fn what_is_written_is_in_no_debug() {
    let secret = "olena-heron";
    let asked = Asked::Calls(wish(CallsWish::WriteTitle, 4, secret));
    let shown = format!("{asked:?}");
    assert!(
        shown.contains("WriteTitle 4") && !shown.contains(secret),
        "{shown}"
    );
}

/// The window drawn to memory, on the page, over a folder of calls.
struct Desk {
    place: Place,
    ui: AppWindow,
    state: TytsState,
    layouts: Layouts,
    phrases: Phrases,
    general: General,
    asked: Rc<RefCell<Vec<Asked>>>,
    /// All that was asked for.
    all: Vec<Wish>,
}

impl Desk {
    fn new(place: Place, width: u32, height: u32) -> Desk {
        draw_to_memory();
        let asked = Rc::new(RefCell::new(Vec::new()));
        let asks = asked.clone();
        let ui = create(move |a| asks.borrow_mut().push(a)).unwrap();
        size_in_memory(ui.window(), width, height);
        ui.window()
            .dispatch_event(WindowEvent::WindowActiveChanged(true));
        ui.show().unwrap();
        ui.set_page(Page::Calls);
        let mut desk = Desk {
            place,
            ui,
            state: TytsState::load(None),
            layouts: Layouts::load(None),
            phrases: Phrases::new(None),
            general: General::default(),
            asked,
            all: Vec::new(),
        };
        desk.state.settings.ui_language = Lang::En;
        desk.settle();
        desk
    }

    fn view(&self) -> CallsView<'_> {
        self.ui.global::<CallsView>()
    }

    /// Does what was asked for, until nothing is, and shows it.
    fn settle(&mut self) {
        let translation = crate::translate::Hands::with("no models here".into());
        for _ in 0..4 {
            show_window(
                &self.ui,
                &View {
                    state: &self.state,
                    hearing: Hearing::Works,
                    old_tyts: false,
                    phrases: &self.phrases,
                    microphone: Access::Allowed,
                    words_full: false,
                    layouts: &self.layouts,
                    translation: &translation,
                    translations: &[],
                    translations_not_saved: false,
                    screen: Access::Allowed,
                    copied: None,
                    call_untold: false,
                    general: &self.general,
                    calls: &self.place.page,
                    going: None,
                    quit_loses: false,
                },
            );
            slint::platform::update_timers_and_animations();
            // What is seen is made only when it is drawn.
            self.ui.window().take_snapshot().unwrap();
            let asked = self.asked.take();
            if asked.is_empty() {
                break;
            }
            for asked in asked {
                let Asked::Calls(wish) = asked else { continue };
                self.all.push(wish.clone());
                match wish.what {
                    CallsWish::Auto => set_auto(&mut self.state.settings, wish.number),
                    CallsWish::Program => toggle_program(&mut self.state.settings, wish.number),
                    _ => {
                        let does = self.place.page.carry_out(wish);
                        self.place.finish(does);
                    }
                }
            }
        }
    }

    /// As `settle`, if there is anything: drawing takes long.
    fn answer(&mut self) {
        slint::platform::update_timers_and_animations();
        if !self.asked.borrow().is_empty() {
            self.settle();
        }
    }

    fn picture(&mut self) -> SharedPixelBuffer<Rgba8Pixel> {
        self.settle();
        self.ui.window().take_snapshot().unwrap()
    }

    fn drawn(&mut self) -> Vec<u8> {
        self.picture().as_bytes().to_vec()
    }

    fn open(&mut self, id: &str) {
        self.place.open(id);
        self.settle();
    }

    fn press(&mut self, key: impl Into<SharedString>) {
        let text = key.into();
        let window = self.ui.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
        self.answer();
    }

    fn type_text(&mut self, text: &str) {
        for letter in text.chars() {
            self.press(letter);
        }
    }

    fn click(&mut self, x: u32, y: u32) {
        let position = LogicalPosition::new(x as f32, y as f32);
        let button = PointerEventButton::Left;
        let window = self.ui.window();
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed { position, button });
        window.dispatch_event(WindowEvent::PointerReleased { position, button });
        self.answer();
    }

    /// What was asked for since the last time.
    fn wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.all)
    }

    /// The first place from `top` down where a click asks for it.
    fn find(&mut self, what: CallsWish, number: i32, top: u32) {
        self.wishes();
        for y in (top..560).step_by(9) {
            for x in (220..850).step_by(18) {
                self.click(x, y);
                let asked = self.wishes();
                if asked.iter().any(|w| w.what == what && w.number == number) {
                    return;
                }
            }
        }
        panic!("nowhere: {what:?} {number}");
    }

    fn tabs(&mut self, count: usize) {
        for _ in 0..count {
            self.press(Key::Tab);
        }
        self.wishes();
    }

    /// What the key asks for.
    fn asks(&mut self, key: impl Into<SharedString>) -> Vec<Wish> {
        self.press(key);
        self.wishes()
    }
}

/// The stops of Tab before the page: the menu.
const MENU: usize = 6;
/// And up to the lines of a call: the way back, three buttons, three fields, the text or the notes,
/// the sound and the place in it.
const LINES: usize = MENU + 11;

fn desk() -> (Desk, String) {
    let (place, id) = Place::with_call();
    (Desk::new(place, 860, 560), id)
}

#[test]
fn the_list_is_looked_through_and_opened_by_the_keyboard() {
    let (place, _) = Place::with_call();
    place.add("Boats", &["the oars are wet"]);
    let mut d = Desk::new(place, 860, 560);
    assert_eq!(d.wishes(), [wish(CallsWish::Arrived, 0, "")]);
    assert_eq!(d.view().get_rows().row_count(), 2);
    // The settings, a file, a note, then the search.
    d.tabs(MENU + 4);
    d.type_text("oar");
    assert_eq!(d.wishes().last(), Some(&wish(CallsWish::Search, 0, "oar")));
    assert_eq!(d.view().get_rows().row_count(), 1);
    // Straight into the list.
    d.press(Key::Tab);
    d.press(Key::Return);
    assert_eq!(d.view().get_place(), CallsPlace::Call);
    assert_eq!(d.view().get_title(), "Boats");
    d.tabs(MENU + 1);
    assert_eq!(d.asks(Key::Return)[0], wish(CallsWish::Back, 0, ""));
    assert_eq!(d.view().get_place(), CallsPlace::List);
    assert_eq!(d.view().get_words(), "oar");
}

#[test]
fn a_click_opens_a_call() {
    let (mut d, id) = desk();
    d.find(CallsWish::Open, 0, 120);
    assert_eq!(d.view().get_place(), CallsPlace::Call);
    let open = d.place.page.open.as_ref().unwrap();
    assert!(open.id == id);
}

#[test]
fn the_list_says_what_there_is() {
    let mut d = Desk::new(Place::new(), 860, 560);
    assert!(d.view().get_listed() && d.view().get_rows().row_count() == 0);
    let empty = d.drawn();
    d.view().set_words("oars".into());
    d.place.ask(CallsWish::Search, 0, "oars");
    assert!(d.drawn() != empty, "nothing found is something else");

    let (place, id) = Place::with_call();
    d.place = place;
    d.place.page.work(Work {
        recording: None,
        now: Some((id.clone(), 0.42)),
    });
    d.place.change(&id, |call| call.state = State::Transcribing);
    d.place.wish(CallsWish::Arrived);
    d.settle();
    let row = d.view().get_rows().row_data(0).unwrap();
    assert_eq!(row.status, "Transcribing: 42%");
    assert!(
        row.about.contains("0:03") && row.about.contains("Zoom"),
        "{}",
        row.about
    );
    d.place.page.work(Work::default());
    d.place.change(&id, |call| call.state = State::Failed);
    d.place.wish(CallsWish::Arrived);
    d.settle();
    let row = d.view().get_rows().row_data(0).unwrap();
    assert!(row.wrong && row.status == "Could not transcribe it");
}

#[test]
fn the_fields_of_a_call_being_deleted_are_closed() {
    let (mut d, id) = desk();
    d.open(&id);
    let stops = [
        (MENU + 5, CallsWish::WriteTitle),
        (1, CallsWish::WriteName),
        (1, CallsWish::WriteName),
    ];
    for (stop, what) in stops {
        d.tabs(stop);
        assert_eq!(d.asks("m")[0].what, what);
        d.place.save();
        let open = d.place.page.text(Field::Title).to_owned();
        delete_slowly(&mut d.place);
        d.settle();
        for key in ["n", "\u{8}", "\u{7f}", "я", "\u{e056}", "\u{e058}"] {
            assert!(d.asks(key).is_empty(), "{what:?} {key:?}");
        }
        assert_eq!(d.view().get_told(), "The call is being deleted.");
        let done = Err(Trouble::Newer);
        let id = id.clone();
        hear_all(&mut d.place, vec![Told::Deleted { id, done }]);
        d.settle();
        assert_eq!(d.place.page.text(Field::Title), open);
        assert_eq!(d.asks("k")[0].what, what, "the keyboard is still there");
        d.place.save();
    }
}

#[test]
fn the_fields_take_what_is_written() {
    let (mut d, id) = desk();
    d.open(&id);
    d.tabs(MENU + 5);
    // On Windows Tab selects what the field has; Home puts the cursor before it on both.
    assert!(d.asks(Key::Home).is_empty());
    assert_eq!(d.asks("~"), [wish(CallsWish::WriteTitle, 0, "~Herons")]);
    d.tabs(1);
    assert_eq!(d.asks("m"), [wish(CallsWish::WriteName, 0, "m")]);
    d.tabs(1);
    assert_eq!(d.asks("t"), [wish(CallsWish::WriteName, 1, "t")]);
    d.place.save();
    assert_eq!(d.place.calls.list()[0].title, "~Herons");
    let who = |i| d.view().get_lines().row_data(i).unwrap().who;
    assert_eq!([who(0), who(1)], ["m", "t"]);
}

#[test]
fn a_line_is_corrected_where_it_stands() {
    let (mut d, id) = desk();
    d.open(&id);
    let line = |d: &Desk, i| d.view().get_lines().row_data(i).unwrap();
    // F2 on the second line. The list is one stop of Tab.
    d.tabs(LINES);
    d.press(Key::DownArrow);
    d.press(Key::F2);
    assert!(line(&d, 1).fixing && !line(&d, 0).fixing);
    d.wishes();
    d.type_text("!");
    let text = format!("{}!", SAID[1]);
    assert_eq!(d.wishes(), [wish(CallsWish::WriteLine, 1, &text)]);
    assert_eq!(line(&d, 1).draft, text);
    d.press(Key::Return);
    assert_eq!(d.place.said(&id)[1], text);
    assert!(!line(&d, 1).fixing && line(&d, 1).text == text);

    // The keyboard is back in the list.
    d.press(Key::DownArrow);
    d.press(Key::F2);
    assert!(line(&d, 2).fixing);
    d.type_text("?");
    d.press(Key::Escape);
    assert!(!line(&d, 2).fixing);
    assert_eq!(d.place.said(&id)[2], SAID[2]);
}

#[test]
fn a_click_on_a_line_plays_it_and_the_button_corrects_it() {
    let (mut d, id) = desk();
    d.open(&id);
    d.find(CallsWish::PlayLine, 2, 250);
    assert!(plays() && d.view().get_playing());
    assert_eq!(d.view().get_now_line(), 2);
    assert_eq!(d.view().get_at_text(), "0:01");
    d.find(CallsWish::Fix, 3, 428);
    assert!(d.view().get_lines().row_data(3).unwrap().fixing);
}

#[test]
fn everything_of_a_call_is_reached_by_the_keyboard() {
    let (mut d, id) = desk();
    d.open(&id);
    d.tabs(MENU + 2);
    assert_eq!(d.asks(Key::Return), [wish(CallsWish::Copy, 0, "")]);
    // The third of the formats.
    d.tabs(1);
    d.press(Key::Return);
    d.press(Key::DownArrow);
    d.press(Key::DownArrow);
    assert_eq!(d.asks(Key::Return), [wish(CallsWish::Export, 2, "")]);
    let menu = [
        CallsWish::ShowFolder,
        CallsWish::Again,
        CallsWish::DeleteSound,
        CallsWish::Delete,
    ];
    assert_eq!(d.place.page.menu(), menu);
    assert_eq!(d.view().get_menu().row_count(), menu.len());
    d.tabs(1);
    d.press(Key::Return);
    d.press(Key::End);
    assert_eq!(d.asks(Key::Return), [wish(CallsWish::Delete, 0, "")]);
    assert_eq!(d.view().get_asks(), CallsAsks::Delete);
    d.place.wish(CallsWish::Cancel);
    d.settle();
    d.tabs(LINES - MENU - 6);
    assert_eq!(d.asks(Key::Return), [wish(CallsWish::Play, 0, "")]);
    d.tabs(1);
    assert_eq!(d.asks(Key::RightArrow)[0].what, CallsWish::Seek);
    assert_eq!(d.place.page.at(), 3.0, "five seconds on is past the end");
    d.tabs(1);
    assert_eq!(d.asks(Key::Return), [wish(CallsWish::PlayLine, 0, "")]);

    d.place.wish(CallsWish::Delete);
    d.settle();
    d.find(CallsWish::Agree, 0, 170);
    assert_eq!(d.view().get_place(), CallsPlace::List);
}

#[test]
fn the_notes_are_written_in_their_own_part() {
    let (mut d, id) = desk();
    d.place.calls.save_notes(&id, "ask").unwrap();
    d.open(&id);
    let mut wrote = None;
    for _ in 0..30 {
        d.press(Key::Tab);
        // On the choice between the text and the notes this goes to the notes.
        d.press(Key::RightArrow);
        d.press("~");
        let asked = d.wishes();
        wrote = asked.into_iter().find(|w| w.what == CallsWish::WriteNotes);
        if wrote.is_some() {
            break;
        }
    }
    // The keyboard comes to the beginning of the text; the arrow went over a letter.
    assert_eq!(wrote.expect("the notes").text, "a~sk");
}

/// A long note goes along with the cursor.
#[test]
fn the_cursor_stays_in_sight_in_long_notes() {
    let (mut d, id) = desk();
    let notes = "the heron\n".repeat(60);
    d.place.calls.save_notes(&id, &notes).unwrap();
    d.open(&id);
    d.tabs(MENU + 8);
    d.press(Key::RightArrow);
    d.tabs(1);
    let from = d.drawn();
    for _ in 0..40 {
        d.press(Key::DownArrow);
    }
    let differ = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(a, b)| a != b).count();
    let down = d.drawn();
    // Far more than the cursor alone.
    assert!(differ(&from, &down) > 9000, "{}", differ(&from, &down));
    for _ in 0..40 {
        d.press(Key::UpArrow);
    }
    assert!(differ(&from, &d.drawn()) < 2000);
}

#[test]
fn how_calls_are_recorded_is_chosen_on_the_page() {
    let (mut d, _) = desk();
    d.find(CallsWish::Settings, 0, 30);
    assert_eq!(d.view().get_place(), CallsPlace::Settings);
    d.find(CallsWish::Auto, 1, 150);
    assert_eq!(d.state.settings.call_auto, CallAuto::Ask);
    // The key of a call is here too, after the way back.
    let key = d.view().get_key_number() as usize;
    assert_eq!(Action::at(key), Some(Action::Call));
    assert_eq!(d.view().get_key().key, d.ui.get_call_key().key);
    // After it and the choice, the second of the programs.
    d.tabs(MENU + 5);
    assert_eq!(d.asks(Key::Space), [wish(CallsWish::Program, 1, "")]);
    assert_eq!(d.state.settings.call_auto_skip, [CALL_PROGRAMS[1]]);
    d.find(CallsWish::Back, 0, 30);
    assert_eq!(d.view().get_place(), CallsPlace::List);
}

#[test]
fn leaving_the_page_is_told_and_what_is_wrong_is_over_it() {
    let (mut d, id) = desk();
    d.open(&id);
    d.place.wish(CallsWish::Play);
    d.settle();
    let before = d.drawn();
    d.state.problem = Some(Problem::Unreadable);
    assert!(d.drawn() != before, "the page has the notices");
    d.state.problem = None;
    d.wishes();
    d.click(60, 70);
    assert_eq!(d.ui.get_page(), Page::General);
    assert_eq!(d.wishes(), [wish(CallsWish::Left, 0, "")]);
    assert!(!plays());
}

/// An hour of talk: `count` lines, some long.
fn long_call(count: usize) -> (Place, String) {
    let place = Place::new();
    let texts: Vec<String> = (0..count)
        .map(|i| format!("{i} {}", "the heron waits in the fog ".repeat(1 + i % 7)))
        .collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let id = place.add("Herons", &texts);
    place.change(&id, |call| call.seconds = count as f64 * 0.75);
    (place, id)
}

/// The keyboard goes to the last line at once, and a correction out of sight is not lost.
#[test]
fn a_long_call_is_gone_through_by_the_keyboard() {
    let (place, id) = long_call(1500);
    let mut d = Desk::new(place, 860, 560);
    d.open(&id);
    // It has no sound, and so nothing to play it with.
    let lines = LINES - 2;
    d.tabs(lines);
    d.press(Key::F2);
    d.type_text("!");
    let draft = d.place.page.text(Field::Line(0)).to_owned();
    assert!(draft.ends_with('!'));
    let first = d.drawn();
    // Past its two buttons and around to the list again.
    d.tabs(2 + lines);
    d.press(Key::End);
    d.wishes();
    assert_eq!(d.asks(Key::F2), [wish(CallsWish::Fix, 1499, "")]);
    assert!(d.drawn() != first);
    d.press(Key::Escape);
    d.press(Key::Home);
    assert_eq!(d.place.page.text(Field::Line(0)), draft);
    assert!(d.view().get_lines().row_data(0).unwrap().fixing);
}

/// cargo test --release -p tyts-app a_long_call_is_quick -- --ignored --nocapture
#[test]
#[ignore = "measures"]
fn a_long_call_is_quick() {
    let window = draw_as(RepaintBufferType::ReusedBuffer);
    let pixels = RefCell::new(vec![PremultipliedRgbaColor::default(); 1720 * 1120]);
    let draw = || {
        slint::platform::update_timers_and_animations();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels.borrow_mut(), 1720);
        });
    };
    let ui = create(|_| {}).unwrap();
    size_in_memory(ui.window(), 860, 560);
    ui.show().unwrap();
    ui.set_page(Page::Calls);
    let settings = Settings::default();
    let timed = |what: &str, work: &mut dyn FnMut()| {
        let began = Instant::now();
        work();
        println!("  {what}: {:?}", began.elapsed());
    };
    for count in [20, 1500] {
        println!("{count} lines");
        let (mut place, id) = long_call(count);
        place.wish(CallsWish::Arrived);
        show(&ui, &place.page, &settings);
        draw();
        timed("read from the disk", &mut || place.open(&id));
        timed("shown and drawn", &mut || {
            show(&ui, &place.page, &settings);
            draw();
        });
        let mut frames = Vec::new();
        let mut moved = 0;
        for i in 0..400 {
            let before = pixels.borrow().clone();
            let began = Instant::now();
            // Down and up again, so that the short one scrolls too.
            let delta_y = if i / 5 % 2 == 0 { -60.0 } else { 60.0 };
            let delta_y = if count > 20 { -60.0 } else { delta_y };
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: LogicalPosition::new(500.0, 450.0),
                delta_x: 0.0,
                delta_y,
            });
            draw();
            frames.push(began.elapsed());
            let now = pixels.borrow();
            let differs = before.iter().zip(&*now).any(|(a, b)| a.red != b.red);
            moved += usize::from(differs);
        }
        assert!(moved > 300, "only {moved} frames differ");
        frames.sort();
        println!(
            "  a frame of scrolling: best {:?}, middle {:?}, 99 of 100 {:?}",
            frames[0], frames[200], frames[395]
        );
        place.ask(CallsWish::Fix, 3, "");
        timed("a letter in a line", &mut || {
            place.ask(CallsWish::WriteLine, 3, "x");
            show(&ui, &place.page, &settings);
            draw();
        });
        timed("another line is heard", &mut || {
            place.ask(CallsWish::Seek, 9_000, "");
            show_play(&ui, &place.page, Lang::En);
            draw();
        });
        timed("a line is saved", &mut || {
            place.ask(CallsWish::SaveLine, 3, "x y")
        });
        place.wish(CallsWish::Back);
        show(&ui, &place.page, &settings);
        draw();
    }
}

/// TYTS_SHOTS=<folder> cargo test -p tyts-app calls_pictures -- --ignored
fn calls_pictures(lang: Lang) {
    let folder = std::env::var_os("TYTS_SHOTS").expect("TYTS_SHOTS=<folder>");
    let folder = Path::new(&folder);
    let talk = match lang {
        Lang::En => [
            "Shall we count the herons before the fog comes in? I have the list from last year, and there were forty.",
            "Forty-two. Let us begin at the far shore, the reeds are lower there.",
            "Good.",
            "I will bring the boat and two pairs of oars. If it rains, we wait in the house by the bridge until noon.",
        ],
        Lang::Uk => [
            "Порахуємо чапель, поки не зайшов туман? У мене є торішній список, там було сорок.",
            "Сорок дві. Почнімо з дальнього берега, там нижчий очерет.",
            "Добре.",
            "Я візьму човен і дві пари весел. Якщо піде дощ, перечекаємо до полудня в хаті біля мосту.",
        ],
        Lang::Ru => [
            "Посчитаем цапель, пока не пришёл туман? У меня есть прошлогодний список, там было сорок.",
            "Сорок две. Начнём с дальнего берега, там ниже камыш.",
            "Хорошо.",
            "Я возьму лодку и две пары вёсел. Если пойдёт дождь, подождём до полудня в доме у моста.",
        ],
    };
    let titles = match lang {
        Lang::En => [
            "Counting the herons",
            "Zoom · 6 November 14:30",
            "The bridge",
        ],
        Lang::Uk => ["Рахуємо чапель", "Zoom · 6 листопада 14:30", "Міст"],
        Lang::Ru => ["Считаем цапель", "Zoom · 6 ноября 14:30", "Мост"],
    };
    let (place, first) = Place::with_call();
    let [herons, zoom, bridge] = titles.map(|title| place.add(title, &[talk, talk, talk].concat()));
    let sound = |id: &str| place.calls.track(id, Track::Microphone).unwrap();
    for id in [&herons, &zoom, &bridge] {
        fs::copy(sound(&first), sound(id)).unwrap();
    }
    place.calls.remove(&first).unwrap();
    place.change(&herons, |call| call.seconds = 3500.0);
    place.change(&zoom, |call| call.state = State::Transcribing);
    place.change(&bridge, |call| call.state = State::Failed);
    place.calls.save_lines(&bridge, &[]).unwrap();
    let mut d = Desk::new(place, 860, 560);
    d.state.settings.ui_language = lang;
    for (theme, name) in [(Theme::Light, "light"), (Theme::Dark, "dark")] {
        d.state.settings.theme = theme;
        let save = |d: &mut Desk, what: &str| {
            let file = format!("calls-{what}-{name}-{}.png", lang.code());
            let picture = d.picture();
            save_picture(&picture, &folder.join(file));
        };
        d.place.wish(CallsWish::Back);
        let transcribing = Work {
            recording: None,
            now: Some((zoom.clone(), 0.42)),
        };
        d.place.page.work(transcribing);
        save(&mut d, "list");
        let word = talk[1].split(' ').next_back().unwrap();
        d.place.ask(CallsWish::Search, 0, word);
        d.view().set_words(word.into());
        save(&mut d, "search");
        d.place.ask(CallsWish::Search, 0, "zzz");
        d.view().set_words("zzz".into());
        save(&mut d, "nothing");
        d.view().set_words("".into());
        d.place.ask(CallsWish::Search, 0, "");

        d.open(&herons);
        d.place.ask(CallsWish::PlayLine, 1, "");
        save(&mut d, "call");
        d.place.wish(CallsWish::Play);
        d.place.ask(CallsWish::Fix, 1, "");
        save(&mut d, "editing");
        d.place.ask(CallsWish::StopFix, 1, "");
        d.place.wish(CallsWish::Delete);
        save(&mut d, "delete");
        d.place.wish(CallsWish::Cancel);
        d.settle();
        // The list of what else there is, then the notes.
        d.click(800, 40);
        save(&mut d, "more");
        d.press(Key::Escape);
        d.click(385, 178);
        save(&mut d, "notes");
        d.click(287, 178);
        d.place.page.outcome = Some(Outcome::NotPlayed);
        save(&mut d, "wrong");
        d.place.page.outcome = Some(Outcome::SoundDeleted(112_400_000));
        // The narrowest window.
        size_in_memory(d.ui.window(), 720, 440);
        save(&mut d, "low");
        size_in_memory(d.ui.window(), 860, 560);
        d.place.page.outcome = Some(Outcome::NotCopiedUnsaved);
        save(&mut d, "not-copied");
        d.place.page.outcome = Some(Outcome::NotExportedUnsaved);
        save(&mut d, "not-exported");
        d.place.page.outcome = None;
        // The disk is slow.
        d.place.ask(CallsWish::Fix, 1, "");
        let mut does = d.place.page.carry_out(wish(CallsWish::Again, 0, ""));
        does.extend(d.place.page.carry_out(wish(CallsWish::Agree, 0, "")));
        assert_eq!(does.len(), 1);
        save(&mut d, "locked");
        let why = Err(Trouble::Busy);
        let id = herons.clone();
        d.place.page.hear(Told::Again { id, done: why });
        d.place.ask(CallsWish::StopFix, 1, "");
        delete_slowly(&mut d.place);
        save(&mut d, "deleting");
        d.click(385, 178);
        save(&mut d, "deleting-notes");
        d.click(287, 178);
        let done = Err(Trouble::Newer);
        let id = herons.clone();
        d.place.page.hear(Told::Deleted { id, done });
        d.place.wish(CallsWish::Back);
        d.settle();
        for (id, what) in [(&zoom, "transcribing"), (&bridge, "failed")] {
            d.open(id);
            save(&mut d, what);
            d.place.wish(CallsWish::Back);
            d.settle();
        }
        d.place.wish(CallsWish::Settings);
        d.state.settings.call_auto = CallAuto::Ask;
        d.state.settings.call_auto_skip = vec![CALL_PROGRAMS[2].into()];
        save(&mut d, "settings");
        d.place.wish(CallsWish::Back);
        d.settle();
    }
    d.place = Place::new();
    d.place.wish(CallsWish::Arrived);
    save_picture(
        &d.picture(),
        &folder.join(format!("calls-empty-{}.png", lang.code())),
    );
}

#[test]
#[ignore = "draws the page for a person to look at"]
fn calls_pictures_en() {
    calls_pictures(Lang::En);
}

#[test]
#[ignore = "draws the page for a person to look at"]
fn calls_pictures_ru() {
    calls_pictures(Lang::Ru);
}

#[test]
#[ignore = "draws the page for a person to look at"]
fn calls_pictures_uk() {
    calls_pictures(Lang::Uk);
}

/// The way of the sound is not only clicked but drawn along, past its end too.
#[test]
fn the_place_in_the_sound_is_drawn_along() {
    let (mut d, id) = desk();
    d.open(&id);
    let button = PointerEventButton::Left;
    let at = |x| LogicalPosition::new(x, 224.0);
    let window = d.ui.window();
    window.dispatch_event(WindowEvent::PointerMoved {
        position: at(400.0),
    });
    window.dispatch_event(WindowEvent::PointerPressed {
        position: at(400.0),
        button,
    });
    window.dispatch_event(WindowEvent::PointerMoved {
        position: at(840.0),
    });
    window.dispatch_event(WindowEvent::PointerReleased {
        position: at(840.0),
        button,
    });
    d.wishes();
    d.answer();
    assert_eq!(d.wishes(), [wish(CallsWish::Seek, 3000, "")]);
}

/// What the recorder, the queue and the panel do to the page and to the end of Tyts.
impl Whole {
    /// A call is being recorded.
    fn records(title: &str) -> (Whole, String) {
        draw_to_memory();
        let mut whole = Whole::new();
        let id = whole.place.add(title, &[]);
        whole
            .place
            .change(&id, |call| call.state = State::Recording);
        let calling = &mut whole.app.calling;
        let queue = tyts_calls::Queue::default();
        calling.caller = crate::call::Caller::new(true);
        let now = Instant::now();
        let _ = calling.caller.ready(queue, now);
        calling.caller.key(now);
        calling.caller.programs(1, &[], now);
        calling.caller.may_start(1);
        let began = Recorded::Began { id: id.clone() };
        whole.app.recorded_call(1, began);
        (whole, id)
    }

    fn recorded(&mut self, id: &str) {
        self.place.change(id, |call| call.state = State::Waiting);
        let (id, why) = (id.into(), Why::Asked);
        let ended = Recorded::Ended(Ended::Saved { id, why });
        self.app.recorded_call(1, ended);
    }

    fn restores(&mut self) {
        let going = crate::jobs::Going::Restore;
        self.app.start_job(going, true, || (), |_, _| {});
    }

    fn disk_answers(&mut self) {
        let job = self.jobs.borrow_mut().pop().unwrap();
        job()(&mut self.app);
    }

    fn leaves(&self) -> bool {
        self.app.jobs.quits == Quits::Now || self.app.state.dictation.leaving()
    }
}

#[test]
fn the_page_and_the_recorder_have_the_same_calls() {
    let whole = Whole::new();
    let calls = &whole.app.calls.calls;
    assert!(Arc::ptr_eq(calls, &whole.app.calling.calls));
    assert_eq!(calls.list().len(), 1);
}

#[test]
fn the_page_follows_a_call_from_the_recorder_to_its_text() {
    let (mut whole, id) = Whole::records("Boats");
    whole.app.calls_asked(wish(CallsWish::Arrived, 0, ""));
    whole.finish();
    let work = |whole: &Whole| {
        let work = &whole.app.calls.page.work;
        (work.recording.clone(), work.now.clone())
    };
    assert_eq!(work(&whole), (Some(id.clone()), None));
    // Nothing plays into the recording.
    whole.ask(CallsWish::Play, 0, "");
    assert!(whole.app.calls.page.playing.is_none());

    whole.recorded(&id);
    assert_eq!(work(&whole), (None, Some((id.clone(), 0.0))));
    assert!(!whole.done().is_empty(), "the list is read again");
    whole.app.call_progress(0.5);
    assert_eq!(work(&whole), (None, Some((id.clone(), 0.5))));
    assert!(whole.done().is_empty(), "nothing new is on the disk");

    whole
        .app
        .call_transcribed(Ok(tyts_calls::End::Done { skipped: 0 }));
    assert_eq!(work(&whole), (None, None));
    assert!(!whole.done().is_empty());
}

#[test]
fn a_call_the_page_wants_again_is_transcribed_after_the_disk_knows() {
    let mut whole = Whole::new();
    let id = whole.id.clone();
    whole.ask(CallsWish::Again, 0, "");
    let waits = |whole: &Whole| whole.app.calling.caller.transcribing().is_none();
    assert!(waits(&whole));
    whole.finish();
    assert_eq!(whole.app.calling.caller.transcribing(), Some((&*id, 0.0)));
    assert_eq!(whole.app.calls.page.transcribed(), Some(&*id));

    // One that is gone is not.
    let mut whole = Whole::new();
    whole.place.calls.remove(&whole.id).unwrap();
    whole.ask(CallsWish::Again, 0, "");
    whole.finish();
    assert!(waits(&whole));
}

#[test]
fn a_call_at_work_is_deleted_when_the_work_has_stopped_and_the_end_waits_for_it() {
    for quits in [false, true] {
        let mut whole = Whole::new();
        whole.ask(CallsWish::Again, 0, "");
        whole.finish();
        whole.ask(CallsWish::Delete, 0, "");
        whole.ask(CallsWish::Agree, 0, "");
        let mut asked = whole.asked.try_iter();
        let deletes = asked.any(|what| matches!(what, Do::Delete { .. }));
        assert!(!deletes, "it is at work");
        if quits {
            whole.quit();
            assert_eq!(whole.app.jobs.quits, Quits::Waits);
        }
        whole.app.call_transcribed(Ok(tyts_calls::End::Stopped));
        assert_eq!(whole.place.calls.list().len(), 1);
        whole.finish();
        assert!(whole.place.calls.list().is_empty());
        assert!(whole.app.calls.page.open.is_none());
        assert_eq!(whole.leaves(), quits);
    }
}

#[test]
fn quitting_asks_of_the_recording_first_and_leaves_the_rest_alone() {
    let (mut whole, id) = Whole::records("Boats");
    whole.restores();
    let change = |app: &mut App| app.state.change(|s| s.dictate_key = "F9".into());
    whole.app.when_free(change);
    whole.ask(CallsWish::WriteNotes, 0, "two boats");
    whole.quit();
    assert_eq!(whole.app.jobs.quits, Quits::No);
    assert!(!whole.app.calls.page.ends);
    let stay = crate::callpanel::Asked::Wish(crate::CallWish::Stay);
    whole.app.call_asked(stay);
    whole.disk_answers();
    assert!(!whole.leaves(), "the person stays");
    assert_eq!(whole.app.calling.caller.recording(), Some(&*id));
}

impl Whole {
    /// A phrase is said to the end, and its words are looked for.
    fn says(&mut self) {
        let d = &mut self.app.state.dictation;
        d.pressed(1);
        d.opened(Instant::now());
        d.finish();
    }

    fn recognizes(&mut self) {
        let heard = crate::worker::Told::Heard("the last".into());
        self.app.heard(crate::keys::Heard::Told(0, heard));
    }

    fn answers_the_panel(&mut self, wish: crate::CallWish) {
        self.app.call_asked(crate::callpanel::Asked::Wish(wish));
    }

    /// Quitting is agreed to, and the call is still being saved: the person may be in another program.
    fn only_keeps(&mut self) {
        assert!(self.app.calling.caller.waits_to_quit());
        self.recognizes();
        assert_eq!(self.copied(), [""; 0], "nothing is typed");
        assert_eq!(self.app.phrases.list()[0].text, "the last");
        // Nor does another begin.
        let press = crate::keys::Heard::Pressed(Action::Dictate, 2);
        self.app.heard(press);
        let phase = self.app.state.dictation.phase();
        assert_eq!(phase, crate::dictation::Phase::Idle);
        assert_eq!(self.app.jobs.quits, Quits::No, "the call is not saved yet");
    }
}

impl Whole {
    fn presses(&mut self, action: Action) {
        self.app.heard(crate::keys::Heard::Pressed(action, 3));
    }

    /// A dictation, whatever this computer allows: nobody is asked for the microphone.
    fn begins(&mut self) {
        let does = self.app.state.dictation.pressed(1);
        self.app.perform(does);
    }

    /// The number of the phrase of now.
    fn phrase(&self) -> u64 {
        let mut numbers = 0..100;
        numbers.find(|n| self.app.worker.is_current(*n)).unwrap()
    }

    /// The program took what was typed.
    fn lands(&mut self) {
        let number = self.phrase();
        let typed = crate::worker::Told::Typed(true);
        self.app.heard(crate::keys::Heard::Told(number, typed));
        assert_eq!(self.phase(), crate::dictation::Phase::Idle);
    }

    /// "the last" is in the log, and was typed.
    fn dictated(&mut self) {
        self.says();
        self.recognizes();
        self.lands();
        assert_eq!(self.app.phrases.list()[0].text, "the last");
    }

    fn phase(&self) -> crate::dictation::Phase {
        self.app.state.dictation.phase()
    }

    fn agreed_long_ago(&mut self) {
        let agreed = self.app.jobs.agreed.as_mut().unwrap();
        *agreed = agreed.checked_sub(crate::LEAVING).unwrap();
    }

    /// Something of the settings waits for a job, and so does the end.
    fn waits_for_the_disk(&mut self) {
        self.restores();
        let change = |app: &mut App| app.state.change(|s| s.dictate_key = "F9".into());
        self.app.when_free(change);
        self.quit();
        assert_eq!(self.app.jobs.quits, Quits::Waits);
    }

    /// A translated text in the card, as if it had come back after a failed paste.
    fn has_a_card(&mut self) {
        let now = Instant::now();
        let translating = &mut self.app.translation.translating;
        translating.pressed(crate::translate::Want::Translate, true, now);
        let turn = translating.turn();
        let does = translating.selected(turn, Some("a".into()), true, now);
        let asked = does.iter().find_map(|does| match does {
            crate::translate::Does::Ask(place, number, _) => Some((*place, *number)),
            _ => None,
        });
        let (place, number) = asked.unwrap();
        let done = tyts_translate::Done {
            lines: vec![tyts_translate::Line {
                prefix: String::new(),
                pairs: vec![("a".into(), "A".into())],
            }],
            rest: String::new(),
        };
        let done = tyts_translate::Told::Done(done);
        translating.told(place, number, done, now);
        assert_eq!(translating.card.outcome(), tyts_translate::Outcome::Ready);
        assert!(translating.card.can_paste());
    }

    /// Tyts is about to end: no key and no button types anything.
    fn types_nothing(&mut self) {
        let before = self.app.phrases.list().len();
        self.presses(Action::Again);
        assert_eq!(self.phase(), crate::dictation::Phase::Idle);
        self.presses(Action::Translate(crate::translate::Want::InPlace));
        assert!(self.app.translation.translating.is_idle());
        self.app.convert(1, vec![], None);
        self.has_a_card();
        let paste = crate::card::Asked::Wish(crate::CardWish::Paste);
        self.app.card_asked(paste);
        let card = &self.app.translation.translating.card;
        assert!(card.can_paste(), "the text is still there");
        assert_eq!(self.copied(), ["the last "], "only what was dictated");
        assert_eq!(self.app.phrases.list().len(), before);
    }
}

#[test]
fn while_a_call_is_saved_to_quit_nothing_is_typed_again() {
    let (mut whole, _) = Whole::records("Boats");
    whole.dictated();
    whole.quit();
    whole.answers_the_panel(crate::CallWish::Quit);
    assert!(whole.app.calling.caller.waits_to_quit());
    whole.types_nothing();
}

#[test]
fn while_tyts_waits_for_the_disk_to_quit_nothing_is_typed_again() {
    draw_to_memory();
    let mut whole = Whole::new();
    whole.dictated();
    whole.waits_for_the_disk();
    whole.types_nothing();
    // Told of what is not saved, with the disk still at work.
    whole.app.waited();
    assert_eq!(whole.app.jobs.quits, Quits::Told);
    whole.presses(Action::Again);
    assert_eq!(whole.phase(), crate::dictation::Phase::Idle);
}

#[test]
fn a_translation_on_its_way_lands_nowhere_once_quitting_is_agreed_to() {
    let (mut whole, _) = Whole::records("Boats");
    let now = Instant::now();
    let translating = &mut whole.app.translation.translating;
    translating.pressed(crate::translate::Want::InPlace, true, now);
    whole.quit();
    assert!(!whole.app.translation.translating.is_idle(), "only asked");
    whole.answers_the_panel(crate::CallWish::Quit);
    assert!(whole.app.translation.translating.is_idle());
}

#[test]
fn a_paste_that_hangs_makes_the_end_no_later() {
    let (mut whole, id) = Whole::records("Boats");
    whole.dictated();
    // Before the person quits, and the program never answers.
    whole.presses(Action::Again);
    assert_eq!(whole.phase(), crate::dictation::Phase::Working);
    whole.quit();
    whole.answers_the_panel(crate::CallWish::Quit);
    whole.agreed_long_ago();
    whole.recorded(&id);
    // The loop calls it: see `Does::Quit`.
    whole.app.ask_quit();
    assert_eq!(whole.app.jobs.quits, Quits::Now);
}

/// The recording is over, and the loop has not called `ask_quit` yet: see `Does::Quit`.
fn types_nothing_after(end: impl FnOnce(&mut Whole, &str)) {
    let (mut whole, id) = Whole::records("Boats");
    whole.dictated();
    whole.quit();
    whole.answers_the_panel(crate::CallWish::Quit);
    end(&mut whole, &id);
    assert!(!whole.app.calling.caller.waits_to_quit());
    assert_eq!(whole.app.jobs.quits, Quits::No);
    whole.types_nothing();
    whole.app.ask_quit();
    whole.finish();
    whole.log_is_read();
    assert!(whole.leaves());
}

#[test]
fn between_a_saved_call_and_the_end_nothing_is_typed_again() {
    types_nothing_after(|whole, id| whole.recorded(id));
}

#[test]
fn between_a_call_that_is_not_saved_and_the_end_nothing_is_typed_again() {
    types_nothing_after(|whole, _| {
        let failed = Ended::Disk(std::io::ErrorKind::StorageFull);
        whole.app.recorded_call(1, Recorded::Ended(failed));
    });
}

#[test]
fn between_a_recorder_without_a_last_word_and_the_end_nothing_is_typed_again() {
    types_nothing_after(|whole, _| whole.app.call_waited());
}

#[test]
fn a_recording_that_has_not_begun_ends_at_once_and_nothing_is_typed_again() {
    draw_to_memory();
    let mut whole = Whole::new();
    whole.dictated();
    // Without the queue it only waits, so nobody asks for the microphone.
    whole.app.calling.caller = crate::call::Caller::new(false);
    whole.app.record_note();
    whole.quit();
    assert!(whole.app.jobs.agreed.is_none(), "only asked");
    whole.answers_the_panel(crate::CallWish::Quit);
    assert!(!whole.app.calling.caller.busy());
    assert_eq!(whole.app.jobs.quits, Quits::No);
    whole.types_nothing();
}

/// Nobody can answer, so the recording is saved, and Tyts ends.
#[test]
fn a_question_that_is_not_seen_is_agreed_to_and_the_phrase_is_kept() {
    let (mut whole, _) = Whole::records("Boats");
    whole.says();
    whole.quit();
    whole.app.calling.frame = None;
    whole.app.call_unseen();
    whole.only_keeps();
}

/// It has what is left of the time, and no time of its own.
#[test]
fn the_last_word_of_a_recording_is_waited_for_no_longer_than_all_the_rest() {
    let (mut whole, _) = Whole::records("Boats");
    whole.quit();
    whole.answers_the_panel(crate::CallWish::Quit);
    assert!(whole.app.calling.last_word.running());
    whole.app.calling.last_word.stop();
    whole.agreed_long_ago();
    whole.app.do_calls(vec![]);
    let waits = whole.app.calling.last_word.interval();
    assert_eq!(waits, crate::disk::LAST_TRY);
}

/// It was asked for before the loop called `ask_quit`, which asks about it then.
#[test]
fn who_stays_for_a_new_recording_has_the_last_phrase_typed_again() {
    let (mut whole, id) = Whole::records("Boats");
    whole.dictated();
    whole.quit();
    whole.answers_the_panel(crate::CallWish::Quit);
    whole.recorded(&id);
    let mut caller = crate::call::Caller::new(false);
    caller.note(Instant::now());
    whole.app.calling.caller = caller;
    whole.app.ask_quit();
    assert!(!whole.leaves());
    whole.answers_the_panel(crate::CallWish::Stay);
    whole.presses(Action::Again);
    assert_eq!(whole.phase(), crate::dictation::Phase::Working);
}

/// The call is saved, and something else is not.
#[test]
fn told_of_what_is_not_saved_after_a_call_the_person_may_type_again() {
    let (mut whole, id) = Whole::records("Boats");
    whole.dictated();
    let settings = whole.place.dir.path().join("settings.json");
    whole.app.state = TytsState::load(Some(&settings));
    fs::create_dir_all(settings.with_extension("json.new").join("full")).unwrap();
    whole.app.state.change(|s| s.dictate_key = "F9".into());
    assert!(whole.app.state.save_failed);
    whole.quit();
    whole.answers_the_panel(crate::CallWish::Quit);
    whole.recorded(&id);
    whole.app.ask_quit();
    whole.finish();
    whole.disk_answers();
    whole.log_is_read();
    assert_eq!(whole.app.jobs.quits, Quits::Told);
    whole.presses(Action::Again);
    assert_eq!(whole.app.jobs.quits, Quits::No);
    assert_eq!(whole.phase(), crate::dictation::Phase::Working);
    whole.lands();
    whole.presses(Action::Again);
    assert_eq!(whole.phase(), crate::dictation::Phase::Working);
}

/// Both together would take more memory than Tyts may.
#[test]
fn the_translator_rests_while_a_phrase_is_said_and_recognized_and_no_longer() {
    use crate::keys::Heard;
    use crate::worker::Told;
    draw_to_memory();
    let mut whole = Whole::new();
    let ends: [fn(&mut Whole); 6] = [
        |whole| whole.app.heard(Heard::Escape),
        |whole| {
            let number = whole.phrase();
            let failed = Told::Failed(crate::dictation::Trouble::NoMicrophone);
            whole.app.heard(Heard::Told(number, failed));
        },
        |whole| whole.app.heard(Heard::Pressed(Action::Pause, 2)),
        |whole| {
            whole.app.heard(Heard::Pressed(Action::Pause, 2));
            whole.says();
            let does = whole.app.state.dictation.recognized("a".into(), "a".into());
            whole.app.perform(does);
        },
        |whole| {
            let (number, app) = (whole.phrase(), &mut whole.app);
            app.heard(Heard::Told(number, Told::Opened));
            app.heard(Heard::Pressed(Action::Dictate, 3));
            assert!(app.state.dictation.recognizes());
            assert!(app.translation.dictates, "it is being recognized");
            app.heard(Heard::Told(number, Told::Heard(String::new())));
        },
        |whole| {
            whole.app.leave();
        },
    ];
    for (i, end) in ends.into_iter().enumerate() {
        assert!(!whole.app.translation.dictates, "{i}");
        whole.begins();
        assert!(whole.app.translation.dictates, "{i}");
        end(&mut whole);
        assert!(!whole.app.translation.dictates, "{i}: it is over");
        if whole.phase() == crate::dictation::Phase::Working {
            whole.lands();
        }
    }
}

#[test]
fn an_open_card_stays_while_a_phrase_is_said() {
    draw_to_memory();
    let mut whole = Whole::new();
    whole.has_a_card();
    whole.begins();
    assert!(whole.app.translation.dictates);
    assert!(whole.app.translation.translating.card.can_paste());
}

#[test]
fn the_last_phrase_typed_again_leaves_the_translator_alone() {
    draw_to_memory();
    let mut whole = Whole::new();
    whole.dictated();
    whole.presses(Action::Again);
    assert_eq!(whole.phase(), crate::dictation::Phase::Working);
    assert!(!whole.app.translation.dictates);
}

#[test]
fn a_paste_that_hangs_has_the_rest_of_its_time() {
    let (mut whole, id) = Whole::records("Boats");
    whole.dictated();
    whole.presses(Action::Again);
    whole.quit();
    whole.answers_the_panel(crate::CallWish::Quit);
    whole.recorded(&id);
    whole.app.ask_quit();
    assert!(whole.app.state.dictation.leaving());
    assert_eq!(whole.app.jobs.quits, Quits::No, "it may land yet");
    whole.app.waited();
    assert_eq!(whole.app.jobs.quits, Quits::Now);
}

#[test]
fn who_stays_has_the_last_phrase_typed_again() {
    let (mut whole, _) = Whole::records("Boats");
    whole.dictated();
    whole.quit();
    whole.presses(Action::Again);
    assert_eq!(
        whole.phase(),
        crate::dictation::Phase::Working,
        "only asked"
    );
    whole.lands();
    whole.answers_the_panel(crate::CallWish::Stay);
    whole.presses(Action::Again);
    assert_eq!(whole.copied(), ["the last "; 3]);
}

#[test]
fn once_the_person_goes_on_the_last_phrase_is_typed_again() {
    draw_to_memory();
    let mut whole = Whole::new();
    whole.dictated();
    // Nothing is being written, and something is not on the disk.
    whole.app.jobs.quits = Quits::Told;
    whole.app.jobs.agreed = Some(Instant::now());
    whole.presses(Action::Again);
    assert_eq!(whole.app.jobs.quits, Quits::No);
    assert!(
        whole.app.jobs.agreed.is_none(),
        "the next end has its own time"
    );
    assert_eq!(whole.copied(), ["the last "; 2]);
}

#[test]
fn once_the_panel_is_told_to_quit_a_phrase_is_kept_and_not_typed() {
    let (mut whole, _) = Whole::records("Boats");
    whole.says();
    whole.quit();
    whole.answers_the_panel(crate::CallWish::Quit);
    whole.only_keeps();
}

#[test]
fn asked_to_quit_twice_a_phrase_is_kept_and_not_typed() {
    let (mut whole, _) = Whole::records("Boats");
    whole.says();
    whole.quit();
    whole.quit();
    whole.only_keeps();
}

#[test]
fn a_phrase_that_waits_for_the_files_is_not_typed_after_quitting_is_agreed_to() {
    let (mut whole, _) = Whole::records("Boats");
    whole.restores();
    whole.says();
    whole.recognizes();
    whole.quit();
    whole.quit();
    whole.disk_answers();
    assert_eq!(whole.copied(), [""; 0], "nothing is typed");
    assert_eq!(whole.app.phrases.list()[0].text, "the last");
}

#[test]
fn who_stays_gets_the_phrase_typed_as_ever() {
    let (mut whole, _) = Whole::records("Boats");
    whole.says();
    whole.quit();
    whole.answers_the_panel(crate::CallWish::Stay);
    whole.recognizes();
    assert_eq!(whole.copied(), ["the last "]);
}

#[test]
fn after_the_recording_the_end_waits_for_the_disk() {
    let (mut whole, id) = Whole::records("Boats");
    whole.restores();
    let change = |app: &mut App| app.state.change(|s| s.dictate_key = "F9".into());
    whole.app.when_free(change);
    whole.quit();
    whole.quit();
    assert!(whole.app.calling.caller.waits_to_quit());
    whole.recorded(&id);
    // The loop calls it: see `Does::Quit`.
    whole.app.ask_quit();
    assert_eq!(whole.app.jobs.quits, Quits::Waits);
    assert!(!whole.leaves());
    whole.disk_answers();
    assert!(whole.leaves());
    assert_eq!(whole.app.state.settings.dictate_key, "F9");
}

#[test]
fn neither_a_recording_nor_a_disk_keeps_tyts_for_ever() {
    let (mut whole, _) = Whole::records("Boats");
    whole.restores();
    let change = |app: &mut App| app.state.change(|s| s.dictate_key = "F9".into());
    whole.app.when_free(change);
    whole.quit();
    whole.quit();
    // The recorder has no last word.
    whole.app.calling.caller.waited();
    whole.app.ask_quit();
    assert_eq!(whole.app.jobs.quits, Quits::Waits);
    // Nor has the disk.
    whole.app.waited();
    assert_eq!(whole.app.jobs.quits, Quits::Told);
    assert!(!whole.leaves());
    whole.quit();
    assert!(whole.leaves());
}

#[test]
fn no_call_begins_while_tyts_waits_for_the_disk_to_quit() {
    draw_to_memory();
    let mut whole = Whole::new();
    let begins = |whole: &mut Whole| {
        whole.app.call_key();
        let now = Instant::now();
        let caller = &mut whole.app.calling.caller;
        caller.programs(1, &[], now);
        // The first time it asks for the consent.
        caller.shown(now).is_some()
    };
    whole.restores();
    let change = |app: &mut App| app.state.change(|s| s.dictate_key = "F9".into());
    whole.app.when_free(change);
    whole.quit();
    assert_eq!(whole.app.jobs.quits, Quits::Waits);
    assert!(!begins(&mut whole));
    whole.disk_answers();
    assert!(whole.leaves());
}

#[test]
fn told_what_is_lost_the_person_may_record_a_call_instead() {
    draw_to_memory();
    let mut whole = Whole::new();
    // Nothing is being written, and something is not on the disk.
    whole.app.jobs.quits = Quits::Told;
    whole.app.call_key();
    assert_eq!(whole.app.jobs.quits, Quits::No);
    let now = Instant::now();
    let caller = &mut whole.app.calling.caller;
    caller.programs(1, &[], now);
    assert!(caller.shown(now).is_some());
}

#[test]
fn a_device_that_is_gone_stops_the_sound_where_it_was_and_is_told_of() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.wish(CallsWish::Play);
    let playing = place.page.playing.as_ref().unwrap();
    hear_sound(playing, 16_000);
    place.page.tick();
    assert!(place.page.playing.is_some());
    SILENT.set(true);
    place.page.tick();
    assert!(place.page.playing.is_none());
    assert_eq!(place.page.at(), 1.0);
    assert!(place.page.outcome == Some(Outcome::NotPlayed));
}

#[test]
fn a_call_whose_sound_cannot_be_read_says_so_and_keeps_the_place() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.ask(CallsWish::Seek, 1_000, "");
    for track in [Track::Microphone, Track::Computer] {
        let _ = fs::remove_file(place.calls.track(&id, track).unwrap());
    }
    place.wish(CallsWish::Play);
    let playing = place.page.playing.as_ref().unwrap();
    assert!(hear_sound(playing, 10).is_empty());
    place.page.tick();
    assert!(place.page.outcome == Some(Outcome::NotPlayed));
    assert_eq!(place.page.at(), 1.0);
}

/// The file of the call is damaged.
#[test]
fn times_that_cannot_be_stop_nothing() {
    let (mut place, id) = Place::with_call();
    place.change(&id, |call| call.seconds = -5.0);
    place.open(&id);
    assert_eq!(place.page.length(), 0.0);
    place.ask(CallsWish::Seek, 1_000, "");
    assert_eq!(place.page.at(), 0.0);
    place.change(&id, |call| call.seconds = 3.0);
    for (start, at) in [(-7.0, 0.0), (1e300, 3.0), (f64::NAN, 0.0), (1.5, 1.5)] {
        place.open(&id);
        let there = place
            .page
            .open
            .as_mut()
            .unwrap()
            .there
            .as_mut()
            .unwrap()
            .as_mut()
            .ok()
            .unwrap();
        there.lines[0].start = start;
        place.ask(CallsWish::PlayLine, 0, "");
        assert_eq!(place.page.at(), at, "{start}");
        place.page.pause();
    }
}

#[test]
fn the_sound_is_over_only_when_the_last_of_it_is_heard() {
    let (mut place, id) = Place::with_call();
    place.open(&id);
    place.wish(CallsWish::Play);
    hear_sound(place.page.playing.as_ref().unwrap(), 99_999);
    // The device still has some.
    SILENT.set(false);
    place.page.tick();
    assert!(place.page.playing.is_some());
    SILENT.set(true);
    place.page.tick();
    assert!(place.page.playing.is_none());
    assert!(place.page.outcome.is_none());
}

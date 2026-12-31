//! The phrases dictated lately, and the one the person corrects in the window.

use std::collections::BTreeMap;
use std::path::Path;

use jiff::{Timestamp, tz::TimeZone};
use tyts_core::{Correction, Found, Lang, Phrase, PhraseLog, find_correction};

use crate::window::say;

/// A line of the page.
pub struct Line<'a> {
    pub at: Timestamp,
    /// None: the phrase is gone, and only what the person was writing is left.
    pub phrase: Option<&'a Phrase>,
    /// The phrase as the person is correcting it.
    pub draft: Option<&'a str>,
}

pub struct Phrases {
    pub log: PhraseLog,
    /// Else there is no place to keep it in, and what is said lasts until Tyts quits.
    has_file: bool,
    /// What the person is writing in place of each phrase. A phrase is known by its time: the list
    /// changes meanwhile. Only here, never on the disk or in the log of errors.
    drafts: BTreeMap<Timestamp, String>,
    /// The one just begun, until something is written.
    pub begun: Option<Timestamp>,
    /// What came of the last correction.
    pub outcome: Option<(Timestamp, Found)>,
}

impl Phrases {
    /// None: the system names no folder.
    pub fn new(file: Option<&Path>) -> Phrases {
        Phrases {
            // No system opens such a file.
            log: PhraseLog::load(file.unwrap_or(Path::new("\0"))),
            has_file: file.is_some(),
            drafts: BTreeMap::new(),
            begun: None,
            outcome: None,
        }
    }

    /// The newest first.
    pub fn list(&self) -> &[Phrase] {
        self.log.list()
    }

    pub fn has_file(&self) -> bool {
        self.has_file
    }

    /// The last change is not on the disk.
    pub fn is_unsaved(&self) -> bool {
        // With no file nothing is left of what was deleted.
        self.log.is_unsaved() && (self.has_file || !self.list().is_empty())
    }

    fn phrase(&self, at: Timestamp) -> Option<&Phrase> {
        self.list().iter().find(|p| p.at == at)
    }

    /// The phrases, and the drafts of those gone, each in its place by time.
    pub fn lines(&self) -> Vec<Line<'_>> {
        let lines = self.list().iter().map(|p| Line {
            at: p.at,
            phrase: Some(p),
            draft: self.drafts.get(&p.at).map(String::as_str),
        });
        let mut lines: Vec<Line> = lines.collect();
        for (&at, draft) in &self.drafts {
            if self.phrase(at).is_none() {
                let place = lines.iter().position(|l| l.at < at);
                let line = Line {
                    at,
                    phrase: None,
                    draft: Some(draft),
                };
                lines.insert(place.unwrap_or(lines.len()), line);
            }
        }
        lines
    }

    /// What there is to copy: the text on the screen, so of a phrase being corrected the draft.
    pub fn text(&self, at: Timestamp) -> Option<&str> {
        let draft = self.drafts.get(&at);
        draft
            .or(self.phrase(at).map(|p| &p.text))
            .map(String::as_str)
    }

    pub fn start_fix(&mut self, at: Timestamp) {
        let Some(text) = self.phrase(at).map(|p| p.text.clone()) else {
            return;
        };
        self.outcome = None;
        self.begun = Some(at);
        self.drafts.entry(at).or_insert(text);
    }

    /// The person wrote on.
    pub fn write(&mut self, at: Timestamp, text: String) {
        self.begun = None;
        if let Some(draft) = self.drafts.get_mut(&at) {
            *draft = text;
        }
    }

    pub fn stop_fix(&mut self, at: Timestamp) {
        self.drafts.remove(&at);
        self.outcome.take_if(|o| o.0 == at);
    }

    /// The phrase as the person has written it, in one line.
    pub fn fix(&mut self, at: Timestamp, text: &str) {
        // Gone meanwhile: the draft stays.
        let Some(was) = self.phrase(at).map(|p| p.text.clone()) else {
            return;
        };
        self.stop_fix(at);
        let now = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if now.is_empty() || now == was {
            return;
        }
        self.change(|log| log.fix(at, &now));
        self.outcome = Some((at, find_correction(&was, &now)));
    }

    /// The pair the person agreed to remember.
    pub fn take_pair(&mut self) -> Option<Correction> {
        match self.outcome.take()?.1 {
            Found::Pair(pair) => Some(pair),
            _ => None,
        }
    }

    pub fn remove(&mut self, at: Timestamp) {
        self.outcome.take_if(|o| o.0 == at);
        self.change(|log| log.remove(at));
    }

    pub fn clear(&mut self) {
        self.outcome = None;
        self.change(PhraseLog::clear);
    }

    fn change(&mut self, change: impl FnOnce(&mut PhraseLog) -> std::io::Result<()>) {
        // The log knows that it is not on the disk.
        let _ = change(&mut self.log);
    }
}

/// "12:41" today, "yesterday 18:02", else "26.10 18:02".
pub fn when_said(at: Timestamp, now: Timestamp, zone: &TimeZone, lang: Lang) -> String {
    let said = at.to_zoned(zone.clone());
    let today = now.to_zoned(zone.clone()).date();
    let time = said.strftime("%H:%M").to_string();
    if said.date() == today {
        time
    } else if said.date().tomorrow().is_ok_and(|next| next == today) {
        say("dictate.yesterdayAt", lang).replace("{time}", &time)
    } else {
        format!("{} {time}", said.strftime("%d.%m"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn said(texts: &[&str]) -> (TempDir, Phrases) {
        let dir = tempfile::tempdir().unwrap();
        let mut log = PhraseLog::load(&dir.path().join("dictation.json"));
        for text in texts {
            log.add((*text).into(), None).unwrap();
        }
        let phrases = Phrases::new(Some(&dir.path().join("dictation.json")));
        (dir, phrases)
    }

    fn at(phrases: &Phrases, text: &str) -> Timestamp {
        phrases.list().iter().find(|p| p.text == text).unwrap().at
    }

    fn draft(phrases: &Phrases, at: Timestamp) -> Option<&str> {
        phrases.lines().into_iter().find(|l| l.at == at)?.draft
    }

    #[test]
    fn a_corrected_word_is_offered_to_be_remembered() {
        let (_dir, mut p) = said(&["call the tits today"]);
        let at = at(&p, "call the tits today");
        p.start_fix(at);
        assert_eq!(draft(&p, at), Some("call the tits today"));
        p.fix(at, " call the\n Tyts  today ");
        assert_eq!(p.list()[0].text, "call the Tyts today");
        let pair = Correction {
            heard: "tits".into(),
            right: "Tyts".into(),
        };
        assert_eq!(p.take_pair(), Some(pair));
        assert_eq!(p.outcome, None);
        assert_eq!(draft(&p, at), None);
        assert_eq!(p.take_pair(), None);
    }

    #[test]
    fn a_fix_that_teaches_nothing_says_why() {
        for (was, now, why) in [
            ("one two", "one two three", Found::Nothing),
            ("he is a cat", "he is a dog", Found::TooShort),
            (
                "alpha beta gamma delta",
                "first beta third delta",
                Found::TooBig,
            ),
        ] {
            let (_dir, mut p) = said(&[was]);
            let at = at(&p, was);
            p.start_fix(at);
            p.fix(at, now);
            assert_eq!(p.list()[0].text, now);
            assert_eq!(p.outcome, Some((at, why)));
            assert_eq!(p.take_pair(), None);
        }
    }

    #[test]
    fn nothing_changed_or_nothing_left_is_no_fix() {
        for now in ["one two", "  "] {
            let (_dir, mut p) = said(&["one two"]);
            let at = at(&p, "one two");
            p.start_fix(at);
            p.fix(at, now);
            assert_eq!(p.outcome, None);
            assert_eq!(draft(&p, at), None);
            assert_eq!(p.list()[0].text, "one two");
        }
    }

    #[test]
    fn a_new_phrase_does_not_move_the_fix_to_another() {
        let (_dir, mut p) = said(&["first phrase"]);
        let at = at(&p, "first phrase");
        p.start_fix(at);
        p.log.add("second".into(), None).unwrap();
        p.fix(at, "first sentence");
        let texts: Vec<_> = p.list().iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, ["second", "first sentence"]);
    }

    #[test]
    fn what_is_being_written_outlives_its_phrase() {
        let (_dir, mut p) = said(&["one", "two", "three"]);
        let (one, two) = (at(&p, "one"), at(&p, "two"));
        p.start_fix(one);
        p.start_fix(two);
        p.write(one, "one more".into());
        assert_eq!(
            (draft(&p, one), draft(&p, two)),
            (Some("one more"), Some("two"))
        );
        // What is on the screen is what is copied.
        assert_eq!(p.text(one), Some("one more"));
        // Begun anew, it goes on from where it was.
        p.start_fix(one);
        assert_eq!(draft(&p, one), Some("one more"));

        p.remove(two);
        let shown = |p: &Phrases| {
            let lines = p.lines();
            let text = |l: &Line| (l.at, l.phrase.is_none());
            lines.iter().map(text).collect::<Vec<_>>()
        };
        let three = at(&p, "three");
        assert_eq!(shown(&p), [(three, false), (two, true), (one, false)]);
        p.clear();
        assert_eq!(shown(&p), [(two, true), (one, true)]);
        assert_eq!(p.text(one), Some("one more"));
        // Too late to save: it is not lost by that.
        p.fix(one, "one more");
        assert_eq!(draft(&p, one), Some("one more"));
        assert!(p.list().is_empty());
        p.stop_fix(one);
        p.stop_fix(two);
        assert!(p.lines().is_empty());
        // Nothing to begin with, and a late letter of one already closed.
        p.start_fix(one);
        p.write(one, "x".into());
        assert!(p.lines().is_empty());
    }

    #[test]
    fn the_outcome_goes_with_its_phrase() {
        let (_dir, mut p) = said(&["one two", "three"]);
        let (one, three) = (at(&p, "one two"), at(&p, "three"));
        p.fix(one, "one two four");
        p.stop_fix(three);
        assert!(p.outcome.is_some());
        p.remove(one);
        assert_eq!(p.outcome, None);
    }

    #[test]
    fn a_change_the_disk_refused_holds_and_is_told() {
        let (dir, mut p) = said(&["one two", "three"]);
        let block = dir.path().join("dictation.json.new");
        fs::create_dir(&block).unwrap();
        let one = at(&p, "one two");
        p.fix(one, "one four");
        assert!(p.is_unsaved());
        assert_eq!(p.list()[1].text, "one four");
        fs::remove_dir(&block).unwrap();
        p.remove(at(&p, "three"));
        assert!(!p.is_unsaved());
    }

    #[test]
    fn the_time_tells_the_day_when_it_is_not_today() {
        let zone = TimeZone::get("Europe/Kyiv").unwrap();
        let at = |s: &str| s.parse::<Timestamp>().unwrap();
        // After midnight in Kyiv, still the day before by UTC.
        let now = at("2026-10-28T22:30:00Z");
        let when = |s, lang| when_said(at(s), now, &zone, lang);
        assert_eq!(when("2026-10-28T22:05:00Z", Lang::En), "00:05");
        assert_eq!(when("2026-10-28T21:05:00Z", Lang::En), "yesterday 23:05");
        assert_eq!(when("2026-10-27T22:05:00Z", Lang::Uk), "учора 00:05");
        assert_eq!(when("2026-10-26T16:02:00Z", Lang::Ru), "26.10 18:02");
        // The clock was put back since.
        assert_eq!(when("2026-10-30T16:02:00Z", Lang::Ru), "30.10 18:02");
    }
}

//! What translation does in the system: the translator, the card's window, the selection, the
//! downloads. Everything here is the main thread's, and nothing waits.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};
use std::{fs, thread};

use slint::{Timer, TimerMode};
use tyts_core::{Settings, TranslationLog, models_dir, translator_cache_dir};
use tyts_platform::{InFront, Permission, open_access_settings};
use tyts_translate::{
    Card, LanguageWords, Models, Side, Stage, Translator, language_of, target_for,
};

use super::{Does, Translating, Want};
use crate::card::{Asked, Frame, View, offered};
use crate::dictation::{Do, Trouble};
use crate::layout::hook::Task;
use crate::models::{engine_file, lists_dir};
use crate::screen::Piece;
use crate::window::{give_front_back, has_keyboard};
use crate::worker::{Moved, Target};
use crate::{App, CardWish, Copying, Field, TranslateWish, later, screen};

/// The most common words of each language, from old Tyts.
const COMMON: &str = include_str!("../../../../assets/lang-words.json");
/// How often a download is told of.
const STEP: Duration = Duration::from_millis(200);
/// After so long a reading says why: the system gets ready for its first one for a minute or two.
const SLOW: Duration = Duration::from_secs(3);
/// How soon the card's window is looked for again.
const AGAIN: Duration = Duration::from_millis(10);

/// By whom and in what the texts are: what the language of a text is guessed from.
#[derive(Default)]
struct Person {
    native: String,
    languages: Vec<String>,
    /// Loaded for a text, and let go with it.
    words: Option<LanguageWords>,
}

impl Person {
    /// The language of a text and the one to translate it into.
    fn guess(&mut self, text: &str) -> (String, String) {
        if text.trim().is_empty() {
            return ("en".into(), target_for("en", &self.native));
        }
        if self.words.is_none() {
            let list = lists_dir().map(|dir| fs::read_to_string(dir.join("en.txt")));
            // Without it short English texts alone are guessed worse.
            let english = list.and_then(Result::ok).unwrap_or_default();
            self.words = LanguageWords::new(COMMON, &english);
        }
        let from = match &self.words {
            Some(words) => language_of(text, &self.native, words, &self.languages),
            None => "en",
        };
        (from.into(), target_for(from, &self.native))
    }
}

pub struct Hands {
    pub translating: Translating,
    pub models: Arc<Models>,
    /// The language whose models could not be deleted.
    pub not_removed: Option<String>,
    /// Those whose models are being deleted.
    pub removing: Vec<String>,
    person: Rc<RefCell<Person>>,
    /// Started with the first text.
    translator: Option<Translator>,
    /// A phrase is said or recognized: the engine does not stay in memory beside that.
    pub dictates: bool,
    pub frame: Option<Frame>,
    /// The program the card took the keyboard from.
    front: Option<InFront>,
    /// Where each key was pressed whose text may still go there, by its turn.
    targets: BTreeMap<u64, Target>,
    /// The piece of the screen asked for last.
    piece: Piece,
    /// Ends when the piece before is taken away.
    before: Option<Receiver<()>>,
    /// For the card's text, once the typing pauses.
    wake: Timer,
    /// For a long reading.
    slow: Timer,
    stand: Timer,
    stop: Arc<AtomicBool>,
}

impl Hands {
    pub fn new() -> Hands {
        // A system that names no folder for programs names one for what may be lost.
        let nowhere = || std::env::temp_dir().join("Tyts RS");
        Hands::with(models_dir().unwrap_or_else(|| nowhere().join("models")))
    }

    pub fn with(models: PathBuf) -> Hands {
        let models = Arc::new(Models::new(models));
        let person = Rc::<RefCell<Person>>::default();
        let guess = |person: &Rc<RefCell<Person>>| {
            let person = person.clone();
            move |text: &str| person.borrow_mut().guess(text)
        };
        let languages = models.languages().into_iter().map(String::from).collect();
        let card = Card::new(languages, guess(&person));
        Hands {
            translating: Translating::new(card, guess(&person)),
            models,
            not_removed: None,
            removing: vec![],
            person,
            translator: None,
            dictates: false,
            frame: None,
            front: None,
            targets: BTreeMap::new(),
            piece: Piece::default(),
            before: None,
            wake: Timer::default(),
            slow: Timer::default(),
            stand: Timer::default(),
            stop: Arc::default(),
        }
    }

    /// Whose texts they are.
    fn meet(&self, settings: &Settings) {
        let mut person = self.person.borrow_mut();
        person.native = settings.native.clone();
        person.languages = settings.languages.clone();
    }

    fn translator(&mut self) -> &Translator {
        self.translator.get_or_insert_with(|| {
            let cache = translator_cache_dir()
                .unwrap_or_else(|| std::env::temp_dir().join("Tyts RS/translator"));
            // Without the file the first text says that the engine does not start.
            let engine = engine_file().unwrap_or_default();
            let models = Arc::clone(&self.models);
            let translator = Translator::start(engine, cache, models, |place, number, told| {
                later(move |app| {
                    let translating = &mut app.translation.translating;
                    let does = translating.told(place, number, told, Instant::now());
                    app.translate(does);
                });
            });
            translator.rest_now(self.dictates);
            translator
        })
    }

    pub fn dictates(&mut self, now: bool) {
        self.dictates = now;
        if let Some(translator) = &self.translator {
            translator.rest_now(now);
        }
    }

    /// The work, for a thread of its own.
    fn download(&self, language: String) -> impl FnOnce() + Send + 'static {
        self.stop.store(false, Ordering::Relaxed);
        let (models, stop) = (Arc::clone(&self.models), Arc::clone(&self.stop));
        move || {
            let mut told: Option<Instant> = None;
            let how = models.fetch(&language, |got, _| {
                if told.is_none_or(|at| at.elapsed() >= STEP) {
                    told = Some(Instant::now());
                    let language = language.clone();
                    later(move |app| {
                        app.translation.translating.downloading(&language, got);
                        app.show();
                        app.show_card();
                    });
                }
                !stop.load(Ordering::Relaxed)
            });
            later(move |app| {
                let does = app.translation.translating.downloaded(&language, how);
                app.translate(does);
                app.show();
            });
        }
    }

    /// A key of translation. `window`: the one in front.
    pub fn pressed(&mut self, want: Want, window: Option<Target>, now: Instant) -> Vec<Does> {
        let last = self.translating.turn();
        let does = self.translating.pressed(want, window.is_some(), now);
        let turn = self.translating.turn();
        if let Some(window) = window.filter(|_| turn != last) {
            self.targets.insert(turn, window);
        }
        does
    }

    /// What was selected where the key of this turn was pressed.
    pub fn selected(
        &mut self,
        turn: u64,
        target: Result<Option<Target>, Moved>,
        now: Instant,
    ) -> Vec<Does> {
        let does = match &target {
            Err(Moved) => self.translating.moved(turn),
            Ok(target) => {
                let text = target.as_ref().map(|t| t.text().to_owned());
                let known = !matches!(target, Some(Target::Unnamed(_)));
                self.translating.selected(turn, text, known, now)
            }
        };
        if let Ok(Some(target)) = target {
            self.targets.insert(turn, target);
        }
        self.forget_targets();
        does
    }

    pub fn target(&self, turn: Option<u64>) -> Option<&Target> {
        self.targets.get(&turn?)
    }

    fn forget_targets(&mut self) {
        let translating = &self.translating;
        self.targets.retain(|&turn, _| translating.needs(turn));
    }

    pub fn has_keyboard(&self) -> bool {
        self.frame.as_ref().is_some_and(Frame::has_keyboard)
    }
}

impl App {
    /// A key of translation.
    pub fn want(&mut self, want: Want) {
        if matches!(want, Want::Translate | Want::InPlace) {
            if self.translation.has_keyboard() {
                // The card is there, with its text in it.
                return;
            }
            // On a Mac a field of Tyts itself cannot be asked for its selection from here.
            if self.window.as_ref().is_some_and(has_keyboard) {
                return self.translate(vec![Does::Say(Trouble::NothingSelected)]);
            }
        }
        self.translation.meet(&self.state.settings);
        // Now: by the time the card is there, or the worker is free, the person may be elsewhere.
        let window = (want != Want::Screen).then(InFront::now).flatten();
        let window = window.map(Target::Window);
        let does = self.translation.pressed(want, window, Instant::now());
        self.translate(does);
    }

    /// A pause, or the end of Tyts.
    pub fn stop_translating(&mut self) {
        let does = self.translation.translating.stop();
        self.translate(does);
    }

    pub fn translate(&mut self, does: Vec<Does>) {
        for what in does {
            match what {
                Does::Ask(place, number, ask) => {
                    self.translation.translator().ask(place, number, ask);
                }
                Does::Forget(place) => {
                    if let Some(translator) = &self.translation.translator {
                        translator.forget(place);
                    }
                }
                Does::Select(turn) => {
                    let window = self.translation.target(Some(turn)).cloned();
                    self.worker.select(turn, window);
                }
                Does::Replace { turn, to, text } => {
                    // What was typed before is no longer at the cursor.
                    self.tell_typist(Task::Forget);
                    let to = self.translation.target(to).cloned();
                    self.worker.replace(turn, text, to);
                }
                Does::Snip(turn) => self.snip(turn),
                Does::StopSnip => {
                    let piece = self.translation.piece.clone();
                    piece.give_up();
                    let (gone, before) = channel::<()>();
                    self.translation.before = Some(before);
                    self.worker.lend(Box::new(move |paster| {
                        screen::take_away(piece, paster, gone)
                    }));
                }
                Does::Download(language) => {
                    let download = self.translation.download(language);
                    // After the deleting of the same one, if that is not over.
                    self.disk.run(move || {
                        thread::spawn(download);
                    });
                }
                Does::StopDownload => self.translation.stop.store(true, Ordering::Relaxed),
                Does::Keep {
                    from,
                    to,
                    text,
                    translation,
                } => {
                    self.disk
                        .lend(move |log| log.add(&from, &to, &text, &translation));
                }
                Does::Fill(text) => {
                    if let Some(frame) = &self.translation.frame {
                        frame.fill(&text);
                    }
                }
                Does::Show => self.open_card(),
                Does::Hide(to) => self.close_card(to),
                Does::Say(trouble) => {
                    self.perform(vec![Do::Say(trouble)]);
                    self.look();
                }
            }
        }
        self.translation.forget_targets();
        self.show_card();
        self.wait_for_typing();
        if self.translation.translating.is_idle() {
            self.translation.person.borrow_mut().words = None;
        }
    }

    fn wait_for_typing(&self) {
        let hands = &self.translation;
        match hands.translating.card.wake() {
            None => hands.wake.stop(),
            Some(at) => {
                let left = at.saturating_duration_since(Instant::now());
                hands.wake.start(TimerMode::SingleShot, left, || {
                    later(|app| {
                        let does = app.translation.translating.tick(Instant::now());
                        app.translate(does);
                    });
                });
            }
        }
    }

    fn snip(&mut self, turn: u64) {
        let settings = &self.state.settings;
        let mut languages = vec![settings.native.clone()];
        for code in settings.languages.iter().map(String::as_str).chain(["en"]) {
            if !languages.iter().any(|l| l == code) {
                languages.push(code.to_owned());
            }
        }
        let hands = &mut self.translation;
        hands.piece = Piece::default();
        let (piece, before) = (hands.piece.clone(), hands.before.take());
        self.worker.lend(Box::new(move |paster| {
            screen::read(piece, paster, before, languages, move |told| {
                later(move |app| {
                    let translating = &mut app.translation.translating;
                    let now = Instant::now();
                    let does = match told {
                        screen::Told::Snipped => {
                            app.translation
                                .slow
                                .start(TimerMode::SingleShot, SLOW, move || {
                                    later(move |app| {
                                        app.translation.translating.is_slow(turn);
                                        app.show_card();
                                    });
                                });
                            translating.snipped(turn, now)
                        }
                        screen::Told::Cancelled => {
                            translating.not_snipped(turn);
                            vec![]
                        }
                        screen::Told::Read(words) => translating.read(turn, words, now),
                    };
                    app.translate(does);
                });
            });
        }));
    }

    fn open_card(&mut self) {
        if self.state.dictation.leaving() {
            return;
        }
        let hands = &mut self.translation;
        // None: Tyts is in front, and the card may be there with another program's text.
        if let Some(front) = InFront::now() {
            hands.front = Some(front);
        }
        if hands.frame.is_none() {
            let text = hands.translating.card.text();
            let ask = |asked| later(|app: &mut App| app.card_asked(asked));
            hands.frame = Frame::new(text, ask)
                .inspect_err(|e| tyts_core::log!("the card did not open: {e}"))
                .ok();
            self.show_card();
        }
        self.stand_card();
    }

    /// On the screen, as soon as the system has made the window.
    fn stand_card(&mut self) {
        let width = self.state.settings.card_width;
        let hands = &mut self.translation;
        let Some(frame) = &mut hands.frame else {
            return;
        };
        if frame.stand(width) {
            return self.show_card();
        }
        hands.stand.start(TimerMode::SingleShot, AGAIN, || {
            later(App::stand_card);
        });
    }

    pub fn keep_card_width(&mut self, width: u32) {
        self.when_free(move |app| {
            app.state.change(|s| s.card_width = width.clamp(320, 1200));
        });
    }

    /// `to`: where its text goes now.
    fn close_card(&mut self, to: Option<u64>) {
        let Some(frame) = self.translation.frame.take() else {
            return;
        };
        if let Some(width) = frame.new_width() {
            self.keep_card_width(width);
        }
        let front = self.translation.front.take();
        if !frame.has_keyboard() {
            return;
        }
        // Before the window goes: see `give_back`.
        let given = match self.translation.target(to) {
            Some(target) => target.give_back(),
            None => front.is_some_and(|front| front.give_back()),
        };
        drop(frame);
        // With the settings open the keyboard goes there.
        if !given && self.window.is_none() {
            give_front_back();
        }
    }

    pub fn show_card(&mut self) {
        let hands = &mut self.translation;
        let Some(frame) = &mut hands.frame else {
            return;
        };
        let settings = &self.state.settings;
        let card = &hands.translating.card;
        let sizes = [card.from(), card.to()].map(|code| hands.models.size(code).unwrap_or(0));
        let copied = match self.copied_now {
            Some((Copying::Card(side), well)) => Some((side, well)),
            _ => None,
        };
        frame.show(&View {
            translating: &hands.translating,
            settings,
            languages: &offered(&hands.models.languages(), settings),
            size: sizes.iter().sum(),
            copied,
        });
        frame.fit(card.expanded());
    }

    pub fn card_asked(&mut self, asked: Asked) {
        let now = Instant::now();
        let translating = &mut self.translation.translating;
        let choices = |i: usize| {
            let models = self.translation.models.languages();
            offered(&models, &self.state.settings).into_iter().nth(i)
        };
        let does = match asked {
            Asked::Wish(wish) => return self.card_wish(wish),
            Asked::Written(text) => translating.with_card(|card| card.edit(text, now)),
            Asked::From(i) => match choices(i) {
                Some(code) => translating.with_card(|card| card.pick_from(&code)),
                None => return,
            },
            Asked::Into(i) => match choices(i) {
                Some(code) => translating.with_card(|card| card.pick_to(&code)),
                None => return,
            },
            Asked::Pointed(side, byte) => {
                translating.card.mark(side, byte);
                let (other, place) = translating.other_side(side);
                if let Some(frame) = &self.translation.frame {
                    frame.mark(other, place);
                }
                return;
            }
            Asked::Left if translating.card.stage() == Stage::Closed => return,
            Asked::Left => translating.left(now),
            Asked::Resized => return self.show_card(),
            Asked::Dragged => {
                if let Some(frame) = &self.translation.frame {
                    frame.dragged();
                }
                return;
            }
            Asked::Clipboard(what, number) => {
                return self.want_clipboard(Field::Card, what, number);
            }
        };
        self.translate(does);
    }

    fn card_wish(&mut self, wish: CardWish) {
        let quits = self.quits_now();
        let translating = &mut self.translation.translating;
        let with = |work: fn(&mut Card)| {
            move |card: &mut Card| {
                work(card);
                vec![]
            }
        };
        let does = match wish {
            CardWish::Close => translating.with_card(Card::close),
            CardWish::Pin => translating.with_card(with(Card::pin)),
            CardWish::Expand => translating.with_card(with(Card::expand)),
            CardWish::Swap => translating.with_card(Card::swap),
            CardWish::Paste if quits => return,
            CardWish::Paste => translating.with_card(Card::paste),
            CardWish::Retry => translating.with_card(Card::retry),
            CardWish::Download => translating.with_card(Card::download),
            CardWish::Settings => {
                open_access_settings(Permission::ScreenRecording);
                translating.with_card(Card::close)
            }
            CardWish::CopyText => {
                let text = translating.card.text().to_owned();
                return self.copy_text(Copying::Card(Side::Text), text);
            }
            CardWish::CopyTranslation => {
                let Some((done, true)) = translating.card.shown() else {
                    return;
                };
                let text = done.text();
                return self.copy_text(Copying::Card(Side::Translation), text);
            }
        };
        self.translate(does);
    }

    /// Of the page. `about`: a language's code or the time of a translation.
    pub fn translate_wish(&mut self, wish: TranslateWish, about: &str) {
        let hands = &mut self.translation;
        let at = about.parse::<jiff::Timestamp>().ok();
        match wish {
            TranslateWish::None => {}
            TranslateWish::Download => {
                hands.not_removed = None;
                let does = hands.translating.download(about);
                self.translate(does);
            }
            TranslateWish::Stop => {
                let does = hands.translating.stop_download(about);
                self.translate(does);
            }
            TranslateWish::Remove => {
                hands.not_removed = None;
                if hands.removing.iter().any(|l| l == about) {
                    return;
                }
                hands.removing.push(about.to_owned());
                let (models, language) = (Arc::clone(&hands.models), about.to_owned());
                self.disk.run(move || {
                    let done = models.remove(&language);
                    if let Err(e) = &done {
                        tyts_core::log!("a translator was not deleted: {:?}", e.kind());
                    }
                    later(move |app| {
                        let hands = &mut app.translation;
                        hands.removing.retain(|l| *l != language);
                        if done.is_err() {
                            hands.not_removed = Some(language);
                        }
                        app.show();
                    });
                });
            }
            TranslateWish::Copy => {
                let found = self.disk.now.list.iter().find(|t| Some(t.at) == at);
                if let Some(text) = found.map(|t| t.translation.clone()) {
                    self.copy_text(Copying::Translation(at.unwrap_or_default()), text);
                }
            }
            TranslateWish::Forget => {
                if let Some(at) = at {
                    self.disk.lend(move |log| log.remove(at));
                }
            }
            TranslateWish::ForgetAll => self.disk.lend(TranslationLog::clear),
            TranslateWish::AllowScreen => open_access_settings(Permission::ScreenRecording),
        }
    }
}

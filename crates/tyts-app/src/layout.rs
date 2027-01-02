//! The layouts: switched by a key, and a word typed in the wrong one typed again in the right one.
//! Here is the main thread's part; the hook's is in `hook`, that of the thread that types in
//! `hands`.

pub mod hands;
pub mod hook;

#[cfg(test)]
pub mod tests;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tyts_core::{LoadProblem, Settings, add_kept};
use tyts_layout::{
    Field, Front, KeyTable, Keyboard, LearnedList, Learning, Lexicon, Press, Rules, Told,
    convert_selection,
};
use tyts_platform::{
    Desktop, FieldKind, Stroke, SystemKeyboard, ask_field, keyboards, press as press_keys,
};

use crate::LayoutWish;
use crate::keys::{Action, Hearing, Keys, Order};
use crate::models::lists_dir;
use crate::state::{Problem, State};
use crate::worker::Convert;
use hands::Hands;
use hook::{Eyes, Fixing, Setup, System, Task};

/// How many of the programs last in front are remembered, to choose from.
const PROGRAMS: usize = 12;
/// How long the end waits for the keys that were kept to be pressed.
const GIVING_BACK: Duration = Duration::from_secs(1);

pub struct Layouts {
    /// What the system has, in its order.
    pub keyboards: Vec<SystemKeyboard>,
    pub learning: Learning,
    pub problem: Option<Problem>,
    /// What was learned last is not on the disk.
    pub save_failed: bool,
    pub fixing: Fixing,
    /// Keys of the person's were not pressed again, and the window has not been closed since.
    pub keys_lost: bool,
    /// Those last in front, the last first.
    pub programs: VecDeque<String>,
    /// The word was in the list of those kept as typed already.
    pub kept_there: bool,
    /// None while no key switches and nothing is fixed: then the system is not looked at.
    on: Option<On>,
    /// Of the typist of now, or the last one.
    life: u32,
    /// The thread that types, or the last one.
    hands: Option<JoinHandle<()>>,
}

struct On {
    desktop: Arc<Desktop>,
    paused: bool,
    /// The settings the typist has; None: they are to be given anew.
    told: Option<Settings>,
    /// The languages whose words it has, or they are on their way.
    langs: Vec<String>,
}

/// Days since 1970.
fn today() -> i64 {
    jiff::Timestamp::now().as_second().div_euclid(24 * 60 * 60)
}

impl Layouts {
    pub fn load(dir: Option<&Path>) -> Layouts {
        // No system opens such a file: without a folder what is learned lasts until Tyts quits.
        let file = dir.unwrap_or(Path::new("\0")).join("learning.json");
        let (learning, problem) = Learning::load(file, today());
        Layouts {
            keyboards: Vec::new(),
            learning,
            problem: problem.map(|p| match p {
                LoadProblem::Broken { kept } => Problem::Broken { kept },
                LoadProblem::Unreadable(_) => Problem::Unreadable,
            }),
            save_failed: false,
            fixing: Fixing::Works,
            keys_lost: false,
            programs: VecDeque::new(),
            kept_there: false,
            on: None,
            life: 0,
            hands: None,
        }
    }

    /// Asks the system for its layouts. True: they are others.
    pub fn look(&mut self, state: &mut State) -> bool {
        let now = keyboards();
        let changed = now != self.keyboards;
        if changed {
            self.set(now, state);
        }
        changed
    }

    fn set(&mut self, keyboards: Vec<SystemKeyboard>, state: &mut State) {
        self.keyboards = keyboards;
        // They count in the layouts.
        state.give_up_recording();
        state.taken = None;
        state.layouts = self.keyboards.iter().map(|k| k.id.clone()).collect();
        self.tell_anew();
    }

    pub fn name(&self, layout: u16) -> &str {
        let keyboard = self.keyboards.get(usize::from(layout));
        keyboard.map(|k| k.name.as_str()).unwrap_or_default()
    }

    /// The layouts the keys go through: those chosen that are there; or those of the person's
    /// languages, when two or more are; or all.
    pub fn cycle(&self, settings: &Settings) -> Vec<&SystemKeyboard> {
        let known = |id: &String| self.keyboards.iter().find(|k| k.id == *id);
        let chosen: Vec<_> = settings.layouts.iter().filter_map(known).collect();
        if !chosen.is_empty() {
            return chosen;
        }
        let spoken =
            |k: &&SystemKeyboard| k.lang == settings.native || settings.languages.contains(&k.lang);
        let theirs: Vec<_> = self.keyboards.iter().filter(spoken).collect();
        if theirs.len() >= 2 {
            theirs
        } else {
            self.keyboards.iter().collect()
        }
    }

    pub fn is_own_order(&self, settings: &Settings) -> bool {
        let there = |id: &String| self.keyboards.iter().any(|k| k.id == *id);
        settings.layouts.iter().any(there)
    }

    /// The person's own order from the one of now. Chosen layouts that are not there keep their
    /// wish; with none of the others left, the order is that of the languages again.
    pub fn reorder(&self, settings: &mut Settings, change: impl FnOnce(&mut Vec<String>)) {
        let cycle = self.cycle(settings).into_iter();
        let mut order: Vec<String> = cycle.map(|k| k.id.clone()).collect();
        change(&mut order);
        if !order.is_empty() {
            let there = |id: &String| self.keyboards.iter().any(|k| k.id == *id);
            let absent = settings.layouts.iter().filter(|id| !there(id));
            order.extend(absent.cloned());
        }
        settings.layouts = order;
    }

    fn rules(&self, settings: &Settings) -> Rules {
        let mut languages = vec![settings.native.clone()];
        languages.extend_from_slice(&settings.languages);
        Rules {
            auto_fix: settings.auto_fix,
            two_caps: settings.fix_two_caps,
            caps_lock: settings.fix_caps_lock,
            keep_caps: settings.keep_caps,
            on_pause: settings.fix_on_pause,
            learn: settings.learn,
            quiet_full_screen: settings.quiet_full_screen,
            left_out: settings.left_out.clone(),
            keep: settings.keep_words.clone(),
            cycle: self.cycle(settings).iter().map(|k| k.id.clone()).collect(),
            languages,
        }
    }

    fn tables(&self) -> Vec<Keyboard> {
        let table = |k: &SystemKeyboard| Keyboard {
            id: k.id.clone(),
            lang: k.lang.clone(),
            table: KeyTable::new(k.keys.iter().copied()),
        };
        self.keyboards.iter().map(table).collect()
    }

    /// The typist is told everything at the next `tune`.
    pub fn tell_anew(&mut self) {
        if let Some(on) = &mut self.on {
            on.told = None;
        }
    }

    /// The typist as the settings say, or none at all.
    /// `paused`: nothing is to be typed now.
    pub fn tune(&mut self, state: &State, keys: &Keys, paused: bool) {
        let asked = state.settings.auto_fix || state.has_layout_key();
        let wanted = asked && !state.dictation.leaving() && self.fixing != Fixing::Broken;
        let way = keys.way().filter(|_| keys.hearing() == Hearing::Works);
        let Some(way) = way else {
            // The hook took the typist with it.
            self.on = None;
            self.hear_fixing(Fixing::Works);
            return;
        };
        let life = self.life + u32::from(self.on.is_none());
        let way = move |task| way(life, task);
        if !wanted {
            if self.on.take().is_some() {
                way(Task::End);
            }
            return;
        }
        if self.on.is_none() {
            self.life = life;
            self.on = Some(self.begin(paused, way.clone()));
        }
        let anew = self.on.as_ref().and_then(|on| on.told.as_ref()) != Some(&state.settings);
        let setup = anew.then(|| {
            (
                self.rules(&state.settings),
                self.tables(),
                self.learning.known(),
            )
        });
        let langs = self.languages(&state.settings);
        let Some(on) = &mut self.on else { return };
        if on.paused != paused {
            on.paused = paused;
            way(Task::Pause(paused));
        }
        if let Some((rules, tables, known)) = setup {
            on.told = Some(state.settings.clone());
            let ids = tables.iter().map(|k| k.id.clone()).collect();
            way(Task::Set(Box::new(Setup {
                eyes: Eyes(Box::new(System(on.desktop.clone(), ids))),
                keyboards: tables,
                rules,
                known,
            })));
        }
        if on.langs != langs {
            on.langs.clone_from(&langs);
            read_lists(langs);
        }
    }

    /// What broke stays so until Tyts is started again.
    pub fn hear_fixing(&mut self, fixing: Fixing) {
        if self.fixing != Fixing::Broken {
            self.fixing = fixing;
        }
    }

    /// For the typist of now.
    pub fn order(&self, task: Task) -> Order {
        Order::Layout(self.life, task)
    }

    fn begin(&mut self, paused: bool, way: impl Fn(Task) + Clone + Send + 'static) -> On {
        let desktop = Arc::new(Desktop::start(|| crate::later(crate::App::see_keyboards)));
        let (jobs, due, thread) = hands::start(Real {
            desktop: desktop.clone(),
            life: self.life,
            way: way.clone(),
        });
        self.hands = Some(thread);
        way(Task::Begin { jobs, due, paused });
        On {
            desktop,
            paused,
            told: None,
            langs: Vec::new(),
        }
    }

    /// Those whose words are needed: none while nothing is to be fixed.
    fn languages(&self, settings: &Settings) -> Vec<String> {
        if !settings.auto_fix && settings.fix_key.is_empty() {
            return Vec::new();
        }
        let cycle = self.cycle(settings).into_iter();
        let mut langs: Vec<String> = cycle.map(|k| k.lang.clone()).collect();
        langs.retain(|l| !l.is_empty());
        langs.sort_unstable();
        langs.dedup();
        langs
    }

    /// The words are read. Those of other languages may be wanted by now.
    pub fn read(&self, langs: &[String], lists: Vec<(String, Lexicon)>, keys: &Keys) {
        if self.on.as_ref().is_some_and(|on| on.langs == langs) {
            keys.order(self.order(Task::Lexicons(lists)));
        }
    }

    /// The program in front, if it is not Tyts. True: the list is another.
    pub fn see_program(&mut self) -> bool {
        let Some(on) = &self.on else {
            return false;
        };
        let (_, program) = on.desktop.front();
        self.add_program(program)
    }

    fn add_program(&mut self, program: String) -> bool {
        if program.is_empty() || self.programs.front() == Some(&program) {
            return false;
        }
        self.programs.retain(|p| *p != program);
        self.programs.push_front(program);
        self.programs.truncate(PROGRAMS);
        true
    }

    /// Those that are not left out yet.
    pub fn to_leave_out<'a>(&'a self, settings: &'a Settings) -> impl Iterator<Item = &'a String> {
        let out = |p: &&String| !settings.left_out.contains(p);
        self.programs.iter().filter(out)
    }

    /// What the selection becomes, for the thread that reads it.
    pub fn converter(&self, cycle: Vec<u16>, now: Option<u16>) -> Convert {
        let tables = self.tables();
        Box::new(move |text| convert_selection(text, &tables, &cycle, now))
    }

    /// True: it may be saved at once; otherwise it can wait.
    pub fn hear(&mut self, told: &Told, state: &mut State) -> bool {
        if matches!(told, Told::SwitchIgnored) {
            tyts_core::log!("a window kept its layout");
        }
        let mut keep = state.settings.keep_words.clone();
        let changed = self.learning.hear(told, &mut keep, today());
        if keep != state.settings.keep_words {
            state.change(|s| s.keep_words = keep);
        }
        if changed {
            self.tell_anew();
        }
        changed
    }

    /// True: the window has something else to say.
    pub fn save(&mut self) -> bool {
        let was = self.save_failed;
        self.save_failed = self
            .learning
            .save()
            .inspect_err(|e| tyts_core::log!("what was learned is not saved: {}", e.kind()))
            .is_err();
        was != self.save_failed
    }

    fn unlearn(&mut self, list: LearnedList, word: &str) {
        self.learning.remove(list, word);
        self.tell_anew();
        self.save();
    }

    fn forget_all(&mut self) {
        self.learning.forget_all();
        self.tell_anew();
        self.save();
    }

    /// What the person asks for on the page. True: a word was added to those kept as typed.
    pub fn carry_out(&mut self, wish: LayoutWish, about: &str, state: &mut State) -> bool {
        self.kept_there = false;
        let order = |layouts: &Layouts, state: &mut State, change: fn(&mut Vec<String>, usize)| {
            state.change(|s| {
                layouts.reorder(s, |order| {
                    if let Some(i) = order.iter().position(|id| id == about) {
                        change(order, i);
                    }
                });
            });
        };
        match wish {
            LayoutWish::AutoFix => state.change(|s| s.auto_fix = !s.auto_fix),
            LayoutWish::TwoCaps => state.change(|s| s.fix_two_caps = !s.fix_two_caps),
            LayoutWish::CapsLock => state.change(|s| s.fix_caps_lock = !s.fix_caps_lock),
            LayoutWish::KeepCaps => state.change(|s| s.keep_caps = !s.keep_caps),
            LayoutWish::OnPause => state.change(|s| s.fix_on_pause = !s.fix_on_pause),
            LayoutWish::FullScreen => {
                state.change(|s| s.quiet_full_screen = !s.quiet_full_screen);
            }
            LayoutWish::Learn => state.change(|s| s.learn = !s.learn),
            LayoutWish::Earlier => order(self, state, |order, i| {
                order.swap(i, i.saturating_sub(1));
            }),
            LayoutWish::Later => order(self, state, |order, i| {
                let last = order.len() - 1;
                order.swap(i, last.min(i + 1));
            }),
            LayoutWish::LeaveOut => order(self, state, |order, i| {
                order.remove(i);
            }),
            LayoutWish::Add => {
                state.change(|s| self.reorder(s, |order| order.push(about.to_owned())));
            }
            LayoutWish::LeaveProgram => {
                if !state.settings.left_out.iter().any(|p| p == about) {
                    state.change(|s| s.left_out.push(about.to_owned()));
                }
            }
            LayoutWish::TakeProgram => state.change(|s| s.left_out.retain(|p| p != about)),
            LayoutWish::Keep => {
                if about.trim().is_empty() {
                    return false;
                }
                let mut added = false;
                state.change(|s| added = add_kept(&mut s.keep_words, about));
                self.kept_there = !added;
                return added;
            }
            LayoutWish::Unkeep => state.change(|s| s.keep_words.retain(|w| w != about)),
            LayoutWish::ForgetFix => self.unlearn(LearnedList::AlwaysFix, about),
            LayoutWish::ForgetWord => self.unlearn(LearnedList::MyWords, about),
            LayoutWish::ForgetAll => self.forget_all(),
        }
        false
    }
}

impl Drop for Layouts {
    /// After the hook is gone: what it kept is still pressed.
    fn drop(&mut self) {
        self.on = None;
        let until = Instant::now() + GIVING_BACK;
        while self.hands.as_ref().is_some_and(|h| !h.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.save();
    }
}

/// On a thread of its own: they take a tenth of a second or more.
fn read_lists(langs: Vec<String>) {
    std::thread::spawn(move || {
        let lists = lists_in(lists_dir().as_deref(), &langs);
        crate::later(move |app| app.layouts.read(&langs, lists, &app.keys));
    });
}

/// A language may have no list: its layout is only switched to.
fn lists_in(dir: Option<&Path>, langs: &[String]) -> Vec<(String, Lexicon)> {
    let Some(dir) = dir else {
        if !langs.is_empty() {
            tyts_core::log!("no word lists beside the program");
        }
        return Vec::new();
    };
    let read = |lang: &String| {
        let words = std::fs::read_to_string(dir.join(format!("{lang}.txt")))
            .inspect_err(|e| tyts_core::log!("no words of {lang}: {}", e.kind()))
            .ok()?;
        Some((lang.clone(), Lexicon::new(words)))
    };
    langs.iter().filter_map(read).collect()
}

/// The hands of the system.
struct Real<W> {
    desktop: Arc<Desktop>,
    life: u32,
    way: W,
}

impl<W: Fn(Task) + Clone + Send + 'static> Hands for Real<W> {
    fn switch(&mut self, window: u64, id: &str) {
        self.desktop.switch_to(window, id);
    }

    fn press(&mut self, keys: &[Press]) -> Result<(), usize> {
        let keys: Vec<Stroke> = keys.iter().map(stroke).collect();
        press_keys(&keys).map_err(|e| {
            tyts_core::log!("the keys were not pressed: {e:?} of {}", keys.len());
            e.sent
        })
    }

    fn front(&mut self) -> Front {
        let (window, program) = self.desktop.front();
        Front { window, program }
    }

    fn lost(&mut self) {
        crate::later(crate::App::keys_lost);
    }

    fn ask(&mut self, question: u32) {
        let way = self.way.clone();
        ask_field(move |kind| {
            let answer = match kind {
                FieldKind::Password => Field::Password,
                FieldKind::Plain => Field::Plain,
                FieldKind::Unknown => Field::Unknown,
            };
            way(Task::Field(question, answer));
        });
    }

    fn convert(&mut self, cycle: Vec<u16>, now: Option<u16>) {
        let life = self.life;
        crate::later(move |app| app.convert(life, cycle, now));
    }

    fn tell(&mut self, told: Told) {
        crate::later(move |app| app.when_free(move |app| app.learn(&told)));
    }

    fn send(&mut self, task: Task) {
        (self.way)(task);
    }
}

fn stroke(press: &Press) -> Stroke {
    match press {
        Press::Key(vk) => Stroke::Key(*vk),
        Press::Text(text) => Stroke::Text(text.clone()),
        &Press::Again { vk, down } => Stroke::Again { vk, down },
        Press::CapsLock => Stroke::CapsLock,
    }
}

/// The action for each layout, with its place among all of them.
pub fn own_keys(layouts: usize) -> impl Iterator<Item = (usize, Action)> {
    let all = Action::all(layouts).enumerate();
    all.filter(|(_, a)| matches!(a, Action::Layout(_)))
}

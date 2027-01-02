//! Tyts's keys: what the hook does with every key and click, and the hook's life.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use tyts_core::{Binding, Edge, Hotkey, Input, Matcher, Recorder, Side, Verdict};
use tyts_platform::{Access, Hook, HookError, HookEvent, Permission, Waker, access};

use crate::layout::hook::{Act, Fixer, Fixing, Task};
use crate::translate::Want;
use crate::worker::Told;

/// What a key of Tyts's does. A feature adds its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    OpenWindow,
    Pause,
    /// Records a phrase while held, or from one press to the next.
    Dictate,
    /// Types the last phrase once more.
    Again,
    /// To the next layout.
    Switch,
    /// Types the last words again in the right layout.
    Fix,
    Translate(Want),
    /// Records a call, and stops it.
    Call,
    /// To a layout, by its number among the system's.
    Layout(u16),
}

impl Action {
    /// Those there always are.
    pub const ALWAYS: [Action; 11] = [
        Action::OpenWindow,
        Action::Pause,
        Action::Dictate,
        Action::Again,
        Action::Switch,
        Action::Fix,
        Action::Translate(Want::Translate),
        Action::Translate(Want::InPlace),
        Action::Translate(Want::Screen),
        Action::Translate(Want::Type),
        Action::Call,
    ];

    /// All of them, with so many layouts in the system.
    pub fn all(layouts: usize) -> impl Iterator<Item = Action> {
        let layouts = (0u16..).take(layouts).map(Action::Layout);
        Action::ALWAYS.into_iter().chain(layouts)
    }

    /// By its place in `all`: the windows know it so.
    pub fn at(place: usize) -> Option<Action> {
        let layout = |i: usize| u16::try_from(i).ok().map(Action::Layout);
        match place.checked_sub(Action::ALWAYS.len()) {
            None => Action::ALWAYS.get(place).copied(),
            Some(i) => layout(i),
        }
    }

    /// What it does with the layout, there on the hook's thread.
    pub fn act(self) -> Option<Act> {
        match self {
            Action::Switch => Some(Act::Switch(None)),
            Action::Layout(to) => Some(Act::Switch(Some(to))),
            Action::Fix => Some(Act::Fix),
            _ => None,
        }
    }
}

/// What a key is taken for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bound {
    Does(Action),
    /// As `Does`, by the second of two taps, the first of which switches the layout: that is taken
    /// back.
    Twice(Action),
    /// Esc, while there is a phrase to throw away.
    Escape,
}

/// What the hook does from the next key on.
pub enum Order {
    Match(Vec<Binding<Bound>>),
    /// Every key goes to the settings and none to a program. Only while Tyts's window is in front.
    /// It ends by itself at `until`: a window that hangs must not cost the person their keyboard.
    Record {
        until: Instant,
    },
    /// Of the layouts, for the typist of this life and no other.
    Layout(u32, Task),
}

/// What the hook tells the window's thread.
#[derive(Debug, PartialEq)]
pub enum Heard {
    /// With the moment by the hook's clock, as `Released`.
    Pressed(Action, u64),
    Released(Action, u64),
    /// The key held for the action was the beginning of a combination.
    Cancelled(Action),
    Escape,
    /// The hook began anew: a release may have been missed.
    Missed,
    /// The key being recorded; a later one replaces it.
    Recorded(Hotkey),
    /// While recording: a modifier went down, and how it ends is not known yet.
    Pressing,
    /// While recording: everything is let go, and it made no key.
    LetGo,
    /// Not from the hook: no second tap began in time. It goes the hook's way, so that a press
    /// the hook told of earlier is heard earlier, however busy the window's thread is.
    TapOver,
    /// While recording: when Ctrl+C came once, a key only if it comes again. None: it did not.
    Copied(Option<u64>),
    /// Not from the hook, as `TapOver`: the time for the second C after the one of this moment.
    CopyOver(u64),
    /// Esc: no key after all.
    GaveUp,
    /// Whether words are fixed, when that changes.
    Fixing(Fixing),
    /// Not from the hook: the worker, of the phrase with this number. It goes the hook's way, so that an Esc
    /// kept from the programs is heard before the words that came after it.
    Told(u64, Told),
}

/// Lives on the hook's thread. All typing waits for it, so it takes no lock and does no work.
pub struct Listener {
    orders: Receiver<Order>,
    heard: Sender<Heard>,
    mode: Mode,
    /// Keys held, and whether each was kept from the program.
    held: Vec<(u16, bool)>,
    buttons: Vec<Side>,
    /// Held since before the last order: they end as they began, whatever the order says.
    old: Vec<(u16, bool)>,
    old_buttons: Vec<Side>,
    /// While layouts are switched or fixed.
    fixer: Option<Fixer>,
    /// Which of the typists there have been it is.
    life: u32,
    /// Broken: until Tyts is started again.
    fixing: Fixing,
    /// Asked for by the key being heard.
    acts: Vec<Act>,
    /// The time of the last event.
    at_ms: u64,
}

enum Mode {
    Match(Matcher<Bound>),
    Record { recorder: Recorder, until: Instant },
}

pub const ESC: u16 = 0x1b;
/// Left and right Shift, Ctrl and Alt, then the two Win keys.
const MODIFIERS: [u16; 8] = [0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0x5b, 0x5c];

fn is_modifier(vk: u16) -> bool {
    MODIFIERS.contains(&vk)
}

/// Let go alone, Alt and Win open a menu on Windows.
fn opens_menu(vk: u16) -> bool {
    matches!(vk, 0xa4 | 0xa5 | 0x5b | 0x5c)
}

impl Listener {
    pub fn new(orders: Receiver<Order>, heard: Sender<Heard>) -> Listener {
        Listener {
            orders,
            heard,
            mode: Mode::Match(Matcher::new(Vec::new())),
            held: Vec::new(),
            buttons: Vec::new(),
            old: Vec::new(),
            old_buttons: Vec::new(),
            fixer: None,
            life: 0,
            fixing: Fixing::Works,
            acts: Vec::new(),
            at_ms: 0,
        }
    }

    pub fn hear(&mut self, event: HookEvent) -> Verdict {
        self.hear_at(event, Instant::now())
    }

    fn hear_at(&mut self, event: HookEvent, now: Instant) -> Verdict {
        self.at_ms = time_of(&event).unwrap_or(self.at_ms);
        while let Ok(order) = self.orders.try_recv() {
            self.obey(order);
        }
        if matches!(self.mode, Mode::Record { until, .. } if now >= until) {
            self.obey(Order::Match(Vec::new()));
        }
        if let Some(fixer) = &mut self.fixer {
            fixer.settle(self.at_ms);
        }
        let verdict = self.event(event);
        if self.fixer.as_ref().is_some_and(Fixer::is_over) {
            self.fixer = None;
        }
        let fixing = self.fixer.as_ref().map_or(Fixing::Works, Fixer::fixing);
        if fixing != self.fixing && self.fixing != Fixing::Broken {
            self.fixing = fixing;
            let _ = self.heard.send(Heard::Fixing(fixing));
        }
        verdict
    }

    fn event(&mut self, event: HookEvent) -> Verdict {
        match event {
            HookEvent::Input { input, at_ms } => match input {
                Input::Key { vk, down } => {
                    if let Some(fixer) = &mut self.fixer {
                        fixer.see(vk, down);
                    }
                    return self.typed(vk, down, false, at_ms);
                }
                Input::Mouse { button, down } => {
                    let verdict = self.button(button, down, at_ms);
                    self.act(at_ms);
                    return verdict;
                }
                Input::OtherMouse => return self.decide(input, at_ms),
            },
            HookEvent::Replayed {
                input: Input::Key { vk, down },
                at_ms,
            } => return self.typed(vk, down, true, at_ms),
            HookEvent::Replayed { .. } | HookEvent::Woken { .. } => {}
            // Only this one says that input was missed.
            HookEvent::Restarted => {
                self.forget();
                if let Some(fixer) = &mut self.fixer {
                    fixer.restarted(self.at_ms);
                }
            }
            HookEvent::Foreign { vk, down, at_ms } => {
                if let Some(fixer) = &mut self.fixer {
                    fixer.foreign(vk, down, at_ms);
                }
            }
            HookEvent::Pointer { kind, x, y, at_ms } => {
                if let Some(fixer) = &mut self.fixer {
                    fixer.pointer(kind, x, y, at_ms);
                }
            }
            HookEvent::Typed { at_ms } => {
                if let Some(fixer) = &mut self.fixer {
                    fixer.typed(at_ms);
                }
            }
        }
        Verdict::Pass
    }

    /// A key, among those the typist keeps. `replayed`: it was kept, and is pressed again.
    fn typed(&mut self, vk: u16, down: bool, replayed: bool, at_ms: u64) -> Verdict {
        if let Some(fixer) = self.fixer.as_mut().filter(|f| f.holding(replayed)) {
            return fixer.key(vk, down, replayed, at_ms);
        }
        if replayed && matches!(self.mode, Mode::Record { .. }) {
            // No key of the person's now, but what they typed before.
            if let Some(fixer) = &mut self.fixer {
                fixer.key(vk, down, true, at_ms);
            }
            return Verdict::Pass;
        }
        let mut verdict = self.key(vk, down, at_ms);
        if verdict != Verdict::Take
            && let Some(fixer) = &mut self.fixer
            && fixer.key(vk, down, replayed, at_ms) == Verdict::Take
        {
            verdict = Verdict::Take;
            // It comes again.
            self.held.retain(|k| k.0 != vk);
        }
        // After the typist: a switch keeps every key that follows, but not the one that made it.
        self.act(at_ms);
        verdict
    }

    fn act(&mut self, at_ms: u64) {
        for act in std::mem::take(&mut self.acts) {
            if let Some(fixer) = &mut self.fixer {
                fixer.act(act, at_ms);
            }
        }
    }

    fn obey(&mut self, mut order: Order) {
        if let Order::Layout(life, task) = order {
            return self.obey_layout(life, task);
        }
        if let (Order::Record { until: new }, Mode::Record { until, .. }) = (&order, &self.mode)
            && new == until
        {
            // The same recording: what is pressed so far counts.
            return;
        }
        if let (Order::Match(keys), Mode::Match(matcher)) = (&mut order, &mut self.mode) {
            // What is held goes on: a phrase must hear its key let go.
            return matcher.rebind(std::mem::take(keys));
        }
        self.old = self.held.clone();
        self.old_buttons = self.buttons.clone();
        if let Some(fixer) = &mut self.fixer {
            fixer.record(matches!(order, Order::Record { .. }), self.at_ms);
        }
        self.mode = match order {
            Order::Layout(..) => return,
            Order::Match(keys) => {
                let mut matcher = Matcher::new(keys);
                // Ctrl held through the change is still Ctrl for the next key, but no tap.
                for &(vk, _) in self.held.iter().filter(|k| is_modifier(k.0)) {
                    matcher.feed(Input::Key { vk, down: true }, 0);
                }
                matcher.feed(Input::OtherMouse, 0);
                Mode::Match(matcher)
            }
            Order::Record { until } => Mode::Record {
                recorder: Recorder::default(),
                until,
            },
        };
    }

    fn obey_layout(&mut self, life: u32, task: Task) {
        // The typist before may have asked for it; only what became of its keys matters to this one.
        if life != self.life && !matches!(task, Task::Begin { .. } | Task::Pressed(..)) {
            return;
        }
        match (task, &mut self.fixer) {
            (Task::Begin { jobs, due, paused }, old) => {
                self.life = life;
                let mut fixer = Fixer::new(life, jobs, due, paused);
                if let Some(old) = old.take() {
                    if old.fixing() == Fixing::Broken {
                        self.fixing = Fixing::Broken;
                        let _ = self.heard.send(Heard::Fixing(Fixing::Broken));
                    }
                    fixer.follow(old, self.at_ms);
                }
                if self.fixing == Fixing::Broken {
                    fixer.stay_broken();
                }
                fixer.record(matches!(self.mode, Mode::Record { .. }), self.at_ms);
                // What is held since before is none of its keys, but it is held.
                self.held.iter().for_each(|k| fixer.see(k.0, true));
                self.fixer = Some(fixer);
            }
            (task, Some(fixer)) => fixer.work(task, self.at_ms),
            (_, None) => {}
        }
    }

    fn forget(&mut self) {
        self.held.clear();
        self.buttons.clear();
        self.old.clear();
        self.old_buttons.clear();
        match &mut self.mode {
            Mode::Match(matcher) => {
                matcher.reset();
                let _ = self.heard.send(Heard::Missed);
            }
            Mode::Record { recorder, .. } => {
                if recorder.holding() {
                    let _ = self.heard.send(Heard::LetGo);
                }
                if recorder.copied_at().is_some() {
                    let _ = self.heard.send(Heard::Copied(None));
                }
                *recorder = Recorder::default();
            }
        }
    }

    fn key(&mut self, vk: u16, down: bool, at_ms: u64) -> Verdict {
        let input = Input::Key { vk, down };
        let old = self.old.iter().find(|k| k.0 == vk).copied();
        if !down {
            self.held.retain(|k| k.0 != vk);
            self.old.retain(|k| k.0 != vk);
        }
        if let Some((_, taken)) = old {
            if is_modifier(vk) && !down {
                self.decide(input, at_ms);
                return if opens_menu(vk) {
                    Verdict::Mask
                } else {
                    Verdict::Pass
                };
            }
            return if taken { Verdict::Take } else { Verdict::Pass };
        }
        let verdict = self.decide(input, at_ms);
        if down && !self.held.iter().any(|k| k.0 == vk) {
            self.held.push((vk, verdict == Verdict::Take));
        }
        verdict
    }

    fn button(&mut self, button: Side, down: bool, at_ms: u64) -> Verdict {
        if !down {
            self.buttons.retain(|b| *b != button);
            if let Some(i) = self.old_buttons.iter().position(|b| *b == button) {
                self.old_buttons.remove(i);
                return Verdict::Take;
            }
        }
        let verdict = self.decide(Input::Mouse { button, down }, at_ms);
        if down && verdict == Verdict::Take {
            self.buttons.push(button);
        }
        verdict
    }

    fn decide(&mut self, input: Input, at_ms: u64) -> Verdict {
        match &mut self.mode {
            Mode::Match(matcher) => {
                let (verdict, edges) = matcher.feed(input, at_ms);
                for (bound, edge) in edges {
                    let bound = match (bound, edge) {
                        (Bound::Twice(action), Edge::Pressed) => {
                            self.acts.push(Act::Unswitch);
                            Bound::Does(action)
                        }
                        (Bound::Twice(action), _) => Bound::Does(action),
                        _ => bound,
                    };
                    if let Bound::Does(action) = bound
                        && let Some(act) = action.act()
                    {
                        if edge == Edge::Pressed {
                            self.acts.push(act);
                        }
                        continue;
                    }
                    let heard = match (bound, edge) {
                        (Bound::Does(action), Edge::Pressed) => Heard::Pressed(action, at_ms),
                        (Bound::Does(action), Edge::Released) => Heard::Released(action, at_ms),
                        (Bound::Does(action), Edge::Cancelled) => Heard::Cancelled(action),
                        (Bound::Escape, Edge::Pressed) => Heard::Escape,
                        (Bound::Escape | Bound::Twice(_), _) => continue,
                    };
                    // The window's thread ends only with the program.
                    let _ = self.heard.send(heard);
                }
                verdict
            }
            Mode::Record { recorder, .. } => {
                if input
                    == (Input::Key {
                        vk: ESC,
                        down: true,
                    })
                    && !recorder.holding()
                {
                    let _ = self.heard.send(Heard::GaveUp);
                    return Verdict::Take;
                }
                let held = recorder.holding();
                let copied = recorder.copied_at();
                let key = recorder.feed(input, at_ms);
                let heard = match (key, held, recorder.holding()) {
                    (Some(key), ..) => Some(Heard::Recorded(key)),
                    (None, false, true) => Some(Heard::Pressing),
                    (None, true, false) => Some(Heard::LetGo),
                    _ if copied != recorder.copied_at() => {
                        Some(Heard::Copied(recorder.copied_at()))
                    }
                    _ => None,
                };
                if let Some(heard) = heard {
                    let _ = self.heard.send(heard);
                }
                match input {
                    // A modifier kept would stick in the program in front.
                    Input::Key { vk, down } if is_modifier(vk) => {
                        if !down && opens_menu(vk) {
                            Verdict::Mask
                        } else {
                            Verdict::Pass
                        }
                    }
                    Input::Key { .. } | Input::Mouse { .. } => Verdict::Take,
                    // The click may be on Cancel.
                    Input::OtherMouse => Verdict::Pass,
                }
            }
        }
    }
}

fn time_of(event: &HookEvent) -> Option<u64> {
    match *event {
        HookEvent::Restarted => None,
        HookEvent::Input { at_ms, .. }
        | HookEvent::Replayed { at_ms, .. }
        | HookEvent::Foreign { at_ms, .. }
        | HookEvent::Pointer { at_ms, .. }
        | HookEvent::Typed { at_ms }
        | HookEvent::Woken { at_ms } => Some(at_ms),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hearing {
    Works,
    NotAllowed,
    Failed,
}

#[derive(Debug, PartialEq)]
enum Step {
    Keep,
    Start,
    Stop,
    /// The hook is gone by itself.
    Lose,
}

fn step(hearing: Hearing, allowed: bool, ended: bool) -> Step {
    match hearing {
        _ if !allowed => Step::Stop,
        Hearing::NotAllowed | Hearing::Failed => Step::Start,
        Hearing::Works if ended => Step::Lose,
        Hearing::Works => Step::Keep,
    }
}

/// The hook while it can work, and why not when it cannot.
pub struct Keys {
    hook: Option<(Hook, Sender<Order>, Waker)>,
    heard: Sender<Heard>,
    hearing: Hearing,
}

impl Keys {
    pub fn new(heard: Sender<Heard>) -> Keys {
        Keys {
            hook: None,
            heard,
            hearing: Hearing::NotAllowed,
        }
    }

    pub fn hearing(&self) -> Hearing {
        self.hearing
    }

    /// Stops the hook when the permission is gone, and starts it when it is there again
    /// or when the last start failed. One that ended by itself is let go, and started at the next look.
    /// True when anything changed: a new hook has no keys until the next `order`.
    pub fn check(&mut self) -> bool {
        let was = self.hearing;
        let allowed = access(Permission::Accessibility) == Access::Allowed;
        let ended = self
            .hook
            .as_ref()
            .is_some_and(|(hook, ..)| hook.is_finished());
        match step(was, allowed, ended) {
            Step::Keep => {}
            Step::Start => self.start(),
            Step::Lose => {
                self.hook = None;
                self.hearing = Hearing::Failed;
            }
            Step::Stop => {
                self.hook = None;
                self.hearing = Hearing::NotAllowed;
            }
        }
        was != self.hearing
    }

    fn start(&mut self) {
        let (sender, orders) = channel();
        let mut listener = Listener::new(orders, self.heard.clone());
        self.hearing = match Hook::start(move |event| listener.hear(event)) {
            Ok(hook) => {
                let waker = hook.waker();
                self.hook = Some((hook, sender, waker));
                Hearing::Works
            }
            Err(HookError::NotAllowed) => Hearing::NotAllowed,
            Err(HookError::System(_)) => Hearing::Failed,
        };
    }

    /// For a timer: tells `what` after all the hook has said by then.
    pub fn tell(&self, what: Heard) -> impl FnMut() + 'static {
        let heard = self.heard.clone();
        let mut what = Some(what);
        move || {
            if let Some(what) = what.take() {
                let _ = heard.send(what);
            }
        }
    }

    pub fn order(&self, order: Order) {
        if let Some((_, orders, waker)) = &self.hook {
            // The hook may have stopped a moment ago; `check` finds out.
            let _ = orders.send(order);
            waker.wake();
        }
    }

    /// The way of another thread to the typist, while the hook of now lives.
    pub fn way(&self) -> Option<impl Fn(u32, Task) + Clone + Send + 'static> {
        let (_, orders, waker) = self.hook.as_ref()?;
        let (orders, waker) = (orders.clone(), waker.clone());
        Some(move |life, task| {
            let _ = orders.send(Order::Layout(life, task));
            waker.wake();
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Verdict::*;
    use std::time::Duration;

    const CTRL: u16 = 0xa2;
    const ALT: u16 = 0xa4;
    const T: u16 = 0x54;
    const Q: u16 = 0x51;
    const W: u16 = 0x57;
    const F9: u16 = 0x78;
    const A: u16 = 0x41;

    struct Desk {
        listener: Listener,
        orders: Sender<Order>,
        heard: Receiver<Heard>,
        now: u64,
        started: Instant,
    }

    impl Desk {
        fn new() -> Desk {
            let (orders, receiver) = channel();
            let (sender, heard) = channel();
            Desk {
                listener: Listener::new(receiver, sender),
                orders,
                heard,
                now: 1000,
                started: Instant::now(),
            }
        }

        fn matching(keys: &[(Action, &str)]) -> Desk {
            let desk = Desk::new();
            desk.bind(keys);
            desk
        }

        fn bind(&self, keys: &[(Action, &str)]) {
            let keys = keys.iter().map(|&(action, key)| Binding {
                action: Bound::Does(action),
                hotkey: Hotkey::parse(key).unwrap(),
                hold: false,
            });
            self.orders.send(Order::Match(keys.collect())).unwrap();
        }

        fn record(&self) {
            let until = self.started + Duration::from_secs(10);
            self.orders.send(Order::Record { until }).unwrap();
        }

        fn feed(&mut self, input: Input) -> Verdict {
            self.now += 20;
            let at_ms = self.now;
            let now = self.started + Duration::from_millis(at_ms - 1000);
            self.listener
                .hear_at(HookEvent::Input { input, at_ms }, now)
        }

        fn down(&mut self, vk: u16) -> Verdict {
            self.feed(Input::Key { vk, down: true })
        }

        fn up(&mut self, vk: u16) -> Verdict {
            self.feed(Input::Key { vk, down: false })
        }

        /// What was done or recorded, whenever that was.
        fn heard(&self) -> Vec<Heard> {
            let mut said = self.said();
            said.retain(|h| {
                !matches!(
                    h,
                    Heard::Pressing | Heard::LetGo | Heard::Released(..) | Heard::Missed
                )
            });
            for heard in &mut said {
                if let Heard::Pressed(_, at_ms) = heard {
                    *at_ms = 0;
                }
            }
            said
        }

        fn said(&self) -> Vec<Heard> {
            self.heard.try_iter().collect()
        }
    }

    fn pressed(action: Action) -> Heard {
        Heard::Pressed(action, 0)
    }

    fn recorded(key: &str) -> Heard {
        Heard::Recorded(Hotkey::parse(key).unwrap())
    }

    #[test]
    fn each_key_does_its_action_and_the_rest_is_typed() {
        let mut d = Desk::matching(&[(Action::OpenWindow, "Control+T"), (Action::Pause, "F9")]);
        assert_eq!(d.down(A), Pass);
        assert_eq!(d.up(A), Pass);
        assert_eq!(d.down(CTRL), Pass);
        assert_eq!(d.down(T), Take);
        assert_eq!(d.up(T), Take);
        assert_eq!(d.up(CTRL), Pass);
        assert_eq!(d.down(F9), Take);
        assert_eq!(
            d.heard(),
            [pressed(Action::OpenWindow), pressed(Action::Pause)]
        );
    }

    #[test]
    fn a_key_kept_stays_kept_when_the_keys_change_under_it() {
        let mut d = Desk::matching(&[(Action::OpenWindow, "F9")]);
        assert_eq!(d.down(F9), Take);
        d.bind(&[]);
        assert_eq!(d.down(F9), Take);
        assert_eq!(d.up(F9), Take);
        assert_eq!(d.down(F9), Pass);
        assert_eq!(d.up(F9), Pass);
        assert_eq!(d.heard().len(), 1);
    }

    #[test]
    fn a_key_typed_stays_typed_when_it_becomes_tyts_s_own() {
        let mut d = Desk::new();
        assert_eq!(d.down(F9), Pass);
        d.bind(&[(Action::Pause, "F9")]);
        assert_eq!(d.down(F9), Pass);
        assert_eq!(d.up(F9), Pass);
        assert!(d.heard().is_empty());
        assert_eq!(d.down(F9), Take);
        assert_eq!(d.heard(), [pressed(Action::Pause)]);
    }

    #[test]
    fn a_modifier_held_through_the_change_counts_but_is_no_tap() {
        let keys = [
            (Action::Pause, "Control+T"),
            (Action::OpenWindow, "LeftControl"),
        ];
        let mut d = Desk::matching(&keys[..1]);
        d.down(CTRL);
        d.bind(&keys);
        assert_eq!(d.up(CTRL), Pass);
        assert!(d.heard().is_empty());

        d.down(CTRL);
        d.bind(&keys[..1]);
        assert_eq!(d.down(T), Take);
        assert_eq!(d.heard(), [pressed(Action::Pause)]);
    }

    #[test]
    fn alt_opens_no_menu_after_its_key_changed_the_keys() {
        let mut d = Desk::matching(&[(Action::Pause, "Alt+T")]);
        d.down(ALT);
        assert_eq!(d.down(T), Take);
        d.bind(&[(Action::Pause, "Alt+T")]);
        assert_eq!(d.up(T), Take);
        assert_eq!(d.up(ALT), Mask);
    }

    #[test]
    fn a_missed_release_leaves_nothing_held() {
        let mut d = Desk::matching(&[(Action::Pause, "Control+T"), (Action::OpenWindow, "F9")]);
        d.down(F9);
        d.down(CTRL);
        d.bind(&[(Action::Pause, "Control+T")]);
        assert_eq!(d.listener.hear(HookEvent::Restarted), Pass);
        assert_eq!(d.down(T), Pass);
        assert_eq!(d.down(F9), Pass);
        assert_eq!(d.heard(), [pressed(Action::OpenWindow)]);
    }

    #[test]
    fn quit_and_close_are_recorded_and_never_reach_the_window() {
        for (vk, name) in [(Q, "Control+Q"), (W, "Control+W")] {
            let mut d = Desk::new();
            d.record();
            assert_eq!(d.down(CTRL), Pass);
            assert_eq!(d.down(vk), Take);
            assert_eq!(d.heard(), [recorded(name)]);
            // The recording ends while the keys are still down.
            d.bind(&[]);
            assert_eq!(d.down(vk), Take);
            assert_eq!(d.up(vk), Take);
            assert_eq!(d.up(CTRL), Pass);
            assert_eq!(d.down(vk), Pass);
        }
    }

    #[test]
    fn a_key_just_recorded_does_nothing_until_pressed_again() {
        let mut d = Desk::new();
        d.record();
        d.down(F9);
        d.bind(&[(Action::Pause, "F9")]);
        d.down(F9);
        d.up(F9);
        assert_eq!(d.heard(), [recorded("F9")]);
        d.down(F9);
        assert_eq!(d.heard(), [pressed(Action::Pause)]);
    }

    #[test]
    fn the_key_that_began_the_recording_is_not_recorded() {
        const ENTER: u16 = 0x0d;
        let mut d = Desk::new();
        d.down(ENTER);
        d.record();
        assert_eq!(d.down(ENTER), Pass);
        assert_eq!(d.up(ENTER), Pass);
        assert!(d.heard().is_empty());
    }

    #[test]
    fn a_double_tap_is_told_after_its_first_tap() {
        let mut d = Desk::new();
        d.record();
        for _ in 0..2 {
            d.down(CTRL);
            d.up(CTRL);
        }
        assert_eq!(
            d.heard(),
            [recorded("LeftControl"), recorded("LeftControl*2")]
        );
    }

    #[test]
    fn esc_alone_gives_up_and_with_a_modifier_is_a_key() {
        let mut d = Desk::new();
        d.record();
        assert_eq!(d.down(ESC), Take);
        assert_eq!(d.heard(), [Heard::GaveUp]);
        d.up(ESC);
        d.down(CTRL);
        d.down(ESC);
        assert_eq!(d.heard(), [recorded("Control+Escape")]);
    }

    #[test]
    fn a_side_button_is_recorded_and_other_clicks_pass() {
        let mut d = Desk::new();
        d.record();
        let back = |down| Input::Mouse {
            button: Side::Back,
            down,
        };
        assert_eq!(d.feed(Input::OtherMouse), Pass);
        assert_eq!(d.feed(back(true)), Take);
        d.bind(&[]);
        assert_eq!(d.feed(back(false)), Take);
        assert_eq!(d.feed(back(true)), Pass);
        assert_eq!(d.feed(back(false)), Pass);
        assert_eq!(d.heard().len(), 1);
    }

    #[test]
    fn alt_let_go_while_recording_opens_no_menu() {
        let mut d = Desk::new();
        d.record();
        d.down(ALT);
        assert_eq!(d.up(ALT), Mask);
        assert_eq!(d.heard(), [recorded("LeftAlt")]);
    }

    #[test]
    fn a_recording_nobody_ends_gives_the_keyboard_back() {
        let mut d = Desk::new();
        d.record();
        d.now += 9_000;
        assert_eq!(d.down(A), Take);
        assert_eq!(d.up(A), Take);
        assert_eq!(d.down(T), Take);
        d.now += 1_000;
        // Kept while the recording lasted, so its end is kept too.
        assert_eq!(d.down(T), Take);
        assert_eq!(d.up(T), Take);
        for vk in [T, A, ESC] {
            assert_eq!(d.down(vk), Pass);
            assert_eq!(d.up(vk), Pass);
        }
        assert!(d.heard().is_empty());
    }

    #[test]
    fn a_recording_ordered_again_forgets_nothing_and_ends_no_later() {
        let mut d = Desk::new();
        d.record();
        d.down(CTRL);
        d.record();
        assert_eq!(d.down(Q), Take);
        assert_eq!(d.heard(), [recorded("Control+Q")]);
        d.up(Q);
        d.up(CTRL);
        d.now += 10_000;
        d.record();
        assert_eq!(d.down(A), Pass);
    }

    #[test]
    fn a_press_is_told_when_it_begins_and_when_it_makes_no_key() {
        let mut d = Desk::new();
        d.record();
        d.down(CTRL);
        assert_eq!(d.said(), [Heard::Pressing]);
        // A click in between: neither a tap nor a key.
        d.feed(Input::OtherMouse);
        d.up(CTRL);
        assert_eq!(d.said(), [Heard::LetGo]);
        d.down(CTRL);
        d.up(CTRL);
        assert_eq!(d.said(), [Heard::Pressing, recorded("LeftControl")]);
    }

    #[test]
    fn a_copy_is_told_once_and_forgotten_after_sleep() {
        const C: u16 = 0x43;
        let mut d = Desk::new();
        d.record();
        d.down(CTRL);
        d.said();
        assert_eq!(d.down(C), Take);
        assert_eq!(d.down(C), Take);
        let said = d.said();
        assert!(matches!(said[..], [Heard::Copied(Some(_))]), "{said:?}");
        d.listener.hear_at(HookEvent::Restarted, d.started);
        assert!(d.said().contains(&Heard::Copied(None)));
    }

    #[test]
    fn a_hook_that_did_not_start_is_tried_again() {
        use Hearing::*;
        for hearing in [Works, NotAllowed, Failed] {
            assert_eq!(step(hearing, false, false), Step::Stop);
            assert_eq!(step(hearing, false, true), Step::Stop);
        }
        assert_eq!(step(Works, true, false), Step::Keep);
        assert_eq!(step(NotAllowed, true, false), Step::Start);
        assert_eq!(step(Failed, true, false), Step::Start);
    }

    #[test]
    fn a_hook_that_ended_by_itself_is_let_go_and_started_again() {
        // The permission was taken and given back between two looks.
        assert_eq!(step(Hearing::Works, true, true), Step::Lose);
        assert_eq!(step(Hearing::Failed, true, false), Step::Start);
    }
}

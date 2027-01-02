//! A call made of the Mac's own voices: two sides, three languages, and what the microphone hears of the loudspeakers.

use std::time::Duration;

use tyts_calls::{Call, Calls, Kind, Track, TrackReader, TrackWriter};
use tyts_speech::RATE;

mod voices;
use voices::spoken;

/// Who says it, the voice, the words. No long word of one side is said by the other.
const SAID: [(Track, &str, &str); 24] = {
    use Track::{Computer as They, Microphone as I};
    [
        (
            I,
            "Milena",
            "Добрый день, давайте начнём с отчёта за прошлую неделю.",
        ),
        (
            They,
            "Samantha",
            "Good morning everyone, the first question is about our budget.",
        ),
        (
            I,
            "Lesya",
            "Я підготував таблицю з усіма витратами на рекламу.",
        ),
        (
            They,
            "Milena",
            "Хорошо, тогда покажите, пожалуйста, новые макеты главной страницы.",
        ),
        (
            I,
            "Samantha",
            "The customers asked for a faster delivery and a simple refund.",
        ),
        (
            They,
            "Lesya",
            "Чудово, наша команда завершить перевірку до п'ятниці.",
        ),
        (
            I,
            "Milena",
            "Мы переписали загрузку файлов, и ошибок стало вдвое меньше.",
        ),
        (
            They,
            "Samantha",
            "Please send me the contract before lunch, the lawyers are waiting.",
        ),
        (
            I,
            "Lesya",
            "Дизайнер намалював три варіанти логотипа, вони лежать у теці.",
        ),
        (
            They,
            "Milena",
            "Нам нужно решить, кто поедет на выставку в октябре.",
        ),
        (
            I,
            "Samantha",
            "Yesterday the server stopped twice because the memory was full.",
        ),
        (
            They,
            "Lesya",
            "Замовник просить перенести зустріч на середу після обіду.",
        ),
        (
            I,
            "Milena",
            "Предлагаю закрыть старую версию и сообщить об этом письмом.",
        ),
        (
            They,
            "Samantha",
            "Our office in London will be closed during the holidays.",
        ),
        (
            I,
            "Lesya",
            "Тестування показало, що кнопка працює на всіх телефонах.",
        ),
        (
            They,
            "Milena",
            "Бухгалтерия ждёт подписанные счета до конца месяца.",
        ),
        (
            I,
            "Samantha",
            "Let us record a short video that explains every step.",
        ),
        (
            They,
            "Lesya",
            "Потрібно знайти ще одного програміста для мобільного застосунку.",
        ),
        (
            I,
            "Milena",
            "Статистика выросла на десять процентов после рассылки.",
        ),
        (
            They,
            "Samantha",
            "Marketing wants bigger pictures and fewer paragraphs on top.",
        ),
        (I, "Lesya", "Завтра вранці я надішлю вам оновлений розклад."),
        (
            They,
            "Milena",
            "Спасибо, обсудим оставшиеся вопросы вечером по телефону.",
        ),
        (
            I,
            "Samantha",
            "Great, then everybody knows what happens next week.",
        ),
        (They, "Lesya", "Домовилися, гарного дня та до побачення."),
    ]
};

/// What I put in while they speak.
const ANSWERS: [(&str, &str); 5] = [
    ("Milena", "да"),
    ("Lesya", "так"),
    ("Samantha", "yes"),
    ("Milena", "понятно"),
    ("Samantha", "okay"),
];

#[allow(dead_code)] // only the test looks into it
/// What was really said, and when: seconds from the first sound of it to the last.
pub struct Turn {
    pub who: Track,
    pub text: &'static str,
    pub start: f64,
    pub end: f64,
}

/// How loud the loudspeakers are in the microphone.
pub const ECHO: f32 = 0.3;

/// Puts a call of so many minutes into `calls`: what was said in turn, and my short answers in the middle of every other
/// phrase of theirs. Every sixth time the next one does not wait for the end of the last.
pub fn record(calls: &Calls, minutes: u64, echo: f32) -> (Call, Vec<Turn>, Vec<Turn>) {
    let said = SAID.iter().map(|(_, voice, text)| (*voice, *text));
    let said: Vec<(&str, &str)> = said.chain(ANSWERS).collect();
    let voices: Vec<Vec<f32>> = std::thread::scope(|all| {
        let said: Vec<_> = said
            .iter()
            .map(|(voice, text)| all.spawn(move || spoken(voice, text)))
            .collect();
        said.into_iter().map(|s| s.join().unwrap()).collect()
    });
    let who = |voice: usize| SAID.get(voice).map_or(Track::Microphone, |said| said.0);
    let second = RATE as usize;
    let length = minutes as usize * 60 * second;
    let (mut turns, mut answers) = (Vec::new(), Vec::new());
    let mut plan = Vec::new();
    let mut at = second;
    for i in 0.. {
        let voice = i % SAID.len();
        let end = at + voices[voice].len();
        if end + second > length {
            break;
        }
        let seconds = |samples: usize| samples as f64 / second as f64;
        let turn = |at: usize, voice: usize| Turn {
            who: who(voice),
            text: said[voice].1,
            start: seconds(at),
            end: seconds(at + voices[voice].len()),
        };
        turns.push(turn(at, voice));
        if who(voice) == Track::Computer && i % 4 == 1 {
            let answer = SAID.len() + answers.len() % ANSWERS.len();
            let at = at + (end - at) / 2;
            answers.push(turn(at, answer));
            plan.push((at, answer));
        }
        plan.push((at, voice));
        at = if i % 6 == 5 {
            end - second
        } else {
            end + second / 2
        };
    }

    let call = calls.create(Kind::Call, "synthetic", None).unwrap();
    let path = |track| calls.track(&call.id, track).unwrap();
    let mut mic = TrackWriter::create(&path(Track::Microphone)).unwrap();
    let mut computer = TrackWriter::create(&path(Track::Computer)).unwrap();
    // The way from the loudspeakers: straight, and from the walls. All within a second, kept from the last one.
    let ways = [(0.05, 1.0), (0.071, 0.4), (0.113, 0.25), (0.19, 0.12)];
    let mut last = vec![0.0; second];
    let mut noise = 1u32;
    for from in (0..length).step_by(second) {
        let (mut mine, mut theirs) = (vec![0.0; second], vec![0.0; second]);
        for (at, voice) in &plan {
            let into = match who(*voice) {
                Track::Microphone => &mut mine,
                Track::Computer => &mut theirs,
            };
            for i in from.max(*at)..(from + second).min(at + voices[*voice].len()) {
                into[i - from] += voices[*voice][i - at];
            }
        }
        last.extend(&theirs);
        for (i, sample) in mine.iter_mut().enumerate() {
            for (late, share) in ways {
                *sample += echo * share * last[second + i - (late * second as f64) as usize];
            }
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *sample += (noise >> 16) as f32 / 65_536.0 * 0.002 - 0.001;
        }
        last.drain(..second);
        let at = Duration::from_secs((from / second) as u64);
        mic.write(at, &mine).unwrap();
        computer.write(at, &theirs).unwrap();
    }
    mic.finish().unwrap();
    computer.finish().unwrap();
    (call, turns, answers)
}

#[allow(dead_code)] // not every user of this file reads
pub fn seconds(calls: &Calls, id: &str) -> f64 {
    let track = TrackReader::open(&calls.track(id, Track::Microphone).unwrap()).unwrap();
    track.length().as_secs_f64()
}

//! The answers of several models next to each other, as Markdown.

use crate::answers::Answer;
use crate::manifest::{Group, Recording};
use crate::run::median;
use crate::score::{Errors, normalize, word_errors};

/// One model's run over the set.
pub struct Run {
    pub name: String,
    pub answers: Vec<Answer>,
    /// The peak, MB.
    pub memory: Option<f64>,
}

/// A recording and how long it is, s.
pub struct Sample {
    pub recording: Recording,
    pub length: f64,
}

/// The phrases the 0.5 s limit is about: around 7 s long.
const LONG_PHRASE: std::ops::RangeInclusive<f64> = 6.0..=8.0;

/// `texts`: also what was said and heard, for the owner's screen only.
pub fn report(set: &[Sample], runs: &[Run], texts: bool) -> Result<String, String> {
    // heard[run][recording]: every run in the order of the set
    let heard: Vec<Vec<&Answer>> = runs
        .iter()
        .map(|r| in_order(set, r))
        .collect::<Result<_, _>>()?;

    let mut out = String::from(
        "| группа | имя | WER | слов | пустых | медиана, с |\n|---|---|---|---|---|---|\n",
    );
    let phrase = |s: &Sample| s.recording.group != Group::Call;
    for group in Group::ALL {
        let of_group = |s: &Sample| s.recording.group == group;
        rows(&mut out, group.code(), set, runs, &heard, &of_group);
    }
    rows(&mut out, "все фразы", set, runs, &heard, &phrase);

    out += "\n| имя | память, МБ | фразы 6–8 с: медиана, с | наибольшее, с | язык угадан |\n\
            |---|---|---|---|---|\n";
    for (run, heard) in runs.iter().zip(&heard) {
        let mut long: Vec<f64> = set
            .iter()
            .zip(heard)
            .filter(|(s, _)| phrase(s) && LONG_PHRASE.contains(&s.length))
            .map(|(_, a)| a.seconds)
            .collect();
        let slowest = long.iter().copied().reduce(f64::max);
        let middle = (!long.is_empty()).then(|| median(&mut long));
        out += &format!(
            "| {} | {} | {} | {} | {} |\n",
            run.name,
            number(run.memory, 0),
            number(middle, 2),
            number(slowest, 2),
            languages(set, heard)
        );
    }

    let differ = |i: usize| {
        heard
            .windows(2)
            .any(|h| normalize(&h[0][i].heard) != normalize(&h[1][i].heard))
    };
    let ids: Vec<&str> = (0..set.len())
        .filter(|&i| differ(i))
        .map(|i| set[i].recording.id.as_str())
        .collect();
    out += &format!(
        "\nОтветы расходятся: {}\n",
        if ids.is_empty() {
            "нет".into()
        } else {
            ids.join(", ")
        }
    );

    if texts {
        for (i, s) in set.iter().enumerate() {
            let reference = &s.recording.reference;
            let wrong = heard
                .iter()
                .any(|h| word_errors(reference, &h[i].heard).wrong > 0);
            if wrong || differ(i) {
                out += &format!("\n{}\n  сказано: {reference}\n", s.recording.id);
                for (run, h) in runs.iter().zip(&heard) {
                    out += &format!("  {}: {}\n", run.name, h[i].heard);
                }
            }
        }
    }
    Ok(out)
}

/// The answers in the order of the set. Models are compared on the same recordings or not at all.
fn in_order<'a>(set: &[Sample], run: &'a Run) -> Result<Vec<&'a Answer>, String> {
    let known = |id: &str| set.iter().any(|s| s.recording.id == id);
    let mut wrong: Vec<&str> = run
        .answers
        .iter()
        .map(|a| a.id.as_str())
        .filter(|id| !known(id))
        .collect();
    let mut answers = Vec::new();
    for s in set {
        let id = s.recording.id.as_str();
        let mut own = run.answers.iter().filter(|a| a.id == id);
        match (own.next(), own.next()) {
            (Some(a), None) => answers.push(a),
            _ => wrong.push(id),
        }
    }
    if wrong.is_empty() {
        Ok(answers)
    } else {
        Err(format!(
            "{}: missing, repeated or not in manifest.tsv: {}. Run it again on the present set",
            run.name,
            wrong.join(", ")
        ))
    }
}

/// A row for every run over the samples `chosen`; none if there are no such samples.
fn rows(
    out: &mut String,
    title: &str,
    set: &[Sample],
    runs: &[Run],
    heard: &[Vec<&Answer>],
    chosen: &dyn Fn(&Sample) -> bool,
) {
    for (run, heard) in runs.iter().zip(heard) {
        let mut sum = Errors::default();
        let mut silent = 0;
        let mut times = Vec::new();
        for (s, a) in set.iter().zip(heard).filter(|(s, _)| chosen(s)) {
            let e = word_errors(&s.recording.reference, &a.heard);
            sum.wrong += e.wrong;
            sum.total += e.total;
            silent += usize::from(normalize(&a.heard).is_empty());
            times.push(a.seconds);
        }
        if times.is_empty() {
            continue;
        }
        let wer = sum
            .percent()
            .map_or("—".into(), |p| format!("{} %", number(Some(p), 1)));
        *out += &format!(
            "| {title} | {} | {wer} | {} | {silent} из {} | {} |\n",
            run.name,
            sum.total,
            times.len(),
            number(Some(median(&mut times)), 2)
        );
    }
}

/// How many phrases got the right language. A call has a language for every piece and is not counted.
fn languages(set: &[Sample], heard: &[&Answer]) -> String {
    let phrases: Vec<(&Sample, &&Answer)> = set
        .iter()
        .zip(heard)
        .filter(|(s, _)| s.recording.group != Group::Call)
        .collect();
    if phrases.iter().all(|(_, a)| a.guessed.is_empty()) {
        return "не определялся".into();
    }
    let right = phrases
        .iter()
        .filter(|(s, a)| a.guessed == s.recording.lang.code())
        .count();
    format!("{right} из {}", phrases.len())
}

fn number(value: Option<f64>, digits: usize) -> String {
    value.map_or("—".into(), |v| format!("{v:.digits$}").replace('.', ","))
}

#[cfg(test)]
mod tests {
    use tyts_core::Lang;

    use super::*;

    fn sample(id: &str, group: Group, lang: Lang, length: f64, reference: &str) -> Sample {
        Sample {
            recording: Recording {
                id: id.into(),
                group,
                lang,
                file: format!("{id}.wav"),
                reference: reference.into(),
            },
            length,
        }
    }

    fn run(name: &str, answers: &[(&str, f64, &str, &str)]) -> Run {
        Run {
            name: name.into(),
            answers: answers
                .iter()
                .map(|(id, seconds, guessed, heard)| Answer {
                    id: (*id).into(),
                    seconds: *seconds,
                    guessed: (*guessed).into(),
                    heard: (*heard).into(),
                })
                .collect(),
            memory: Some(123.4),
        }
    }

    fn set() -> Vec<Sample> {
        vec![
            sample("r1", Group::Ru, Lang::Ru, 7.0, "мама мыла раму вчера"),
            sample("m1", Group::Mixed, Lang::Ru, 6.5, "открой фигма"),
            sample("m2", Group::Mixed, Lang::Ru, 1.0, "да"),
            sample("c1", Group::Call, Lang::Uk, 180.0, "так ні"),
        ]
    }

    fn first() -> Run {
        run(
            "one",
            &[
                ("r1", 0.2, "ru", "мама мыла раму"),
                ("m1", 0.4, "uk", "открой фигма"),
                ("m2", 0.1, "", ""),
                ("c1", 9.0, "uk,ru", "так"),
            ],
        )
    }

    fn second() -> Run {
        run(
            "two",
            &[
                ("r1", 0.3, "", "Мама мыла раму!"),
                ("m1", 0.3, "", "открой фигму"),
                ("m2", 0.3, "", "да"),
                ("c1", 8.0, "", "так"),
            ],
        )
    }

    #[test]
    fn groups_are_scored_and_a_call_stays_out_of_the_phrases() {
        let text = report(&set(), &[first(), second()], false).unwrap();
        for line in [
            "| ru | one | 25,0 % | 4 | 0 из 1 | 0,20 |",
            "| mixed | one | 33,3 % | 3 | 1 из 2 | 0,25 |",
            "| mixed | two | 33,3 % | 3 | 0 из 2 | 0,30 |",
            "| call | one | 50,0 % | 2 | 0 из 1 | 9,00 |",
            "| все фразы | one | 28,6 % | 7 | 1 из 3 | 0,20 |",
        ] {
            assert!(text.contains(line), "{line}\n{text}");
        }
    }

    #[test]
    fn memory_speed_of_long_phrases_and_languages() {
        let text = report(&set(), &[first(), second()], false).unwrap();
        // mixed is Russian; the silent answer is a wrong guess; the call does not count
        assert!(
            text.contains("| one | 123 | 0,30 | 0,40 | 1 из 3 |"),
            "{text}"
        );
        assert!(
            text.contains("| two | 123 | 0,30 | 0,30 | не определялся |"),
            "{text}"
        );
    }

    #[test]
    fn differences_are_named_without_their_texts() {
        let quiet = report(&set(), &[first(), second()], false).unwrap();
        assert!(quiet.contains("расходятся: m1, m2\n"), "{quiet}");
        assert!(
            !quiet.contains("мыла") && !quiet.contains("фигм"),
            "{quiet}"
        );
        let loud = report(&set(), &[first(), second()], true).unwrap();
        assert!(
            loud.contains("открой фигма") && loud.contains("открой фигму"),
            "{loud}"
        );
        // both wrong in the same way: no difference, but still an error to look at
        assert!(loud.contains("мама мыла раму вчера"), "{loud}");
    }

    #[test]
    fn a_group_with_no_words_divides_by_nothing() {
        let set = [sample("e", Group::En, Lang::En, 1.0, "…")];
        let text = report(&set, &[run("one", &[("e", 0.1, "en", "hm")])], false).unwrap();
        assert!(
            text.contains("| en | one | — | 0 | 0 из 1 | 0,10 |"),
            "{text}"
        );
    }

    #[test]
    fn answers_to_another_set_are_refused() {
        let mut short = first();
        short.answers.retain(|a| a.id != "m1");
        let error = report(&set(), &[short], false).unwrap_err();
        assert!(error.contains("one") && error.contains("m1"), "{error}");

        let mut extra = first();
        extra.answers.push(Answer {
            id: "zz".into(),
            ..extra.answers[0].clone()
        });
        let error = report(&set(), &[extra], false).unwrap_err();
        assert!(error.contains("zz"), "{error}");
    }
}

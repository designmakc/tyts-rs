//! What a model heard, `samples/results/<name>.tsv`: `id⇥seconds⇥guessed⇥heard`.

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub id: String,
    pub seconds: f64,
    /// Empty: not guessed. A call has one for every piece, with commas.
    pub guessed: String,
    pub heard: String,
}

pub fn write(answers: &[Answer]) -> String {
    answers
        .iter()
        .map(|a| {
            let heard: Vec<&str> = a.heard.split_whitespace().collect();
            format!(
                "{}\t{:.4}\t{}\t{}\n",
                a.id,
                a.seconds,
                a.guessed,
                heard.join(" ")
            )
        })
        .collect()
}

pub fn parse(tsv: &str) -> Result<Vec<Answer>, String> {
    tsv.lines()
        .enumerate()
        .map(|(i, line)| {
            let bad = |what: &str| format!("line {}: {what}", i + 1);
            let fields: Vec<&str> = line.split('\t').collect();
            let [id, seconds, guessed, heard] = fields[..] else {
                return Err(bad(&format!("{} fields, not 4", fields.len())));
            };
            Ok(Answer {
                id: id.into(),
                seconds: seconds
                    .parse()
                    .ok()
                    .filter(|s: &f64| s.is_finite())
                    .ok_or_else(|| bad("the seconds are not a number"))?,
                guessed: guessed.into(),
                heard: heard.into(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_come_back_as_written() {
        let mut answers = vec![
            Answer {
                id: "a".into(),
                seconds: 0.125,
                guessed: "ru,uk".into(),
                heard: "да\tтак\nні".into(),
            },
            Answer {
                id: "b".into(),
                seconds: 1.0,
                guessed: String::new(),
                heard: String::new(),
            },
        ];
        let back = parse(&write(&answers)).unwrap();
        answers[0].heard = "да так ні".into();
        assert_eq!(back, answers);
    }

    #[test]
    fn a_bad_line_is_named_by_its_number_only() {
        for bad in ["b\t1\tтайна", "b\tтайна\tru\tда", "b\tNaN\tru\tтайна"] {
            let error = parse(&format!("a\t1\tru\tда\n{bad}\n")).unwrap_err();
            assert!(error.contains("line 2"), "{error}");
            assert!(!error.contains("тайна"), "{error}");
        }
    }
}

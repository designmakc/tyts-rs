//! The set of recordings, `samples/manifest.tsv`: `id⇥group⇥lang⇥file⇥reference`.
//! An error names the line and never quotes it: the texts are the owner's.

use tyts_core::Lang;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Ru,
    Uk,
    En,
    /// Russian with English terms.
    Mixed,
    /// A part of a call: long, several languages.
    Call,
}

impl Group {
    pub const ALL: [Group; 5] = [Group::Ru, Group::Uk, Group::En, Group::Mixed, Group::Call];

    pub fn code(self) -> &'static str {
        match self {
            Group::Ru => "ru",
            Group::Uk => "uk",
            Group::En => "en",
            Group::Mixed => "mixed",
            Group::Call => "call",
        }
    }

    /// The language its phrases are spoken in. None: a call may be in any.
    fn lang(self) -> Option<Lang> {
        match self {
            Group::Ru | Group::Mixed => Some(Lang::Ru),
            Group::Uk => Some(Lang::Uk),
            Group::En => Some(Lang::En),
            Group::Call => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recording {
    pub id: String,
    pub group: Group,
    pub lang: Lang,
    /// Relative to `samples/`.
    pub file: String,
    pub reference: String,
}

pub fn parse(manifest: &str) -> Result<Vec<Recording>, String> {
    let mut set: Vec<Recording> = Vec::new();
    for (i, line) in manifest.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let bad = |what: &str| format!("line {}: {what}", i + 1);
        let fields: Vec<&str> = line.split('\t').collect();
        let [id, group, lang, file, reference] = fields[..] else {
            return Err(bad(&format!("{} fields, not 5", fields.len())));
        };
        if id.is_empty() || set.iter().any(|r| r.id == id) {
            return Err(bad("the id is empty or already used"));
        }
        // An id is also the name of a file, and on most disks these two are one file.
        if let Some(same) = set.iter().find(|r| r.id.eq_ignore_ascii_case(id)) {
            return Err(bad(&format!(
                "the ids {} and {id} differ only in case",
                same.id
            )));
        }
        let group = Group::ALL
            .into_iter()
            .find(|g| g.code() == group)
            .ok_or_else(|| bad("unknown group"))?;
        let lang = Lang::from_code(lang).ok_or_else(|| bad("unknown language"))?;
        if group.lang().is_some_and(|l| l != lang) {
            return Err(bad("the language is not the one of its group"));
        }
        set.push(Recording {
            id: id.into(),
            group,
            lang,
            file: file.into(),
            reference: reference.into(),
        });
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "ru-1\tru\tru\tru-1.wav\tДа";

    #[test]
    fn a_line_becomes_a_recording() {
        let set = parse(&format!("{GOOD}\n\nc\tcall\tuk\tc.wav\tТак, це воно\n")).unwrap();
        assert_eq!(set.len(), 2);
        assert_eq!(set[1].group, Group::Call);
        assert_eq!(set[1].lang, Lang::Uk);
        assert_eq!(set[1].reference, "Так, це воно");
    }

    #[test]
    fn a_bad_line_is_named_by_its_number_only() {
        for bad in [
            "x\tru\tru\tтайна",
            "x\tru\tde\tx.wav\tтайна",
            "x\tpl\tru\tx.wav\tтайна",
            "ru-1\tru\tru\tx.wav\tтайна",
            "\tru\tru\tx.wav\tтайна",
            "x\tmixed\ten\tx.wav\tтайна",
            "x\tuk\tru\tx.wav\tтайна",
        ] {
            let error = parse(&format!("{GOOD}\n{bad}\n")).unwrap_err();
            assert!(error.contains("line 2"), "{error}");
            assert!(!error.contains("тайна"), "{error}");
        }
    }

    #[test]
    fn ids_that_differ_only_in_case_are_both_named() {
        let error = parse(&format!("{GOOD}\nRU-1\tru\tru\tx.wav\tтайна\n")).unwrap_err();
        assert!(
            error.contains("line 2") && error.contains("ru-1") && error.contains("RU-1"),
            "{error}"
        );
        assert!(!error.contains("тайна"), "{error}");
    }
}

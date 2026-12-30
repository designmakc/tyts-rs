//! What every part of Tyts shares, with no operating system in it.

mod hotkey;
mod matcher;
mod paths;
pub mod phrases;
mod settings;

pub use hotkey::{Hotkey, Mod, Recorder, Side};
pub use matcher::{Binding, Edge, Input, Matcher, Verdict};
pub use paths::data_dir;
pub use phrases::phrase;
pub use settings::{LoadProblem, Settings, Theme};

use serde::{Deserialize, Serialize};

/// A language Tyts speaks: its interface, and what it recognizes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    En,
    Ru,
    Uk,
}

impl Lang {
    pub const ALL: [Lang; 3] = [Lang::En, Lang::Ru, Lang::Uk];

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Ru => "ru",
            Lang::Uk => "uk",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|l| l.code() == code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_leads_back_to_its_language() {
        for l in Lang::ALL {
            assert_eq!(Lang::from_code(l.code()), Some(l));
        }
        assert_eq!(Lang::from_code("de"), None);
    }

    #[test]
    fn json_holds_the_code() {
        for l in Lang::ALL {
            assert_eq!(serde_json::to_value(l).unwrap(), l.code());
        }
    }
}

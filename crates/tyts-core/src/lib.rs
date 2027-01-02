//! What every part of Tyts shares, with no operating system in it.

mod backup;
mod corrections;
mod download;
mod files;
mod hotkey;
mod log;
mod matcher;
mod paths;
mod phraselog;
pub mod phrases;
mod recent;
mod report;
mod settings;
mod translationlog;
mod update;
mod worddiff;
mod words;

pub use backup::{
    Backup, BackupError, BackupHolds, BackupParts, Restored, backup_name, make_backup, read_backup,
};
pub use corrections::{Correction, Found, add_correction, apply_corrections, find_correction};
pub use download::{DownloadError, Pinned, fetch};
pub use files::{Earlier, LoadProblem, load_fields, read_fields, write_picked, write_whole};
pub use hotkey::{Hotkey, Mod, Recorder, Side};
#[doc(hidden)]
pub use log::write_log;
pub use log::{flush_log, start_log};
pub use matcher::{Binding, Edge, Input, Matcher, Verdict};
pub use paths::{calls_dir, data_dir, models_dir, translator_cache_dir};
pub use phraselog::{Phrase, PhraseLog};
pub use phrases::phrase;
pub use report::{Facts, Names, Report, make_report, report_name};
pub use settings::{CallAuto, Settings, Theme, add_kept, keep_earlier};
pub use translationlog::{Translated, TranslationLog};
pub use update::{Update, check_update};
pub use words::{WordEntry, add_word, hints, spell, word_entries};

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

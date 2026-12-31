//! Calls, and the person's own files and voice notes: their sound on the disk, who said what, and the files that go out of Tyts.
//!
//! What was said, the titles and the notes are the person's: no type that holds them has `Debug`, and no error
//! says anything of them.

mod apps;
mod desk;
mod echo;
mod export;
mod media;
mod merge;
mod queue;
mod quiet;
mod recorder;
mod store;
mod track;
mod transcribe;
mod watch;

pub use apps::{CALL_PROGRAMS, app_of, call_title, note_title, only_app};
pub use desk::{CallDesk, CallDo, Note, Panel, PanelStage};
pub use export::{Format, render};
pub use media::{MediaError, Taken, import, take_file};
pub use merge::{Line, Said, meeting, solo};
pub use queue::{Job, Queue};
pub use quiet::{Quiet, quiet};
pub use recorder::{Ended, NoSource, Recorded, Recorder, Sound, Wanted, Why};
pub use store::{Call, Calls, Draft, Kind, State, Track};
pub use track::{TrackReader, TrackWriter, repair, shrink};
pub use transcribe::{CallError, End, transcribe};
pub use watch::{Act, Began, KEEP, MicUser, Seen, Watch};

//! Which programs take sound from the microphone, to notice a call.
//!
//! The titles of windows are the person's. They leave here as plain strings, which can be printed:
//! whoever gets them keeps them out of logs and errors.

use crate::sys;

/// Each program with its process, the name of its file, and the titles of its windows. `None`
/// when the system does not say: then nothing is known, not that no one listens.
///
/// Tyts itself is left out. The process is 0 on Windows. Titles are there on a Mac only with
/// `Permission::ScreenRecording`, and no one is asked for it. It may take tens of milliseconds:
/// not for the main thread, nor for the hook's. A Mac tells of programs started since only while
/// the main thread runs its loop.
pub fn microphone_users() -> Option<Vec<(u32, String, Vec<String>)>> {
    sys::microphone_users()
}

/// The system would not say.
#[derive(Debug, PartialEq)]
pub(crate) struct Refused;

/// What the system said with `code`: the value, or that there is none, by one of the codes `gone`.
/// Anything else is no answer, and must not pass for "no one listens".
pub(crate) fn said<T, C: PartialEq>(
    code: C,
    good: C,
    gone: &[C],
    value: T,
) -> Result<Option<T>, Refused> {
    if code == good {
        Ok(Some(value))
    } else if gone.contains(&code) {
        Ok(None)
    } else {
        Err(Refused)
    }
}

type User = (u32, String, Vec<String>);

/// A window of a program: the process and the title.
pub(crate) type Window = (u32, String);

fn titles_of(processes: &[u32], windows: &[Window]) -> Vec<String> {
    windows
        .iter()
        .filter(|(process, title)| processes.contains(process) && !title.is_empty())
        .map(|(_, title)| title.clone())
        .collect()
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or_default()
}

#[cfg(any(target_os = "macos", test))]
pub(crate) mod mac {
    use super::{User, Window, file_name, titles_of};

    /// A process that takes sound.
    pub struct Holder {
        pub process: u32,
        /// Empty when it has none.
        pub bundle: String,
        /// Its file; empty when it is not known.
        pub path: String,
    }

    /// A running app.
    pub struct App {
        pub process: u32,
        pub bundle: String,
        /// The name of its file.
        pub name: String,
        /// It has a place in the Dock. Helpers of Chrome and Slack are apps too, but have none.
        pub is_regular: bool,
    }

    /// `own`: the process and the file of this program.
    pub fn users(
        holders: &[Holder],
        apps: &[App],
        windows: &[Window],
        own: (u32, &str),
    ) -> Vec<User> {
        let mut users: Vec<User> = vec![];
        for holder in holders {
            if holder.process == own.0 || (!own.1.is_empty() && holder.path == own.1) {
                continue;
            }
            let app = owner(holder, apps);
            let process = app.map_or(holder.process, |app| app.process);
            if users.iter().any(|user| user.0 == process) {
                continue;
            }
            let names = [
                app.map_or("", |app| &app.name),
                file_name(&holder.path),
                &holder.bundle,
            ];
            let name = names.into_iter().find(|name| !name.is_empty());
            let mut processes = vec![process];
            // A web app installed from a browser has its window in a process of its own.
            if let Some(app) = app.filter(|app| !app.bundle.is_empty()) {
                let web = format!("{}.app.", app.bundle);
                let web = apps.iter().filter(|other| other.bundle.starts_with(&web));
                processes.extend(web.map(|other| other.process));
            }
            users.push((
                process,
                name.unwrap_or_default().into(),
                titles_of(&processes, windows),
            ));
        }
        users
    }

    /// The app a process works for: itself, or the one whose bundle's name begins its own, as
    /// "com.google.Chrome.helper".
    fn owner<'a>(holder: &Holder, apps: &'a [App]) -> Option<&'a App> {
        let own = apps.iter().find(|app| app.process == holder.process);
        if own.is_some_and(|app| app.is_regular) {
            return own;
        }
        let begins = |app: &&App| {
            let rest = holder.bundle.strip_prefix(&app.bundle);
            app.is_regular
                && !app.bundle.is_empty()
                && rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        };
        apps.iter()
            .filter(begins)
            .max_by_key(|app| app.bundle.len())
            .or(own)
    }
}

#[cfg(any(windows, test))]
pub(crate) mod win {
    use super::{User, Window, file_name, titles_of};

    /// A program that has not given the microphone back, as Windows writes it down.
    pub enum Holder {
        /// The path of its file, with # for \.
        File(String),
        /// The family of its package, of a program from the Store.
        Family(String),
    }

    pub struct Process {
        pub id: u32,
        pub path: String,
        /// Of a program from the Store.
        pub family: Option<String>,
    }

    /// `own`: the process and the file of this program. A program that is not running does not
    /// listen, whatever is written down: it may have fallen.
    pub fn users(
        holders: &[Holder],
        processes: &[Process],
        windows: &[Window],
        own: (u32, &str),
    ) -> Vec<User> {
        let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
        let user = |holder: &Holder| {
            let is_its = |process: &&Process| {
                process.id != own.0
                    && !same(&process.path, own.1)
                    && match holder {
                        Holder::File(key) => same(&process.path.replace('\\', "#"), key),
                        Holder::Family(family) => {
                            process.family.as_ref().is_some_and(|own| same(own, family))
                        }
                    }
            };
            let its: Vec<_> = processes.iter().filter(is_its).collect();
            // A package may have several programs: the one the person sees names it.
            let is_seen = |process: &&&Process| {
                let has_title = |(id, title): &Window| *id == process.id && !title.is_empty();
                windows.iter().any(has_title)
            };
            let first = its.iter().find(is_seen).or(its.first())?;
            let ids: Vec<_> = its.iter().map(|process| process.id).collect();
            Some((
                0,
                file_name(&first.path).to_string(),
                titles_of(&ids, windows),
            ))
        };
        holders.iter().filter_map(user).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compares without telling: titles are never told, here too.
    fn are(users: &[User], expected: &[(u32, &str, &[&str])]) {
        let same = users.len() == expected.len()
            && users.iter().zip(expected).all(|(user, expected)| {
                user.0 == expected.0 && user.1 == expected.1 && user.2 == expected.2
            });
        assert!(same, "{} users, not those {}", users.len(), expected.len());
    }

    fn windows(of: &[(u32, &str)]) -> Vec<Window> {
        of.iter().map(|&(id, title)| (id, title.into())).collect()
    }

    mod on_a_mac {
        use super::super::mac::{App, Holder, users};
        use super::{are, windows};

        fn holder(process: u32, bundle: &str, path: &str) -> Holder {
            Holder {
                process,
                bundle: bundle.into(),
                path: path.into(),
            }
        }

        fn apps() -> Vec<App> {
            let app = |process, bundle: &str, name: &str, is_regular| App {
                process,
                bundle: bundle.into(),
                name: name.into(),
                is_regular,
            };
            vec![
                app(10, "com.google.Chrome", "Google Chrome", true),
                app(
                    11,
                    "com.google.Chrome.helper",
                    "Google Chrome Helper",
                    false,
                ),
                app(12, "com.google.Chrome.app.abc", "app_mode_loader", true),
                app(20, "com.google.Chrome.canary", "Chrome Canary", true),
                app(30, "us.zoom.xos", "zoom.us", true),
                app(40, "", "nameless", true),
                app(50, "com.menu.bar", "Bar", false),
            ]
        }

        const OWN: (u32, &str) = (99, "/Applications/Tyts RS.app/Contents/MacOS/tyts");

        #[test]
        fn a_helper_is_told_as_its_program() {
            for (process, bundle, path, expected) in [
                (30, "us.zoom.xos", "/z/zoom.us", (30, "zoom.us")),
                (11, "com.google.Chrome.helper", "", (10, "Google Chrome")),
                (13, "com.google.Chrome.helper", "", (10, "Google Chrome")),
                // The longest that begins it.
                (
                    21,
                    "com.google.Chrome.canary.helper",
                    "",
                    (20, "Chrome Canary"),
                ),
                // Begins the same, and is another.
                (31, "us.zoom.xosphere", "/bin/other", (31, "other")),
                (50, "com.menu.bar", "", (50, "Bar")),
                (60, "", "/opt/bin/sox", (60, "sox")),
                (61, "com.lone", "", (61, "com.lone")),
                (62, "", "", (62, "")),
            ] {
                let told = users(&[holder(process, bundle, path)], &apps(), &[], OWN);
                are(&told, &[(expected.0, expected.1, &[])]);
            }
        }

        #[test]
        fn a_program_is_told_once_with_all_its_windows() {
            let holders = [
                holder(11, "com.google.Chrome.helper", ""),
                holder(13, "com.google.Chrome.helper", ""),
                holder(30, "us.zoom.xos", ""),
            ];
            let windows = windows(&[
                (10, "Mail"),
                (30, "Zoom Meeting"),
                (12, "Meet"),
                (10, ""),
                (20, "Canary"),
                (77, "Other"),
            ]);
            are(
                &users(&holders, &apps(), &windows, OWN),
                &[
                    (10, "Google Chrome", &["Mail", "Meet"]),
                    (30, "zoom.us", &["Zoom Meeting"]),
                ],
            );
        }

        #[test]
        fn tyts_is_no_user_whichever_process_it_is() {
            let holders = [
                holder(99, "com.tyts.rs", ""),
                holder(98, "", OWN.1),
                holder(97, "", "/other/tyts"),
            ];
            are(&users(&holders, &[], &[], OWN), &[(97, "tyts", &[])]);
            // Its own file may not be known: that is no reason to leave others out.
            let unknown = [holder(60, "", "")];
            are(&users(&unknown, &[], &[], (99, "")), &[(60, "", &[])]);
        }
    }

    mod on_windows {
        use super::super::win::{Holder, Process, users};
        use super::{are, windows};

        const OWN: (u32, &str) = (99, r"C:\Tyts\tyts.exe");

        fn processes() -> Vec<Process> {
            let process = |id, path: &str, family: Option<&str>| Process {
                id,
                path: path.into(),
                family: family.map(str::to_string),
            };
            let teams = Some("MSTeams_8wekyb3d8bbwe");
            vec![
                process(1, r"C:\Program Files\Google\Chrome\chrome.exe", None),
                process(2, r"C:\Program Files\Google\Chrome\chrome.exe", None),
                process(3, r"D:\Portable\chrome.exe", None),
                process(4, r"C:\Apps\MSTeams\helper.exe", teams),
                process(5, r"C:\Apps\MSTeams\ms-teams.exe", teams),
                process(6, r"C:\C# tools\talk.exe", None),
                process(98, r"c:\tyts\TYTS.exe", None),
                process(99, OWN.1, None),
            ]
        }

        fn file(key: &str) -> Holder {
            Holder::File(key.into())
        }

        #[test]
        fn a_program_is_found_by_its_whole_path_with_the_windows_of_all_its_processes() {
            let windows = windows(&[(1, "Meet"), (3, "Portable"), (2, ""), (2, "Mail")]);
            are(
                &users(
                    &[file("c:#program files#Google#Chrome#CHROME.exe")],
                    &processes(),
                    &windows,
                    OWN,
                ),
                &[(0, "chrome.exe", &["Meet", "Mail"])],
            );
            // Its path has a # of its own.
            let holders = [file("C:#C# tools#talk.exe")];
            are(
                &users(&holders, &processes(), &windows, OWN),
                &[(0, "talk.exe", &[])],
            );
        }

        #[test]
        fn a_program_from_the_store_is_named_by_the_file_the_person_sees() {
            let holders = [Holder::Family("msteams_8wekyb3d8bbwe".into())];
            let seen = windows(&[(5, "Meeting")]);
            are(
                &users(&holders, &processes(), &seen, OWN),
                &[(0, "ms-teams.exe", &["Meeting"])],
            );
            are(
                &users(&holders, &processes(), &[], OWN),
                &[(0, "helper.exe", &[])],
            );
        }

        #[test]
        fn who_is_not_running_and_tyts_are_no_users() {
            let holders = [
                file("C:#Gone#zoom.exe"),
                Holder::Family("Gone_1".into()),
                file("C:#Tyts#tyts.exe"),
            ];
            are(&users(&holders, &processes(), &[], OWN), &[]);
        }
    }

    #[test]
    fn a_refusal_is_not_an_absence() {
        assert_eq!(said(0, 0, &[2, 3], 'a'), Ok(Some('a')));
        assert_eq!(said(3, 0, &[2, 3], 'a'), Ok(None));
        assert_eq!(said(5, 0, &[2, 3], 'a'), Err(Refused));
    }

    /// The microphone is not turned on: only the answer is looked at, and no name is told.
    #[test]
    fn this_computer_answers() {
        let users = microphone_users();
        #[cfg(target_os = "macos")]
        assert!(users.is_some() || !sys::tells_who_listens());
        if let Some(users) = users {
            println!("{} programs listen", users.len());
        } else {
            println!("NOT CHECKED: the system does not say");
        }
    }
}

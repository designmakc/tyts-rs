//! What this computer is, for a report of a problem, and the names that must not be in it.

use crate::sys;

/// Not `Debug`: here are the person's names.
pub struct AboutSystem {
    /// The account's name, the person's in it, and the name of the home folder.
    pub you: Vec<String>,
    /// All the names the computer goes by, and its domain.
    pub computer: Vec<String>,
    /// "macOS 15.2", "Windows 11 Pro 24H2 (26100.1234)".
    pub system: String,
}

/// What the system does not tell is left out. Not for the main thread: Windows may ask the
/// network for the person's name.
pub fn about_system() -> AboutSystem {
    let home = std::env::home_dir();
    let folder = home.as_deref().and_then(|home| home.file_name());
    let folder = folder.map(|name| name.to_string_lossy().into_owned());
    AboutSystem {
        you: names(sys::account().into_iter().chain([folder])),
        computer: names(sys::computer_names()),
        system: sys::system_name(),
    }
}

/// Those that are there, each once.
fn names(given: impl IntoIterator<Item = Option<String>>) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    for name in given.into_iter().flatten() {
        let name = name.trim();
        if !name.is_empty() && names.iter().all(|other| other != name) {
            names.push(name.into());
        }
    }
    names
}

/// A name as the network has it: whole, the computer's own part, and the domain, in which the
/// name of a firm may be.
pub(crate) fn parts_of(host: Option<String>) -> [Option<String>; 3] {
    /// Not of a firm, but of any network.
    const COMMON: [&str; 4] = ["local", "localdomain", "lan", "home"];
    let Some(host) = host else {
        return [None, None, None];
    };
    let (own, domain) = host.split_once('.').unwrap_or((&host, ""));
    let is_common = COMMON.iter().any(|name| domain.eq_ignore_ascii_case(name));
    let domain = (!is_common).then(|| domain.to_string());
    let own = own.to_string();
    [Some(host), Some(own), domain]
}

/// `product` is as the registry has it: "Windows 10 Pro" on Windows 11 too.
#[cfg(any(windows, test))]
pub(crate) fn windows_name(
    product: Option<String>,
    version: Option<String>,
    build: Option<String>,
    revision: Option<u32>,
) -> String {
    const ELEVEN: u32 = 22_000;
    let there = |text: Option<String>| {
        let text = text?.trim().to_string();
        (!text.is_empty()).then_some(text)
    };
    let build: Option<u32> = build.and_then(|build| build.trim().parse().ok());
    let mut name = there(product).unwrap_or_else(|| "Windows".into());
    if build.is_some_and(|build| build >= ELEVEN) {
        name = name.replace("Windows 10", "Windows 11");
    }
    if let Some(version) = there(version) {
        name += &format!(" {version}");
    }
    match (build, revision) {
        (Some(build), Some(revision)) => name += &format!(" ({build}.{revision})"),
        (Some(build), None) => name += &format!(" ({build})"),
        (None, _) => {}
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(text: &str) -> Option<String> {
        Some(text.into())
    }

    #[test]
    fn only_names_that_are_there_and_each_once() {
        let given = [
            some(" anna "),
            None,
            some(""),
            some("  "),
            some("Анна К"),
            some("anna"),
        ];
        assert!(names(given) == ["anna", "Анна К"]);
        assert!(names([None, None]).is_empty());
    }

    #[test]
    fn a_network_name_is_whole_and_in_parts() {
        let parts = |host| names(parts_of(some(host)));
        assert!(parts("pc.firm.example") == ["pc.firm.example", "pc", "firm.example"]);
        assert!(parts("pc.firm") == ["pc.firm", "pc", "firm"]);
        assert!(parts("pc") == ["pc"]);
        assert!(parts("pc.") == ["pc.", "pc"]);
        // Said of every home network: it would be taken out of every line with the word.
        assert!(parts("Mac.local") == ["Mac.local", "Mac"]);
        assert!(parts("Mac.LAN") == ["Mac.LAN", "Mac"]);
        assert!(parts("").is_empty());
        assert!(names(parts_of(None)).is_empty());
    }

    #[test]
    fn windows_is_named_by_its_build() {
        let name =
            |product, version, build, revision| windows_name(product, version, build, revision);
        for (told, expected) in [
            (
                name(
                    some("Windows 10 Pro"),
                    some("24H2"),
                    some("26100"),
                    Some(1234),
                ),
                "Windows 11 Pro 24H2 (26100.1234)",
            ),
            (
                name(
                    some("Windows 10 Home"),
                    some("22H2"),
                    some("19045"),
                    Some(5),
                ),
                "Windows 10 Home 22H2 (19045.5)",
            ),
            (
                name(
                    some("Windows Server 2025"),
                    some("24H2"),
                    some("26100"),
                    None,
                ),
                "Windows Server 2025 24H2 (26100)",
            ),
            (
                name(some("Windows 10 Pro"), None, some("?"), Some(1)),
                "Windows 10 Pro",
            ),
            (name(None, None, some("22000"), None), "Windows (22000)"),
            (name(some(" "), some(""), None, None), "Windows"),
        ] {
            assert_eq!(told, expected);
        }
    }

    /// Only counts are told: the names are the person's.
    #[test]
    fn this_computer_has_names_and_a_version() {
        let about = about_system();
        assert!(!about.you.is_empty(), "no name of the account");
        assert!(!about.computer.is_empty(), "no name of the computer");
        let blank = |names: &[String]| names.iter().any(|name| name.trim().is_empty());
        assert!(!blank(&about.you) && !blank(&about.computer));
        let name = if cfg!(windows) { "Windows" } else { "macOS " };
        assert!(about.system.starts_with(name));
        assert!(about.system.contains(|c: char| c.is_ascii_digit()));
        println!(
            "{} names of the person, {} of the computer",
            about.you.len(),
            about.computer.len()
        );
    }
}

//! `recognize_while` on a Mac: this program starts itself, as Tyts does.
//!
//! `cargo test -p tyts-platform --test mac_ocr -- --ignored` reads text too: about a minute, as
//! the system prepares its models for every new build.

#[cfg(target_os = "macos")]
#[path = "drawn/mod.rs"]
mod drawn;

#[cfg(target_os = "macos")]
fn main() {
    if tyts_platform::read_picture_if_asked() {
        return;
    }
    mac::the_answer_comes_from_another_process();
    mac::without_a_picture_nothing_is_done();
    if std::env::args().any(|arg| arg == "--ignored") {
        mac::who_cancels_the_first_reading_does_not_wait();
        mac::text_is_read_and_its_memory_is_given_back();
        mac::a_reader_ends_with_the_one_who_asked();
    }
    println!("mac_ocr: ok");
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::Cell;
    use std::io::{Read, Write};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use tyts_platform::{OcrError, recognize_while};

    use super::drawn::drawn;

    fn codes(languages: &[&str]) -> Vec<String> {
        languages.iter().map(|&code| code.into()).collect()
    }

    /// The system reads no text in a picture this narrow, so no models are waited for.
    pub fn the_answer_comes_from_another_process() {
        let narrow = drawn(2, 300, &[]);
        let readings = recognize_while(&narrow, &codes(&["ru", "en"]), || true).unwrap();
        let readings = readings.unwrap();
        assert_eq!(readings.len(), 1);
        assert!(readings[0].0 == "ru" && readings[0].1.is_empty());
        let told = recognize_while(&narrow, &codes(&["xx"]), || true).unwrap();
        assert_eq!(told.err(), Some(OcrError::NoEngine));
    }

    fn reader() -> Child {
        Command::new(std::env::current_exe().unwrap())
            .args(["--read-picture", "en"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn answer(mut reader: Child) -> Vec<u8> {
        let mut answer = vec![];
        let mut stdout = reader.stdout.take().unwrap();
        stdout.read_to_end(&mut answer).unwrap();
        assert!(reader.wait().unwrap().success());
        answer
    }

    pub fn without_a_picture_nothing_is_done() {
        let png = drawn(2, 300, &[]);
        let mut half = (png.len() as u64).to_le_bytes().to_vec();
        half.extend(&png[..png.len() / 2]);
        for sent in [&[][..], &half[..5], &half] {
            let mut reader = reader();
            reader.stdin.take().unwrap().write_all(sent).unwrap();
            assert_eq!(answer(reader).len(), 0, "{} bytes sent", sent.len());
        }
    }

    /// With a new build the system is making its models ready at that time.
    pub fn who_cancels_the_first_reading_does_not_wait() {
        let png = drawn(600, 100, &[("Save the document", 28.0, 40.0, 30.0)]);
        let looks = Cell::new(0);
        let wanted = || looks.replace(looks.get() + 1) == 0;
        let began = Instant::now();
        assert!(recognize_while(&png, &codes(&["en"]), wanted).is_none());
        println!("cancelled in {} ms", began.elapsed().as_millis());
        assert!(began.elapsed() < Duration::from_secs(2));
    }

    pub fn text_is_read_and_its_memory_is_given_back() {
        let texts = [("Save the document", 28.0, 40.0, 30.0)];
        let png = drawn(600, 100, &texts);
        let before = memory();
        for _ in 0..3 {
            let began = Instant::now();
            let readings = recognize_while(&png, &codes(&["en"]), || true).unwrap();
            let readings = readings.unwrap();
            println!("read in {} ms", began.elapsed().as_millis());
            assert!(readings[0].1.len() == 1 && readings[0].1[0].text == texts[0].0);
        }
        let after = memory();
        println!("memory: {before} KB before, {after} KB after three readings");
        assert!(after < before + 5000);
    }

    /// Runs after a reading, so that the models are ready and it would soon answer.
    pub fn a_reader_ends_with_the_one_who_asked() {
        let png = drawn(1600, 1000, &[("Save the document", 28.0, 40.0, 30.0)]);
        let mut reader = reader();
        let mut stdin = reader.stdin.take().unwrap();
        stdin.write_all(&(png.len() as u64).to_le_bytes()).unwrap();
        stdin.write_all(&png).unwrap();
        drop(stdin);
        let began = Instant::now();
        assert_eq!(answer(reader).len(), 0);
        assert!(began.elapsed() < Duration::from_secs(1));
    }

    fn memory() -> u64 {
        let id = std::process::id().to_string();
        let told = Command::new("ps").args(["-o", "rss=", "-p", &id]).output();
        String::from_utf8(told.unwrap().stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }
}

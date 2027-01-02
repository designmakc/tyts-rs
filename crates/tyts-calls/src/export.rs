//! A call as a file for other programs.

use std::io::{Cursor, Write};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use tyts_core::Lang;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::{Call, Kind, Line, Track};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Txt,
    Md,
    Srt,
    Vtt,
    Docx,
    Json,
}

/// The call as the bytes of a file, with what Tyts itself says in `lang` and times by the computer's clock.
pub fn render(call: &Call, lines: &[Line], notes: &str, format: Format, lang: Lang) -> Vec<u8> {
    render_in(call, lines, notes, format, lang, &TimeZone::system())
}

fn render_in(
    call: &Call,
    lines: &[Line],
    notes: &str,
    format: Format,
    lang: Lang,
    zone: &TimeZone,
) -> Vec<u8> {
    let words = words(lang);
    let own = |track: Track| {
        let name = call.names[track as usize].as_deref().map(str::trim);
        name.filter(|name| !name.is_empty())
            .unwrap_or(words.sides[track as usize])
    };
    let sided = call.kind == Kind::Call;
    let talk = Talk {
        sided,
        title: &call.title,
        about: format!(
            "{} · {} · {}",
            words.when(call.created, zone),
            words.length(call.seconds),
            words.kinds[call.kind as usize]
        ),
        notes: notes.trim(),
        // An edit may have put more than one line into it.
        lines: lines
            .iter()
            .map(|line| Line {
                text: one_line(&line.text),
                who: if sided { line.who } else { Track::Microphone },
                ..line.clone()
            })
            .collect(),
        names: [own(Track::Microphone), own(Track::Computer)],
        words,
    };
    let text = match format {
        Format::Txt => talk.txt(),
        Format::Md => talk.md(),
        Format::Srt => talk.srt(),
        Format::Vtt => talk.vtt(),
        Format::Docx => return talk.docx(),
        Format::Json => talk.json(call),
    };
    if cfg!(windows) {
        text.replace('\n', "\r\n").into()
    } else {
        text.into()
    }
}

/// What Tyts says in an exported file.
pub(crate) struct Words {
    pub(crate) sides: [&'static str; 2],
    /// By `Kind`.
    kinds: [&'static str; 3],
    notes: &'static str,
    transcript: &'static str,
    speakers: &'static str,
    pub(crate) months: [&'static str; 12],
    /// Seconds, minutes, hours.
    units: [&'static str; 3],
}

pub(crate) fn words(lang: Lang) -> &'static Words {
    match lang {
        Lang::En => &Words {
            sides: ["Me", "Others"],
            kinds: ["Call", "File", "Note"],
            notes: "Notes",
            transcript: "Transcript",
            speakers: "Speakers",
            months: [
                "January",
                "February",
                "March",
                "April",
                "May",
                "June",
                "July",
                "August",
                "September",
                "October",
                "November",
                "December",
            ],
            units: ["s", "min", "h"],
        },
        Lang::Uk => &Words {
            sides: ["Я", "Співрозмовники"],
            kinds: ["Дзвінок", "Файл", "Голосова нотатка"],
            notes: "Нотатки",
            transcript: "Розшифровка",
            speakers: "Учасники",
            months: [
                "січня",
                "лютого",
                "березня",
                "квітня",
                "травня",
                "червня",
                "липня",
                "серпня",
                "вересня",
                "жовтня",
                "листопада",
                "грудня",
            ],
            units: ["с", "хв", "год"],
        },
        Lang::Ru => &Words {
            sides: ["Я", "Собеседники"],
            kinds: ["Созвон", "Файл", "Голосовая заметка"],
            notes: "Заметки",
            transcript: "Расшифровка",
            speakers: "Участники",
            months: [
                "января",
                "февраля",
                "марта",
                "апреля",
                "мая",
                "июня",
                "июля",
                "августа",
                "сентября",
                "октября",
                "ноября",
                "декабря",
            ],
            units: ["с", "мин", "ч"],
        },
    }
}

impl Words {
    /// "5 March 2026, 14:07".
    fn when(&self, created: Timestamp, zone: &TimeZone) -> String {
        let at = created.to_zoned(zone.clone());
        let month = self.months[usize::from(at.month().unsigned_abs()) - 1];
        format!(
            "{} {month} {}, {:02}:{:02}",
            at.day(),
            at.year(),
            at.hour(),
            at.minute()
        )
    }

    fn length(&self, seconds: f64) -> String {
        let [s, min, h] = self.units;
        match (seconds / 60.0).round_ties_even() as u64 {
            0 => format!("{} {s}", seconds as u64),
            minutes @ 1..60 => format!("{minutes} {min}"),
            minutes => format!("{} {h} {} {min}", minutes / 60, minutes % 60),
        }
    }
}

/// 00:12, 1:02:03.
fn clock(seconds: f64) -> String {
    let (h, m, s) = parts(seconds as u64);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// 00:00:12,345, as subtitles have it.
fn precise(seconds: f64, point: char) -> String {
    let millis = (seconds * 1000.0).round() as u64;
    let (h, m, s) = parts(millis / 1000);
    format!("{h:02}:{m:02}:{s:02}{point}{:03}", millis % 1000)
}

fn parts(seconds: u64) -> (u64, u64, u64) {
    (seconds / 3600, seconds % 3600 / 60, seconds % 60)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whoever speaks in `lines`, in the order they begin to.
fn speakers(lines: &[Line]) -> Vec<Track> {
    let mut seen = Vec::new();
    for line in lines {
        if !seen.contains(&line.who) {
            seen.push(line.who);
        }
    }
    seen
}

/// Lines cut into subtitles of a sentence or so, the time shared out by length.
fn cues(lines: &[Line], names: &[&str; 2]) -> Vec<(f64, f64, String)> {
    let both = speakers(lines).len() > 1;
    let mut cues = Vec::new();
    for line in lines {
        let sentences = sentences(&line.text);
        let long = |text: &str| text.chars().count() as f64;
        let whole = sentences.iter().map(|s| long(s)).sum::<f64>().max(1.0);
        let span = (line.end - line.start).max(0.1);
        let mut start = line.start;
        for sentence in sentences {
            let end = start + span * long(sentence) / whole;
            let text = if both {
                format!("{}: {sentence}", names[line.who as usize])
            } else {
                sentence.to_owned()
            };
            cues.push((start, end, text));
            start = end;
        }
    }
    cues
}

fn sentences(text: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut from = 0;
    for (at, _) in text.match_indices(char::is_whitespace) {
        if text[from..at].ends_with(['.', '!', '?', '…']) {
            sentences.push(text[from..at].trim());
            from = at;
        }
    }
    sentences.push(text[from..].trim());
    sentences.retain(|sentence| !sentence.is_empty());
    sentences
}

/// A call made ready to be written.
struct Talk<'a> {
    /// A call has two sides with names; a file and a note have none.
    sided: bool,
    title: &'a str,
    about: String,
    notes: &'a str,
    lines: Vec<Line>,
    names: [&'a str; 2],
    words: &'static Words,
}

impl Talk<'_> {
    fn name(&self, line: &Line) -> &str {
        self.names[line.who as usize]
    }

    /// "Me, Others", when both speak.
    fn speakers(&self) -> Option<String> {
        let speakers = speakers(&self.lines);
        let names: Vec<&str> = speakers
            .iter()
            .map(|who| self.names[*who as usize])
            .collect();
        (names.len() > 1).then(|| names.join(", "))
    }

    fn txt(&self) -> String {
        let mut out = format!("{}\n{}\n\n", self.title, self.about);
        if !self.notes.is_empty() {
            let Words {
                notes, transcript, ..
            } = self.words;
            out += &format!("{notes}\n\n{}\n\n{transcript}\n\n", self.notes);
        }
        for line in &self.lines {
            out += &format!("[{}] ", clock(line.start));
            if self.sided {
                out += &format!("{}: ", self.name(line));
            }
            out += &format!("{}\n", line.text);
        }
        out
    }

    fn md(&self) -> String {
        let mut out = format!("# {}\n\n*{}*\n\n", self.title, self.about);
        if !self.notes.is_empty() {
            let Words {
                notes, transcript, ..
            } = self.words;
            out += &format!("## {notes}\n\n{}\n\n## {transcript}\n\n", self.notes);
        }
        let speakers = self.speakers();
        if let Some(names) = &speakers {
            out += &format!("**{}:** {names}\n\n", self.words.speakers);
        }
        let mut before = None;
        for line in &self.lines {
            if speakers.is_none() {
                out += &format!("`{}`  \n", clock(line.start));
            } else if before != Some(line.who) {
                out += &format!("**{}** `{}`  \n", self.name(line), clock(line.start));
            }
            out += &format!("{}\n\n", line.text);
            before = Some(line.who);
        }
        out
    }

    fn srt(&self) -> String {
        let cues = cues(&self.lines, &self.names);
        let cues = cues.iter().zip(1..).map(|((start, end, text), i)| {
            format!(
                "{i}\n{} --> {}\n{text}\n",
                precise(*start, ','),
                precise(*end, ',')
            )
        });
        cues.collect::<Vec<_>>().join("\n")
    }

    fn vtt(&self) -> String {
        let cues = cues(&self.lines, &self.names);
        let cues = cues.iter().map(|(start, end, text)| {
            let text = text
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            format!(
                "{} --> {}\n{text}\n",
                precise(*start, '.'),
                precise(*end, '.')
            )
        });
        format!("WEBVTT\n\n{}", cues.collect::<Vec<_>>().join("\n"))
    }

    fn json(&self, call: &Call) -> String {
        let mut json = serde_json::json!({
            "kind": call.kind,
            "title": call.title,
            "app": call.app,
            "created": call.created,
            "seconds": call.seconds,
            "notes": self.notes,
            "lines": self.lines,
        });
        if self.sided {
            json["names"] = serde_json::json!(self.names);
        } else {
            for line in json["lines"].as_array_mut().into_iter().flatten() {
                line.as_object_mut().map(|line| line.remove("who"));
            }
        }
        format!("{json:#}\n")
    }

    fn docx(&self) -> Vec<u8> {
        let mut body = String::new();
        let mut add = |style: &str, runs: &[(&str, &str)]| {
            body += "<w:p>";
            if !style.is_empty() {
                body += &format!(r#"<w:pPr><w:pStyle w:val="{style}"/></w:pPr>"#);
            }
            for (look, text) in runs {
                let text = escape(text);
                body += &format!(
                    r#"<w:r><w:rPr>{look}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#
                );
            }
            body += "</w:p>";
        };
        add("Heading1", &[("", self.title)]);
        add("", &[(GREY, &self.about)]);
        if !self.notes.is_empty() {
            add("Heading2", &[("", self.words.notes)]);
            for line in self.notes.lines().filter(|line| !line.trim().is_empty()) {
                if line.starts_with('#') {
                    add("Heading3", &[("", line.trim_start_matches('#').trim())]);
                } else if let Some(point) = line.strip_prefix("- ") {
                    add("ListBullet", &[("", &format!("• {point}"))]);
                } else {
                    add("", &[("", line)]);
                }
            }
            add("Heading2", &[("", self.words.transcript)]);
        }
        let speakers = self.speakers();
        if let Some(names) = &speakers {
            add("", &[("", &format!("{}: {names}", self.words.speakers))]);
        }
        for line in &self.lines {
            let time = format!("{}  ", clock(line.start));
            let name = format!("{}: ", self.name(line));
            let mut runs = vec![
                (SMALL_GREY, time.as_str()),
                ("<w:b/>", &name),
                ("", &line.text),
            ];
            if speakers.is_none() {
                runs.remove(1);
            }
            add("", &runs);
        }
        let document =
            format!("{XML}<w:document {W}><w:body>{body}<w:sectPr/></w:body></w:document>");
        zipped(&[
            ("[Content_Types].xml", CONTENT_TYPES),
            ("_rels/.rels", RELATIONS),
            ("word/_rels/document.xml.rels", DOCUMENT_RELATIONS),
            ("word/styles.xml", STYLES),
            ("word/document.xml", &document),
        ])
    }
}

const GREY: &str = r#"<w:color w:val="6E7681"/>"#;
const SMALL_GREY: &str = r#"<w:color w:val="6E7681"/><w:sz w:val="18"/>"#;

const XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/></Types>"#;
const RELATIONS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
const DOCUMENT_RELATIONS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;
const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:spacing w:before="240"/><w:outlineLvl w:val="1"/></w:pPr><w:rPr><w:b/><w:sz w:val="26"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:pPr><w:keepNext/><w:outlineLvl w:val="2"/></w:pPr><w:rPr><w:b/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="ListBullet"><w:name w:val="List Bullet"/><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="360" w:hanging="180"/></w:pPr></w:style></w:styles>"#;

/// XML has no way to write most of the control characters.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push(' '),
            '\u{0}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {}
            c => out.push(c),
        }
    }
    out
}

fn zipped(files: &[(&str, &str)]) -> Vec<u8> {
    let how = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        zip.start_file(*name, how).expect("a few names, each once");
        zip.write_all(text.as_bytes())
            .expect("memory takes what is written");
    }
    zip.finish()
        .expect("memory takes what is written")
        .into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn call() -> Call {
        Call {
            id: "2026-03-05_140700".into(),
            kind: Kind::Call,
            title: "Call".into(),
            app: Some("Zoom".into()),
            created: "2026-03-05T14:07:00Z".parse().unwrap(),
            seconds: 125.0,
            state: crate::State::Done,
            names: [None, None],
            broken: false,
        }
    }

    fn line(who: Track, start: f64, end: f64, text: &str) -> Line {
        let text = text.into();
        Line {
            who,
            start,
            end,
            text,
            edited: false,
        }
    }

    fn lines() -> Vec<Line> {
        vec![
            line(Track::Microphone, 0.0, 4.0, "Hello there. How are you?"),
            line(Track::Computer, 5.0, 7.0, "Fine."),
        ]
    }

    fn solo() -> Vec<Line> {
        vec![line(Track::Computer, 3.0, 4.0, "Note.")]
    }

    fn text(lines: &[Line], notes: &str, format: Format, lang: Lang) -> String {
        let bytes = render_in(&call(), lines, notes, format, lang, &TimeZone::UTC);
        let text = String::from_utf8(bytes).unwrap();
        assert_eq!(text.contains("\r\n"), cfg!(windows));
        text.replace("\r\n", "\n")
    }

    #[test]
    fn times_are_written_as_a_clock() {
        assert_eq!(clock(12.0), "00:12");
        assert_eq!(clock(59.99), "00:59");
        assert_eq!(clock(3723.0), "1:02:03");
        assert_eq!(precise(12.345, ','), "00:00:12,345");
        assert_eq!(precise(3723.5, '.'), "01:02:03.500");
        // Rounded once.
        assert_eq!(precise(0.9996, ','), "00:00:01,000");
    }

    #[test]
    fn a_length_is_in_words() {
        for (seconds, en, uk, ru) in [
            (29.9, "29 s", "29 с", "29 с"),
            (125.0, "2 min", "2 хв", "2 мин"),
            (3900.0, "1 h 5 min", "1 год 5 хв", "1 ч 5 мин"),
        ] {
            for (lang, length) in [(Lang::En, en), (Lang::Uk, uk), (Lang::Ru, ru)] {
                assert_eq!(words(lang).length(seconds), length);
            }
        }
    }

    #[test]
    fn a_date_is_in_words_and_in_the_zone_of_the_computer() {
        let created = call().created;
        let zone = TimeZone::fixed(jiff::tz::offset(10));
        for (lang, utc, east) in [
            (Lang::En, "5 March 2026, 14:07", "6 March 2026, 00:07"),
            (Lang::Uk, "5 березня 2026, 14:07", "6 березня 2026, 00:07"),
            (Lang::Ru, "5 марта 2026, 14:07", "6 марта 2026, 00:07"),
        ] {
            assert_eq!(words(lang).when(created, &TimeZone::UTC), utc);
            assert_eq!(words(lang).when(created, &zone), east);
        }
    }

    #[test]
    fn a_text_names_who_speaks() {
        let text = text(&lines(), "", Format::Txt, Lang::En);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Call");
        assert_eq!(lines[1], "5 March 2026, 14:07 · 2 min · Call");
        assert_eq!(lines[3], "[00:00] Me: Hello there. How are you?");
        assert_eq!(lines[4], "[00:05] Others: Fine.");
    }

    #[test]
    fn the_person_names_the_sides() {
        let mut call = call();
        call.names = [Some("Olena".into()), Some("  ".into())];
        let text = render_in(&call, &lines(), "", Format::Txt, Lang::Ru, &TimeZone::UTC);
        let text = String::from_utf8(text).unwrap();
        assert!(text.contains("] Olena: Hello") && text.contains("] Собеседники: Fine."));
    }

    #[test]
    fn markdown_names_the_sides_when_there_are_two() {
        let md = text(&lines(), "", Format::Md, Lang::En);
        assert!(md.starts_with("# Call"));
        assert!(md.contains("**Speakers:** Me, Others"));
        assert!(md.contains("**Me** `00:00`"));
        let solo = text(&solo(), "", Format::Md, Lang::En);
        assert!(!solo.contains("Speakers") && !solo.contains("Others"));
        assert!(solo.contains("`00:03`"));
    }

    #[test]
    fn notes_go_before_the_talk() {
        for format in [Format::Txt, Format::Md] {
            let text = text(&lines(), " my note\n- one\n", format, Lang::Uk);
            let at = |part: &str| text.find(part).unwrap();
            assert!(at("Нотатки") < at("my note\n- one"));
            assert!(at("my note") < at("Розшифровка") && at("Розшифровка") < at("Hello"));
        }
        assert!(!text(&lines(), " \n", Format::Md, Lang::Uk).contains("Нотатки"));
    }

    #[test]
    fn subtitles_are_of_a_sentence_and_share_the_time() {
        let cues = cues(&lines(), &["Me", "Others"]);
        let texts: Vec<&str> = cues.iter().map(|c| c.2.as_str()).collect();
        assert_eq!(
            texts,
            ["Me: Hello there.", "Me: How are you?", "Others: Fine."]
        );
        assert_eq!(cues[0].0, 0.0);
        assert!((cues[1].1 - 4.0).abs() < 1e-9);
        assert_eq!(cues[0].1, cues[1].0);
        assert_eq!(super::cues(&solo(), &["Me", "Others"])[0].2, "Note.");
    }

    #[test]
    fn srt() {
        let srt = text(&lines(), "", Format::Srt, Lang::En);
        assert!(srt.starts_with("1\n00:00:00,000 --> "));
        assert!(srt.contains("\n\n2\n"));
        assert!(srt.contains("\n\n3\n00:00:05,000 --> 00:00:07,000\nOthers: Fine."));
    }

    #[test]
    fn vtt() {
        let vtt = text(&lines(), "", Format::Vtt, Lang::En);
        assert!(vtt.starts_with("WEBVTT\n\n00:00:00.000 --> "));
        assert!(!vtt.lines().nth(2).unwrap().contains(','));
    }

    #[test]
    fn what_was_said_does_not_break_the_subtitles() {
        let odd = [line(Track::Microphone, 0.0, 1.0, "a <b> & c -->\n\n2\nd")];
        let vtt = text(&odd, "", Format::Vtt, Lang::En);
        assert!(vtt.ends_with("\na &lt;b&gt; &amp; c --&gt; 2 d\n"));
        assert_eq!(vtt.matches("-->").count(), 1);
        let srt = text(&odd, "", Format::Srt, Lang::En);
        assert_eq!(srt.lines().count(), 3);
    }

    #[test]
    fn json_holds_everything() {
        let json = text(&lines(), "my note", Format::Json, Lang::Ru);
        let json: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["title"], "Call");
        assert_eq!(json["app"], "Zoom");
        assert_eq!(json["kind"], "call");
        assert_eq!(json["created"], "2026-03-05T14:07:00Z");
        assert_eq!(json["seconds"], 125.0);
        assert_eq!(json["notes"], "my note");
        assert_eq!(json["names"], serde_json::json!(["Я", "Собеседники"]));
        assert_eq!(json["lines"][1]["who"], "computer");
        assert_eq!(json["lines"][1]["text"], "Fine.");
    }

    #[test]
    fn docx_is_a_zip_with_the_text_escaped() {
        let odd = [
            line(Track::Microphone, 0.0, 1.0, "a <b> & \"c\"\u{1}"),
            line(Track::Computer, 1.0, 2.0, "Добре"),
        ];
        let bytes = render(
            &call(),
            &odd,
            "# Head\n- point\nplain",
            Format::Docx,
            Lang::Uk,
        );
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut part = |name: &str| {
            let mut text = String::new();
            zip.by_name(name)
                .unwrap()
                .read_to_string(&mut text)
                .unwrap();
            text
        };
        assert!(part("[Content_Types].xml").contains("word/document.xml"));
        assert!(part("_rels/.rels").contains("word/document.xml"));
        assert!(part("word/_rels/document.xml.rels").contains("styles.xml"));
        assert!(part("word/styles.xml").contains("Heading3"));
        let document = part("word/document.xml");
        assert!(document.contains("a &lt;b&gt; &amp; &quot;c&quot;<"));
        assert!(document.contains("Добре") && document.contains("Учасники: Я, Співрозмовники"));
        assert!(document.contains(">Head<") && document.contains(">• point<"));
    }

    #[test]
    fn nothing_said_is_still_a_file() {
        for format in [
            Format::Txt,
            Format::Md,
            Format::Srt,
            Format::Vtt,
            Format::Docx,
            Format::Json,
        ] {
            let bytes = render(&call(), &[], "", format, Lang::En);
            assert_eq!(bytes.is_empty(), matches!(format, Format::Srt));
        }
    }

    #[test]
    fn a_file_or_a_note_names_no_sides() {
        let said = [
            line(Track::Microphone, 3.0, 4.0, "One. Two."),
            line(Track::Microphone, 65.0, 66.0, "Three."),
        ];
        for (kind, lang, word) in [
            (Kind::File, Lang::En, "File"),
            (Kind::File, Lang::Uk, "Файл"),
            (Kind::File, Lang::Ru, "Файл"),
            (Kind::Note, Lang::En, "Note"),
            (Kind::Note, Lang::Uk, "Голосова нотатка"),
            (Kind::Note, Lang::Ru, "Голосовая заметка"),
        ] {
            let mut call = call();
            call.kind = kind;
            call.names[0] = Some("Olena".into());
            let text = |format| {
                let bytes = render_in(&call, &said, "", format, lang, &TimeZone::UTC);
                String::from_utf8_lossy(&bytes).replace("\r\n", "\n")
            };
            let txt = text(Format::Txt);
            assert!(txt.lines().nth(1).unwrap().ends_with(&format!(" · {word}")));
            assert!(txt.ends_with("\n[00:03] One. Two.\n[01:05] Three.\n"));
            let side = words(lang).sides[0];
            for format in [
                Format::Txt,
                Format::Md,
                Format::Srt,
                Format::Vtt,
                Format::Docx,
                Format::Json,
            ] {
                let text = text(format);
                assert!(!text.contains("Olena"), "{format:?}");
                assert!(!text.contains(&format!("{side}:")), "{format:?}");
            }
            let json: serde_json::Value = serde_json::from_str(&text(Format::Json)).unwrap();
            assert!(json.get("names").is_none() && json["lines"][0].get("who").is_none());
            assert_eq!(
                json["kind"],
                if kind == Kind::File { "file" } else { "note" }
            );
            assert_eq!(json["lines"][1]["text"], "Three.");
        }
    }
}

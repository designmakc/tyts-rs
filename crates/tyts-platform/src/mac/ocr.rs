//! Vision, which finds the language of each line by itself.

use objc2::AnyThread;
use objc2::rc::autoreleasepool;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSError, NSString};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRecognizedTextObservation,
    VNRequestTextRecognitionLevel,
};

use crate::ocr::chosen;
use crate::{OcrError, SeenLine};

/// VNErrorInvalidImage.
const INVALID_IMAGE: isize = 13;
/// Vision takes no picture smaller than this, and there is no text in it.
const LEAST_SIDE: u32 = 3;

/// Keeps some 40 MB in the program for good.
pub fn recognize(
    png: &[u8],
    (width, height): (u32, u32),
    languages: &[String],
) -> Result<Vec<(String, Vec<SeenLine>)>, OcrError> {
    // This thread may live long and have no pool of its own: the picture must not stay with it.
    autoreleasepool(|_| {
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        // SAFETY: the request is ours, and nothing else uses it.
        let known = unsafe { request.supportedRecognitionLanguagesAndReturnError() };
        let known = known.map_err(|e| system(&e))?;
        let known: Vec<_> = known.iter().map(|code| code.to_string()).collect();
        let chosen = chosen(languages, &known);
        let &(first, _) = chosen.first().ok_or(OcrError::NoEngine)?;
        let hints: Vec<_> = chosen
            .iter()
            .map(|&(_, place)| NSString::from_str(&known[place]))
            .collect();
        request.setRecognitionLanguages(&NSArray::from_retained_slice(&hints));
        request.setAutomaticallyDetectsLanguage(true);

        let first = languages[first].clone();
        if width < LEAST_SIDE || height < LEAST_SIDE {
            return Ok(vec![(first, vec![])]);
        }
        let (width, height) = (f64::from(width), f64::from(height));
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &NSData::with_bytes(png),
            &NSDictionary::new(),
        );
        handler
            .performRequests_error(&NSArray::from_slice(&[request.as_ref()]))
            .map_err(|e| system(&e))?;
        let seen = request.results().unwrap_or_default();
        let line = |seen: &VNRecognizedTextObservation| {
            let text = seen.topCandidates(1).firstObject()?.string().to_string();
            // SAFETY: only reads a number of the observation's.
            let place = unsafe { seen.boundingBox() };
            // Parts of the picture, from its bottom left.
            let (w, h) = (place.size.width * width, place.size.height * height);
            Some(SeenLine {
                text,
                x: place.origin.x * width,
                y: (1.0 - place.origin.y) * height - h,
                w,
                h,
            })
        };
        let lines = seen.iter().filter_map(|seen| line(&seen)).collect();
        Ok(vec![(first, lines)])
    })
}

fn system(error: &NSError) -> OcrError {
    match error.code() {
        INVALID_IMAGE => OcrError::Picture,
        code => OcrError::System(code as i32),
    }
}

#[cfg(test)]
#[path = "../../tests/drawn/mod.rs"]
mod drawn;

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::{Duration, Instant};

    use super::drawn::drawn;
    use super::*;
    use crate::ocr::size_of_png;

    fn read(png: &[u8], languages: &[&str]) -> Result<Vec<(String, Vec<SeenLine>)>, OcrError> {
        let languages: Vec<_> = languages.iter().map(|&code| code.to_string()).collect();
        let size = size_of_png(png).ok_or(OcrError::Picture)?;
        // As `reader` does: the system says "cancelled" while it makes its model ready.
        let by = Instant::now() + Duration::from_secs(180);
        loop {
            let answer = recognize(png, size, &languages);
            if !matches!(answer, Err(OcrError::System(1))) || Instant::now() > by {
                return answer;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }

    fn texts(lines: &[SeenLine]) -> Vec<&str> {
        lines.iter().map(|line| &line.text[..]).collect()
    }

    #[test]
    fn three_languages_are_read_where_they_are() {
        let png = drawn(
            900,
            300,
            &[
                ("Save the document before closing", 28.0, 40.0, 30.0),
                ("Сохраните документ перед закрытием", 28.0, 40.0, 120.0),
                ("Збережіть документ перед закриттям", 28.0, 40.0, 210.0),
            ],
        );
        let readings = read(&png, &["ru", "uk", "en"]).unwrap();
        assert_eq!(readings.len(), 1);
        let (language, lines) = &readings[0];
        assert_eq!(language, "ru");
        assert_eq!(
            texts(lines),
            [
                "Save the document before closing",
                "Сохраните документ перед закрытием",
                "Збережіть документ перед закриттям",
            ]
        );
        for (line, top) in lines.iter().zip([30.0, 120.0, 210.0]) {
            assert!((line.x - 40.0).abs() < 12.0, "x {}", line.x);
            assert!((line.y - top).abs() < 14.0, "y {} of {top}", line.y);
            assert!((20.0..50.0).contains(&line.h), "h {}", line.h);
            assert!((350.0..620.0).contains(&line.w), "w {}", line.w);
        }
    }

    #[test]
    fn small_text_is_read() {
        let png = drawn(
            420,
            80,
            &[
                ("Open the settings page", 11.0, 10.0, 10.0),
                ("Откройте страницу настроек", 11.0, 10.0, 45.0),
            ],
        );
        let readings = read(&png, &["en", "ru"]).unwrap();
        let expected = ["Open the settings page", "Откройте страницу настроек"];
        assert_eq!(texts(&readings[0].1), expected);
    }

    #[test]
    fn a_picture_without_text_has_no_lines() {
        for (width, height) in [(300, 200), (3, 3), (300, 3), (2, 300), (1, 1)] {
            let readings = read(&drawn(width, height, &[]), &["en"]).unwrap();
            assert_eq!(readings.len(), 1);
            assert_eq!(readings[0].1.len(), 0);
        }
    }

    #[test]
    fn a_broken_picture_is_an_error() {
        let png = drawn(300, 100, &[("Hello world", 24.0, 10.0, 10.0)]);
        let mut spoiled = png.clone();
        spoiled[40..].fill(0);
        for broken in [
            &[][..],
            b"not a picture",
            &png[..20],
            &png[..png.len() / 2],
            &spoiled,
        ] {
            let told = read(broken, &["en"]).err();
            assert_eq!(told, Some(OcrError::Picture), "{} bytes", broken.len());
        }
    }

    #[test]
    fn a_language_no_one_reads_is_told() {
        let png = drawn(300, 100, &[("Hello world", 24.0, 10.0, 10.0)]);
        assert_eq!(read(&png, &[]).err(), Some(OcrError::NoEngine));
        assert_eq!(read(&png, &["xx"]).err(), Some(OcrError::NoEngine));
    }
}

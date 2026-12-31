//! Windows' text recognition: an engine for each language the person has installed it for.

use windows::Globalization::Language;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode, SoftwareBitmap,
};
use windows::Media::Ocr::{OcrEngine, OcrLine, OcrResult};
use windows::core::Result;

use super::snip::stream_of;
use crate::ocr::{Readings, chosen, enlarged, line_of};
use crate::{OcrError, SeenLine};

/// Only a Mac reads in a process of its own.
pub fn read_picture_if_asked() -> bool {
    false
}

/// The engines cannot be stopped, and take a second or so.
pub fn recognize_while(
    png: &[u8],
    size: (u32, u32),
    languages: &[String],
    wanted: &dyn Fn() -> bool,
) -> Option<std::result::Result<Readings, OcrError>> {
    if !wanted() {
        return None;
    }
    let readings = recognize(png, size, languages);
    wanted().then_some(readings)
}

fn recognize(
    png: &[u8],
    (width, height): (u32, u32),
    languages: &[String],
) -> std::result::Result<Readings, OcrError> {
    let engines = engines(languages).map_err(|e| system(&e))?;
    if engines.is_empty() {
        return Err(OcrError::NoEngine);
    }
    let most = OcrEngine::MaxImageDimension().map_err(|e| system(&e))?;
    let longest = width.max(height);
    // A larger picture than the engines take is made smaller.
    let fits = (f64::from(most) / f64::from(longest)).min(1.0);
    let decoder = decoder_of(png).map_err(|_| OcrError::Picture)?;
    let picture = |scale: f64| {
        let side = |pixels: u32| ((f64::from(pixels) * scale) as u32).max(1);
        scaled(&decoder, side(width), side(height)).map_err(|_| OcrError::Picture)
    };
    let mut bitmap = picture(fits)?;
    let first = read(&engines[0].1, &bitmap).map_err(|e| system(&e))?;
    let mut heights = heights(&first).map_err(|e| system(&e))?;
    let grown = if fits < 1.0 {
        1
    } else {
        enlarged(&mut heights, longest, most)
    };
    let scale = fits * f64::from(grown);
    let mut first = (grown == 1).then_some(first);
    if grown > 1 {
        bitmap = picture(scale)?;
    }
    let reading = |(tag, engine): (String, OcrEngine)| {
        let result = first.take().map_or_else(|| read(&engine, &bitmap), Ok)?;
        Ok((tag, lines(&result, scale)?))
    };
    let readings: Result<Vec<_>> = engines.into_iter().map(reading).collect();
    readings.map_err(|e| system(&e))
}

fn engines(languages: &[String]) -> Result<Vec<(String, OcrEngine)>> {
    let known: Vec<Language> = OcrEngine::AvailableRecognizerLanguages()?
        .into_iter()
        .collect();
    let tag = |language: &Language| Ok(String::from_utf16_lossy(&language.LanguageTag()?));
    let tags = known.iter().map(tag).collect::<Result<Vec<_>>>()?;
    let engine = |(_, place): (usize, usize)| {
        // One that is listed and still not made is as one not installed.
        let engine = OcrEngine::TryCreateFromLanguage(&known[place]).ok()?;
        Some((tags[place].clone(), engine))
    };
    Ok(chosen(languages, &tags)
        .into_iter()
        .filter_map(engine)
        .collect())
}

fn decoder_of(png: &[u8]) -> Result<BitmapDecoder> {
    BitmapDecoder::CreateWithIdAsync(BitmapDecoder::PngDecoderId()?, &stream_of(png)?)?.join()
}

fn scaled(decoder: &BitmapDecoder, width: u32, height: u32) -> Result<SoftwareBitmap> {
    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(width)?;
    transform.SetScaledHeight(height)?;
    transform.SetInterpolationMode(BitmapInterpolationMode::Fant)?;
    decoder
        .GetSoftwareBitmapTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .join()
}

fn read(engine: &OcrEngine, picture: &SoftwareBitmap) -> Result<OcrResult> {
    engine.RecognizeAsync(picture)?.join()
}

type Boxes = Vec<(f64, f64, f64, f64)>;

fn boxes(line: &OcrLine) -> Result<Boxes> {
    let place = |word: windows::Media::Ocr::OcrWord| {
        let place = word.BoundingRect()?;
        Ok((
            place.X.into(),
            place.Y.into(),
            place.Width.into(),
            place.Height.into(),
        ))
    };
    line.Words()?.into_iter().map(place).collect()
}

/// Of each line, by its tallest word.
fn heights(result: &OcrResult) -> Result<Vec<f64>> {
    let tallest = |line: OcrLine| {
        let heights = boxes(&line)?.into_iter().map(|(.., h)| h);
        Ok(heights.fold(0.0, f64::max))
    };
    result.Lines()?.into_iter().map(tallest).collect()
}

fn lines(result: &OcrResult, scale: f64) -> Result<Vec<SeenLine>> {
    let line = |line: OcrLine| {
        let text = String::from_utf16_lossy(&line.Text()?);
        Ok(line_of(text, &boxes(&line)?, scale))
    };
    let lines = result.Lines()?.into_iter().map(line);
    Ok(lines
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect())
}

fn system(error: &windows::core::Error) -> OcrError {
    OcrError::System(error.code().0)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Gdi::{
        BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CreateCompatibleDC, CreateDIBSection,
        CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush,
        SelectObject, TextOutW,
    };
    use windows::core::w;

    use super::super::snip::Taken;
    use super::*;
    use crate::snip::bmp_of;

    /// Black on white: each text with its height and where its top left is.
    fn drawn(width: i32, height: i32, texts: &[(&str, i32, i32, i32)]) -> Vec<u8> {
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        let bytes = (width * height * 4) as usize;
        let mut dib = Vec::new();
        // SAFETY: the picture's memory is `bytes` long and lives until it is deleted; the header
        // is plain numbers; everything made here is let go here.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let mut pixels = std::ptr::null_mut();
            let picture =
                CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0).unwrap();
            let before = SelectObject(dc, picture.into());
            pixels.cast::<u8>().write_bytes(255, bytes);
            for &(text, tall, x, y) in texts {
                let (quality, face) = (CLEARTYPE_QUALITY, w!("Segoe UI"));
                let charset = DEFAULT_CHARSET;
                let plain = Default::default();
                let font = CreateFontW(
                    -tall,
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    charset,
                    plain,
                    Default::default(),
                    quality,
                    0,
                    face,
                );
                let other = SelectObject(dc, font.into());
                let units: Vec<u16> = text.encode_utf16().collect();
                assert!(TextOutW(dc, x, y, &units).as_bool());
                SelectObject(dc, other);
                let _ = DeleteObject(font.into());
            }
            let _ = GdiFlush();
            let header: *const BITMAPINFOHEADER = &header;
            dib.extend(std::slice::from_raw_parts(header.cast::<u8>(), 40));
            dib.extend(std::slice::from_raw_parts(pixels.cast::<u8>(), bytes));
            SelectObject(dc, before);
            let _ = DeleteObject(picture.into());
            let _ = DeleteDC(dc);
        }
        Taken::Bmp(bmp_of(&dib).unwrap()).into_png().unwrap()
    }

    /// The engines of this computer, by the codes asked for. Without any there is nothing to check.
    fn installed(codes: &[&str]) -> Vec<String> {
        let codes: Vec<_> = codes.iter().map(|&code| code.to_string()).collect();
        let codes: Vec<_> = codes
            .into_iter()
            .filter(|code| !engines(std::slice::from_ref(code)).unwrap().is_empty())
            .collect();
        if codes.is_empty() {
            eprintln!("NOT CHECKED: Windows has no text recognition for these languages here");
        }
        codes
    }

    fn read(png: &[u8], codes: &[String]) -> std::result::Result<Readings, OcrError> {
        crate::recognize_while(png, codes, || true).unwrap()
    }

    #[test]
    fn text_is_read_where_it_is() {
        for (code, text) in [
            ("en", "Save the document before closing"),
            ("ru", "Сохраните документ перед закрытием"),
        ] {
            let codes = installed(&[code]);
            if codes.is_empty() {
                continue;
            }
            // The second is read twice as large, and its place is that of the picture.
            for tall in [32, 14] {
                let png = drawn(800, 200, &[(text, tall, 40, 60)]);
                let readings = read(&png, &codes).unwrap();
                assert_eq!(readings.len(), 1);
                assert!(readings[0].0.starts_with(code));
                let lines = &readings[0].1;
                assert_eq!(lines.len(), 1, "{code} {tall}");
                assert_eq!(lines[0].text, text);
                assert!((lines[0].x - 40.0).abs() < 6.0, "x {}", lines[0].x);
                let middle = lines[0].y + lines[0].h / 2.0;
                let tall = f64::from(tall);
                assert!(
                    (middle - 60.0 - tall * 0.66).abs() < tall / 2.0,
                    "y {middle}"
                );
            }
        }
    }

    #[test]
    fn a_picture_larger_than_the_engine_takes_is_read_all_the_same() {
        let codes = installed(&["en"]);
        if codes.is_empty() {
            return;
        }
        let width = OcrEngine::MaxImageDimension().unwrap() as i32 + 1000;
        let png = drawn(width, 200, &[("Save the document", 48, width - 900, 60)]);
        let readings = read(&png, &codes).unwrap();
        let line = &readings[0].1[0];
        assert_eq!(line.text, "Save the document");
        assert!(
            (line.x - f64::from(width - 900)).abs() < 12.0,
            "x {}",
            line.x
        );
    }

    #[test]
    fn a_picture_without_text_has_no_lines() {
        let codes = installed(&["en"]);
        if !codes.is_empty() {
            let readings = read(&drawn(300, 200, &[]), &codes).unwrap();
            assert_eq!(readings[0].1.len(), 0);
        }
    }

    #[test]
    fn a_broken_picture_is_an_error() {
        let codes = ["en".to_string()];
        let png = drawn(300, 100, &[("Hello world", 24, 10, 10)]);
        for broken in [&[][..], b"not a picture", &png[..20], &png[..png.len() / 2]] {
            let told = read(broken, &codes).err();
            assert_eq!(told, Some(OcrError::Picture));
        }
    }

    #[test]
    fn a_language_no_one_reads_is_told() {
        let png = drawn(300, 100, &[("Hello world", 24, 10, 10)]);
        for codes in [&[][..], &["xx".to_string()]] {
            assert_eq!(read(&png, codes).err(), Some(OcrError::NoEngine));
        }
    }

    #[test]
    fn what_is_not_wanted_any_more_is_not_told() {
        let png = drawn(300, 100, &[("Hello world", 24, 10, 10)]);
        for looks in [0, 1] {
            let looked = std::cell::Cell::new(0);
            let wanted = || looked.replace(looked.get() + 1) < looks;
            assert!(crate::recognize_while(&png, &["en".to_string()], wanted).is_none());
            assert_eq!(looked.get(), looks + 1);
        }
    }
}

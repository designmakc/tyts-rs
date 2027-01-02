//! Windows' own selection, as Win+Shift+S has it: its picture comes through the clipboard.

use std::time::{Duration, Instant};

use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapEncoder, BitmapPixelFormat,
};
use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, Result, w};

use super::hook::send;
use super::keyboards::{file_of, front};
use super::typing::tap;
use crate::{SnipError, marks};

/// The programs that show the selection, of the Windows versions there are.
const SELECTIONS: [&str; 3] = [
    "screenclippinghost.exe",
    "snippingtool.exe",
    "screensketch.exe",
];
/// The selection closes within this, or it is not going to.
const CLOSES: Duration = Duration::from_millis(500);

/// A picture as it was on the clipboard.
pub enum Taken {
    Png(Vec<u8>),
    /// A file of its own kind, made of CF_DIB.
    Bmp(Vec<u8>),
}

impl Taken {
    pub fn into_png(self) -> std::result::Result<Vec<u8>, SnipError> {
        match self {
            Taken::Png(png) => Ok(png),
            Taken::Bmp(bmp) => png_of(&bmp).map_err(|e| SnipError::System(e.code().0)),
        }
    }
}

/// On a thread that looks at its messages: Windows hands the address to another program with them.
pub fn open() -> std::result::Result<(), SnipError> {
    // SAFETY: constant strings; no window and no memory of ours is passed. What was begun here is
    // ended here.
    let told = unsafe {
        let begun = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let none = PCWSTR::null();
        let address = w!("ms-screenclip:");
        let told = ShellExecuteW(None, w!("open"), address, none, none, SW_SHOWNORMAL);
        if begun {
            CoUninitialize();
        }
        told.0 as isize
    };
    // Its errors are the numbers up to 32.
    if told > 32 {
        Ok(())
    } else {
        Err(SnipError::System(told as i32))
    }
}

/// Esc, if the selection is in front: in any other window it is not Tyts's to press. `let_go`
/// waits for the modifiers, as Ctrl+Esc is the Start menu; `rest` sleeps.
pub fn close(let_go: impl FnOnce() -> bool, rest: impl Fn(Duration)) {
    if !is_in_front() || !let_go() || !is_in_front() {
        return;
    }
    send(&tap(VK_ESCAPE.0, marks::PASTE));
    let by = Instant::now() + CLOSES;
    while is_in_front() && Instant::now() < by {
        rest(Duration::from_millis(15));
    }
}

fn is_in_front() -> bool {
    file_of(front().2).is_some_and(|file| SELECTIONS.contains(&&file[..]))
}

fn png_of(bmp: &[u8]) -> Result<Vec<u8>> {
    let decoder =
        BitmapDecoder::CreateWithIdAsync(BitmapDecoder::BmpDecoderId()?, &stream_of(bmp)?)?;
    // What stands for the transparency in a picture of the screen means nothing.
    let picture = decoder
        .join()?
        .GetSoftwareBitmapConvertedAsync(BitmapPixelFormat::Bgra8, BitmapAlphaMode::Ignore)?
        .join()?;
    let stream = InMemoryRandomAccessStream::new()?;
    let encoder = BitmapEncoder::CreateAsync(BitmapEncoder::PngEncoderId()?, &stream)?.join()?;
    encoder.SetSoftwareBitmap(&picture)?;
    encoder.FlushAsync()?.join()?;
    let size = stream.Size()? as u32; // less than the 128 MB of the clipboard, as the picture was
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    reader.LoadAsync(size)?.join()?;
    let mut png = vec![0; size as usize];
    reader.ReadBytes(&mut png)?;
    Ok(png)
}

pub fn stream_of(data: &[u8]) -> Result<InMemoryRandomAccessStream> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(data)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?; // else the stream is closed with the writer
    stream.Seek(0)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use windows::Graphics::Imaging::{BitmapTransform, ColorManagementMode, ExifOrientationMode};

    use super::*;
    use crate::ocr::size_of_png;
    use crate::snip::bmp_of;
    use crate::snip::tests::two_pixels;

    #[test]
    fn a_picture_of_the_clipboard_becomes_a_png_with_its_colours() {
        let png = Taken::Bmp(bmp_of(&two_pixels()).unwrap()).into_png();
        let png = png.unwrap();
        assert_eq!(size_of_png(&png), Some((2, 1)));
        let decoder = BitmapDecoder::CreateAsync(&stream_of(&png).unwrap()).unwrap();
        let pixels = decoder.join().unwrap().GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Straight,
            &BitmapTransform::new().unwrap(),
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        );
        let pixels = pixels.unwrap().join().unwrap().DetachPixelData().unwrap();
        assert_eq!(pixels[..], [255, 0, 0, 255, 0, 0, 255, 255]);
    }

    #[test]
    fn a_picture_that_is_none_is_an_error() {
        let broken = Taken::Bmp(b"BM and nothing".to_vec()).into_png();
        assert!(matches!(broken, Err(SnipError::System(code)) if code != 0));
    }

    /// The test's own program is in front, or none.
    #[test]
    fn nothing_is_pressed_when_the_selection_is_not_in_front() {
        close(|| panic!("it was about to press Esc"), |_| {});
    }
}

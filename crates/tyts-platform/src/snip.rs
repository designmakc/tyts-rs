//! A piece of the screen the person selects with the system's own selection.

use std::time::Duration;

/// How long the person may take to select.
pub(crate) const SNIP_WAIT: Duration = Duration::from_secs(120);

/// Not `Debug`: a picture of the person's screen is in no log.
pub enum Snip {
    /// A PNG.
    Picture(Vec<u8>),
    /// The person changed their mind, took too long, or something else of Tyts's came first.
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnipError {
    /// See `Permission::ScreenRecording`.
    NotAllowed,
    /// Another program holds the clipboard, which a snip of Windows' comes through.
    Busy,
    /// The system's error code; 0 when it gave none.
    System(i32),
}

/// The picture of CF_DIB as a file: the clipboard has it without the first 14 bytes, which tell
/// where the pixels begin. None when it is no such picture.
#[cfg(any(windows, test))]
pub(crate) fn bmp_of(dib: &[u8]) -> Option<Vec<u8>> {
    const FILE_HEADER: u32 = 14;
    /// BITMAPINFOHEADER; the longer ones begin with it.
    const HEADER: u32 = 40;
    const BI_BITFIELDS: u32 = 3;
    const BI_ALPHABITFIELDS: u32 = 6;
    let number = |at: usize| Some(u32::from_le_bytes(*dib.get(at..)?.first_chunk()?));
    let header = number(0).filter(|&size| size >= HEADER)?;
    let bits = number(12)? >> 16;
    let masks = match number(16)? {
        BI_BITFIELDS if header == HEADER => 12,
        BI_ALPHABITFIELDS if header == HEADER => 16,
        _ => 0,
    };
    let colours = match number(32)? {
        0 if bits <= 8 => 1 << bits,
        said => said,
    };
    let before = header
        .checked_add(masks)?
        .checked_add(colours.checked_mul(4)?)?;
    let size = u32::try_from(dib.len()).ok()?;
    if before >= size {
        return None;
    }
    let mut bmp = b"BM".to_vec();
    bmp.extend(size.checked_add(FILE_HEADER)?.to_le_bytes());
    bmp.extend([0; 4]);
    bmp.extend((before + FILE_HEADER).to_le_bytes());
    bmp.extend(dib);
    Some(bmp)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// CF_DIB of a blue pixel and a red one; the fourth byte of each means nothing.
    #[cfg(windows)]
    pub fn two_pixels() -> Vec<u8> {
        let mut dib = dib(32, 0, 0, 8);
        dib[40..].copy_from_slice(&[255, 0, 0, 0, 0, 0, 255, 0]);
        dib
    }

    /// BITMAPINFOHEADER and what follows it.
    fn dib(bits: u16, compression: u32, colours: u32, after: usize) -> Vec<u8> {
        let mut dib = Vec::new();
        dib.extend(40u32.to_le_bytes());
        dib.extend([2i32.to_le_bytes(), 1i32.to_le_bytes()].concat());
        dib.extend([1u16.to_le_bytes(), bits.to_le_bytes()].concat());
        dib.extend(compression.to_le_bytes());
        dib.extend([[0; 4]; 3].concat());
        dib.extend(colours.to_le_bytes());
        dib.extend([0; 4]);
        dib.resize(40 + after, 7);
        dib
    }

    fn pixels_at(bmp: &[u8]) -> u32 {
        u32::from_le_bytes(bmp[10..14].try_into().unwrap())
    }

    #[test]
    fn a_picture_of_the_clipboard_becomes_a_file() {
        for (bits, compression, colours, before) in [
            (32, 0, 0, 0),
            (24, 0, 0, 0),
            // Three masks of the colours, and four.
            (32, 3, 0, 12),
            (32, 6, 0, 16),
            // A palette, whole or as long as said.
            (8, 0, 0, 1024),
            (8, 0, 16, 64),
            (1, 0, 0, 8),
        ] {
            let dib = dib(bits, compression, colours, before + 8);
            let bmp = bmp_of(&dib).unwrap();
            assert_eq!(&bmp[..2], b"BM");
            let size = u32::from_le_bytes(bmp[2..6].try_into().unwrap());
            assert_eq!(size as usize, bmp.len());
            assert_eq!(bmp[14..], dib);
            assert_eq!(pixels_at(&bmp) as usize, 14 + 40 + before, "{bits}");
        }
    }

    /// The masks are a part of the longer headers.
    #[test]
    fn a_longer_header_is_passed_over_whole() {
        let mut dib = dib(32, 3, 0, 84 + 8);
        dib[..4].copy_from_slice(&124u32.to_le_bytes());
        assert_eq!(pixels_at(&bmp_of(&dib).unwrap()), 14 + 124);
    }

    #[test]
    fn what_is_no_picture_is_not_made_one() {
        let whole = dib(32, 0, 0, 8);
        for cut in [0, 3, 12, 39, 40] {
            assert!(bmp_of(&whole[..cut]).is_none(), "{cut}");
        }
        let mut old = whole.clone();
        old[..4].copy_from_slice(&12u32.to_le_bytes());
        assert!(bmp_of(&old).is_none());
        let mut long = whole;
        long[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(bmp_of(&long).is_none());
        assert!(bmp_of(&dib(8, 0, u32::MAX, 8)).is_none());
    }
}

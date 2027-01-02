//! When the sound of an MP4 begins. symphonia leaves out what the file says of it, and counts from the first sound.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;

/// A damaged file may have any number of boxes.
const MOST_BOXES: usize = 10_000;
/// The empty edits come first, and one is usual.
const MOST_EDITS: u64 = 16;

/// How long after the film its track begins, in seconds. None if the file does not say.
pub(super) fn delay(file: &mut File, track: u32) -> Option<f64> {
    let size = file.metadata().ok()?.len();
    let film = first(file, 0..size, b"moov")?;
    let head = first(file, film.clone(), b"mvhd")?;
    let ticks = u32::from_be_bytes(after_the_times(file, &head)?);
    let own = boxes(file, film, b"trak", usize::MAX)
        .into_iter()
        .find(|own| {
            let head = first(file, own.clone(), b"tkhd");
            let id = head.and_then(|head| after_the_times(file, &head));
            id.map(u32::from_be_bytes) == Some(track)
        })?;
    let edits = first(file, own, b"edts")?;
    let list = first(file, edits, b"elst")?;
    let [version, ..] = field::<4>(file, &list, 0)?;
    let count = u32::from_be_bytes(field(file, &list, 4)?);
    let one = match version {
        0 => 12,
        1 => 20,
        _ => return None,
    };
    if u64::from(count) * one > list.end - list.start - 8 {
        return None;
    }
    let mut empty = 0.0;
    for edit in 0..u64::from(count) {
        if edit == MOST_EDITS {
            // The sum so far is not all of it.
            return None;
        }
        let place = 8 + edit * one;
        // How long, and from where in the track: nowhere is -1.
        let (long, nowhere) = if version == 0 {
            let long = u32::from_be_bytes(field(file, &list, place)?);
            (u64::from(long), field(file, &list, place + 4)? == [0xff; 4])
        } else {
            let long = u64::from_be_bytes(field(file, &list, place)?);
            (long, field(file, &list, place + 8)? == [0xff; 8])
        };
        if !nowhere {
            break;
        }
        empty += long as f64;
    }
    (ticks > 0).then(|| empty / f64::from(ticks))
}

/// What comes in a head after the times it was made and changed: they are longer in the second version.
fn after_the_times(file: &mut File, head: &Range<u64>) -> Option<[u8; 4]> {
    let [version, ..] = field::<4>(file, head, 0)?;
    match version {
        0 => field(file, head, 12),
        1 => field(file, head, 20),
        _ => None,
    }
}

/// So many bytes from `at` in a box. None: they are not all in it.
fn field<const N: usize>(file: &mut File, inside: &Range<u64>, at: u64) -> Option<[u8; N]> {
    let place = inside.start + at;
    (place + N as u64 <= inside.end).then(|| read(file, place))?
}

fn first(file: &mut File, within: Range<u64>, name: &[u8; 4]) -> Option<Range<u64>> {
    boxes(file, within, name, 1).pop()
}

/// The insides of the boxes of this name, not of those in other boxes.
fn boxes(file: &mut File, within: Range<u64>, name: &[u8; 4], most: usize) -> Vec<Range<u64>> {
    let mut found = Vec::new();
    let mut place = within.start;
    for _ in 0..MOST_BOXES {
        let Some([a, b, c, d, own @ ..]) = read::<8>(file, place) else {
            break;
        };
        let (head, size) = match u32::from_be_bytes([a, b, c, d]) {
            0 => (8, within.end - place),
            1 => match read(file, place + 8) {
                Some(size) => (16, u64::from_be_bytes(size)),
                None => break,
            },
            size => (8, size.into()),
        };
        let end = place.saturating_add(size);
        if size < head || end > within.end {
            break;
        }
        if own == *name {
            found.push(place + head..end);
        }
        place = end;
        if found.len() == most || place == within.end {
            break;
        }
    }
    found
}

fn read<const N: usize>(file: &mut File, place: u64) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    file.seek(SeekFrom::Start(place)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn put(name: &[u8; 4], inside: &[Vec<u8>]) -> Vec<u8> {
        let inside = inside.concat();
        let size = (inside.len() as u32 + 8).to_be_bytes();
        [&size, name.as_slice(), &inside].concat()
    }

    /// A head with a number after its times, of the first or the second version.
    fn head(name: &[u8; 4], version: u8, number: u32) -> Vec<u8> {
        let mut inside = vec![0; if version == 0 { 12 } else { 20 }];
        inside[0] = version;
        inside.extend(number.to_be_bytes());
        inside.extend([7; 40]);
        put(name, &[inside])
    }

    fn track(version: u8, id: u32, edits: &[(u32, i32)]) -> Vec<u8> {
        let mut list = vec![version, 0, 0, 0];
        list.extend((edits.len() as u32).to_be_bytes());
        for (long, from) in edits {
            if version == 0 {
                list.extend(long.to_be_bytes());
                list.extend(from.to_be_bytes());
            } else {
                list.extend(u64::from(*long).to_be_bytes());
                list.extend(i64::from(*from).to_be_bytes());
            }
            list.extend([0, 1, 0, 0]);
        }
        let edits = put(b"edts", &[put(b"elst", &[list])]);
        put(b"trak", &[head(b"tkhd", version, id), edits])
    }

    fn film(version: u8) -> Vec<u8> {
        let tracks = [
            head(b"mvhd", version, 600),
            track(version, 1, &[(6000, 0)]),
            track(version, 2, &[(900, -1), (300, -1), (6000, 1024), (60, -1)]),
        ];
        [put(b"free", &[vec![1; 5]]), put(b"moov", &tracks)].concat()
    }

    fn told(bytes: &[u8], track: u32) -> Option<f64> {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        delay(&mut file, track)
    }

    #[test]
    fn each_track_begins_by_its_own_edits() {
        for version in [0, 1] {
            let film = film(version);
            assert_eq!(told(&film, 1), Some(0.0));
            assert_eq!(told(&film, 2), Some(2.0));
            assert_eq!(told(&film, 3), None);
        }
    }

    #[test]
    fn a_big_box_and_one_up_to_the_end() {
        let film = film(0);
        let (free, film) = film.split_at(13);
        let mut big = vec![0, 0, 0, 1];
        big.extend(b"free");
        big.extend(21u64.to_be_bytes());
        big.extend(&free[8..]);
        let mut last = film.to_vec();
        last[..4].fill(0);
        assert_eq!(told(&[big, last].concat(), 2), Some(2.0));
    }

    /// A film of one track, with these insides of its two heads and its list of edits.
    fn made_of(film: &[u8], track: &[u8], list: &[u8]) -> Vec<u8> {
        let edits = put(b"edts", &[put(b"elst", &[list.to_vec()])]);
        let track = put(b"trak", &[put(b"tkhd", &[track.to_vec()]), edits]);
        // What comes after the list looks like one more edit, a long and empty one.
        let after = [[0, 9, 9, 9], [0xff; 4], [0xff; 4]].concat().repeat(4);
        put(b"moov", &[put(b"mvhd", &[film.to_vec()]), track, after])
    }

    /// The insides of a head, up to its number.
    fn inside(version: u8, number: u32) -> Vec<u8> {
        let mut inside = vec![0; if version == 0 { 12 } else { 20 }];
        inside[0] = version;
        inside.extend(number.to_be_bytes());
        inside
    }

    fn list(version: u8, count: u32, edits: &[(u32, i32)]) -> Vec<u8> {
        let track = track(version, 1, edits);
        let place = track.windows(4).position(|x| x == b"elst").unwrap() + 4;
        let mut list = track[place..].to_vec();
        list[4..8].copy_from_slice(&count.to_be_bytes());
        list
    }

    #[test]
    fn nothing_is_read_past_the_end_of_a_box() {
        let edits = [(600, -1), (6000, 0)];
        for version in [0, 1] {
            let (film, track) = (inside(version, 600), inside(version, 1));
            let whole = list(version, 2, &edits);
            let told =
                |film: &[u8], track: &[u8], list: &[u8]| told(&made_of(film, track, list), 1);
            assert_eq!(told(&film, &track, &whole), Some(1.0));
            for end in 0..whole.len() {
                assert_eq!(told(&film, &track, &whole[..end]), None, "{end}");
            }
            for end in 0..film.len() {
                assert_eq!(told(&film[..end], &track, &whole), None, "{end}");
                assert_eq!(told(&film, &track[..end], &whole), None, "{end}");
            }
            // It says it has more edits than there are, though what is there would do.
            for count in [3, u32::MAX] {
                let more = list(version, count, &edits);
                assert_eq!(told(&film, &track, &more), None, "{count}");
            }
        }
    }

    #[test]
    fn a_version_that_is_not_known_is_not_guessed() {
        for version in [0, 1] {
            let (head, id) = (inside(version, 600), inside(version, 1));
            let list = list(version, 1, &[(600, -1)]);
            let newer = |bytes: &[u8]| [&[2], &bytes[1..]].concat();
            for film in [
                made_of(&newer(&head), &id, &list),
                made_of(&head, &newer(&id), &list),
                made_of(&head, &id, &newer(&list)),
            ] {
                assert_eq!(told(&film, 1), None);
            }
        }
    }

    #[test]
    fn empty_edits_without_an_end_tell_nothing() {
        for version in [0, 1] {
            let (head, id) = (inside(version, 600), inside(version, 1));
            let told = |empty: usize| {
                let mut edits = vec![(600, -1); empty];
                edits.push((6000, 0));
                let list = list(version, edits.len() as u32, &edits);
                told(&made_of(&head, &id, &list), 1)
            };
            let most = MOST_EDITS as usize;
            assert_eq!(told(most - 1), Some(15.0));
            assert_eq!(told(most), None);
            assert_eq!(told(most + 5), None);
        }
    }

    #[test]
    fn a_damaged_film_tells_nothing_and_does_not_hold_up() {
        let film = film(1);
        for end in 0..film.len() {
            assert_eq!(told(&film[..end], 2), None, "{end}");
        }
        // The film is longer than the file, a box shorter than its head, and no ticks in a second.
        for (name, size) in [(b"moov", 0x7fff_ffff_u32), (b"mvhd", 3)] {
            let mut bytes = film.clone();
            let place = bytes.windows(4).position(|x| x == name).unwrap() - 4;
            bytes[place..place + 4].copy_from_slice(&size.to_be_bytes());
            assert_eq!(told(&bytes, 2), None);
        }
        let place = film.windows(4).position(|x| x == b"mvhd").unwrap() + 24;
        let mut bytes = film;
        bytes[place..place + 4].fill(0);
        assert_eq!(told(&bytes, 2), None);
    }
}

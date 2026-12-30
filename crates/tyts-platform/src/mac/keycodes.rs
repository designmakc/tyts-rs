//! A Mac's key codes (Carbon's kVK_*) as Windows virtual-key codes, by the key's place.

/// The other direction takes the first of a kind: the main Enter, not the number pad's.
#[rustfmt::skip]
const KEYS: &[(u16, u16)] = &[
    // Letters, A to Z.
    (0, 0x41), (11, 0x42), (8, 0x43), (2, 0x44), (14, 0x45), (3, 0x46), (5, 0x47), (4, 0x48), (34, 0x49),
    (38, 0x4a), (40, 0x4b), (37, 0x4c), (46, 0x4d), (45, 0x4e), (31, 0x4f), (35, 0x50), (12, 0x51), (15, 0x52),
    (1, 0x53), (17, 0x54), (32, 0x55), (9, 0x56), (13, 0x57), (7, 0x58), (16, 0x59), (6, 0x5a),
    // Digits, 0 to 9.
    (29, 0x30), (18, 0x31), (19, 0x32), (20, 0x33), (21, 0x34), (23, 0x35), (22, 0x36), (26, 0x37), (28, 0x38), (25, 0x39),
    // ; = , - . / ` [ \ ] ' and the ISO key by the left Shift.
    (41, 0xba), (24, 0xbb), (43, 0xbc), (27, 0xbd), (47, 0xbe), (44, 0xbf), (50, 0xc0),
    (33, 0xdb), (42, 0xdc), (30, 0xdd), (39, 0xde), (10, 0xe2),
    // Enter, Tab, Space, Backspace, Esc, Forward Delete.
    (36, 0x0d), (48, 0x09), (49, 0x20), (51, 0x08), (53, 0x1b), (117, 0x2e),
    // Home, End, Page Up, Page Down, left, right, down, up.
    (115, 0x24), (119, 0x23), (116, 0x21), (121, 0x22), (123, 0x25), (124, 0x27), (125, 0x28), (126, 0x26),
    // Cmd, Shift, Option, Control (left, right), Caps Lock.
    (55, 0xa2), (54, 0xa3), (56, 0xa0), (60, 0xa1), (58, 0xa4), (61, 0xa5), (59, 0x5b), (62, 0x5c), (57, 0x14),
    // F1 to F20.
    (122, 0x70), (120, 0x71), (99, 0x72), (118, 0x73), (96, 0x74), (97, 0x75), (98, 0x76), (100, 0x77), (101, 0x78), (109, 0x79),
    (103, 0x7a), (111, 0x7b), (105, 0x7c), (107, 0x7d), (113, 0x7e), (106, 0x7f), (64, 0x80), (79, 0x81), (80, 0x82), (90, 0x83),
    // The number pad: 0 to 9, * + - . / and its Enter.
    (82, 0x60), (83, 0x61), (84, 0x62), (85, 0x63), (86, 0x64), (87, 0x65), (88, 0x66), (89, 0x67), (91, 0x68), (92, 0x69),
    (67, 0x6a), (69, 0x6b), (78, 0x6d), (65, 0x6e), (75, 0x6f), (76, 0x0d),
];

pub fn vk_of(mac: u16) -> Option<u16> {
    KEYS.iter().find(|k| k.0 == mac).map(|k| k.1)
}

/// The other way round; nothing types on a Mac yet.
#[cfg(test)]
fn mac_of(vk: u16) -> Option<u16> {
    KEYS.iter().find(|k| k.1 == vk).map(|k| k.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_leads_to_its_windows_key_and_back() {
        let letters = 0x41..=0x5a;
        let digits = 0x30..=0x39;
        let f1_to_f20 = 0x70..=0x83;
        let arrows = 0x25..=0x28;
        let modifiers = [0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0x5b, 0x5c];
        let number_pad = (0x60..=0x6b).chain(0x6d..=0x6f);
        for vk in letters
            .chain(digits)
            .chain(f1_to_f20)
            .chain(arrows)
            .chain(modifiers)
            .chain(number_pad)
        {
            let mac = mac_of(vk).unwrap_or_else(|| panic!("no Mac key for {vk:#x}"));
            assert_eq!(vk_of(mac), Some(vk));
        }
    }

    #[test]
    fn no_key_is_listed_twice_but_enter() {
        for (i, a) in KEYS.iter().enumerate() {
            for b in &KEYS[i + 1..] {
                assert_ne!(a.0, b.0);
                assert!(a.1 != b.1 || a.1 == 0x0d, "{:#x}", a.1);
            }
        }
        assert_eq!(mac_of(0x0d), Some(36));
    }

    #[test]
    fn letters_go_by_their_place() {
        assert_eq!(vk_of(0x00), Some(0x41)); // A
        assert_eq!(vk_of(5), Some(0x47)); // G
        assert_eq!(vk_of(45), Some(0x4e)); // N
        assert_eq!(vk_of(43), Some(0xbc)); // the comma
        assert_eq!(vk_of(49), Some(0x20)); // Space
        assert_eq!(vk_of(51), Some(0x08)); // Delete is Backspace
        assert_eq!(vk_of(100), Some(0x77)); // F8
    }

    #[test]
    fn cmd_is_control_option_is_alt_control_is_win() {
        assert_eq!([55, 54].map(vk_of), [Some(0xa2), Some(0xa3)]);
        assert_eq!([58, 61].map(vk_of), [Some(0xa4), Some(0xa5)]);
        assert_eq!([59, 62].map(vk_of), [Some(0x5b), Some(0x5c)]);
        assert_eq!([56, 60].map(vk_of), [Some(0xa0), Some(0xa1)]);
    }

    #[test]
    fn a_key_windows_has_no_name_for_has_none() {
        assert_eq!(vk_of(63), None); // Fn
        assert_eq!(vk_of(999), None);
    }
}

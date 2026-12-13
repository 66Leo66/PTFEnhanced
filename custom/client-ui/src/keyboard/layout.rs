//! US ANSI key positions. The host applies its own layout to the virtual-key codes.

#[derive(Clone, Copy)]
pub(super) struct Key {
    pub vk: u8,
    pub label: &'static str,
    pub shift: &'static str,
    pub width: f32,
}

const fn key(vk: u8, label: &'static str) -> Key {
    Key {
        vk,
        label,
        shift: label,
        width: 1.0,
    }
}

const fn wide(width: f32, vk: u8, label: &'static str) -> Key {
    Key {
        width,
        ..key(vk, label)
    }
}

const fn symbol(vk: u8, label: &'static str, shift: &'static str) -> Key {
    Key {
        shift,
        ..key(vk, label)
    }
}

const fn gap(width: f32) -> Key {
    wide(width, 0, "")
}

pub(super) const UNITS: f32 = 18.25;
pub(super) const ROWS: [&[Key]; 6] = [
    &[
        key(0x1B, "Esc"),
        gap(1.0),
        key(0x70, "F1"),
        key(0x71, "F2"),
        key(0x72, "F3"),
        key(0x73, "F4"),
        gap(0.5),
        key(0x74, "F5"),
        key(0x75, "F6"),
        key(0x76, "F7"),
        key(0x77, "F8"),
        gap(0.5),
        key(0x78, "F9"),
        key(0x79, "F10"),
        key(0x7A, "F11"),
        key(0x7B, "F12"),
        gap(0.25),
        key(0x2C, "PrtSc"),
        key(0x91, "ScrLk"),
        key(0x13, "Pause"),
    ],
    &[
        symbol(0xC0, "`", "~"),
        symbol(b'1', "1", "!"),
        symbol(b'2', "2", "@"),
        symbol(b'3', "3", "#"),
        symbol(b'4', "4", "$"),
        symbol(b'5', "5", "%"),
        symbol(b'6', "6", "^"),
        symbol(b'7', "7", "&"),
        symbol(b'8', "8", "*"),
        symbol(b'9', "9", "("),
        symbol(b'0', "0", ")"),
        symbol(0xBD, "-", "_"),
        symbol(0xBB, "=", "+"),
        wide(2.0, 0x08, "⌫"),
        gap(0.25),
        key(0x2D, "Ins"),
        key(0x24, "Home"),
        key(0x21, "PgUp"),
    ],
    &[
        wide(1.5, 0x09, "Tab"),
        key(b'Q', "Q"),
        key(b'W', "W"),
        key(b'E', "E"),
        key(b'R', "R"),
        key(b'T', "T"),
        key(b'Y', "Y"),
        key(b'U', "U"),
        key(b'I', "I"),
        key(b'O', "O"),
        key(b'P', "P"),
        symbol(0xDB, "[", "{"),
        symbol(0xDD, "]", "}"),
        Key {
            width: 1.5,
            ..symbol(0xDC, "\\", "|")
        },
        gap(0.25),
        key(0x2E, "Del"),
        key(0x23, "End"),
        key(0x22, "PgDn"),
    ],
    &[
        wide(1.75, 0x14, "Caps"),
        key(b'A', "A"),
        key(b'S', "S"),
        key(b'D', "D"),
        key(b'F', "F"),
        key(b'G', "G"),
        key(b'H', "H"),
        key(b'J', "J"),
        key(b'K', "K"),
        key(b'L', "L"),
        symbol(0xBA, ";", ":"),
        symbol(0xDE, "'", "\""),
        wide(2.25, 0x0D, "Enter"),
        gap(3.25),
    ],
    &[
        wide(2.25, 0xA0, "Shift"),
        key(b'Z', "Z"),
        key(b'X', "X"),
        key(b'C', "C"),
        key(b'V', "V"),
        key(b'B', "B"),
        key(b'N', "N"),
        key(b'M', "M"),
        symbol(0xBC, ",", "<"),
        symbol(0xBE, ".", ">"),
        symbol(0xBF, "/", "?"),
        wide(2.75, 0xA1, "Shift"),
        gap(1.25),
        key(0x26, "↑"),
        gap(1.0),
    ],
    &[
        wide(1.25, 0xA2, "Ctrl"),
        wide(1.25, 0x5B, "Win"),
        wide(1.25, 0xA4, "Alt"),
        wide(6.25, 0x20, "Space"),
        wide(1.25, 0xA5, "Alt"),
        wide(1.25, 0x5C, "Win"),
        wide(1.25, 0x5D, "Menu"),
        wide(1.25, 0xA3, "Ctrl"),
        gap(0.25),
        key(0x25, "←"),
        key(0x28, "↓"),
        key(0x27, "→"),
    ],
];

pub(super) fn modifier(vk: u8) -> bool {
    matches!(vk, 0x5B | 0x5C | 0xA0..=0xA5)
}

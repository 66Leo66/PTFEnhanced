package io.unom.punktfunk.custom

import android.view.InputDevice
import android.view.KeyEvent

/**
 * Positional Android KeyEvent → Windows Virtual-Key table matching upstream `kit/Keymap.kt`.
 * Prefers the raw Linux evdev scancode for the layout-variant typing area and falls back to
 * Android keycodes for soft keyboards and layout-invariant keys.
 */
object AndroidKeymap {
    /**
     * Many Android OEM ROMs and Bluetooth/USB keyboards translate physical Esc into `KEYCODE_BACK`
     * with varying scancodes (1, 158, 0, etc.). Detect real hardware keyboards here while leaving
     * virtual nav-bar Back, edge swipe gestures, mice, and gamepads untouched.
     */
    fun isHardwareKeyboardBackAsEsc(event: KeyEvent): Boolean {
        if (event.keyCode != KeyEvent.KEYCODE_BACK) return false
        if (event.scanCode == 1) return true
        val dev = event.device ?: return false
        if (dev.isVirtual) return false
        if (event.isFromSource(InputDevice.SOURCE_MOUSE) ||
            event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE) ||
            event.isFromSource(InputDevice.SOURCE_GAMEPAD)
        ) {
            return false
        }
        return dev.keyboardType == InputDevice.KEYBOARD_TYPE_ALPHABETIC
    }

    fun toVk(event: KeyEvent): Int {
        if (isHardwareKeyboardBackAsEsc(event)) return 0x1B
        val positional = evdevToVk(event.scanCode)
        return if (positional != 0) positional else toVk(event.keyCode)
    }

    fun evdevToVk(scan: Int): Int = when (scan) {
        1 -> 0x1B // KEY_ESC (some Android ROMs translate Esc to KEYCODE_BACK)
        in 2..10 -> 0x31 + (scan - 2)
        11 -> 0x30
        12 -> 0xBD
        13 -> 0xBB
        16 -> 0x51
        17 -> 0x57
        18 -> 0x45
        19 -> 0x52
        20 -> 0x54
        21 -> 0x59
        22 -> 0x55
        23 -> 0x49
        24 -> 0x4F
        25 -> 0x50
        26 -> 0xDB
        27 -> 0xDD
        30 -> 0x41
        31 -> 0x53
        32 -> 0x44
        33 -> 0x46
        34 -> 0x47
        35 -> 0x48
        36 -> 0x4A
        37 -> 0x4B
        38 -> 0x4C
        39 -> 0xBA
        40 -> 0xDE
        41 -> 0xC0
        43 -> 0xDC
        44 -> 0x5A
        45 -> 0x58
        46 -> 0x43
        47 -> 0x56
        48 -> 0x42
        49 -> 0x4E
        50 -> 0x4D
        51 -> 0xBC
        52 -> 0xBE
        53 -> 0xBF
        86 -> 0xE2
        else -> 0
    }

    fun toVk(keyCode: Int): Int = when (keyCode) {
        in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z -> 0x41 + (keyCode - KeyEvent.KEYCODE_A)
        in KeyEvent.KEYCODE_0..KeyEvent.KEYCODE_9 -> 0x30 + (keyCode - KeyEvent.KEYCODE_0)
        in KeyEvent.KEYCODE_F1..KeyEvent.KEYCODE_F12 -> 0x70 + (keyCode - KeyEvent.KEYCODE_F1)
        in KeyEvent.KEYCODE_NUMPAD_0..KeyEvent.KEYCODE_NUMPAD_9 ->
            0x60 + (keyCode - KeyEvent.KEYCODE_NUMPAD_0)

        KeyEvent.KEYCODE_DEL -> 0x08
        KeyEvent.KEYCODE_TAB -> 0x09
        KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> 0x0D
        KeyEvent.KEYCODE_ESCAPE -> 0x1B
        KeyEvent.KEYCODE_SPACE -> 0x20
        KeyEvent.KEYCODE_CAPS_LOCK -> 0x14
        KeyEvent.KEYCODE_BREAK -> 0x13
        KeyEvent.KEYCODE_SYSRQ -> 0x2C
        KeyEvent.KEYCODE_INSERT -> 0x2D
        KeyEvent.KEYCODE_FORWARD_DEL -> 0x2E
        KeyEvent.KEYCODE_NUM_LOCK -> 0x90
        KeyEvent.KEYCODE_SCROLL_LOCK -> 0x91

        KeyEvent.KEYCODE_PAGE_UP -> 0x21
        KeyEvent.KEYCODE_PAGE_DOWN -> 0x22
        KeyEvent.KEYCODE_MOVE_END -> 0x23
        KeyEvent.KEYCODE_MOVE_HOME -> 0x24
        KeyEvent.KEYCODE_DPAD_LEFT -> 0x25
        KeyEvent.KEYCODE_DPAD_UP -> 0x26
        KeyEvent.KEYCODE_DPAD_RIGHT -> 0x27
        KeyEvent.KEYCODE_DPAD_DOWN -> 0x28
        KeyEvent.KEYCODE_DPAD_CENTER -> 0x0D

        KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
        KeyEvent.KEYCODE_MEDIA_PLAY,
        KeyEvent.KEYCODE_MEDIA_PAUSE -> 0xB3
        KeyEvent.KEYCODE_MEDIA_NEXT -> 0xB0
        KeyEvent.KEYCODE_MEDIA_PREVIOUS -> 0xB1
        KeyEvent.KEYCODE_MEDIA_STOP -> 0xB2

        KeyEvent.KEYCODE_SHIFT_LEFT -> 0xA0
        KeyEvent.KEYCODE_SHIFT_RIGHT -> 0xA1
        KeyEvent.KEYCODE_CTRL_LEFT -> 0xA2
        KeyEvent.KEYCODE_CTRL_RIGHT -> 0xA3
        KeyEvent.KEYCODE_ALT_LEFT -> 0xA4
        KeyEvent.KEYCODE_ALT_RIGHT -> 0xA5
        KeyEvent.KEYCODE_META_LEFT -> 0x5B
        KeyEvent.KEYCODE_META_RIGHT -> 0x5C
        KeyEvent.KEYCODE_MENU -> 0x5D

        KeyEvent.KEYCODE_NUMPAD_MULTIPLY -> 0x6A
        KeyEvent.KEYCODE_NUMPAD_ADD -> 0x6B
        KeyEvent.KEYCODE_NUMPAD_SUBTRACT -> 0x6D
        KeyEvent.KEYCODE_NUMPAD_DOT -> 0x6E
        KeyEvent.KEYCODE_NUMPAD_DIVIDE -> 0x6F

        KeyEvent.KEYCODE_SEMICOLON -> 0xBA
        KeyEvent.KEYCODE_EQUALS -> 0xBB
        KeyEvent.KEYCODE_COMMA -> 0xBC
        KeyEvent.KEYCODE_MINUS -> 0xBD
        KeyEvent.KEYCODE_PERIOD -> 0xBE
        KeyEvent.KEYCODE_SLASH -> 0xBF
        KeyEvent.KEYCODE_GRAVE -> 0xC0
        KeyEvent.KEYCODE_LEFT_BRACKET -> 0xDB
        KeyEvent.KEYCODE_BACKSLASH -> 0xDC
        KeyEvent.KEYCODE_RIGHT_BRACKET -> 0xDD
        KeyEvent.KEYCODE_APOSTROPHE -> 0xDE

        KeyEvent.KEYCODE_KANA -> 0x15
        KeyEvent.KEYCODE_EISU -> 0x19
        KeyEvent.KEYCODE_HENKAN -> 0x1C
        KeyEvent.KEYCODE_MUHENKAN -> 0x1D
        KeyEvent.KEYCODE_KATAKANA_HIRAGANA -> 0xF2
        KeyEvent.KEYCODE_ZENKAKU_HANKAKU -> 0xF3
        KeyEvent.KEYCODE_RO -> 0xC1
        KeyEvent.KEYCODE_NUMPAD_COMMA -> 0xC2
        KeyEvent.KEYCODE_YEN -> 0xE1

        else -> 0
    }
}

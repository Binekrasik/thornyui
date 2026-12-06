//! Turns xkbcommon key events into the crate's [`KeyEvent`].
use crate::event::{Key, KeyCode, KeyEvent, Modifiers};
use smithay_client_toolkit::seat::keyboard::{self, Keysym};

/// The key a keysym stands for, after the layout and Shift were applied.
pub(super) fn key(keysym: Keysym) -> Key {
    match keysym {
        Keysym::Return | Keysym::KP_Enter => Key::Enter,
        Keysym::Tab | Keysym::ISO_Left_Tab | Keysym::KP_Tab => Key::Tab,
        Keysym::space | Keysym::KP_Space => Key::Space,
        Keysym::BackSpace => Key::Backspace,
        Keysym::Delete | Keysym::KP_Delete => Key::Delete,
        Keysym::Escape => Key::Escape,
        Keysym::Left | Keysym::KP_Left => Key::ArrowLeft,
        Keysym::Right | Keysym::KP_Right => Key::ArrowRight,
        Keysym::Up | Keysym::KP_Up => Key::ArrowUp,
        Keysym::Down | Keysym::KP_Down => Key::ArrowDown,
        Keysym::Home | Keysym::KP_Home => Key::Home,
        Keysym::End | Keysym::KP_End => Key::End,
        Keysym::Page_Up | Keysym::KP_Page_Up => Key::PageUp,
        Keysym::Page_Down | Keysym::KP_Page_Down => Key::PageDown,
        Keysym::Insert | Keysym::KP_Insert => Key::Insert,
        Keysym::Print => Key::PrintScreen,
        Keysym::Scroll_Lock => Key::ScrollLock,
        Keysym::Pause | Keysym::Break => Key::Pause,
        Keysym::Caps_Lock => Key::CapsLock,
        Keysym::Num_Lock => Key::NumLock,
        Keysym::Menu => Key::ContextMenu,
        Keysym::Shift_L | Keysym::Shift_R => Key::Shift,
        Keysym::Control_L | Keysym::Control_R => Key::Control,
        Keysym::Alt_L | Keysym::Alt_R | Keysym::ISO_Level3_Shift => Key::Alt,
        Keysym::Super_L | Keysym::Super_R => Key::Super,
        Keysym::XF86_AudioPlay | Keysym::XF86_AudioPause => Key::MediaPlayPause,
        Keysym::XF86_AudioStop => Key::MediaStop,
        Keysym::XF86_AudioNext => Key::MediaNext,
        Keysym::XF86_AudioPrev => Key::MediaPrevious,
        Keysym::XF86_AudioRaiseVolume => Key::VolumeUp,
        Keysym::XF86_AudioLowerVolume => Key::VolumeDown,
        Keysym::XF86_AudioMute => Key::VolumeMute,
        Keysym::XF86_MonBrightnessUp => Key::BrightnessUp,
        Keysym::XF86_MonBrightnessDown => Key::BrightnessDown,
        Keysym::XF86_PowerOff => Key::Power,
        Keysym::XF86_Sleep => Key::Sleep,
        _ => match function_key(keysym) {
            Some(number) => Key::F(number),
            None => character(keysym),
        },
    }
}

/// The number of a function key, F1 to F24.
fn function_key(keysym: Keysym) -> Option<u8> {
    let first = Keysym::F1.raw();
    let offset = keysym.raw().checked_sub(first)?;
    (offset < 24)
        .then(|| u8::try_from(offset + 1).ok())
        .flatten()
}

/// A key that types `keysym`'s character, or [`Key::Other`] for keys that type nothing.
fn character(keysym: Keysym) -> Key {
    match keysym.key_char() {
        Some(character) if !character.is_control() => Key::Character(character.to_string()),
        _ => Key::Other,
    }
}

/// A key event from xkbcommon's interpretation of a key.
///
/// Compositors that repeat keys themselves send each repeat without the text xkbcommon gives a
/// press, so a repeat types the character of its keysym, which already reflects the modifiers.
pub(super) fn key_event(
    event: &keyboard::KeyEvent,
    pressed: bool,
    repeat: bool,
    modifiers: Modifiers,
) -> KeyEvent {
    KeyEvent {
        key: key(event.keysym),
        pressed,
        repeat,
        text: match &event.utf8 {
            _ if !pressed => None,
            None if repeat => event
                .keysym
                .key_char()
                .filter(|character| !character.is_control())
                .map(String::from),
            utf8 => utf8.clone(),
        },
        modifiers,
        code: Some(KeyCode(event.raw_code)),
    }
}

pub(super) const fn modifiers(modifiers: keyboard::Modifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        control: modifiers.ctrl,
        alt: modifiers.alt,
        logo: modifiers.logo,
    }
}

#[cfg(test)]
mod tests {
    use super::{Key, Keysym, Modifiers, key, key_event, keyboard};

    #[test]
    fn keysyms_map_to_named_keys_and_characters() {
        assert_eq!(key(Keysym::Return), Key::Enter);
        assert_eq!(key(Keysym::ISO_Left_Tab), Key::Tab);
        assert_eq!(key(Keysym::space), Key::Space);
        assert_eq!(key(Keysym::Page_Down), Key::PageDown);
        assert_eq!(key(Keysym::a), Key::Character("a".to_owned()));
        assert_eq!(key(Keysym::A), Key::Character("A".to_owned()));
        assert_eq!(key(Keysym::greater), Key::Character(">".to_owned()));
        assert_eq!(key(Keysym::F1), Key::F(1));
        assert_eq!(key(Keysym::F12), Key::F(12));
        assert_eq!(key(Keysym::Shift_L), Key::Shift);
        assert_eq!(key(Keysym::XF86_AudioMute), Key::VolumeMute);
        assert_eq!(key(Keysym::Hyper_L), Key::Other);
    }

    fn sctk_event(keysym: Keysym, utf8: Option<&str>) -> keyboard::KeyEvent {
        keyboard::KeyEvent {
            time: 0,
            raw_code: 0,
            keysym,
            utf8: utf8.map(str::to_owned),
        }
    }

    #[test]
    fn repeats_without_text_type_their_keysym() {
        let modifiers = Modifiers::default();
        let repeat = key_event(&sctk_event(Keysym::A, None), true, true, modifiers);
        assert_eq!(repeat.text.as_deref(), Some("A"));
        assert!(repeat.repeat);
        let backspace = key_event(&sctk_event(Keysym::BackSpace, None), true, true, modifiers);
        assert_eq!(backspace.text, None);
        let composing = key_event(
            &sctk_event(Keysym::dead_acute, None),
            true,
            false,
            modifiers,
        );
        assert_eq!(composing.text, None);
        let release = key_event(&sctk_event(Keysym::a, None), false, false, modifiers);
        assert_eq!(release.text, None);
    }
}

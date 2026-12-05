//! Turns xkbcommon key events into the crate's [`KeyEvent`].
use crate::event::{Key, KeyEvent, Modifiers};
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
        _ => match keysym.key_char() {
            Some(character) if !character.is_control() => Key::Character(character.to_string()),
            _ => Key::Other,
        },
    }
}

/// A key event from xkbcommon's interpretation of a key.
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
        text: if pressed { event.utf8.clone() } else { None },
        modifiers,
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
    use super::{Key, Keysym, key};

    #[test]
    fn keysyms_map_to_named_keys_and_characters() {
        assert_eq!(key(Keysym::Return), Key::Enter);
        assert_eq!(key(Keysym::ISO_Left_Tab), Key::Tab);
        assert_eq!(key(Keysym::space), Key::Space);
        assert_eq!(key(Keysym::Page_Down), Key::PageDown);
        assert_eq!(key(Keysym::a), Key::Character("a".to_owned()));
        assert_eq!(key(Keysym::A), Key::Character("A".to_owned()));
        assert_eq!(key(Keysym::greater), Key::Character(">".to_owned()));
        assert_eq!(key(Keysym::F1), Key::Other);
        assert_eq!(key(Keysym::Shift_L), Key::Other);
    }
}

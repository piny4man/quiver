//! Keyboard shortcuts, and the key filter text fields use so a shortcut
//! does not also type its letter.

use freya::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shortcut {
    NewSet,
    Search,
    Open,
    Save,
}

impl Shortcut {
    /// The shortcut `Ctrl` plus a letter makes, if any.
    pub fn of(event: &KeyboardEventData) -> Option<Self> {
        if !event.modifiers.contains(Modifiers::CONTROL) {
            return None;
        }
        let Key::Character(letter) = &event.key else {
            return None;
        };
        match letter.to_lowercase().as_str() {
            "n" => Some(Self::NewSet),
            "f" => Some(Self::Search),
            "o" => Some(Self::Open),
            "s" => Some(Self::Save),
            _ => None,
        }
    }

    /// How a tooltip writes the shortcut.
    pub fn hint(self) -> &'static str {
        match self {
            Self::NewSet => "Ctrl+N",
            Self::Search => "Ctrl+F",
            Self::Open => "Ctrl+O",
            Self::Save => "Ctrl+S",
        }
    }
}

/// `Esc`, which cancels or closes what is open.
pub fn is_escape(event: &KeyboardEventData) -> bool {
    event.key == Key::Named(NamedKey::Escape)
}

/// Pre-key handler for every text field: Freya's own, except that a
/// shortcut is left to the app instead of typing its letter.
pub fn field_keys(event: Event<KeyboardEventData>) -> bool {
    if Shortcut::of(&event).is_some() {
        return false;
    }
    match &event.key {
        Key::Named(NamedKey::Enter | NamedKey::Escape | NamedKey::Shift) => true,
        Key::Named(NamedKey::Tab) => false,
        _ => {
            event.stop_propagation();
            event.prevent_default();
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(letter: &str, modifiers: Modifiers) -> KeyboardEventData {
        KeyboardEventData::new(Key::Character(letter.into()), Code::Unidentified, modifiers)
    }

    #[test]
    fn ctrl_and_a_letter_make_a_shortcut_in_either_case() {
        assert_eq!(
            Shortcut::of(&key("n", Modifiers::CONTROL)),
            Some(Shortcut::NewSet)
        );
        assert_eq!(
            Shortcut::of(&key("S", Modifiers::CONTROL | Modifiers::SHIFT)),
            Some(Shortcut::Save)
        );
    }

    #[test]
    fn a_letter_alone_or_an_unused_chord_is_no_shortcut() {
        assert_eq!(Shortcut::of(&key("n", Modifiers::empty())), None);
        assert_eq!(Shortcut::of(&key("c", Modifiers::CONTROL)), None);
    }
}

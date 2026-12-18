//! Key presses as the app sees them, independent of the UI toolkit, plus the
//! small single-line text editing shared by the cell editor, the `/` search
//! line and the new-sheet name prompt.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Escape,
    Enter,
    Tab,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F2,
    Space,
    /// A character key, as printed on the key (lowercase for letters).
    Char(char),
    Other,
}

#[derive(Clone, PartialEq, Debug)]
pub struct KeyPress {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// The text this key types, if any (e.g. "A" for Shift+a, " " for Space).
    pub text: Option<String>,
}

#[cfg(test)]
impl KeyPress {
    pub fn new(key: Key) -> Self {
        Self {
            key,
            ctrl: false,
            shift: false,
            alt: false,
            text: None,
        }
    }

    /// A plain typed character, as from the keyboard without modifiers.
    pub fn typed(ch: char) -> Self {
        let key = if ch == ' ' {
            Key::Space
        } else {
            Key::Char(ch.to_ascii_lowercase())
        };
        Self {
            shift: ch.is_uppercase(),
            text: Some(ch.to_string()),
            ..Self::new(key)
        }
    }

    pub fn ctrl(key: Key) -> Self {
        Self {
            ctrl: true,
            ..Self::new(key)
        }
    }
}

impl KeyPress {
    /// Is this exactly `key` with no modifiers?
    pub fn is(&self, key: Key) -> bool {
        self.key == key && !self.ctrl && !self.shift && !self.alt
    }

    /// Is this Ctrl + `ch` (Shift as given)?
    pub fn is_ctrl(&self, ch: char, shift: bool) -> bool {
        self.key == Key::Char(ch) && self.ctrl && self.shift == shift && !self.alt
    }

    /// The text to insert, for typing (not for shortcuts).
    pub fn typed_text(&self) -> Option<&str> {
        if self.ctrl || self.alt {
            return None;
        }
        self.text
            .as_deref()
            .filter(|t| !t.chars().any(char::is_control))
    }
}

/// A single line of text with a cursor (a byte offset on a char boundary).
#[derive(Clone, Default, Debug)]
pub struct Field {
    pub text: String,
    pub cursor: usize,
    /// Ctrl+A: the whole text is selected (typing replaces it).
    pub all_selected: bool,
}

impl Field {
    pub fn new(text: String) -> Self {
        let cursor = text.len();
        Self {
            text,
            cursor,
            all_selected: false,
        }
    }

    fn clamp(&mut self) {
        self.all_selected &= !self.text.is_empty();
        self.cursor = self.cursor.min(self.text.len());
        while !self.text.is_char_boundary(self.cursor) {
            self.cursor -= 1;
        }
    }

    fn prev(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    /// Start of the word before the cursor (Ctrl+Backspace / Ctrl+w).
    fn word_start(&self) -> usize {
        let before = &self.text[..self.cursor];
        let trimmed = before.trim_end();
        trimmed
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8())
    }

    pub fn insert(&mut self, s: &str) {
        self.clamp();
        if self.all_selected {
            self.clear();
        }
        // Cells are one line: newlines from a paste become spaces.
        let s = s.replace(['\n', '\r'], " ");
        self.text.insert_str(self.cursor, &s);
        self.cursor += s.len();
    }

    /// Empty the field.
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.all_selected = false;
    }

    /// The selected text, if any (for copy and cut).
    pub fn selection(&self) -> Option<&str> {
        self.all_selected.then_some(self.text.as_str())
    }

    /// Apply an editing key. Returns whether the key was used.
    pub fn key(&mut self, k: &KeyPress) -> bool {
        self.clamp();
        if std::mem::take(&mut self.all_selected) {
            // With everything selected, moving drops the selection, deleting
            // clears it, and typing replaces it.
            match k.key {
                Key::Left | Key::Home => self.cursor = 0,
                Key::Right | Key::End => self.cursor = self.text.len(),
                Key::Backspace | Key::Delete => self.clear(),
                Key::Char('w' | 'u') if k.ctrl => self.clear(),
                _ => match k.typed_text() {
                    Some(t) => {
                        self.clear();
                        self.insert(t);
                    }
                    None => return self.key(k),
                },
            }
            return true;
        }
        let word = k.ctrl || k.alt;
        match k.key {
            Key::Left if word => self.cursor = self.word_start(),
            Key::Left => self.cursor = self.prev(),
            Key::Right => self.cursor = self.next(),
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = self.text.len(),
            Key::Char('a') if k.ctrl => {
                self.cursor = self.text.len();
                self.all_selected = !self.text.is_empty();
            }
            Key::Char('e') if k.ctrl => self.cursor = self.text.len(),
            Key::Backspace if word => {
                let start = self.word_start();
                self.text.replace_range(start..self.cursor, "");
                self.cursor = start;
            }
            Key::Char('w') if k.ctrl => {
                let start = self.word_start();
                self.text.replace_range(start..self.cursor, "");
                self.cursor = start;
            }
            Key::Char('u') if k.ctrl => {
                self.text.replace_range(..self.cursor, "");
                self.cursor = 0;
            }
            Key::Backspace => {
                let start = self.prev();
                self.text.replace_range(start..self.cursor, "");
                self.cursor = start;
            }
            Key::Delete => {
                let end = self.next();
                self.text.replace_range(self.cursor..end, "");
            }
            _ => match k.typed_text() {
                Some(t) => self.insert(t),
                None => return false,
            },
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(f: &mut Field, s: &str) {
        for ch in s.chars() {
            f.key(&KeyPress::typed(ch));
        }
    }

    #[test]
    fn typing_moving_and_deleting() {
        let mut f = Field::default();
        typed(&mut f, "héllo world");
        f.key(&KeyPress::new(Key::Left));
        f.key(&KeyPress::new(Key::Backspace));
        assert_eq!(f.text, "héllo word");
        f.key(&KeyPress::new(Key::Home));
        f.key(&KeyPress::new(Key::Right));
        f.key(&KeyPress::new(Key::Delete));
        assert_eq!(f.text, "hllo word");
        f.key(&KeyPress::new(Key::End));
        f.key(&KeyPress::ctrl(Key::Backspace));
        assert_eq!(f.text, "hllo ");
        f.insert("a\nb");
        assert_eq!(f.text, "hllo a b");
    }

    #[test]
    fn ctrl_a_selects_all_for_replacing_or_deleting() {
        let mut f = Field::new("Kid A".into());
        f.key(&KeyPress::ctrl(Key::Char('a')));
        assert_eq!(f.selection(), Some("Kid A"));
        typed(&mut f, "Amnesiac");
        assert_eq!(f.text, "Amnesiac");
        assert_eq!(f.selection(), None);

        f.key(&KeyPress::ctrl(Key::Char('a')));
        f.key(&KeyPress::new(Key::Backspace));
        assert_eq!(f.text, "");

        // Moving drops the selection; Home still goes to the start.
        let mut f = Field::new("OK Computer".into());
        f.key(&KeyPress::ctrl(Key::Char('a')));
        f.key(&KeyPress::new(Key::Home));
        assert_eq!((f.cursor, f.selection()), (0, None));
        typed(&mut f, "x");
        assert_eq!(f.text, "xOK Computer");

        // A paste replaces it too.
        f.key(&KeyPress::ctrl(Key::Char('a')));
        f.insert("Untrue");
        assert_eq!(f.text, "Untrue");
    }

    #[test]
    fn shortcuts_are_not_typed() {
        let mut f = Field::default();
        let mut k = KeyPress::typed('s');
        k.ctrl = true;
        assert!(!f.key(&k));
        assert_eq!(f.text, "");
    }
}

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
}

impl Field {
    pub fn new(text: String) -> Self {
        let cursor = text.len();
        Self { text, cursor }
    }

    fn clamp(&mut self) {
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
        // Cells are one line: newlines from a paste become spaces.
        let s = s.replace(['\n', '\r'], " ");
        self.text.insert_str(self.cursor, &s);
        self.cursor += s.len();
    }

    /// Apply an editing key. Returns whether the key was used.
    pub fn key(&mut self, k: &KeyPress) -> bool {
        self.clamp();
        let word = k.ctrl || k.alt;
        match k.key {
            Key::Left if word => self.cursor = self.word_start(),
            Key::Left => self.cursor = self.prev(),
            Key::Right => self.cursor = self.next(),
            Key::Home => self.cursor = 0,
            Key::End => self.cursor = self.text.len(),
            Key::Char('a') if k.ctrl => self.cursor = 0, // like a shell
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
    fn shortcuts_are_not_typed() {
        let mut f = Field::default();
        let mut k = KeyPress::typed('s');
        k.ctrl = true;
        assert!(!f.key(&k));
        assert_eq!(f.text, "");
    }
}

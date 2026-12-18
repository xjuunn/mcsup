use crossterm::event::{KeyCode, KeyModifiers};

use super::edit::LineEdit;
use super::keys::Chord;

#[derive(Debug, Clone, Default)]
pub(crate) struct Filter {
    input: LineEdit,
    focused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilterOutcome {
    NotHandled,
    Handled,
    Changed,
    Confirmed,
    Cancelled,
}

impl Filter {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn text(&self) -> &str {
        self.input.text()
    }

    pub(crate) fn cursor(&self) -> usize {
        self.input.cursor()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.input.is_empty()
    }

    pub(crate) fn focused(&self) -> bool {
        self.focused
    }

    pub(crate) fn focus(&mut self) {
        self.focused = true;
    }

    pub(crate) fn blur(&mut self) {
        self.focused = false;
    }

    pub(crate) fn clear(&mut self) {
        self.input.clear();
    }

    pub(crate) fn reset(&mut self) {
        self.input.clear();
        self.focused = false;
    }

    #[cfg(test)]
    pub(crate) fn set_text(&mut self, text: impl Into<String>) {
        self.input = LineEdit::from_text(text);
    }

    pub(crate) fn handle_focused(&mut self, chord: Chord) -> FilterOutcome {
        if !self.focused {
            return FilterOutcome::NotHandled;
        }
        match chord.code {
            KeyCode::Esc => {
                self.input.clear();
                self.focused = false;
                FilterOutcome::Cancelled
            }
            KeyCode::Enter => {
                self.focused = false;
                FilterOutcome::Confirmed
            }
            KeyCode::Left => {
                self.input.move_left();
                FilterOutcome::Handled
            }
            KeyCode::Right => {
                self.input.move_right();
                FilterOutcome::Handled
            }
            KeyCode::Home => {
                self.input.move_home();
                FilterOutcome::Handled
            }
            KeyCode::End => {
                self.input.move_end();
                FilterOutcome::Handled
            }
            KeyCode::Backspace => {
                self.input.backspace();
                FilterOutcome::Changed
            }
            KeyCode::Delete => {
                self.input.delete();
                FilterOutcome::Changed
            }
            KeyCode::Char(c) if !chord.mods.contains(KeyModifiers::CONTROL) => {
                self.input.insert_char(c);
                FilterOutcome::Changed
            }
            _ => FilterOutcome::NotHandled,
        }
    }

    pub(crate) fn normalize(query: &str) -> String {
        query.trim().to_lowercase()
    }

    pub(crate) fn needle_lower(&self) -> String {
        Self::normalize(self.text())
    }

    pub(crate) fn matches_lower(needle_lower: &str, fields: &[&str]) -> bool {
        needle_lower.is_empty()
            || fields
                .iter()
                .any(|field| field.to_lowercase().contains(needle_lower))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(code: KeyCode) -> Chord {
        Chord {
            code,
            mods: KeyModifiers::NONE,
        }
    }

    #[test]
    fn focus_only_edits_after_explicit_focus() {
        let mut f = Filter::new();
        assert!(!f.focused());
        assert_eq!(
            f.handle_focused(chord(KeyCode::Char('j'))),
            FilterOutcome::NotHandled
        );
        assert!(f.is_empty());
        f.focus();
        assert!(f.focused());
        assert_eq!(
            f.handle_focused(chord(KeyCode::Char('j'))),
            FilterOutcome::Changed
        );
        assert_eq!(f.text(), "j");
    }

    #[test]
    fn enter_confirms_and_keeps_text_esc_clears_and_blurs() {
        let mut f = Filter::new();
        f.focus();
        f.handle_focused(chord(KeyCode::Char('a')));
        assert_eq!(
            f.handle_focused(chord(KeyCode::Enter)),
            FilterOutcome::Confirmed
        );
        assert!(!f.focused());
        assert_eq!(f.text(), "a");
        f.focus();
        assert_eq!(
            f.handle_focused(chord(KeyCode::Esc)),
            FilterOutcome::Cancelled
        );
        assert!(!f.focused());
        assert!(f.is_empty());
    }

    #[test]
    fn editing_and_cursor_movement() {
        let mut f = Filter::new();
        f.focus();
        for c in "abc".chars() {
            f.handle_focused(chord(KeyCode::Char(c)));
        }
        assert_eq!(
            f.handle_focused(chord(KeyCode::Left)),
            FilterOutcome::Handled
        );
        f.handle_focused(chord(KeyCode::Char('x')));
        assert_eq!(f.text(), "abxc");
        assert_eq!(f.cursor(), 3);
        f.handle_focused(chord(KeyCode::Home));
        assert_eq!(f.cursor(), 0);
        f.handle_focused(chord(KeyCode::Delete));
        assert_eq!(f.text(), "bxc");
        f.handle_focused(chord(KeyCode::End));
        f.handle_focused(chord(KeyCode::Backspace));
        assert_eq!(f.text(), "bx");
    }

    #[test]
    fn navigation_keys_are_left_to_parent() {
        let mut f = Filter::new();
        f.focus();
        for code in [KeyCode::Up, KeyCode::Down, KeyCode::Tab, KeyCode::BackTab] {
            assert_eq!(f.handle_focused(chord(code)), FilterOutcome::NotHandled);
        }
        assert!(f.is_empty());
    }

    #[test]
    fn matching_is_trimmed_case_insensitive_and_multi_field() {
        let mut f = Filter::new();
        f.set_text("  ONLINE ");
        assert_eq!(f.needle_lower(), "online");
        assert!(Filter::matches_lower(
            &f.needle_lower(),
            &["server-name", "ONLINE-MODE"]
        ));
        assert!(!Filter::matches_lower(
            &f.needle_lower(),
            &["motd", "hello"]
        ));
        assert!(Filter::matches_lower("", &["anything"]));
    }

    #[test]
    fn reset_clears_and_blurs() {
        let mut f = Filter::new();
        f.set_text("abc");
        f.focus();
        f.reset();
        assert!(f.is_empty());
        assert!(!f.focused());
    }
}

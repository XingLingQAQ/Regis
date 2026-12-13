use crate::ui::{TextFocus, UiState};
#[cfg(windows)]
#[path = "text_input_paint.rs"]
mod paint;

#[derive(Clone, Debug, Default)]
pub struct TextViewport {
    focus: std::cell::Cell<Option<TextFocus>>,
    offset: std::cell::Cell<crate::Point>,
}
impl TextViewport {
    pub fn for_focus(&self, focus: TextFocus) -> &std::cell::Cell<crate::Point> {
        if self.focus.replace(Some(focus)) != Some(focus) {
            self.offset.set(crate::Point::default());
        }
        &self.offset
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextSelection {
    pub anchor: usize,
    pub caret: usize,
}

impl TextSelection {
    pub fn place(&mut self, position: usize, extend: bool) {
        self.caret = position;
        if !extend {
            self.anchor = position;
        }
    }
    pub fn word(&mut self, text: &str, right: bool, extend: bool) {
        *self = self.constrained(text);
        let mut position = self.caret;
        if right {
            let mut chars = text[position..].char_indices().peekable();
            if let Some(&(_, first)) = chars.peek() {
                let class = word_class(first);
                while let Some(&(i, ch)) = chars.peek() {
                    if word_class(ch) != class {
                        break;
                    }
                    position = self.caret + i + ch.len_utf8();
                    chars.next();
                }
                while let Some(&(i, ch)) = chars.peek() {
                    if !ch.is_whitespace() {
                        break;
                    }
                    position = self.caret + i + ch.len_utf8();
                    chars.next();
                }
            }
        } else {
            let mut chars = text[..position].char_indices().rev().peekable();
            while let Some(&(i, ch)) = chars.peek() {
                if !ch.is_whitespace() {
                    break;
                }
                position = i;
                chars.next();
            }
            if let Some(&(_, first)) = chars.peek() {
                let class = word_class(first);
                while let Some(&(i, ch)) = chars.peek() {
                    if word_class(ch) != class {
                        break;
                    }
                    position = i;
                    chars.next();
                }
            }
        }
        self.place(position, extend);
    }
    pub fn select_word(&mut self, text: &str, at: usize) {
        if text.is_empty() {
            self.place(0, false);
            return;
        }
        let at = text.floor_char_boundary(at.min(text.len()));
        let at = if at == text.len() {
            text.char_indices().next_back().expect("nonempty text").0
        } else {
            at
        };
        let class = word_class(text[at..].chars().next().expect("character boundary"));
        self.anchor = text[..at]
            .char_indices()
            .rev()
            .take_while(|(_, c)| word_class(*c) == class)
            .last()
            .map_or(at, |(i, _)| i);
        self.caret = at
            + text[at..]
                .chars()
                .take_while(|c| word_class(*c) == class)
                .map(char::len_utf8)
                .sum::<usize>();
    }
    pub fn backspace_word(&mut self, text: &mut String) {
        if self.anchor == self.caret {
            self.word(text, false, true);
        }
        self.replace(text, "");
    }

    pub fn all(&mut self, text: &str) {
        self.anchor = 0;
        self.caret = text.len();
    }
    pub fn end(&mut self, text: &str) {
        self.anchor = text.len();
        self.caret = text.len();
    }
    pub fn range(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }
    pub fn constrained(&self, text: &str) -> Self {
        Self {
            anchor: text.floor_char_boundary(self.anchor.min(text.len())),
            caret: text.floor_char_boundary(self.caret.min(text.len())),
        }
    }
    pub fn replace(&mut self, text: &mut String, inserted: &str) {
        *self = self.constrained(text);
        let range = self.range();
        let start = range.start;
        text.replace_range(range, inserted);
        self.caret = start + inserted.len();
        self.anchor = self.caret;
    }
    pub fn backspace(&mut self, text: &mut String) {
        *self = self.constrained(text);
        if self.anchor == self.caret && self.caret > 0 {
            self.anchor = text[..self.caret]
                .char_indices()
                .next_back()
                .expect("preceding character")
                .0;
        }
        self.replace(text, "");
    }
    pub fn delete(&mut self, text: &mut String) {
        *self = self.constrained(text);
        if self.anchor == self.caret && self.caret < text.len() {
            self.anchor += text[self.caret..]
                .chars()
                .next()
                .expect("following character")
                .len_utf8();
        }
        self.replace(text, "");
    }
    pub fn step(&mut self, text: &str, right: bool, shift: bool) {
        *self = self.constrained(text);
        self.caret = if !shift && self.anchor != self.caret {
            if right {
                self.range().end
            } else {
                self.range().start
            }
        } else if right {
            self.caret + text[self.caret..].chars().next().map_or(0, char::len_utf8)
        } else {
            text[..self.caret]
                .char_indices()
                .next_back()
                .map_or(0, |(i, _)| i)
        };
        if !shift {
            self.anchor = self.caret;
        }
    }
}

fn word_class(ch: char) -> u8 {
    if ch.is_whitespace() {
        0
    } else if ch.is_alphanumeric() || ch == '_' {
        1
    } else {
        2
    }
}

#[cfg(windows)]
pub fn font(focus: TextFocus) -> super::painter::FontStyle {
    use super::painter::FontStyle;
    match focus {
        TextFocus::TreeFilter
        | TextFocus::ValueFilter
        | TextFocus::Mcp
        | TextFocus::AppSearch
        | TextFocus::AppResultFilter => FontStyle::Sans(13.0),
        TextFocus::Search => FontStyle::Sans(15.0),
        TextFocus::Address => FontStyle::Mono(11.5),
        _ => FontStyle::Mono(12.0),
    }
}
#[cfg(windows)]
pub fn text_rect(rect: crate::Rect, focus: TextFocus) -> crate::Rect {
    let pad = match focus {
        TextFocus::Search => 32.0,
        TextFocus::TreeFilter
        | TextFocus::ValueFilter
        | TextFocus::AppSearch
        | TextFocus::AppResultFilter => 25.0,
        _ => 10.0,
    };
    let trailing = if focus == TextFocus::Search {
        32.0
    } else {
        10.0
    };
    rect.inset(crate::Insets::new(pad, 4.0, trailing, 4.0))
}
#[cfg(windows)]
pub fn multiline(focus: TextFocus) -> bool {
    matches!(
        focus,
        TextFocus::Inspector(crate::ui::InspectorField::Text | crate::ui::InspectorField::Binary)
            | TextFocus::Mcp
            | TextFocus::NewValueData
    )
}
#[cfg(windows)]
#[derive(Default)]
pub(crate) struct TextHistory {
    focus: Option<TextFocus>,
    text: String,
    undo: Vec<(String, TextSelection)>,
    redo: Vec<(String, TextSelection)>,
}

#[cfg(windows)]
impl TextHistory {
    pub fn edit(
        &mut self,
        state: &mut UiState,
        edit: impl FnOnce(&mut TextSelection, &mut String),
    ) {
        if !state.text_editable() {
            return;
        }
        let focus = state.text_focus.expect("editable input");
        let mut text = state.focused_text().expect("editable text").to_owned();
        state.text_selection = state.text_selection.constrained(&text);
        let before = (text.clone(), state.text_selection.clone());
        edit(&mut state.text_selection, &mut text);
        self.record(focus, before, &text);
        state.set_focused_text(text);
        state.motion.caret.reset(true, state.motion.frame);
    }

    pub fn key(
        &mut self,
        state: &mut UiState,
        key: u32,
        control: bool,
        shift: bool,
    ) -> Option<crate::ui::UiCommand> {
        use crate::ui::UiCommand;
        state.motion.caret.reset(true, state.motion.frame);
        let text = state.focused_text()?.to_owned();
        state.text_selection = state.text_selection.constrained(&text);
        if control {
            match key {
                8 => self.edit(state, |s, t| s.backspace_word(t)),
                0x25 | 0x27 => state.text_selection.word(&text, key == 0x27, shift),
                0x24 | 0x23 => state
                    .text_selection
                    .place(if key == 0x24 { 0 } else { text.len() }, shift),
                0x41 => state.text_selection.all(&text),
                0x43 | 0x58 => {
                    let range = state.text_selection.range();
                    if !range.is_empty() {
                        let selected = text[range].to_owned();
                        if key == 0x58 {
                            self.edit(state, |s, t| s.replace(t, ""));
                        }
                        return Some(UiCommand::CopyText(selected));
                    }
                }
                0x5A | 0x59 if state.text_editable() => {
                    let current = (text, state.text_selection.clone());
                    if let Some((text, selection)) = self.restore(
                        state.text_focus.expect("focused input"),
                        current,
                        key == 0x59,
                    ) {
                        state.set_focused_text(text);
                        state.text_selection = selection;
                    }
                }
                0x56 if state.text_editable() => {
                    return Some(UiCommand::PasteText(
                        state.text_focus.expect("focused input"),
                    ));
                }
                _ => {}
            }
        } else {
            match key {
                8 => self.edit(state, |s, t| s.backspace(t)),
                0x2E => self.edit(state, |s, t| s.delete(t)),
                0x25 | 0x27 => state.text_selection.step(&text, key == 0x27, shift),
                0x23 | 0x24 | 0x26 | 0x28 if state.text_focus.is_some_and(multiline) => {
                    let caret = state.text_selection.caret;
                    let start = text[..caret].rfind('\n').map_or(0, |i| i + 1);
                    let end = text[caret..].find('\n').map_or(text.len(), |i| caret + i);
                    let column = text[start..caret].chars().count();
                    let in_line = |line: usize| {
                        let target = text[line..]
                            .split('\n')
                            .next()
                            .unwrap_or_default()
                            .trim_end_matches('\r');
                        line + target
                            .char_indices()
                            .nth(column)
                            .map_or(target.len(), |(i, _)| i)
                    };
                    let next = match key {
                        0x24 => start,
                        0x23 => start + text[start..end].trim_end_matches('\r').len(),
                        0x26 if start > 0 => {
                            in_line(text[..start - 1].rfind('\n').map_or(0, |i| i + 1))
                        }
                        0x28 if end < text.len() => in_line(end + 1),
                        _ => caret,
                    };
                    state.text_selection.place(next, shift);
                }
                0x24 | 0x23 => state
                    .text_selection
                    .place(if key == 0x24 { 0 } else { text.len() }, shift),
                _ => {}
            }
        }
        None
    }

    fn sync(&mut self, focus: TextFocus, text: &str) {
        if self.focus != Some(focus) || self.text != text {
            self.focus = Some(focus);
            self.text = text.into();
            self.undo.clear();
            self.redo.clear();
        }
    }

    pub fn record(&mut self, focus: TextFocus, before: (String, TextSelection), after: &str) {
        self.sync(focus, &before.0);
        if before.0 != after {
            self.undo.push(before);
            self.redo.clear();
            self.text = after.into();
        }
    }

    pub fn can_undo(&self, focus: TextFocus, text: &str) -> bool {
        self.focus == Some(focus) && self.text == text && !self.undo.is_empty()
    }

    pub fn can_redo(&self, focus: TextFocus, text: &str) -> bool {
        self.focus == Some(focus) && self.text == text && !self.redo.is_empty()
    }

    pub fn restore(
        &mut self,
        focus: TextFocus,
        current: (String, TextSelection),
        redo: bool,
    ) -> Option<(String, TextSelection)> {
        self.sync(focus, &current.0);
        let (source, target) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let restored = source.pop()?;
        target.push(current);
        self.text.clone_from(&restored.0);
        Some(restored)
    }
}

impl UiState {
    pub fn text_editable(&self) -> bool {
        match self.text_focus {
            Some(TextFocus::Inspector(_)) => {
                !self.read_only_lock && self.inspector_draft.as_ref().is_some_and(|d| !d.submitting)
            }
            Some(TextFocus::Mcp) => !self.mcp_submitting,
            Some(TextFocus::NewName | TextFocus::NewValueName | TextFocus::NewValueData) => {
                !self.read_only_lock && !self.form_submitting
            }
            Some(_) => true,
            None => false,
        }
    }
    pub fn focused_text(&self) -> Option<&str> {
        Some(match self.text_focus? {
            TextFocus::Address => &self.address_input,
            TextFocus::Command => &self.command_query,
            TextFocus::TreeFilter => &self.tree_filter,
            TextFocus::ValueFilter => &self.value_filter,
            TextFocus::Search => &self.search.query,
            TextFocus::Mcp => &self.mcp_input,
            TextFocus::NewName => &self.new_name,
            TextFocus::NewValueName => &self.new_value_name,
            TextFocus::NewValueData => &self.new_value_data,
            TextFocus::ConfirmName => &self.confirm_name,
            TextFocus::AppSearch => &self.app_filter.app_query,
            TextFocus::AppResultFilter => &self.app_filter.result_query,
            TextFocus::ReplaceFind => &self.find_replace.find,
            TextFocus::ReplaceWith => &self.find_replace.replace,
            TextFocus::Inspector(field) => self.inspector_draft.as_ref()?.buffer(field),
        })
    }
    pub fn set_focused_text(&mut self, text: String) {
        if !self.text_editable() {
            return;
        }
        match self.text_focus {
            Some(TextFocus::Address) => self.address_input = text,
            Some(TextFocus::Command) => {
                self.command_query = text;
                self.command_selected = 0;
                self.overlay_scroll = 0.0;
            }
            Some(TextFocus::ConfirmName) => self.confirm_name = text,
            Some(TextFocus::TreeFilter) => {
                self.tree_filter = text;
                self.tree_scroll = 0.0;
            }
            Some(TextFocus::ValueFilter) => {
                self.value_filter = text;
                self.values_scroll = 0.0;
            }
            Some(TextFocus::AppSearch) => {
                self.app_filter.app_query = text;
                self.app_filter.apps_scroll = 0.0;
            }
            Some(TextFocus::AppResultFilter) => {
                self.app_filter.result_query = text;
                self.app_filter.results_scroll = 0.0;
            }
            Some(TextFocus::Search) => {
                if self.search.query != text {
                    self.invalidate_search_results();
                    self.search.query = text;
                }
            }
            Some(TextFocus::Mcp) => self.mcp_input = text,
            Some(TextFocus::NewName) => {
                self.new_name = text;
                self.form_error = None;
            }
            Some(TextFocus::NewValueName) => {
                self.new_value_name = text;
                self.form_error = None;
            }
            Some(TextFocus::NewValueData) => {
                self.new_value_data = text;
                self.form_error = None;
            }
            Some(TextFocus::ReplaceFind) => {
                self.find_replace.find = text;
                self.find_replace.error = None;
            }
            Some(TextFocus::ReplaceWith) => {
                self.find_replace.replace = text;
                self.find_replace.error = None;
            }
            Some(TextFocus::Inspector(field)) => {
                let draft = self
                    .inspector_draft
                    .as_mut()
                    .expect("focused inspector draft");
                draft.edit(field, text);
                draft.update_environment(&self.environment);
            }
            None => {}
        }
        if let Some(text) = self.focused_text() {
            self.text_selection = self.text_selection.constrained(text);
        }
    }
}

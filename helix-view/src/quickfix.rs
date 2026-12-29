//! State of the quickfix list: a list of locations displayed in an editable buffer.
//!
//! Each line of the buffer is rendered as `path:line:column: text`. The part before the text (the
//! "key") identifies the entry and can't be edited, see [`ProtectedLocations`]. Lines can be
//! deleted and reordered, and their text can be edited freely.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use helix_core::{
    line_ending::line_end_char_index, Assoc, Change, Range, Rope, RopeSlice, Selection, Transaction,
};

use crate::{DocumentId, ViewId};

pub const QUICKFIX_BUFFER_NAME: &str = "[quickfix]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickfixEntry {
    pub path: PathBuf,
    /// 0-indexed line.
    pub line: usize,
    /// 0-indexed char offset within the line.
    pub column: usize,
    /// Content of the line in the file, without its line ending.
    pub source: Option<String>,
    /// Text to show instead of the source line. Entries with a message can't be written back.
    pub message: Option<String>,
}

impl QuickfixEntry {
    pub fn text(&self) -> &str {
        self.message
            .as_deref()
            .or(self.source.as_deref())
            .unwrap_or_default()
    }

    /// The source line, if that is what is displayed for this entry.
    pub fn editable_source(&self) -> Option<&str> {
        match self.message {
            Some(_) => None,
            None => self.source.as_deref(),
        }
    }

    pub fn key(&self) -> String {
        let path = helix_stdx::path::get_relative_path(&self.path);
        format!("{}:{}:{}:", path.display(), self.line + 1, self.column + 1)
    }

    /// Find the line this entry refers to in the current `text` of its file, which might have
    /// changed since the entry was created. Prefers the closest line with the same content.
    pub fn locate(&self, text: RopeSlice) -> usize {
        let last_line = text.len_lines().saturating_sub(1);
        let source = match self.source.as_deref() {
            Some(source) if !source.trim().is_empty() => source,
            _ => return self.line.min(last_line),
        };
        if self.line <= last_line && line_content(text, self.line) == source {
            return self.line;
        }
        matching_lines(text, source)
            .min_by_key(|line| line.abs_diff(self.line))
            .unwrap_or_else(|| self.line.min(last_line))
    }

    /// Like [`Self::locate`] but only returns a line whose content is unchanged and which can't be
    /// confused with another one.
    pub fn locate_exact(&self, text: RopeSlice) -> Option<usize> {
        let source = self.source.as_deref()?;
        if self.line < text.len_lines() && line_content(text, self.line) == source {
            return Some(self.line);
        }
        let mut lines = matching_lines(text, source);
        lines.next().filter(|_| lines.next().is_none())
    }
}

/// The content of a line without its line ending.
pub fn line_content(text: RopeSlice<'_>, line: usize) -> RopeSlice<'_> {
    text.slice(text.line_to_char(line)..line_end_char_index(&text, line))
}

fn matching_lines<'a>(text: RopeSlice<'a>, source: &'a str) -> impl Iterator<Item = usize> + 'a {
    (0..text.len_lines()).filter(move |&line| line_content(text, line) == source)
}

/// Split a line of the quickfix buffer into the key of its entry and its text.
pub fn parse_line(line: &str) -> Option<(&str, &str)> {
    fn number(text: &str) -> Option<&str> {
        let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
        (rest.len() < text.len()).then_some(rest)?.strip_prefix(':')
    }

    line.match_indices(':').find_map(|(idx, _)| {
        let rest = number(&line[idx + 1..]).and_then(number)?;
        let key = &line[..line.len() - rest.len()];
        Some((key, rest.strip_prefix(' ').unwrap_or(rest)))
    })
}

/// The char index at which the editable text of a line in the quickfix buffer starts. `None` if
/// the line doesn't start with a location.
pub fn content_start(text: RopeSlice, line: usize) -> Option<usize> {
    let content = line_content(text, line).to_string();
    let (_, rest) = parse_line(&content)?;
    let prefix = &content[..content.len() - rest.len()];
    Some(text.line_to_char(line) + prefix.chars().count())
}

/// Shrink ranges which start in the location of a line and end in the text of the same line to
/// the text, so that changing a whole line keeps its location.
pub fn select_content(text: RopeSlice, selection: Selection) -> Selection {
    selection.transform(|range| {
        let line = text.char_to_line(range.from());
        let Some(start) = content_start(text, line) else {
            return range;
        };
        let end = line_end_char_index(&text, line);
        let next_line = text.line_to_char((line + 1).min(text.len_lines()));
        if range.from() < start && range.to() > start.min(end - 1) && range.to() <= next_line {
            Range::new(start, range.to().min(end)).with_direction(range.direction())
        } else {
            range
        }
    })
}

/// Restricts edits of the quickfix buffer to the text after the locations. Whole lines can still
/// be removed, moved and copied.
#[derive(Debug)]
pub struct ProtectedLocations {
    keys: HashSet<String>,
    /// Whether an edit was rejected since this was last reset.
    pub edit_rejected: bool,
}

impl ProtectedLocations {
    pub fn new(keys: impl IntoIterator<Item = String>) -> Self {
        Self {
            keys: keys.into_iter().collect(),
            edit_rejected: false,
        }
    }

    /// Remove changes which aren't allowed. Returns `None` if all of them are.
    pub fn restrict(&mut self, text: &Rope, transaction: &Transaction) -> Option<Transaction> {
        let mut is_unchanged = true;
        let mut allowed = Vec::new();
        for change in transaction.changes_iter() {
            let restricted = self.restrict_change(text.slice(..), &change);
            is_unchanged &= restricted.as_ref() == Some(&change);
            self.edit_rejected |= restricted.is_none();
            allowed.extend(restricted);
        }
        // The selection of the transaction doesn't fit to the remaining changes.
        (!is_unchanged).then(|| Transaction::change(text, allowed.into_iter()))
    }

    fn restrict_change(&self, text: RopeSlice, change: &Change) -> Option<Change> {
        let (from, to, insert) = change;
        let (from, to) = (*from, *to);
        let insert = insert.as_deref().unwrap_or_default();

        let line = text.char_to_line(from);
        if from == text.line_to_char(line) && self.replaces_lines(text, to, insert) {
            return Some(change.clone());
        }

        let start = content_start(text, line)?;
        if to > line_end_char_index(&text, line) || insert.contains(['\n', '\r']) {
            return None;
        }
        if from >= start {
            Some(change.clone())
        } else if to > start && insert.is_empty() {
            // Only delete the part after the location.
            Some((start, to, None))
        } else {
            None
        }
    }

    /// Whether replacing the text from the start of a line up to `to` by `insert` results in
    /// complete lines with known locations.
    fn replaces_lines(&self, text: RopeSlice, to: usize, insert: &str) -> bool {
        let line = text.char_to_line(to);
        let at_line_start = text.line_to_char(line) == to;
        if insert.is_empty() {
            return at_line_start;
        }
        let has_known_location = |line: &str| {
            parse_line(line.trim_end_matches('\r')).is_some_and(|(key, _)| self.keys.contains(key))
        };
        match insert.strip_suffix('\n') {
            Some(lines) => at_line_start && lines.split('\n').all(has_known_location),
            None => {
                !at_line_start
                    && line_end_char_index(&text, line) == to
                    && insert.split('\n').all(has_known_location)
            }
        }
    }
}

/// Keep cursors off the empty line after the last entry. Cursors which would move there from the
/// last entry stay where they were in the `previous` selection.
pub fn clamp_selection(
    text: RopeSlice,
    selection: Selection,
    previous: Option<&Selection>,
) -> Selection {
    let len = text.len_chars();
    let is_past_end = |range: &Range| range.cursor(text) >= len;
    if len == 0
        || text.line_to_char(text.char_to_line(len)) != len
        || !selection.ranges().iter().any(is_past_end)
    {
        return selection;
    }
    let last_line = text.char_to_line(len - 1);
    let previous = previous.filter(|previous| previous.len() == selection.len());
    let mut idx = 0;
    selection.transform(|range| {
        let previous = previous.map(|previous| previous.ranges()[idx]);
        idx += 1;
        if !is_past_end(&range) {
            return range;
        }
        previous
            .filter(|range| range.to() <= len && range.cursor_line(text) == last_line)
            .filter(|range| !is_past_end(range))
            .unwrap_or_else(|| Range::point(text.line_to_char(last_line)))
    })
}

/// Positions in a document that were changed by an operation, for example by renaming a symbol.
#[derive(Debug, Default)]
pub struct EditedPositions {
    /// Changes from before the operation that should be kept in the quickfix list.
    pub earlier: Vec<usize>,
    pub new: Vec<usize>,
}

impl EditedPositions {
    /// Add the changes of a transaction, and update the existing positions accordingly.
    pub fn record(&mut self, transaction: &Transaction) {
        for pos in self.earlier.iter_mut().chain(&mut self.new) {
            *pos = transaction.changes().map_pos(*pos, Assoc::Before);
        }
        let mut offset = 0isize;
        for (from, to, insert) in transaction.changes_iter() {
            let insert = insert.as_deref().unwrap_or_default();
            // If new lines are inserted point to the first one instead of the line before.
            let line_endings = insert
                .chars()
                .take_while(|char| matches!(char, '\n' | '\r'))
                .count();
            let len = insert.chars().count();
            let start = from.saturating_add_signed(offset);
            self.new
                .push(start + if line_endings < len { line_endings } else { 0 });
            offset += len as isize - (to - from) as isize;
        }
    }
}

#[derive(Debug)]
pub struct Quickfix {
    pub doc_id: DocumentId,
    pub entries: HashMap<String, QuickfixEntry>,
    /// Key of the entry that was jumped to last, and the line it was on.
    pub current: Option<(String, usize)>,
    /// The view that was focused before the quickfix window, entries are opened there.
    pub target_view: Option<ViewId>,
    /// Documents that were changed by the operation which created the list, such as renaming a
    /// symbol, and that weren't saved since. Writing the list saves them.
    pub unsaved: HashSet<DocumentId>,
}

impl Quickfix {
    pub fn new(doc_id: DocumentId) -> Self {
        Self {
            doc_id,
            entries: HashMap::new(),
            current: None,
            target_view: None,
            unsaved: HashSet::new(),
        }
    }

    /// Lines of the quickfix buffer that refer to an entry, and the keys of these entries.
    pub fn locations(&self, text: &Rope) -> Vec<(usize, String)> {
        text.lines()
            .enumerate()
            .filter_map(|(idx, line)| {
                let line = line.to_string();
                let (key, _) = parse_line(line.trim_end_matches(['\r', '\n']))?;
                self.entries
                    .contains_key(key)
                    .then(|| (idx, key.to_string()))
            })
            .collect()
    }

    /// The index into `locations` after moving by `offset` from the current entry. The offset is
    /// clamped to the bounds of the list. Returns `None` if there is nothing to move to.
    pub fn step(&self, locations: &[(usize, String)], offset: isize) -> Option<usize> {
        let last = locations.len().checked_sub(1)? as isize;
        // If the current entry was deleted from the list continue from the lines around it.
        let (hint, position) = match &self.current {
            Some((key, hint)) => (
                *hint,
                locations
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, k))| k == key)
                    .min_by_key(|(_, (line, _))| line.abs_diff(*hint))
                    .map(|(idx, _)| idx as isize),
            ),
            None => (0, None),
        };
        let (target, in_bounds) = match position {
            Some(position) => (
                position + offset,
                (offset > 0 && position < last) || (offset < 0 && position > 0),
            ),
            None => {
                let after = locations.partition_point(|(line, _)| *line < hint) as isize;
                if offset > 0 {
                    (after + offset - 1, after <= last)
                } else {
                    (after + offset, after > 0)
                }
            }
        };
        in_bounds.then(|| target.clamp(0, last) as usize)
    }
}

#[cfg(test)]
mod test {
    use super::*;

    fn entry(line: usize, source: &str) -> QuickfixEntry {
        QuickfixEntry {
            path: "/quickfix/a.rs".into(),
            line,
            column: 0,
            source: Some(source.into()),
            message: None,
        }
    }

    #[test]
    fn parse_lines() {
        assert_eq!(parse_line("a.rs:1:2: foo"), Some(("a.rs:1:2:", "foo")));
        assert_eq!(parse_line("a.rs:1:2:   foo"), Some(("a.rs:1:2:", "  foo")));
        assert_eq!(parse_line("a.rs:1:2:"), Some(("a.rs:1:2:", "")));
        assert_eq!(
            parse_line("C:\\a b:c.rs:10:2: x:3:4: y"),
            Some(("C:\\a b:c.rs:10:2:", "x:3:4: y"))
        );
        assert_eq!(parse_line("a.rs:1: foo"), None);
        assert_eq!(parse_line("a.rs::1: foo"), None);
        assert_eq!(parse_line(""), None);
    }

    #[test]
    fn locate_moved_lines() {
        let text = Rope::from("new\nfoo\r\nbar\nbaz\nbar\n");
        let text = text.slice(..);
        assert_eq!(entry(0, "foo").locate(text), 1);
        assert_eq!(entry(0, "foo").locate_exact(text), Some(1));
        // the closest match is good enough to jump to, but not to edit
        assert_eq!(entry(5, "bar").locate(text), 4);
        assert_eq!(entry(5, "bar").locate_exact(text), None);
        assert_eq!(entry(2, "bar").locate_exact(text), Some(2));
        assert_eq!(entry(20, "gone").locate(text), 5);
        assert_eq!(entry(1, "gone").locate_exact(text), None);
    }

    #[test]
    fn protect_locations() {
        let text = Rope::from("a:1:1: foo\na:2:1:\nb:1:1: bär\n");
        // Returns the text after the change and whether it was rejected.
        let change = |from: usize, to: usize, insert: &str| {
            let mut locations =
                ProtectedLocations::new(["a:1:1:", "a:2:1:", "b:1:1:"].map(String::from));
            let insert = (!insert.is_empty()).then(|| insert.into());
            let transaction = Transaction::change(&text, [(from, to, insert)].into_iter());
            let transaction = locations
                .restrict(&text, &transaction)
                .unwrap_or(transaction);
            let mut text = text.clone();
            assert!(transaction.apply(&mut text));
            (text.to_string(), locations.edit_rejected)
        };
        let allowed = |text: &str| (text.to_string(), false);
        let rejected = (text.to_string(), true);

        // text
        assert_eq!(
            change(7, 10, "x"),
            allowed("a:1:1: x\na:2:1:\nb:1:1: bär\n")
        );
        assert_eq!(
            change(10, 10, "!"),
            allowed("a:1:1: foo!\na:2:1:\nb:1:1: bär\n")
        );
        assert_eq!(
            change(17, 17, "x"),
            allowed("a:1:1: foo\na:2:1:x\nb:1:1: bär\n")
        );
        assert_eq!(
            change(28, 28, "!"),
            allowed("a:1:1: foo\na:2:1:\nb:1:1: bär!\n")
        );
        // only the text is deleted
        assert_eq!(change(0, 10, ""), allowed("a:1:1: \na:2:1:\nb:1:1: bär\n"));
        // location
        assert_eq!(change(0, 1, ""), rejected);
        assert_eq!(change(0, 0, "x"), rejected);
        assert_eq!(change(6, 7, ""), rejected);
        assert_eq!(change(0, 10, "x"), rejected);
        assert_eq!(change(2, 3, "2"), rejected);
        // line breaks
        assert_eq!(change(10, 11, ""), rejected);
        assert_eq!(change(8, 8, "\n"), rejected);
        assert_eq!(change(11, 11, "\n"), rejected);
        assert_eq!(change(29, 29, "x"), rejected);
        // whole lines
        assert_eq!(change(0, 11, ""), allowed("a:2:1:\nb:1:1: bär\n"));
        assert_eq!(change(0, 29, ""), allowed(""));
        assert_eq!(
            change(29, 29, "a:1:1: foo\n"),
            allowed("a:1:1: foo\na:2:1:\nb:1:1: bär\na:1:1: foo\n")
        );
        assert_eq!(
            change(0, 10, "b:1:1: x"),
            allowed("b:1:1: x\na:2:1:\nb:1:1: bär\n")
        );
        assert_eq!(change(0, 0, "c:1:1: x\n"), rejected);
    }

    #[test]
    fn keep_allowed_changes() {
        let text = Rope::from("foo:1:1: foo\n");
        let mut locations = ProtectedLocations::new(["foo:1:1:".to_string()]);
        let changes = [(0, 3, Some("bar".into())), (9, 12, Some("bar".into()))];
        let transaction = Transaction::change(&text, changes.into_iter());
        let mut result = text.clone();
        locations
            .restrict(&text, &transaction)
            .unwrap()
            .apply(&mut result);
        assert_eq!(result, "foo:1:1: bar\n");
        assert!(locations.edit_rejected);
    }

    #[test]
    fn select_content_of_lines() {
        let text = Rope::from("a:1:1: foo\na:2:1:\n");
        let select = |from, to| {
            let range = select_content(text.slice(..), Selection::single(from, to)).primary();
            (range.anchor, range.head)
        };
        assert_eq!(select(0, 11), (7, 10));
        assert_eq!(select(3, 9), (7, 9));
        assert_eq!(select(8, 9), (8, 9));
        assert_eq!(select(0, 1), (0, 1));
        assert_eq!(select(0, 18), (0, 18));
        assert_eq!(select(11, 18), (17, 17));
    }

    #[test]
    fn clamp_to_last_entry() {
        let text = Rope::from("a:1:1: foo\na:2:1: x\n");
        let len = text.len_chars();
        let clamp = |selection, previous: Option<Selection>| {
            clamp_selection(text.slice(..), selection, previous.as_ref())
        };
        let end = Selection::point(len);
        assert_eq!(clamp(end.clone(), None), Selection::point(11));
        // the cursor stays where it is when moving down from the last line
        let previous = Selection::single(18, 19);
        assert_eq!(clamp(end.clone(), Some(previous.clone())), previous);
        assert_eq!(clamp(end, Some(Selection::point(3))), Selection::point(11));
        // the last line can be selected
        let line = Selection::single(11, len);
        assert_eq!(clamp(line.clone(), None), line);
    }

    #[test]
    fn record_edited_positions() {
        let text = Rope::from("foo a\nb foo foo\n");
        let rename = |text: &Rope, changes: Vec<(usize, usize, &str)>| {
            Transaction::change(
                text,
                changes
                    .into_iter()
                    .map(|(from, to, insert)| (from, to, Some(insert.into()))),
            )
        };
        let mut edited = EditedPositions {
            earlier: vec![6],
            new: Vec::new(),
        };
        // foo -> foobar
        let first = rename(&text, vec![(0, 3, "foobar"), (8, 11, "x"), (12, 15, "y")]);
        edited.record(&first);
        assert_eq!(edited.new, [0, 11, 13]);
        assert_eq!(edited.earlier, [9]);

        // positions follow later changes, inserted lines are found after their line ending
        let mut text = text;
        assert!(first.apply(&mut text));
        edited.record(&rename(&text, vec![(8, 8, "\nnew")]));
        assert_eq!(edited.new, [0, 15, 17, 9]);
        assert_eq!(edited.earlier, [13]);
    }

    #[test]
    fn step_through_edited_list() {
        let mut quickfix = Quickfix::new(DocumentId::default());
        let locations = |lines: &[usize]| -> Vec<_> {
            lines
                .iter()
                .enumerate()
                .map(|(idx, line)| (idx, format!("a:{line}:1:")))
                .collect()
        };
        let all = locations(&[1, 2, 3, 4]);

        assert_eq!(quickfix.step(&[], 1), None);
        assert_eq!(quickfix.step(&all, 1), Some(0));
        assert_eq!(quickfix.step(&all, -1), None);

        quickfix.current = Some(("a:2:1:".into(), 1));
        assert_eq!(quickfix.step(&all, 1), Some(2));
        assert_eq!(quickfix.step(&all, -1), Some(0));
        assert_eq!(quickfix.step(&all, 10), Some(3));
        // a line above was deleted
        assert_eq!(quickfix.step(&locations(&[2, 3, 4]), 1), Some(1));
        // the current line was deleted
        assert_eq!(quickfix.step(&locations(&[1, 3, 4]), 1), Some(1));
        assert_eq!(quickfix.step(&locations(&[1, 3, 4]), -1), Some(0));

        quickfix.current = Some(("a:4:1:".into(), 3));
        assert_eq!(quickfix.step(&all, 1), None);
        assert_eq!(quickfix.step(&locations(&[1, 2, 3]), 1), None);
    }
}

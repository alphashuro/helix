//! Commands for the quickfix list, see [`helix_view::quickfix`].

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    future::Future,
    path::{Path, PathBuf},
};

use anyhow::{anyhow, bail, Result};
use helix_core::{diagnostic::DiagnosticProvider, Rope, RopeSlice, Selection, Transaction, Uri};
use helix_lsp::{lsp, util::lsp_pos_to_pos};
use helix_vcs::{FileChange, Hunk};
use helix_view::{
    align_view,
    document::Mode,
    editor::Action,
    quickfix::{
        line_content, parse_line, EditedPositions, ProtectedLocations, Quickfix, QuickfixEntry,
    },
    Align, Document, DocumentId, Editor, ViewId,
};

/// Default number of lines in the quickfix window.
const WINDOW_HEIGHT: u16 = 20;

/// Replace the content of the quickfix list and focus its window.
pub fn show(editor: &mut Editor, entries: Vec<QuickfixEntry>) -> Result<()> {
    if entries.is_empty() {
        bail!("Nothing to show in the quickfix list");
    }
    if has_pending_edits(editor) {
        bail!("Quickfix list has unapplied edits, use :write in it to apply or undo them");
    }

    let mut text = String::new();
    for entry in &entries {
        text.push_str(format!("{} {}", entry.key(), entry.text()).trim_end());
        text.push('\n');
    }

    if editor.quickfix.is_none() {
        editor.new_quickfix_list();
    }
    open(editor)?;

    let (view, doc) = current!(editor);
    // The locations are about to be replaced.
    doc.quickfix_locations = None;
    let transaction = Transaction::change(
        doc.text(),
        std::iter::once((0, doc.text().len_chars(), Some(text.into()))),
    )
    .with_selection(Selection::point(0));
    doc.apply(&transaction, view.id);
    doc.append_changes_to_history(view);
    doc.reset_modified();
    doc.quickfix_locations = Some(ProtectedLocations::new(
        entries.iter().map(QuickfixEntry::key),
    ));
    align_view(doc, view, Align::Top);

    let len = entries.len();
    if let Some(quickfix) = &mut editor.quickfix {
        quickfix.current = None;
        quickfix.unsaved.clear();
        quickfix.entries.clear();
        for entry in entries {
            quickfix.entries.entry(entry.key()).or_insert(entry);
        }
    }
    editor.set_status(format!(
        "{len} quickfix item{}",
        if len == 1 { "" } else { "s" }
    ));
    Ok(())
}

/// Run an operation that can change many locations, for example renaming a symbol. If it changes
/// multiple lines, not only in the current file, and some of them aren't visible, all of them are
/// shown in the quickfix list so that they can be reviewed and saved.
pub fn show_edits_of<T>(editor: &mut Editor, operation: impl FnOnce(&mut Editor) -> T) -> T {
    let current = view!(editor).doc;
    editor.edited_positions = Some(unsaved_positions(editor));
    let result = operation(editor);
    let edited = editor.edited_positions.take().unwrap_or_default();

    // The operation might have failed after some of the changes.
    let error = editor
        .get_status()
        .filter(|_| editor.is_err())
        .map(|(error, _)| error.clone());
    if let Err(err) = show_edits(editor, current, edited) {
        editor.set_error(format!("Changes are not in the quickfix list: {err}"));
    }
    if let Some(error) = error {
        editor.set_error(error);
    }
    result
}

/// Positions of the entries in the quickfix list that stem from an earlier operation and are not
/// saved yet.
fn unsaved_positions(editor: &Editor) -> BTreeMap<DocumentId, EditedPositions> {
    let mut positions: BTreeMap<_, EditedPositions> = BTreeMap::new();
    let Ok((quickfix, locations)) = locations(editor) else {
        return positions;
    };
    for (_, key) in locations {
        let entry = &quickfix.entries[&key];
        let Some(doc) = unsaved_document(editor, quickfix, entry) else {
            continue;
        };
        let pos = entry_position(entry, doc.text().slice(..));
        positions.entry(doc.id()).or_default().earlier.push(pos);
    }
    positions
}

/// The document of an entry if it has to be saved when writing the list.
fn unsaved_document<'a>(
    editor: &'a Editor,
    quickfix: &Quickfix,
    entry: &QuickfixEntry,
) -> Option<&'a Document> {
    editor
        .document_by_path(&entry.path)
        .filter(|doc| quickfix.unsaved.contains(&doc.id()) && doc.is_modified())
}

fn show_edits(
    editor: &mut Editor,
    current: DocumentId,
    edited: BTreeMap<DocumentId, EditedPositions>,
) -> Result<()> {
    // Don't interrupt typing, for example if accepting a completion adds an import.
    if editor.mode() == Mode::Insert {
        return Ok(());
    }

    let mut line_count = 0;
    let mut all_visible = true;
    let mut other_files = false;
    let mut unsaved = Vec::new();
    let mut entries = Vec::new();
    for (doc_id, positions) in edited {
        // Files can also be deleted by the operation.
        let Some(doc) = editor.document(doc_id) else {
            continue;
        };
        let Some(path) = doc.path() else {
            continue;
        };
        let text = doc.text().slice(..);
        let line_of = |pos: usize| text.char_to_line(pos.min(text.len_chars()));

        let new_lines: BTreeSet<_> = positions.new.iter().map(|&pos| line_of(pos)).collect();
        line_count += new_lines.len();
        other_files |= doc_id != current && !new_lines.is_empty();
        all_visible &= positions.new.iter().all(|&pos| {
            editor.tab_pages.active_views().any(|(view, _)| {
                view.doc == doc_id && view.screen_coords_at_pos(doc, text, pos).is_some()
            })
        });

        // The first change of each line.
        let mut lines = BTreeMap::new();
        for pos in positions.earlier.into_iter().chain(positions.new) {
            let line = line_of(pos);
            let column = pos.min(text.len_chars()) - text.line_to_char(line);
            lines
                .entry(line)
                .and_modify(|first: &mut usize| *first = column.min(*first))
                .or_insert(column);
        }
        entries.extend(lines.into_iter().map(|(line, column)| QuickfixEntry {
            path: path.to_path_buf(),
            line,
            column,
            source: Some(line_content(text, line).to_string()),
            message: None,
        }));
        unsaved.push(doc_id);
    }
    if line_count < 2 || all_visible || !other_files {
        return Ok(());
    }

    entries.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
    let status = format!(
        "{} changed line(s) in {} file(s), use :write to save them",
        entries.len(),
        unsaved.len()
    );
    show(editor, entries)?;
    if let Some(quickfix) = &mut editor.quickfix {
        quickfix.unsaved.extend(unsaved);
    }
    editor.set_status(status);
    Ok(())
}

/// Focus the quickfix window, opening it if necessary.
pub fn open(editor: &mut Editor) -> Result<()> {
    let doc_id = list(editor)?.doc_id;
    let focused = view!(editor);
    if focused.doc == doc_id {
        return Ok(());
    }
    let focused = focused.id;
    let window = windows(editor, doc_id).first().copied();
    match window {
        Some(view_id) => editor.focus(view_id),
        None => {
            editor.switch(doc_id, Action::HorizontalSplit);
            // One more line for the statusline.
            editor.set_max_height(view!(editor).id, Some(WINDOW_HEIGHT + 1));
        }
    }
    if let Some(quickfix) = &mut editor.quickfix {
        quickfix.target_view = Some(focused);
    }
    Ok(())
}

/// Close the quickfix window. The list is kept.
pub fn close(editor: &mut Editor) -> Result<()> {
    let quickfix = list(editor)?;
    let (doc_id, target) = (quickfix.doc_id, quickfix.target_view);
    let was_focused = view!(editor).doc == doc_id;

    for view_id in windows(editor, doc_id) {
        if editor.tab_pages.active_views().count() > 1 {
            editor.close(view_id);
            continue;
        }
        // Closing the last view would quit the editor.
        editor.focus(view_id);
        let other = editor
            .documents()
            .map(Document::id)
            .find(|&id| id != doc_id);
        match other {
            Some(id) => editor.switch(id, Action::Replace),
            None => {
                editor.new_file(Action::Replace);
            }
        }
    }

    match target {
        Some(view_id) if was_focused && editor.tab_pages.active_contains(view_id) => {
            editor.focus(view_id)
        }
        _ => (),
    }
    Ok(())
}

/// Jump to the entry `offset` positions after the current one.
pub fn step(editor: &mut Editor, offset: isize) -> Result<()> {
    let (quickfix, locations) = locations(editor)?;
    let idx = quickfix
        .step(&locations, offset)
        .ok_or_else(|| anyhow!("No more items in the quickfix list"))?;
    jump(editor, &locations, idx)
}

pub fn first(editor: &mut Editor) -> Result<()> {
    let (_, locations) = locations(editor)?;
    jump(editor, &locations, 0)
}

pub fn last(editor: &mut Editor) -> Result<()> {
    let (_, locations) = locations(editor)?;
    jump(editor, &locations, locations.len().saturating_sub(1))
}

/// Jump to the entry under the cursor in the quickfix window.
pub fn select(editor: &mut Editor) -> Result<()> {
    let (_, locations) = locations(editor)?;
    let (view, doc) = current_ref!(editor);
    let text = doc.text().slice(..);
    let line = doc.selection(view.id).primary().cursor_line(text);
    let idx = locations
        .iter()
        .position(|(idx, _)| *idx == line)
        .ok_or_else(|| anyhow!("No quickfix location on this line"))?;
    jump(editor, &locations, idx)
}

fn list(editor: &Editor) -> Result<&Quickfix> {
    editor
        .quickfix
        .as_ref()
        .ok_or_else(|| anyhow!("Quickfix list is empty"))
}

fn locations(editor: &Editor) -> Result<(&Quickfix, Vec<(usize, String)>)> {
    let quickfix = list(editor)?;
    let locations = quickfix.locations(doc!(editor, &quickfix.doc_id).text());
    Ok((quickfix, locations))
}

/// The position of an entry in the current text of its file.
fn entry_position(entry: &QuickfixEntry, text: RopeSlice) -> usize {
    let line = entry.locate(text);
    let last_column = line_content(text, line).len_chars().saturating_sub(1);
    text.line_to_char(line) + entry.column.min(last_column)
}

/// Views of the current tab that show the quickfix list.
fn windows(editor: &Editor, doc_id: DocumentId) -> Vec<ViewId> {
    editor
        .tab_pages
        .active_views()
        .filter(|(view, _)| view.doc == doc_id)
        .map(|(view, _)| view.id)
        .collect()
}

fn jump(editor: &mut Editor, locations: &[(usize, String)], idx: usize) -> Result<()> {
    let quickfix = list(editor)?;
    let doc_id = quickfix.doc_id;
    let (list_line, entry) = locations
        .get(idx)
        .and_then(|(line, key)| Some((*line, quickfix.entries.get(key)?.clone())))
        .ok_or_else(|| anyhow!("Quickfix list is empty"))?;

    // Find a view to open the location in.
    let target = {
        let focused = view!(editor);
        let is_target = |view_id: ViewId| {
            editor
                .tab_pages
                .try_get_active(view_id)
                .is_some_and(|view| view.doc != doc_id)
        };
        if focused.doc != doc_id {
            Some(focused.id)
        } else {
            quickfix
                .target_view
                .filter(|&view_id| is_target(view_id))
                .or_else(|| {
                    let mut views = editor.tab_pages.active_views();
                    views
                        .find(|(view, _)| view.doc != doc_id)
                        .map(|(view, _)| view.id)
                })
        }
    };

    if let Some(quickfix) = &mut editor.quickfix {
        // Also remember locations that fail to open so that it's possible to step over them.
        quickfix.current = Some((locations[idx].1.clone(), list_line));
    }
    for view_id in windows(editor, doc_id) {
        let doc = doc_mut!(editor, &doc_id);
        let line_start = doc.text().line_to_char(list_line);
        doc.set_selection(view_id, Selection::point(line_start));
        editor.ensure_cursor_in_view(view_id);
    }

    let is_open = editor.document_id_by_path(&entry.path).is_some();
    if !is_open && !entry.path.is_file() {
        bail!("File does not exist: {}", entry.path.display());
    }
    let action = match target {
        Some(view_id) => {
            editor.focus(view_id);
            Action::Replace
        }
        None => Action::HorizontalSplit,
    };
    editor.open(&entry.path, action)?;

    let (view, doc) = current!(editor);
    let text = doc.text().slice(..);
    let pos = entry_position(&entry, text);
    doc.set_selection(view.id, Selection::point(pos));
    align_view(doc, view, Align::Center);

    editor.set_status(format!(
        "({}/{}) {}",
        idx + 1,
        locations.len(),
        entry.text().trim()
    ));
    Ok(())
}

/// Collect the entries whose displayed source line was edited, and the new content of that line.
fn edits(quickfix: &Quickfix, text: &Rope) -> Result<BTreeMap<String, String>> {
    let mut edits = BTreeMap::new();
    // Text of lists which only contain messages has no meaning outside of the list.
    let is_editable = |entry: &QuickfixEntry| entry.editable_source().is_some();
    if !quickfix.entries.values().any(is_editable) {
        return Ok(edits);
    }

    for (idx, line) in text.lines().enumerate() {
        let line = line.to_string();
        let line = line.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            continue;
        }
        let (key, new, entry) = parse_line(line)
            .and_then(|(key, text)| Some((key, text, quickfix.entries.get(key)?)))
            .ok_or_else(|| {
                anyhow!(
                    "Line {} of the quickfix list doesn't start with a known location",
                    idx + 1
                )
            })?;
        let Some(source) = entry.editable_source() else {
            continue;
        };
        // Trailing whitespace is not displayed.
        if new.trim_end() == source.trim_end() {
            continue;
        }
        if let Some(previous) = edits.insert(key.to_string(), new.to_string()) {
            if previous != new {
                bail!("Conflicting edits for {key} in the quickfix list");
            }
        }
    }
    Ok(edits)
}

fn has_pending_edits(editor: &Editor) -> bool {
    let Some(quickfix) = &editor.quickfix else {
        return false;
    };
    let doc = doc!(editor, &quickfix.doc_id);
    doc.is_modified() && !edits(quickfix, doc.text()).is_ok_and(|edits| edits.is_empty())
}

/// Write edited source lines of the quickfix list back to their files. If the list shows the
/// changes of an operation like renaming a symbol the files in the list are saved as well.
///
/// Either all edits are applied or, if any of the lines changed in the meantime, none of them.
/// Lines that were removed from the list are left alone.
pub fn apply(editor: &mut Editor) -> Result<()> {
    let quickfix = list(editor)?;
    let list_id = quickfix.doc_id;
    let list_text = doc!(editor, &list_id).text();
    let edits = edits(quickfix, list_text)?;
    let mut to_save: BTreeSet<_> = quickfix
        .locations(list_text)
        .iter()
        .filter_map(|(_, key)| unsaved_document(editor, quickfix, &quickfix.entries[key]))
        .map(Document::id)
        .collect();

    let mut files: BTreeMap<PathBuf, Vec<(String, QuickfixEntry, String)>> = BTreeMap::new();
    for (key, text) in edits {
        let entry = quickfix.entries[&key].clone();
        files
            .entry(entry.path.clone())
            .or_default()
            .push((key, entry, text));
    }

    // Check everything before changing anything.
    let mut changes = Vec::new();
    for (path, edits) in files {
        let is_open = editor.document_id_by_path(&path).is_some();
        if !is_open && !path.is_file() {
            bail!("File does not exist: {}", path.display());
        }
        let doc_id = editor.open(&path, Action::Load)?;
        let doc = doc!(editor, &doc_id);
        if doc.readonly {
            bail!("File is read-only: {}", path.display());
        }
        let text = doc.text().slice(..);
        let mut lines = BTreeMap::new();
        for (key, entry, new) in edits {
            let line = entry
                .locate_exact(text)
                .ok_or_else(|| anyhow!("{key} changed since the quickfix list was created"))?;
            if lines.insert(line, (key.clone(), new)).is_some() {
                bail!("{key} changed since the quickfix list was created");
            }
        }
        changes.push((doc_id, doc.is_modified(), lines));
    }

    let mut line_count = 0;
    let mut not_saved = 0;
    let mut errors = Vec::new();
    let file_count = changes.len();
    for (doc_id, was_modified, lines) in changes {
        line_count += lines.len();
        let view_id = editor.get_synced_view_id(doc_id);
        let doc = doc_mut!(editor, &doc_id);
        let text = doc.text().slice(..);
        let transaction = Transaction::change(
            doc.text(),
            lines.iter().map(|(&line, (_, new))| {
                let start = text.line_to_char(line);
                let end = start + line_content(text, line).len_chars();
                (start, end, Some(new.as_str().into()))
            }),
        );
        doc.apply(&transaction, view_id);
        doc.append_changes_to_history(view_mut!(editor, view_id));

        if let Some(quickfix) = &mut editor.quickfix {
            for (key, new) in lines.into_values() {
                if let Some(entry) = quickfix.entries.get_mut(&key) {
                    entry.source = Some(new);
                }
            }
        }

        // Don't save unrelated changes the user didn't ask to save.
        if !was_modified {
            to_save.insert(doc_id);
        } else if !to_save.contains(&doc_id) {
            not_saved += 1;
        }
    }

    let save_count = to_save.len();
    for doc_id in to_save {
        if let Err(err) = editor.save(doc_id, None::<PathBuf>, false) {
            errors.push(err.to_string());
        }
    }

    // Commit outstanding changes so that the list is considered unmodified.
    if let Some(&view_id) = windows(editor, list_id).first() {
        let doc = doc_mut!(editor, &list_id);
        doc.append_changes_to_history(view_mut!(editor, view_id));
    }
    doc_mut!(editor, &list_id).reset_modified();

    if !errors.is_empty() {
        bail!("Error saving: {}", errors.join(", "));
    }
    let mut status = format!("Changed {line_count} line(s) in {file_count} file(s)");
    if line_count == 0 && save_count > 0 {
        status = format!("Saved {save_count} file(s)");
    } else if save_count > file_count {
        status.push_str(&format!(", saved {save_count} file(s)"));
    }
    if not_saved > 0 {
        status.push_str(&format!(
            ", {not_saved} not saved because of other unsaved changes"
        ));
    }
    editor.set_status(status);
    Ok(())
}

/// The current text of a file, preferring open buffers.
fn read_text(open: &HashMap<PathBuf, Rope>, path: &Path) -> Option<Rope> {
    open.get(path)
        .cloned()
        .or_else(|| std::fs::read_to_string(path).ok().map(Rope::from))
}

fn open_documents(editor: &Editor) -> HashMap<PathBuf, Rope> {
    editor
        .documents()
        .filter_map(|doc| Some((doc.path()?.to_path_buf(), doc.text().clone())))
        .collect()
}

pub fn document_diagnostics(editor: &Editor) -> Result<Vec<QuickfixEntry>> {
    let uri = doc!(editor)
        .uri()
        .ok_or_else(|| anyhow!("Current buffer has no path"))?;
    let entries = editor
        .diagnostics
        .get(&uri)
        .map(|diagnostics| diagnostic_entries(editor, [(&uri, diagnostics)]))
        .unwrap_or_default();
    if entries.is_empty() {
        bail!("No diagnostics in the current buffer");
    }
    Ok(entries)
}

pub fn workspace_diagnostics(editor: &Editor) -> Result<Vec<QuickfixEntry>> {
    let entries = diagnostic_entries(editor, &editor.diagnostics);
    if entries.is_empty() {
        bail!("No diagnostics in the workspace");
    }
    Ok(entries)
}

fn diagnostic_entries<'a>(
    editor: &Editor,
    diagnostics: impl IntoIterator<Item = (&'a Uri, &'a Vec<(lsp::Diagnostic, DiagnosticProvider)>)>,
) -> Vec<QuickfixEntry> {
    let open = open_documents(editor);
    let mut entries = Vec::new();
    for (uri, diagnostics) in diagnostics {
        let Some(path) = uri.as_path().filter(|_| !diagnostics.is_empty()) else {
            continue;
        };
        let text = read_text(&open, path);
        for (diagnostic, provider) in diagnostics {
            let Some(server) = provider
                .language_server_id()
                .and_then(|id| editor.language_server_by_id(id))
            else {
                continue;
            };
            let start = diagnostic.range.start;
            let pos = text.as_ref().and_then(|text| {
                let pos = lsp_pos_to_pos(text, start, server.offset_encoding())?;
                let line = text.char_to_line(pos);
                let source = line_content(text.slice(..), line).to_string();
                Some((line, pos - text.line_to_char(line), source))
            });
            let (line, column, source) = match pos {
                Some((line, column, source)) => (line, column, Some(source)),
                None => (start.line as usize, start.character as usize, None),
            };
            entries.push(QuickfixEntry {
                path: path.to_path_buf(),
                line,
                column,
                source,
                message: Some(diagnostic_message(diagnostic)),
            });
        }
    }
    entries.sort_by(|a, b| (&a.path, a.line, a.column).cmp(&(&b.path, b.line, b.column)));
    entries
}

fn diagnostic_message(diagnostic: &lsp::Diagnostic) -> String {
    let severity = match diagnostic.severity {
        Some(lsp::DiagnosticSeverity::ERROR) => "error: ",
        Some(lsp::DiagnosticSeverity::WARNING) => "warning: ",
        Some(lsp::DiagnosticSeverity::INFORMATION) => "info: ",
        Some(lsp::DiagnosticSeverity::HINT) => "hint: ",
        _ => "",
    };
    // Entries can't span multiple lines.
    let words: Vec<_> = diagnostic.message.split_whitespace().collect();
    format!("{severity}{}", words.join(" "))
}

pub fn document_changes(editor: &Editor) -> Result<Vec<QuickfixEntry>> {
    let doc = doc!(editor);
    let (Some(path), Some(handle)) = (doc.path(), doc.diff_handle()) else {
        bail!("Diff is not available in current buffer");
    };
    let diff = handle.load();
    let hunks = (0..diff.len()).map(|idx| diff.nth_hunk(idx));
    let entries = hunk_entries(path, diff.diff_base(), diff.doc(), hunks);
    if entries.is_empty() {
        bail!("No changes in the current buffer");
    }
    Ok(entries)
}

/// One entry for each hunk in a file.
fn hunk_entries(
    path: &Path,
    base: &Rope,
    text: &Rope,
    hunks: impl IntoIterator<Item = Hunk>,
) -> Vec<QuickfixEntry> {
    let (base, text) = (base.slice(..), text.slice(..));
    let is_blank = |text: RopeSlice, line| {
        line_content(text, line)
            .chars()
            .all(|char| char.is_whitespace())
    };
    let first_line = |text, range: std::ops::Range<u32>| {
        let mut lines = range.start as usize..range.end as usize;
        let start = lines.start;
        lines.find(|&line| !is_blank(text, line)).unwrap_or(start)
    };

    hunks
        .into_iter()
        .map(|hunk| {
            if hunk.after.is_empty() {
                let count = hunk.before.len();
                let removed = line_content(base, first_line(base, hunk.before)).to_string();
                return QuickfixEntry {
                    path: path.to_path_buf(),
                    line: (hunk.after.start as usize).min(text.len_lines().saturating_sub(1)),
                    column: 0,
                    source: None,
                    message: Some(format!("({count} deleted) {}", removed.trim())),
                };
            }
            let line = first_line(text, hunk.after);
            let source = line_content(text, line);
            QuickfixEntry {
                path: path.to_path_buf(),
                line,
                column: source
                    .chars()
                    .position(|char| !char.is_whitespace())
                    .unwrap_or_default(),
                source: Some(source.to_string()),
                message: None,
            }
        })
        .collect()
}

/// Collect the changes of all files in the repository in the background.
pub fn workspace_changes(
    editor: &Editor,
) -> impl Future<Output = Result<Vec<QuickfixEntry>>> + Send + 'static {
    let cwd = helix_stdx::env::current_working_dir();
    let trust_full = editor
        .workspace_trust
        .query(
            &helix_loader::find_workspace_in(&cwd).0,
            helix_loader::workspace_trust::TrustQuery::Git,
        )
        .is_trusted();
    let open = open_documents(editor);
    let providers = editor.diff_providers.clone();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    providers
        .clone()
        .for_each_changed_file(cwd, trust_full, move |change| tx.send(change).is_ok());

    async move {
        let mut changes = Vec::new();
        let mut error = None;
        while let Some(change) = rx.recv().await {
            match change {
                Ok(change) => changes.push(change),
                Err(err) => {
                    log::error!("Failed to query changed files: {err}");
                    error = Some(err);
                }
            }
        }
        match error {
            Some(err) if changes.is_empty() => return Err(err),
            _ => (),
        }
        if changes.is_empty() {
            bail!("No changes in the workspace");
        }

        let entries = tokio::task::spawn_blocking(move || {
            changes.sort_by(|a, b| a.path().cmp(b.path()));
            changes
                .iter()
                .flat_map(|change| {
                    change_entries(change, &open, |path| {
                        let base = providers.get_diff_base(path, trust_full)?;
                        String::from_utf8(base).ok().map(Rope::from)
                    })
                })
                .collect()
        })
        .await?;
        Ok(entries)
    }
}

fn change_entries(
    change: &FileChange,
    open: &HashMap<PathBuf, Rope>,
    diff_base: impl Fn(&Path) -> Option<Rope>,
) -> Vec<QuickfixEntry> {
    let path = change.path();
    let (base_path, fallback) = match change {
        FileChange::Untracked { .. } => (None, "(untracked)".to_string()),
        FileChange::Deleted { .. } => (None, "(deleted)".to_string()),
        FileChange::Modified { .. } => (Some(path), "(modified)".to_string()),
        FileChange::Conflict { .. } => (Some(path), "(conflict)".to_string()),
        FileChange::Renamed { from_path, .. } => {
            let from = helix_stdx::path::get_relative_path(from_path);
            (None, format!("(renamed from {})", from.display()))
        }
    };

    let entries = base_path
        .and_then(diff_base)
        .zip(read_text(open, path))
        .map(|(base, text)| {
            let hunks = helix_vcs::diff_ropes(base.clone(), text.clone());
            hunk_entries(path, &base, &text, hunks)
        })
        .unwrap_or_default();
    if !entries.is_empty() {
        return entries;
    }
    // There is no diff to show, for example because the file is binary.
    vec![QuickfixEntry {
        path: path.to_path_buf(),
        line: 0,
        column: 0,
        source: None,
        message: Some(fallback),
    }]
}

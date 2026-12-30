use std::path::Path;

use helix_lsp::{lsp, OffsetEncoding, Url};
use helix_term::application::Application;
use helix_view::editor::Action;

use super::*;

// Not written as one word so that the search doesn't find this file.
const NEEDLE: &str = concat!("quickfix_", "needle");
const SEARCH: &str = ":quickfix-global-search quickfix_need[l]e<ret>";

/// A directory in the workspace with two files that contain three matches.
fn workspace() -> anyhow::Result<tempfile::TempDir> {
    let dir = tempfile::Builder::new()
        .prefix("quickfix-test-")
        .tempdir_in(".")?;
    std::fs::write(
        dir.path().join("a.txt"),
        format!("one\n  {NEEDLE} 1\n{NEEDLE} 2\n"),
    )?;
    std::fs::write(dir.path().join("b.txt"), format!("x {NEEDLE} 3\nlast\n"))?;
    Ok(dir)
}

fn list_text(app: &Application) -> String {
    let id = app.editor.quickfix.as_ref().unwrap().doc_id;
    app.editor.document(id).unwrap().text().to_string()
}

/// File name, 1-indexed line and column of the cursor in the focused view.
fn location(app: &Application) -> (String, usize, usize) {
    let (view, doc) = helix_view::current_ref!(app.editor);
    let text = doc.text().slice(..);
    let cursor = doc.selection(view.id).primary().cursor(text);
    let line = text.char_to_line(cursor);
    let name = Path::new(doc.display_name().as_ref())
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    (name, line + 1, cursor - text.line_to_char(line) + 1)
}

fn assert_location(app: &Application, name: &str, line: usize, column: usize) {
    helpers::assert_status_not_error(&app.editor);
    assert_eq!((name.to_string(), line, column), location(app));
}

#[tokio::test(flavor = "multi_thread")]
async fn test_quickfix_search_and_navigation() -> anyhow::Result<()> {
    let _guard = LOCK.lock().await;
    let _dir = workspace()?;
    let mut app = helpers::AppBuilder::new().build()?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some(SEARCH),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    let text = list_text(app);
                    let lines: Vec<_> = text.lines().collect();
                    assert_eq!(3, lines.len(), "{text}");
                    assert!(lines[0].ends_with(&format!("a.txt:2:3:   {NEEDLE} 1")));
                    assert!(lines[1].ends_with(&format!("a.txt:3:1: {NEEDLE} 2")));
                    assert!(lines[2].ends_with(&format!("b.txt:1:3: x {NEEDLE} 3")));
                    assert_location(app, "[quickfix]", 1, 1);
                    assert_eq!(2, app.editor.tab_pages.active_views().count());
                    let (view, doc) = helix_view::current_ref!(app.editor);
                    assert_eq!(20, view.inner_height(doc));
                }),
            ),
            (
                Some(":quickfix-next<ret>"),
                Some(&|app| assert_location(app, "a.txt", 2, 3)),
            ),
            (
                Some(":qn 2<ret>"),
                Some(&|app| assert_location(app, "b.txt", 1, 3)),
            ),
            (
                Some(":quickfix-next<ret>"),
                Some(&|app| assert!(app.editor.is_err())),
            ),
            (
                Some(":quickfix-previous<ret>"),
                Some(&|app| assert_location(app, "a.txt", 3, 1)),
            ),
            // Lines added above an entry don't invalidate it.
            (
                Some("ggOnew<esc>:quickfix-last<ret>:quickfix-previous<ret>"),
                Some(&|app| assert_location(app, "a.txt", 4, 1)),
            ),
            // Deleted lines are skipped, enter opens the line under the cursor.
            (
                Some(":quickfix-open<ret>ggjxd:quickfix-first<ret>:quickfix-next<ret>"),
                Some(&|app| assert_location(app, "b.txt", 1, 3)),
            ),
            (
                Some(":quickfix-open<ret>gg<ret>"),
                Some(&|app| {
                    assert_location(app, "a.txt", 3, 3);
                    assert_eq!(2, app.editor.tab_pages.active_views().count());
                }),
            ),
            // The list survives closing its window.
            (
                Some(":quickfix-close<ret>:quickfix-next<ret>"),
                Some(&|app| {
                    assert_location(app, "b.txt", 1, 3);
                    assert_eq!(1, app.editor.tab_pages.active_views().count());
                }),
            ),
            (
                Some(":quickfix-open<ret><C-w>o:quickfix-close<ret>"),
                Some(&|app| {
                    assert_eq!(1, app.editor.tab_pages.active_views().count());
                    assert_ne!("[quickfix]", location(app).0);
                }),
            ),
            (Some(":qa!<ret>"), None),
        ],
        true,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn test_quickfix_default_keys() -> anyhow::Result<()> {
    let _guard = LOCK.lock().await;
    let _dir = workspace()?;
    let mut app = helpers::AppBuilder::new().build()?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("]q"),
                Some(&|app| assert!(app.editor.is_err(), "there is no list yet")),
            ),
            // Works from the quickfix window and from other windows.
            (Some(SEARCH), None),
            (Some("]q"), Some(&|app| assert_location(app, "a.txt", 2, 3))),
            (
                Some("]q]q"),
                Some(&|app| assert_location(app, "b.txt", 1, 3)),
            ),
            (Some("]q"), Some(&|app| assert!(app.editor.is_err()))),
            (Some("[q"), Some(&|app| assert_location(app, "a.txt", 3, 1))),
            (Some(":qa!<ret>"), None),
        ],
        true,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn test_quickfix_write_edits() -> anyhow::Result<()> {
    let _guard = LOCK.lock().await;
    let dir = workspace()?;
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    let mut app = helpers::AppBuilder::new().build()?;

    test_key_sequences(
        &mut app,
        vec![
            (Some(SEARCH), None),
            // Edit the first and last entry and remove the second one from the list.
            (
                Some("A!<esc>jxdA?<esc>"),
                Some(&|app| {
                    assert_eq!(2, list_text(app).lines().count());
                    // nothing is written yet
                    assert_eq!(format!("one\n  {NEEDLE} 1\n{NEEDLE} 2\n"), read("a.txt"));
                }),
            ),
            // A new list would discard the edits.
            (Some(SEARCH), Some(&|app| assert!(app.editor.is_err()))),
            (
                Some(":w<ret>"),
                Some(&|app| helpers::assert_status_not_error(&app.editor)),
            ),
            (
                Some("<esc>"),
                Some(&|app| {
                    assert_eq!(format!("one\n  {NEEDLE} 1!\n{NEEDLE} 2\n"), read("a.txt"));
                    assert_eq!(format!("x {NEEDLE} 3?\nlast\n"), read("b.txt"));
                    assert!(app.editor.documents().all(|doc| !doc.is_modified()));
                }),
            ),
            // Nothing is written if one of the lines changed or lost its location.
            (
                Some("gg:quickfix-next<ret>xchanged<ret><esc>:quickfix-open<ret>A#<esc>jA#<esc>:w<ret>"),
                Some(&|app| {
                    assert!(app.editor.is_err());
                    assert_eq!(format!("x {NEEDLE} 3?\nlast\n"), read("b.txt"));
                }),
            ),
            (Some(":qa!<ret>"), None),
        ],
        true,
    )
    .await
}

/// Replace the first `len` characters of the given lines with `text`.
fn rename(files: &[(&Path, &[u32])], len: u32, text: &str) -> lsp::WorkspaceEdit {
    let changes = files.iter().map(|(path, lines)| {
        let edits = lines.iter().map(|&line| {
            let range = lsp::Range::new(lsp::Position::new(line, 0), lsp::Position::new(line, len));
            lsp::TextEdit::new(range, text.to_string())
        });
        (Url::from_file_path(path).unwrap(), edits.collect())
    });
    lsp::WorkspaceEdit {
        changes: Some(changes.collect()),
        ..Default::default()
    }
}

fn apply_edit(app: &mut Application, edit: &lsp::WorkspaceEdit) {
    helix_term::quickfix::show_edits_of(&mut app.editor, |editor| {
        editor
            .apply_workspace_edit(OffsetEncoding::Utf8, edit)
            .unwrap()
    });
    helpers::assert_status_not_error(&app.editor);
}

#[tokio::test(flavor = "multi_thread")]
async fn test_quickfix_workspace_edit() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = |name: &str| dir.path().join(name);
    let read = |name: &str| std::fs::read_to_string(path(name)).unwrap();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        std::fs::write(path(name), "foo 1\nfoo 2\nbar 3\n")?;
    }
    let long = path("long.txt");
    std::fs::write(&long, "foo\n".repeat(500))?;
    let (a, b, c, d) = (path("a.txt"), path("b.txt"), path("c.txt"), path("d.txt"));
    let mut app = helpers::AppBuilder::new().with_file(&a, None).build()?;

    // Changes which are all visible don't open the list, and neither does a single one.
    apply_edit(&mut app, &rename(&[(&a, &[0, 1])], 3, "foo"));
    apply_edit(&mut app, &rename(&[(&b, &[0])], 3, "foo"));
    assert!(app.editor.quickfix.is_none());

    // Changes to the current file don't open it either, even if they aren't visible.
    app.editor.open(&long, Action::Replace)?;
    apply_edit(&mut app, &rename(&[(&long, &[0, 450, 499])], 3, "x"));
    assert!(app.editor.quickfix.is_none());
    app.editor.open(&a, Action::Replace)?;

    apply_edit(&mut app, &rename(&[(&a, &[0]), (&b, &[0, 1])], 3, "x"));
    assert_eq!("[quickfix]", location(&app).0);
    let lines = |app: &Application| -> Vec<String> {
        let text = list_text(app);
        text.lines()
            .map(|line| line.rsplit('/').next().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        ["a.txt:1:1: x 1", "b.txt:1:1: x 1", "b.txt:2:1: x 2"],
        lines(&app)[..]
    );

    // Changes that aren't saved yet stay in the list.
    apply_edit(
        &mut app,
        &rename(&[(&b, &[1]), (&c, &[0]), (&d, &[0])], 1, "yy"),
    );
    assert_eq!(
        [
            "a.txt:1:1: x 1",
            "b.txt:1:1: x 1",
            "b.txt:2:1: yy 2",
            "c.txt:1:1: yyoo 1",
            "d.txt:1:1: yyoo 1"
        ],
        lines(&app)[..]
    );
    assert_eq!("foo 1\nfoo 2\nbar 3\n", read("a.txt"));

    test_key_sequences(
        &mut app,
        vec![
            // Edit a line and remove a file from the list before saving.
            (Some("A!<esc>gexd:w<ret>"), None),
            (
                Some("<esc>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!("x 1!\nfoo 2\nbar 3\n", read("a.txt"));
                    assert_eq!("x 1\nyy 2\nbar 3\n", read("b.txt"));
                    assert_eq!("yyoo 1\nfoo 2\nbar 3\n", read("c.txt"));
                    assert_eq!("foo 1\nfoo 2\nbar 3\n", read("d.txt"));
                    let quickfix = app.editor.quickfix.as_ref().unwrap();
                    assert_eq!(1, quickfix.unsaved.len());
                }),
            ),
            (Some(":qa!<ret>"), None),
        ],
        true,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn test_quickfix_write_all() -> anyhow::Result<()> {
    let _guard = LOCK.lock().await;
    let dir = workspace()?;
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    let mut app = helpers::AppBuilder::new().build()?;

    test_key_sequences(
        &mut app,
        vec![
            (
                // With an anchor the matches on adjacent lines are found as one.
                Some(":quickfix-global-search ^.*quickfix_need[l]e<ret>"),
                Some(&|app| assert_eq!(3, list_text(app).lines().count())),
            ),
            (
                Some("jA!<esc>:wa<ret>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!(format!("one\n  {NEEDLE} 1\n{NEEDLE} 2!\n"), read("a.txt"));
                    assert!(app.editor.documents().all(|doc| !doc.is_modified()));
                }),
            ),
            (Some(":qa<ret>"), None),
        ],
        true,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn test_quickfix_protects_locations() -> anyhow::Result<()> {
    let _guard = LOCK.lock().await;
    let _dir = workspace()?;
    let mut app = helpers::AppBuilder::new().build()?;
    let original = std::cell::RefCell::new(String::new());
    let assert_rejected = |app: &Application| {
        assert!(app.editor.is_err());
        assert_eq!(*original.borrow(), list_text(app));
    };
    let line = |app: &Application, line: usize| {
        list_text(app)
            .lines()
            .nth(line)
            .unwrap_or_default()
            .to_string()
    };

    test_key_sequences(
        &mut app,
        vec![
            (
                Some(SEARCH),
                Some(&|app| *original.borrow_mut() = list_text(app)),
            ),
            (Some("d"), Some(&assert_rejected)),
            (Some("rx"), Some(&assert_rejected)),
            (Some("ix"), Some(&assert_rejected)),
            (Some("<esc>ox"), None),
            (
                Some("<esc>"),
                Some(&|app| assert_eq!(*original.borrow(), list_text(app))),
            ),
            (Some("ggJ"), Some(&assert_rejected)),
            // Only the text of the line is replaced.
            (
                Some("jxcnew<esc>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert!(line(app, 1).ends_with("a.txt:3:1: new"), "{}", line(app, 1));
                }),
            ),
            (
                Some("u"),
                Some(&|app| assert_eq!(*original.borrow(), list_text(app))),
            ),
            // The part of an edit which affects the text is applied.
            (
                Some("%st<ret>cT<esc>"),
                Some(&|app| assert_eq!(*original.borrow(), list_text(app))),
            ),
            // The empty line at the end can't be selected.
            (Some(",ge"), Some(&|app| assert_eq!(3, location(app).1))),
            (
                Some("lllj"),
                Some(&|app| assert_location(app, "[quickfix]", 3, 4)),
            ),
            (Some("gg20j"), Some(&|app| assert_eq!(3, location(app).1))),
            // Lines can be moved and removed.
            (
                Some("ggxdp"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert!(line(app, 0).contains("a.txt:3:1:"));
                    assert!(line(app, 1).contains("a.txt:2:3:"));
                }),
            ),
            (
                Some("gexd"),
                Some(&|app| {
                    assert_eq!(2, list_text(app).lines().count());
                    assert_location(app, "[quickfix]", 2, 1);
                }),
            ),
            (Some(":qa!<ret>"), None),
        ],
        true,
    )
    .await
}

/// The tests search the same directory, so they can't run at the same time.
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

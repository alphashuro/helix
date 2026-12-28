use super::*;

fn current_doc_text(editor: &helix_view::Editor) -> String {
    let (tree, nodes) = editor.tab_pages.active_parts();
    let view = tree.get(nodes, tree.focus);
    editor.document(view.doc).unwrap().text().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn test_tab_new_switch_close() -> anyhow::Result<()> {
    let file = tempfile::NamedTempFile::new()?;
    let mut app = helpers::AppBuilder::new()
        .with_file(file.path(), None)
        .build()?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("ihello<esc>:tabnew<ret>:new<ret>iworld<esc>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!(2, app.editor.tab_pages.len());
                    assert_eq!("world\n", current_doc_text(&app.editor));
                }),
            ),
            (
                Some(":tabprev<ret>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!("hello", current_doc_text(&app.editor));
                }),
            ),
            (
                Some(":tabnext<ret>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!("world\n", current_doc_text(&app.editor));
                }),
            ),
            (
                Some(":tabclose<ret>o<esc>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!(1, app.editor.tab_pages.len());
                    assert_eq!("hello\n", current_doc_text(&app.editor));
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn test_tab_close_preserves_split_views() -> anyhow::Result<()> {
    let file = tempfile::NamedTempFile::new()?;
    let mut app = helpers::AppBuilder::new()
        .with_file(file.path(), None)
        .build()?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("ihello<esc>:sp<ret>:tabnew<ret>:tabclose<ret>o<esc>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!(1, app.editor.tab_pages.len());
                    let (tree, nodes) = app.editor.tab_pages.active_parts();
                    assert_eq!(2, tree.views(nodes).count());
                    assert_eq!("hello\n", current_doc_text(&app.editor));
                }),
            ),
            (Some(":qa!<ret>"), None),
        ],
        true,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn test_tab_shared_document() -> anyhow::Result<()> {
    let file = tempfile::NamedTempFile::new()?;
    let path = file.path().to_path_buf();
    let mut app = helpers::AppBuilder::new().with_file(&path, None).build()?;

    let open_cmd = format!(":tabnew<ret>:o {}<ret>:tabclose<ret>o<esc>", path.display());
    test_key_sequences(
        &mut app,
        vec![
            (Some("ihello<esc>"), None),
            (
                Some(&open_cmd),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!(1, app.editor.tab_pages.len());
                    assert_eq!("hello\n", current_doc_text(&app.editor));
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn test_tab_picker_goto() -> anyhow::Result<()> {
    use helix_core::hashmap;
    use helix_term::keymap;

    let mut config = helpers::test_config();
    helix_term::keymap::merge_keys(
        &mut config.keys,
        hashmap!(
            helix_view::document::Mode::Normal => keymap!({ "Normal mode"
                "F2" => tab_picker,
            }),
        ),
    );
    let mut app = helpers::AppBuilder::new().with_config(config).build()?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("ihello<esc>:vsplit<ret>:tabnew<ret>:new<ret>iworld<esc>"),
                Some(&|app| {
                    assert_eq!(1, app.editor.tab_pages.active_index());
                }),
            ),
            (
                Some("<F2><ret>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!(0, app.editor.tab_pages.active_index());
                    assert!(current_doc_text(&app.editor).starts_with("hello"));
                }),
            ),
            // The command palette must open the picker as well.
            (
                Some("<F2><down><ret><space>?tab_picker<ret>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!(1, app.editor.tab_pages.active_index());
                }),
            ),
            (
                Some("<ret>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!(0, app.editor.tab_pages.active_index());
                }),
            ),
            (Some(":qa!<ret>"), None),
        ],
        true,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn test_tab_default_keys() -> anyhow::Result<()> {
    let assert_active = |app: &helix_term::application::Application, index: usize| {
        helpers::assert_status_not_error(&app.editor);
        assert_eq!(index, app.editor.tab_pages.active_index());
    };

    test_key_sequences(
        &mut helpers::AppBuilder::new().build()?,
        vec![
            (
                Some("]t"),
                Some(&|app| assert_active(app, 0)), // there is only one tab
            ),
            (
                Some(":tabnew<ret>:tabnew<ret>"),
                Some(&|app| assert_active(app, 2)),
            ),
            (Some("]t"), Some(&|app| assert_active(app, 0))),
            (Some("]t"), Some(&|app| assert_active(app, 1))),
            (Some("[t"), Some(&|app| assert_active(app, 0))),
            (Some("g<tab>"), Some(&|app| assert_active(app, 1))),
            (Some("g<S-tab>"), Some(&|app| assert_active(app, 0))),
            (
                Some("<space>t<down><ret>"),
                Some(&|app| assert_active(app, 1)),
            ),
            (
                Some("<space><tab><down><down><ret>"),
                Some(&|app| assert_active(app, 2)),
            ),
            (Some(":qa!<ret>"), None),
        ],
        true,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn test_tab_new_shows_current_document() -> anyhow::Result<()> {
    let file = tempfile::NamedTempFile::new()?;
    std::fs::write(file.path(), "line\n".repeat(300))?;
    let state = |app: &helix_term::application::Application| {
        let (view, doc) = helix_view::current_ref!(app.editor);
        let selection = doc.selection(view.id).clone();
        (doc.id(), selection, doc.view_offset(view.id))
    };
    let mut app = helpers::AppBuilder::new()
        .with_file(file.path(), None)
        .build()?;
    let before = std::cell::RefCell::new(None);

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("100ggzt:vsplit<ret>"),
                Some(&|app| {
                    assert_ne!(0, state(app).2.anchor);
                    before.replace(Some(state(app)));
                }),
            ),
            (
                Some(":tabnew<ret>"),
                Some(&|app| {
                    helpers::assert_status_not_error(&app.editor);
                    assert_eq!(1, app.editor.tab_pages.active_index());
                    assert_eq!(1, app.editor.tab_pages.active_views().count());
                    assert_eq!(1, app.editor.documents().count());
                    assert_eq!(*before.borrow(), Some(state(app)));
                }),
            ),
            // The tabs have separate cursors, and edits are visible in both.
            (
                Some("ggdd:tabprev<ret>"),
                Some(&|app| {
                    let (_, doc) = helix_view::current_ref!(app.editor);
                    assert!(doc.is_modified());
                    assert_ne!(0, state(app).1.primary().head);
                }),
            ),
            (Some(":qa!<ret>"), None),
        ],
        true,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn test_close_buffer_shown_in_other_tabs() -> anyhow::Result<()> {
    let [a, b] = [
        tempfile::NamedTempFile::new()?,
        tempfile::NamedTempFile::new()?,
    ];
    std::fs::write(a.path(), "a")?;
    std::fs::write(b.path(), "b")?;
    let open_b = format!(":o {}<ret>", b.path().display());
    let assert_tab = |app: &helix_term::application::Application, index, count, text: &str| {
        helpers::assert_status_not_error(&app.editor);
        assert_eq!(index, app.editor.tab_pages.active_index());
        assert_eq!(count, app.editor.tab_pages.len());
        assert_eq!(text, current_doc_text(&app.editor));
    };

    // Tabs that only show the closed buffer are closed.
    let mut app = helpers::AppBuilder::new()
        .with_file(a.path(), None)
        .build()?;
    test_key_sequences(
        &mut app,
        vec![
            (
                Some(&format!(":tabnew<ret>:tabnew<ret>{open_b}")),
                Some(&|app| assert_tab(app, 2, 3, "b")),
            ),
            (
                Some(&format!(":bc {}<ret>", a.path().display())),
                Some(&|app| assert_tab(app, 0, 1, "b")),
            ),
        ],
        false,
    )
    .await?;

    // Others switch to their previous buffer.
    let mut app = helpers::AppBuilder::new()
        .with_file(a.path(), None)
        .build()?;
    test_key_sequences(
        &mut app,
        vec![
            (
                Some(&format!("{open_b}:tabnew<ret>:bc<ret>")),
                Some(&|app| assert_tab(app, 1, 2, "a")),
            ),
            (
                Some(":tabprev<ret>"),
                Some(&|app| assert_tab(app, 0, 2, "a")),
            ),
        ],
        false,
    )
    .await?;

    // An empty scratch buffer is kept while another tab shows it.
    let mut app = helpers::AppBuilder::new().build()?;
    test_key_sequences(
        &mut app,
        vec![
            (
                Some(&format!(":tabnew<ret>{open_b}")),
                Some(&|app| assert_tab(app, 1, 2, "b")),
            ),
            (
                Some(":tabprev<ret>"),
                Some(&|app| {
                    assert_eq!(0, app.editor.tab_pages.active_index());
                    let (_, doc) = helix_view::current_ref!(app.editor);
                    assert!(doc.path().is_none());
                }),
            ),
        ],
        false,
    )
    .await
}

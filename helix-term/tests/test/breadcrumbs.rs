use super::*;

use helix_term::application::Application;
use helix_view::current_ref;

/// Height of the text and whether the breadcrumbs are visible.
fn layout(app: &Application) -> (usize, bool) {
    let (view, doc) = current_ref!(app.editor);
    let breadcrumbs = view.breadcrumbs_area(doc);
    let inner = view.inner_area(doc);
    let top = breadcrumbs.map_or(view.area.y, |area| area.bottom());
    assert_eq!(top, inner.y);
    assert_eq!(view.inner_height(doc), inner.height as usize);
    (view.inner_height(doc), breadcrumbs.is_some())
}

#[tokio::test(flavor = "multi_thread")]
async fn breadcrumbs_layout() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("a.txt");
    std::fs::write(&path, "line\n".repeat(500))?;

    // Buffers without a path don't have breadcrumbs.
    let app = helpers::AppBuilder::new().build()?;
    let (height, visible) = layout(&app);
    assert!(!visible);

    let mut app = helpers::AppBuilder::new().with_file(&path, None).build()?;
    test_key_sequences(
        &mut app,
        vec![
            (
                // The last line on the screen is directly above the statusline.
                Some("gb"),
                Some(&|app| {
                    assert_eq!((height - 1, true), layout(app));
                    let (view, doc) = current_ref!(app.editor);
                    let text = doc.text().slice(..);
                    let range = doc.selection(view.id).primary();
                    let scrolloff = app.editor.config().scrolloff;
                    assert_eq!(height - 2 - scrolloff, range.cursor_line(text));
                }),
            ),
            (
                Some(":set breadcrumbs false<ret>"),
                Some(&|app| assert_eq!((height, false), layout(app))),
            ),
        ],
        false,
    )
    .await
}

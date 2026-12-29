use super::*;

use helix_term::application::Application;

fn cursor_line(app: &Application) -> String {
    let (view, doc) = helix_view::current_ref!(app.editor);
    assert!(app.editor.is_directory_buffer(doc.id()));
    let text = doc.text().slice(..);
    let line = doc.selection(view.id).primary().cursor_line(text);
    text.line(line).to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn file_explorer_focuses_current_file() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(dir.path().join("sub"))?;
    // More files than fit on the screen.
    for i in 100..300 {
        std::fs::write(dir.path().join(format!("{i}.txt")), "text")?;
    }
    std::fs::write(dir.path().join(".hidden"), "text")?;

    // The file is focused, or the first entry if the file isn't listed.
    for (file, expected) in [("250.txt", "250.txt\n"), (".hidden", "sub/\n")] {
        let mut app = helpers::AppBuilder::new()
            .with_file(dir.path().join(file), None)
            .build()?;
        test_key_sequence(
            &mut app,
            Some("<space>."),
            Some(&|app| {
                assert_eq!(expected, cursor_line(app));
                let (view, doc) = helix_view::current_ref!(app.editor);
                let text = doc.text().slice(..);
                let cursor = doc.selection(view.id).primary().cursor(text);
                assert!(view.screen_coords_at_pos(doc, text, cursor).is_some());
            }),
            false,
        )
        .await?;
    }
    Ok(())
}

use super::*;

use helix_stdx::path;

#[tokio::test(flavor = "multi_thread")]
async fn file_picker_focuses_directories() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(dir.path().join("sub"))?;
    for file in ["sub/one.txt", "sub/two.txt", "zzz.txt"] {
        std::fs::write(dir.path().join(file), file)?;
    }
    let open_picker = format!(":o {}<ret>", dir.path().display());
    let current_path = |app: &helix_term::application::Application| {
        let (_, doc) = helix_view::current_ref!(app.editor);
        doc.path().map(|path| path.to_path_buf())
    };
    let expected = |file: &str| Some(path::normalize(dir.path().join(file)));

    test_key_sequences(
        &mut AppBuilder::new().build()?,
        vec![
            (Some(&open_picker), None),
            // Enter shows the content of the directory without opening anything.
            (
                Some("<ret>"),
                Some(&|app| assert_eq!(current_path(app), None)),
            ),
            (Some("<down>"), None),
            (
                Some("<ret>"),
                Some(&|app| assert_eq!(current_path(app), expected("sub/two.txt"))),
            ),
            // Escape returns to the parent directory.
            (Some(&open_picker), None),
            (Some("<ret>"), None),
            (Some("<esc>"), None),
            // The last entry is outside of the directory again.
            (Some("<end>"), None),
            (
                Some("<ret>"),
                Some(&|app| assert_eq!(current_path(app), expected("zzz.txt"))),
            ),
        ],
        false,
    )
    .await
}

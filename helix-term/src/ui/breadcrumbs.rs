//! The path of a file and the symbols around the cursor, shown at the top of a view.

use std::{cmp::Reverse, collections::HashSet, path::Component};

use helix_core::{
    movement::skip_while,
    syntax::{self, QueryMatchIterEvent},
    unicode::width::UnicodeWidthStr,
    RopeSlice, Syntax,
};
use helix_view::{
    graphics::{Rect, Style},
    Document, Theme, View,
};
use tui::buffer::Buffer as Surface;

const SEPARATOR: &str = " › ";
const ELLIPSIS: &str = "…";
/// Names can be arbitrary code, for example the type of an `impl` block.
const MAX_NAME_LEN: usize = 60;

pub fn render(
    doc: &Document,
    view: &View,
    theme: &Theme,
    loader: &syntax::Loader,
    area: Rect,
    surface: &mut Surface,
) {
    let style = theme
        .try_get("ui.breadcrumbs")
        .unwrap_or_else(|| theme.get("ui.text"));
    let muted_style = theme
        .try_get_exact("ui.breadcrumbs.separator")
        .unwrap_or_else(|| Style {
            fg: theme.get("comment").fg,
            ..Style::default()
        });

    let mut crumbs: Vec<(String, Style)> = doc
        .relative_path()
        .into_iter()
        .flat_map(|path| path.components())
        // The separators replace the slash at the start of absolute paths.
        .filter(|component| !matches!(component, Component::RootDir))
        .map(|component| (component.as_os_str().to_string_lossy().into(), muted_style))
        .collect();
    if let Some((_, file_style)) = crumbs.last_mut() {
        *file_style = style;
    }

    if let Some(syntax) = doc.syntax() {
        let text = doc.text().slice(..);
        let cursor = doc.selection(view.id).primary().cursor(text);
        let symbols = symbols_at(syntax, loader, text, cursor);
        crumbs.extend(symbols.into_iter().map(|name| (name, style)));
    }

    // Remove crumbs from the start if there is not enough space.
    let area = area.clip_left(1);
    let available = area.width as usize;
    let skipped = skipped_crumbs(crumbs.iter().map(|(name, _)| name.width()), available);
    if skipped > 0 {
        crumbs.drain(..skipped);
        crumbs.insert(0, (ELLIPSIS.to_string(), muted_style));
    }

    let mut x = area.x;
    for (i, (name, style)) in crumbs.iter().enumerate() {
        let separator = (SEPARATOR, muted_style);
        let parts = (i > 0).then_some(separator);
        for (part, style) in parts.into_iter().chain([(name.as_str(), *style)]) {
            let width = area.right().saturating_sub(x) as usize;
            x = surface.set_stringn(x, area.y, part, width, style).0;
        }
    }
}

/// The number of crumbs at the start that have to be replaced by an ellipsis to fit the others.
/// The last one is always kept.
fn skipped_crumbs(widths: impl Iterator<Item = usize>, available: usize) -> usize {
    let widths: Vec<_> = widths.collect();
    let separator = SEPARATOR.width();
    let mut total = widths.iter().sum::<usize>() + separator * widths.len().saturating_sub(1);
    let mut skipped = 0;
    let mut ellipsis = 0;
    while total + ellipsis > available && skipped + 1 < widths.len() {
        total -= widths[skipped] + separator;
        ellipsis = ELLIPSIS.width() + separator;
        skipped += 1;
    }
    skipped
}

/// Names of the definitions that contain the cursor, starting with the outermost one.
fn symbols_at(
    syntax: &Syntax,
    loader: &syntax::Loader,
    text: RopeSlice,
    cursor: usize,
) -> Vec<String> {
    // In the indentation use the definition that starts on the line.
    let line_start = text.line_to_char(text.char_to_line(cursor));
    let is_blank = |c: char| c == ' ' || c == '\t';
    let cursor = if text.slice(line_start..cursor).chars().all(is_blank) {
        skip_while(text, cursor, is_blank).unwrap_or(cursor)
    } else {
        cursor
    };
    let cursor = text.char_to_byte(cursor) as u32;

    let mut symbols = Vec::new();
    // The same definition can match multiple patterns.
    let mut names = HashSet::new();
    let mut matches = syntax.tags(text, loader, cursor..cursor + 1);
    while let Some(event) = matches.next() {
        let QueryMatchIterEvent::Match(mat) = event else {
            continue;
        };
        let Some(tags) = loader.tag_query(matches.current_language()) else {
            continue;
        };
        let name_capture = tags.query.get_capture("name");
        let mut scope = None;
        let mut name = None::<std::ops::Range<u32>>;
        for node in mat.nodes.iter() {
            let range = node.node.byte_range();
            let capture = tags.query.capture_name(node.capture);
            if capture == "scope" || capture.starts_with("definition.") {
                scope = Some(range);
            } else if name_capture == Some(node.capture) {
                // Multiple captures include everything in between.
                name = Some(match name {
                    Some(name) => name.start.min(range.start)..name.end.max(range.end),
                    None => range,
                });
            }
        }
        // Without a name only the name itself is captured, not the definition around it.
        let (Some(scope), Some(name)) = (scope, name) else {
            continue;
        };
        if scope.contains(&cursor) && names.insert(name.start) {
            symbols.push((scope.start, Reverse(scope.end), name));
        }
    }
    symbols.sort_by_key(|(start, end, _)| (*start, *end));
    symbols
        .into_iter()
        .map(|(_, _, name)| display_name(text.byte_slice(name.start as usize..name.end as usize)))
        .filter(|name| !name.is_empty())
        .collect()
}

/// Put the name on a single line and limit its length.
fn display_name(name: RopeSlice) -> String {
    let mut result = String::new();
    let mut len = 0;
    for char in name.chars() {
        let char = if char.is_whitespace() { ' ' } else { char };
        if char == ' ' && (result.is_empty() || result.ends_with(' ')) {
            continue;
        }
        if len == MAX_NAME_LEN {
            result.push_str(ELLIPSIS);
            break;
        }
        result.push(char);
        len += 1;
    }
    result.truncate(result.trim_end().len());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_core::Rope;

    /// `|` is the cursor.
    #[track_caller]
    fn check(language: &str, source: &str, expected: &[&str]) {
        let loader = helix_core::config::default_lang_loader();
        let cursor = source.chars().position(|c| c == '|').unwrap();
        let text = Rope::from(source.replacen('|', "", 1));
        let language = loader.language_for_name(language).unwrap();
        let syntax = Syntax::new(text.slice(..), language, &loader).unwrap();
        assert_eq!(
            symbols_at(&syntax, &loader, text.slice(..), cursor),
            expected,
            "{source}"
        );
    }

    #[test]
    fn rust_symbols() {
        let source = "mod a {\n    impl<T> Display\n        for B<T> {\n        fn c() {\n            |x();\n        }\n    }\n}\nfn d() {}\n";
        check("rust", source, &["a", "impl<T> Display for B<T>", "c"]);
        check("rust", "struct A;\n\n|\nfn b() {}\n", &[]);
        check("rust", "mod a {\n |   fn b() {}\n}\n", &["a", "b"]);
        check("rust", "fn a() {}\n|", &[]);
        check("rust", "|", &[]);
    }

    #[test]
    fn other_languages() {
        for (language, source, expected) in [
            (
                "python",
                "class A:\n    def b(self):\n        |pass\n",
                &["A", "b"][..],
            ),
            ("go", "// doc\nfunc (a *A) B() {\n\t|x()\n}\n", &["B"]),
            (
                "javascript",
                "class A {\n  constructor() {\n    |x()\n  }\n}\n",
                &["A", "constructor"],
            ),
            (
                "typescript",
                "class A {\n  b() {\n    const c = () => { |x() }\n  }\n}\n",
                &["A", "b", "c"],
            ),
            ("typescript", "enum A { |B }\n", &["A"]),
            ("c", "static char **a(int b) {\n  |x();\n}\n", &["a"]),
            ("c", "struct a {\n  int |b;\n};\n", &["a"]),
            (
                "cpp",
                "namespace a {\nclass B {\n  int &c() { |x(); }\n};\n}\n",
                &["a", "B", "c"],
            ),
            ("cpp", "void A::b() {\n  |x();\n}\n", &["A::b"]),
            (
                "java",
                "class A {\n  @Override\n  public void b() {\n    |x();\n  }\n}\n",
                &["A", "b"],
            ),
            (
                "kotlin",
                "class A {\n  fun b() {\n    |x()\n  }\n}\n",
                &["A", "b"],
            ),
            ("bash", "a() {\n  |x\n}\n", &["a"]),
            ("toml", "[a.b]\nc = |1\n", &["a.b"]),
            ("markdown", "# A\n\n## B\n\ntext|\n\n## C\n", &["A", "B"]),
            (
                "protobuf",
                "message A {\n  message B {\n    |int32 c = 1;\n  }\n}\n",
                &["A", "B"],
            ),
            ("wgsl", "fn a() {\n  |x();\n}\n", &["a"]),
        ] {
            check(language, source, expected);
        }
    }

    #[test]
    fn long_names() {
        assert_eq!(display_name("a\n    b ".into()), "a b");
        let name = "a".repeat(MAX_NAME_LEN);
        assert_eq!(display_name(name.as_str().into()), name);
        assert_eq!(
            display_name(format!("{name}b").as_str().into()),
            format!("{name}…")
        );
    }

    #[test]
    fn skip_crumbs_without_space() {
        let skipped = |available| skipped_crumbs([5, 5, 5].into_iter(), available);
        assert_eq!(skipped(21), 0);
        assert_eq!(skipped(20), 1); // … › 5 › 5
        assert_eq!(skipped(17), 1);
        assert_eq!(skipped(16), 2);
        assert_eq!(skipped(2), 2);
        assert_eq!(skipped_crumbs([].into_iter(), 0), 0);
    }
}

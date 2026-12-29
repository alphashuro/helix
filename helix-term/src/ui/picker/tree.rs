//! A tree layout for pickers over files, modelled after [broot](https://dystroy.org/broot).
//!
//! Without a query the tree is opened breadth-first and only as deep as fits on the screen.
//! Entries which don't fit are summarized as "n unlisted". With a query, the best matches which
//! fit on the screen are shown together with their parent directories.

use std::{
    collections::{HashMap, VecDeque},
    ffi::OsStr,
    path::{Path, PathBuf},
};

use helix_core::movement::Direction;
use nucleo::Snapshot;

/// Index of the root in [`FileTree::dirs`].
const ROOT: usize = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Node {
    /// Index into [`FileTree::dirs`].
    Dir(usize),
    /// Index of the item in the matcher.
    File(u32),
}

#[derive(Debug)]
struct Dir {
    /// Path relative to the root of the picker.
    path: PathBuf,
    parent: usize,
    children: Vec<Node>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RowKind {
    /// The directory all other rows are in. This row can't be selected.
    Root,
    Dir {
        id: usize,
        /// Whether none of the directory's content is shown.
        closed: bool,
        /// The best matching file in this directory, if there is a query.
        best_match: Option<u32>,
    },
    File(u32),
    /// Entries of a directory which don't fit on the screen.
    Unlisted(usize),
    /// Matches in a directory which don't fit on the screen.
    MoreMatches(usize),
}

impl RowKind {
    fn node(&self) -> Option<Node> {
        match *self {
            Self::Dir { id, .. } => Some(Node::Dir(id)),
            Self::File(idx) => Some(Node::File(idx)),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Row {
    /// The branches drawn in front of the entry.
    pub branches: String,
    pub kind: RowKind,
}

/// The visible part of a directory.
#[derive(Default)]
struct Listing {
    children: Vec<Node>,
    unlisted: usize,
    more_matches: usize,
    best_match: Option<u32>,
}

/// The state to return to when leaving a focused directory.
struct Focus {
    dir: usize,
    selected: Node,
    query: String,
}

pub struct FileTree<T> {
    root: PathBuf,
    path_fn: fn(&T) -> &Path,

    dirs: Vec<Dir>,
    dir_ids: HashMap<PathBuf, usize>,
    /// The directory of each item in the matcher.
    file_dirs: Vec<usize>,

    /// The directory which is currently shown.
    focus: usize,
    focus_history: Vec<Focus>,

    rows: Vec<Row>,
    height: usize,
    needs_layout: bool,
    /// Index of the selected row.
    cursor: usize,
    /// Index of the first visible row.
    offset: usize,
    /// The entry the user moved to. `None` follows the first entry or the best match.
    selected: Option<Node>,
}

impl<T: Send + Sync + 'static> FileTree<T> {
    pub fn new(root: PathBuf, path_fn: fn(&T) -> &Path) -> Self {
        Self {
            root,
            path_fn,
            dirs: vec![Dir {
                path: PathBuf::new(),
                parent: ROOT,
                children: Vec::new(),
            }],
            dir_ids: HashMap::from([(PathBuf::new(), ROOT)]),
            file_dirs: Vec::new(),
            focus: ROOT,
            focus_history: Vec::new(),
            rows: Vec::new(),
            height: 0,
            needs_layout: true,
            cursor: 0,
            offset: 0,
            selected: None,
        }
    }

    /// Bring the rows up to date with the matcher.
    pub fn update(&mut self, snapshot: &Snapshot<T>, changed: bool, height: usize) {
        if !(changed || self.needs_layout || self.height != height) {
            return;
        }
        // Items are only ever appended to the matcher.
        for idx in self.file_dirs.len() as u32..snapshot.item_count() {
            let Some(item) = snapshot.get_item(idx) else {
                break;
            };
            self.push((self.path_fn)(item.data));
        }
        let has_query = !snapshot.pattern().column_pattern(0).atoms.is_empty();
        if !has_query {
            self.layout(height, self.list_all(height), None);
            return;
        }

        let match_dirs: Vec<_> = snapshot
            .matched_items(..)
            .map(|item| {
                let dir = self.relative_path(item.data).parent();
                dir.and_then(|dir| self.dir_ids.get(dir))
                    .copied()
                    .unwrap_or(ROOT)
            })
            .collect();
        let (listings, best_match) = self.list_matches(height, &match_dirs, |n| {
            self.index_of(snapshot, snapshot.get_matched_item(n as u32)?.data)
        });
        self.layout(height, listings, best_match);
    }

    /// The index of a matched item, which nucleo doesn't expose.
    fn index_of(&self, snapshot: &Snapshot<T>, item: &T) -> Option<u32> {
        let path = self.relative_path(item);
        let dir = *self.dir_ids.get(path.parent()?)?;
        self.dirs[dir]
            .children
            .iter()
            .find_map(|child| match child {
                Node::File(idx) => snapshot
                    .get_item(*idx)
                    .is_some_and(|other| std::ptr::eq(other.data, item))
                    .then_some(*idx),
                Node::Dir(_) => None,
            })
    }

    /// Add the next item of the matcher. Paths must be added in the order they are displayed in.
    fn push(&mut self, path: &Path) {
        let path = path.strip_prefix(&self.root).unwrap_or(path);
        let idx = self.file_dirs.len() as u32;
        let dir = self.dir_id(path.parent().unwrap_or(Path::new("")));
        self.dirs[dir].children.push(Node::File(idx));
        self.file_dirs.push(dir);
    }

    fn dir_id(&mut self, path: &Path) -> usize {
        if let Some(id) = self.dir_ids.get(path) {
            return *id;
        }
        let parent = self.dir_id(path.parent().unwrap_or(Path::new("")));
        let id = self.dirs.len();
        self.dirs.push(Dir {
            path: path.to_path_buf(),
            parent,
            children: Vec::new(),
        });
        self.dirs[parent].children.push(Node::Dir(id));
        self.dir_ids.insert(path.to_path_buf(), id);
        id
    }

    fn parent(&self, node: Node) -> usize {
        match node {
            Node::Dir(id) => self.dirs[id].parent,
            Node::File(idx) => self.file_dirs[idx as usize],
        }
    }

    /// The directories from the focused one (exclusive) down to `dir` (inclusive), innermost
    /// first.
    fn dirs_below_focus(&self, mut dir: usize) -> Vec<usize> {
        let mut dirs = Vec::new();
        while dir != self.focus && dir != ROOT {
            dirs.push(dir);
            dir = self.dirs[dir].parent;
        }
        dirs
    }

    fn layout(
        &mut self,
        height: usize,
        listings: HashMap<usize, Listing>,
        best_match: Option<u32>,
    ) {
        self.height = height;
        self.needs_layout = false;

        self.rows.clear();
        self.rows.push(Row {
            branches: String::new(),
            kind: RowKind::Root,
        });
        push_rows(&mut self.rows, &listings, self.focus, "");
        // Keep the selection on the same entry, or the closest parent which is still visible.
        let mut selected = self.selected;
        self.cursor = loop {
            match selected {
                Some(node) => {
                    if let Some(row) = self.row_of(node) {
                        break row;
                    }
                    let parent = self.parent(node);
                    selected =
                        (parent != self.focus && parent != ROOT).then_some(Node::Dir(parent));
                }
                None => {
                    break best_match
                        .and_then(|idx| self.row_of(Node::File(idx)))
                        .unwrap_or(1)
                }
            }
        };
        self.scroll_to_cursor();
    }

    fn row_of(&self, node: Node) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| row.kind.node() == Some(node))
    }

    /// List everything in the focused directory, then fill the remaining rows by opening
    /// directories level by level, taking turns between the directories of a level.
    fn list_all(&self, height: usize) -> HashMap<usize, Listing> {
        let budget = height.saturating_sub(1);
        let child_dirs = |children: &[Node]| -> VecDeque<usize> {
            children
                .iter()
                .filter_map(|child| match child {
                    Node::Dir(id) => Some(*id),
                    Node::File(_) => None,
                })
                .collect()
        };

        let children = &self.dirs[self.focus].children;
        let mut shown = HashMap::from([(self.focus, children.len())]);
        let mut used = children.len();
        let mut level = child_dirs(children);
        while used < budget && !level.is_empty() {
            let mut next_level = VecDeque::new();
            while used < budget {
                let Some(dir) = level.pop_front() else {
                    break;
                };
                let count = shown.entry(dir).or_insert(0);
                if let Some(child) = self.dirs[dir].children.get(*count) {
                    *count += 1;
                    used += 1;
                    if let Node::Dir(id) = child {
                        next_level.push_back(*id);
                    }
                    level.push_back(dir);
                }
            }
            level = next_level;
        }

        shown
            .into_iter()
            .filter_map(|(dir, count)| {
                let children = &self.dirs[dir].children;
                let mut listing = Listing::default();
                if count == children.len() {
                    listing.children = children.clone();
                } else if count > 1 {
                    // The last row is used for the number of unlisted entries.
                    listing.children = children[..count - 1].to_vec();
                    listing.unlisted = children.len() - (count - 1);
                } else {
                    // Only the number of entries would be visible, keep the directory closed.
                    return None;
                }
                Some((dir, listing))
            })
            .collect()
    }

    /// List the best matches with their parents. Also returns the best match.
    ///
    /// `match_dirs` are the directories of all matches, best match first, and `file_index` returns
    /// the item index of the nth match. It is only called for matches which are listed.
    fn list_matches(
        &self,
        height: usize,
        match_dirs: &[usize],
        file_index: impl Fn(usize) -> Option<u32>,
    ) -> (HashMap<usize, Listing>, Option<u32>) {
        // Parents always have a lower id than their children.
        let mut in_focus = vec![false; self.dirs.len()];
        in_focus[self.focus] = true;
        for id in self.focus + 1..self.dirs.len() {
            in_focus[id] = in_focus[self.dirs[id].parent];
        }
        // Number of matches in each directory, including its subdirectories.
        let mut totals = vec![0; self.dirs.len()];
        for dir in match_dirs {
            totals[*dir] += 1;
        }
        for id in (1..self.dirs.len()).rev() {
            totals[self.dirs[id].parent] += totals[id];
        }

        // Leave space for the root.
        let budget = height.saturating_sub(1);
        // `more_matches` of a listing is the number of matches in the directory which are neither
        // listed nor in a listed subdirectory. It takes up a row unless it is zero.
        let mut listings = HashMap::from([(
            self.focus,
            Listing {
                more_matches: totals[self.focus],
                ..Default::default()
            },
        )]);
        let mut used = usize::from(totals[self.focus] > 0);
        let mut files = Vec::new();

        for (n, dir) in match_dirs.iter().enumerate() {
            if !in_focus[*dir] {
                continue;
            }
            let mut new_dirs = self.dirs_below_focus(*dir);
            let listed = new_dirs
                .iter()
                .position(|dir| listings.contains_key(dir))
                .unwrap_or(new_dirs.len());
            let parent = new_dirs.get(listed).copied().unwrap_or(self.focus);
            new_dirs.truncate(listed);

            // What remains in the listed parent and in each new directory, innermost first.
            let mut moved = 1;
            let mut remaining = Vec::with_capacity(new_dirs.len());
            for dir in &new_dirs {
                remaining.push(totals[*dir] - moved);
                moved = totals[*dir];
            }
            let parent_remaining = listings[&parent].more_matches - moved;

            let new_used = used + 1 + new_dirs.len()
                + remaining.iter().filter(|count| **count > 0).count()
                // The parent had a row for at least this match.
                - usize::from(parent_remaining == 0);
            // The best match is always listed. Later matches may still fit if they are in a
            // directory which is already listed.
            if new_used > budget && !files.is_empty() {
                continue;
            }
            let Some(idx) = file_index(n) else {
                continue;
            };
            used = new_used;
            if let Some(listing) = listings.get_mut(&parent) {
                listing.more_matches = parent_remaining;
            }
            for (dir, more_matches) in new_dirs.into_iter().zip(remaining) {
                let listing = Listing {
                    more_matches,
                    best_match: Some(idx),
                    ..Default::default()
                };
                listings.insert(dir, listing);
            }
            files.push(idx);
        }

        let best = files.first().copied();
        // Items are in display order.
        files.sort_unstable();
        for idx in files {
            let mut node = Node::File(idx);
            loop {
                let parent = self.parent(node);
                let children = &mut listings.entry(parent).or_default().children;
                // All files of a directory are adjacent, so it can only be the last child.
                if children.last() == Some(&node) {
                    break;
                }
                children.push(node);
                if parent == self.focus {
                    break;
                }
                node = Node::Dir(parent);
            }
        }
        (listings, best)
    }

    fn scroll_to_cursor(&mut self) {
        let height = self.height.max(1);
        if self.cursor <= 1 && height > 1 {
            // Reveal the root as well.
            self.offset = 0;
        }
        self.offset = self
            .offset
            .min(self.rows.len().saturating_sub(height))
            .clamp((self.cursor + 1).saturating_sub(height), self.cursor);
    }

    fn set_cursor(&mut self, row: usize) {
        self.cursor = row;
        self.selected = self.selected_node();
        self.scroll_to_cursor();
    }

    /// The rows matching `filter` and the position of the cursor within them, which is `Err` with
    /// the position of the next row if the cursor is on another row.
    fn candidates(&self, filter: impl Fn(Node) -> bool) -> (Vec<usize>, Result<usize, usize>) {
        let rows: Vec<_> = (0..self.rows.len())
            .filter(|row| self.rows[*row].kind.node().is_some_and(&filter))
            .collect();
        let position = rows.binary_search(&self.cursor);
        (rows, position)
    }

    /// Move to the next or previous entry, wrapping around at the ends.
    pub fn move_by_one(&mut self, direction: Direction, only_files: bool) {
        let (rows, position) = self.candidates(|node| !only_files || matches!(node, Node::File(_)));
        if rows.is_empty() {
            return;
        }
        let next = match (direction, position) {
            (Direction::Forward, Ok(pos)) => pos + 1,
            (Direction::Forward, Err(pos)) => pos,
            (Direction::Backward, Ok(pos) | Err(pos)) => pos + rows.len() - 1,
        };
        self.set_cursor(rows[next % rows.len()]);
    }

    pub fn move_page(&mut self, direction: Direction) {
        let (rows, position) = self.candidates(|_| true);
        if rows.is_empty() {
            return;
        }
        let (Ok(position) | Err(position)) = position;
        let next = match direction {
            Direction::Forward => position + self.height,
            Direction::Backward => position.saturating_sub(self.height),
        };
        self.set_cursor(rows[next.min(rows.len() - 1)]);
    }

    pub fn move_to_start(&mut self) {
        if let Some(row) = self.candidates(|_| true).0.first() {
            self.set_cursor(*row);
        }
    }

    pub fn move_to_end(&mut self) {
        if let Some(row) = self.candidates(|_| true).0.last() {
            self.set_cursor(*row);
        }
    }

    /// Select the first entry or best match after the query changed.
    pub fn reset_selection(&mut self) {
        self.selected = None;
        self.offset = 0;
        self.needs_layout = true;
    }

    pub fn selected_node(&self) -> Option<Node> {
        self.rows.get(self.cursor)?.kind.node()
    }

    /// Absolute path of the selected entry if it is a directory.
    pub fn selected_dir(&self) -> Option<PathBuf> {
        match self.selected_node()? {
            Node::Dir(id) => Some(self.root.join(self.dir_path(id))),
            Node::File(_) => None,
        }
    }

    /// Show only the content of the selected directory. Returns `false` if the selected entry is
    /// not a directory.
    pub fn focus_selected(&mut self, query: String) -> bool {
        let Some(selected @ Node::Dir(dir)) = self.selected_node() else {
            return false;
        };
        self.focus_history.push(Focus {
            dir: self.focus,
            selected,
            query,
        });
        self.set_focus(dir);
        true
    }

    /// Return to the state before the last call of [`Self::focus_selected`]. Returns the query of
    /// that state and the entry which was selected, which has to be passed to [`Self::select`]
    /// after restoring the query.
    pub fn unfocus(&mut self) -> Option<(String, Node)> {
        let previous = self.focus_history.pop()?;
        self.set_focus(previous.dir);
        Some((previous.query, previous.selected))
    }

    pub fn select(&mut self, node: Node) {
        self.selected = Some(node);
    }

    fn set_focus(&mut self, dir: usize) {
        self.focus = dir;
        // The rows are outdated, don't allow selecting them until the next layout.
        self.rows.clear();
        self.cursor = 0;
        self.reset_selection();
    }

    /// Absolute path of the directory which is currently shown.
    pub fn focused_path(&self) -> PathBuf {
        let path = self.dir_path(self.focus);
        if path.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.root.join(path)
        }
    }

    /// Path of an item relative to the root of the picker.
    pub fn relative_path<'a>(&self, item: &'a T) -> &'a Path {
        let path = (self.path_fn)(item);
        path.strip_prefix(&self.root).unwrap_or(path)
    }

    /// Path of a directory relative to the root of the picker.
    pub fn dir_path(&self, id: usize) -> &Path {
        &self.dirs[id].path
    }

    /// The visible rows and whether they are selected.
    pub fn visible_rows(&self) -> impl Iterator<Item = (&Row, bool)> {
        self.rows
            .iter()
            .enumerate()
            .skip(self.offset)
            .take(self.height)
            .map(|(i, row)| (row, i == self.cursor && row.kind.node().is_some()))
    }
}

fn push_rows(rows: &mut Vec<Row>, listings: &HashMap<usize, Listing>, dir: usize, indent: &str) {
    let Some(listing) = listings.get(&dir) else {
        return;
    };
    let has_summary = listing.unlisted > 0 || listing.more_matches > 0;
    let mut children = listing.children.iter().peekable();
    while let Some(child) = children.next() {
        let is_last = children.peek().is_none() && !has_summary;
        let branches = format!("{indent}{}", if is_last { "└──" } else { "├──" });
        match *child {
            Node::File(idx) => rows.push(Row {
                branches,
                kind: RowKind::File(idx),
            }),
            Node::Dir(id) => {
                let listing = listings.get(&id);
                rows.push(Row {
                    branches,
                    kind: RowKind::Dir {
                        id,
                        closed: listing.is_none(),
                        best_match: listing.and_then(|listing| listing.best_match),
                    },
                });
                let indent = format!("{indent}{}", if is_last { "   " } else { "│  " });
                push_rows(rows, listings, id, &indent);
            }
        }
    }
    if has_summary {
        rows.push(Row {
            branches: format!("{indent}└──"),
            kind: if listing.unlisted > 0 {
                RowKind::Unlisted(listing.unlisted)
            } else {
                RowKind::MoreMatches(listing.more_matches)
            },
        });
    }
}

/// Case-insensitive order of file names, as used by the tree.
pub fn compare_file_names(a: &OsStr, b: &OsStr) -> std::cmp::Ordering {
    let lowercase = |name: &OsStr| {
        name.as_encoded_bytes()
            .to_vec()
            .into_iter()
            .map(|byte| byte.to_ascii_lowercase())
    };
    lowercase(a).cmp(lowercase(b)).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILES: &[&str] = &[
        "a/one.rs",
        "a/sub/deep.rs",
        "a/two.rs",
        "b/1",
        "b/2",
        "b/3",
        "b/4",
        "c.rs",
    ];

    fn tree(files: &[&str]) -> FileTree<PathBuf> {
        let mut tree = FileTree::new(PathBuf::from("/root"), |path: &PathBuf| path.as_path());
        for file in files {
            tree.push(&Path::new("/root").join(file));
        }
        tree
    }

    fn layout(tree: &mut FileTree<PathBuf>, height: usize, matches: Option<&[u32]>) {
        let Some(matches) = matches else {
            tree.layout(height, tree.list_all(height), None);
            return;
        };
        let dirs: Vec<_> = matches
            .iter()
            .map(|idx| tree.file_dirs[*idx as usize])
            .collect();
        let (listings, best_match) = tree.list_matches(height, &dirs, |n| Some(matches[n]));
        tree.layout(height, listings, best_match);
    }

    fn render(tree: &FileTree<PathBuf>, files: &[&str]) -> Vec<String> {
        tree.visible_rows()
            .map(|(row, selected)| {
                let name = match row.kind {
                    RowKind::Root => tree.focused_path().display().to_string(),
                    RowKind::Dir { id, closed, .. } => {
                        let name = tree.dir_path(id).file_name().unwrap().to_string_lossy();
                        format!("{name}{}", if closed { " …" } else { "" })
                    }
                    RowKind::File(idx) => files[idx as usize].rsplit('/').next().unwrap().into(),
                    RowKind::Unlisted(count) => format!("{count} unlisted"),
                    RowKind::MoreMatches(count) => format!("{count} more"),
                };
                let cursor = if selected { ">" } else { "" };
                format!("{cursor}{}{name}", row.branches)
            })
            .collect()
    }

    #[test]
    fn shows_everything_if_it_fits() {
        let mut tree = tree(FILES);
        layout(&mut tree, 20, None);
        assert_eq!(
            render(&tree, FILES),
            [
                "/root",
                ">├──a",
                "│  ├──one.rs",
                "│  ├──sub",
                "│  │  └──deep.rs",
                "│  └──two.rs",
                "├──b",
                "│  ├──1",
                "│  ├──2",
                "│  ├──3",
                "│  └──4",
                "└──c.rs",
            ]
        );
    }

    #[test]
    fn balances_directories() {
        let mut tree = tree(FILES);
        layout(&mut tree, 9, None);
        assert_eq!(
            render(&tree, FILES),
            [
                "/root",
                ">├──a",
                "│  ├──one.rs",
                "│  ├──sub …",
                "│  └──two.rs",
                "├──b",
                "│  ├──1",
                "│  └──3 unlisted",
                "└──c.rs",
            ]
        );
        layout(&mut tree, 4, None);
        assert_eq!(
            render(&tree, FILES),
            ["/root", ">├──a …", "├──b …", "└──c.rs"]
        );
    }

    #[test]
    fn scrolls_a_long_root() {
        let mut tree = tree(FILES);
        layout(&mut tree, 2, None);
        assert_eq!(render(&tree, FILES), ["/root", ">├──a …"]);
        tree.move_to_end();
        assert_eq!(render(&tree, FILES), ["├──b …", ">└──c.rs"]);
        tree.move_by_one(Direction::Forward, false);
        assert_eq!(render(&tree, FILES), ["/root", ">├──a …"]);
    }

    #[test]
    fn matches_keep_parents_and_select_the_best() {
        let mut tree = tree(FILES);
        layout(&mut tree, 20, Some(&[7, 1, 0]));
        assert_eq!(
            render(&tree, FILES),
            [
                "/root",
                "├──a",
                "│  ├──one.rs",
                "│  └──sub",
                "│     └──deep.rs",
                ">└──c.rs",
            ]
        );
        // Skips directories.
        tree.move_by_one(Direction::Backward, true);
        assert_eq!(tree.selected_node(), Some(Node::File(1)));
        tree.move_by_one(Direction::Backward, true);
        assert_eq!(tree.selected_node(), Some(Node::File(0)));

        tree.reset_selection();
        layout(&mut tree, 5, Some(&[7, 1, 0]));
        assert_eq!(
            render(&tree, FILES),
            ["/root", "├──a", "│  ├──one.rs", "│  └──1 more", ">└──c.rs"],
            "a match is only listed if its parents fit"
        );

        layout(&mut tree, 5, Some(&[]));
        assert_eq!(render(&tree, FILES), ["/root"]);
        assert_eq!(tree.selected_node(), None);
        tree.move_by_one(Direction::Forward, false);
        tree.move_page(Direction::Forward);
    }

    #[test]
    fn counts_more_matches_per_directory() {
        let mut tree = tree(FILES);
        let all = [3, 0, 7, 4, 5, 6, 1, 2];
        layout(&mut tree, 8, Some(&all));
        assert_eq!(
            render(&tree, FILES),
            [
                "/root",
                "├──a",
                "│  ├──one.rs",
                "│  └──2 more",
                "├──b",
                ">│  ├──1",
                "│  └──3 more",
                "└──c.rs",
            ]
        );
        // Matches in directories which aren't listed count towards the closest listed parent.
        layout(&mut tree, 5, Some(&all));
        assert_eq!(
            render(&tree, FILES),
            ["/root", "├──b", ">│  ├──1", "│  └──3 more", "└──4 more"]
        );
        // A single remaining match is listed instead of counted.
        layout(&mut tree, 5, Some(&[3, 4, 5]));
        assert_eq!(
            render(&tree, FILES),
            ["/root", "└──b", ">   ├──1", "   ├──2", "   └──3"]
        );
        // Matches outside of the focused directory aren't counted.
        layout(&mut tree, 20, None);
        assert!(tree.focus_selected(String::new()));
        layout(&mut tree, 3, Some(&all));
        assert_eq!(render(&tree, FILES), ["/root/a", ">├──one.rs", "└──2 more"]);
        layout(&mut tree, 20, Some(&[7]));
        assert_eq!(render(&tree, FILES), ["/root/a"]);
    }

    #[test]
    fn focus() {
        let mut tree = tree(FILES);
        layout(&mut tree, 20, None);
        assert!(tree.focus_selected("query".into()));
        layout(&mut tree, 20, Some(&[2]));
        assert_eq!(render(&tree, FILES), ["/root/a", ">└──two.rs"]);
        assert!(!tree.focus_selected(String::new()));

        let (query, selected) = tree.unfocus().unwrap();
        assert_eq!(query, "query");
        tree.select(selected);
        layout(&mut tree, 20, None);
        assert_eq!(tree.selected_dir(), Some(PathBuf::from("/root/a")));
        assert!(tree.unfocus().is_none());
    }

    #[test]
    fn selection_survives_new_items() {
        let mut tree = tree(&FILES[..3]);
        layout(&mut tree, 6, None);
        for _ in 0..2 {
            tree.move_by_one(Direction::Forward, false);
        }
        assert_eq!(tree.selected_dir(), Some(PathBuf::from("/root/a/sub")));
        for file in &FILES[3..] {
            tree.push(&Path::new("/root").join(file));
        }
        // The row is gone, its parent is still there.
        layout(&mut tree, 4, None);
        assert_eq!(tree.selected_dir(), Some(PathBuf::from("/root/a")));
        layout(&mut tree, 20, None);
        assert_eq!(tree.selected_dir(), Some(PathBuf::from("/root/a/sub")));
    }

    #[test]
    fn file_names_ignore_case() {
        let mut names = ["b", "C", "a", "B"];
        names.sort_by(|a, b| compare_file_names(OsStr::new(a), OsStr::new(b)));
        assert_eq!(names, ["a", "B", "b", "C"]);
    }
}

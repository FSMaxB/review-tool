//! The files of a view as a tree of directories, as the file list shows them.

use std::collections::HashSet;
use std::{iter, mem};

use crate::diff_lines::FileSlot;

/// A directory of the file tree: a repository-relative path without a trailing `/`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DirectoryPath(String);

impl DirectoryPath {
    pub fn new(path: String) -> Self {
        Self(path)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `path` lies somewhere below this directory.
    pub fn contains(&self, path: &str) -> bool {
        path.strip_prefix(self.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeItem {
    Directory(DirectoryPath),
    /// Index into the files of the view.
    File(usize),
}

/// One row the file list shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub item: TreeItem,
    pub depth: usize,
    /// The file name, or the names of a chain of directories that each hold
    /// nothing but the next one, joined with `/`.
    pub label: String,
}

/// Directories and files keep the order in which the files of the view first mention them.
#[derive(Clone, Debug, Default)]
pub struct FileTree {
    entries: Vec<Entry>,
}

#[derive(Clone, Debug)]
enum Entry {
    Directory { name: String, contents: FileTree },
    File { name: String, file: usize },
}

impl FileTree {
    pub fn new(files: &[FileSlot]) -> Self {
        files
            .iter()
            .enumerate()
            .fold(Self::default(), |tree, (file, slot)| {
                let components = slot.entry.path.as_str().split('/').collect::<Vec<_>>();
                tree.with_file(&components, file)
            })
    }

    /// The visible rows, leaving out everything inside a collapsed directory.
    pub fn rows(&self, collapsed: &HashSet<DirectoryPath>) -> Vec<TreeRow> {
        self.rows_below("", 0, collapsed)
    }

    fn with_file(mut self, components: &[&str], file: usize) -> Self {
        let [first, rest @ ..] = components else {
            return self;
        };
        if rest.is_empty() {
            self.entries.push(Entry::File {
                name: (*first).to_owned(),
                file,
            });
            return self;
        }
        let existing = self.entries.iter_mut().find_map(|entry| match entry {
            Entry::Directory { name, contents } if name == first => Some(contents),
            Entry::Directory { .. } | Entry::File { .. } => None,
        });
        match existing {
            Some(contents) => *contents = mem::take(contents).with_file(rest, file),
            None => self.entries.push(Entry::Directory {
                name: (*first).to_owned(),
                contents: Self::default().with_file(rest, file),
            }),
        }
        self
    }

    fn rows_below(
        &self,
        parent: &str,
        depth: usize,
        collapsed: &HashSet<DirectoryPath>,
    ) -> Vec<TreeRow> {
        self.entries
            .iter()
            .flat_map(|entry| match entry {
                Entry::File { name, file } => vec![TreeRow {
                    item: TreeItem::File(*file),
                    depth,
                    label: name.clone(),
                }],
                Entry::Directory { name, contents } => {
                    let (label, contents) = contents.merged_chain(name.clone());
                    let path = DirectoryPath::new(if parent.is_empty() {
                        label.clone()
                    } else {
                        format!("{parent}/{label}")
                    });
                    let children = if collapsed.contains(&path) {
                        Vec::new()
                    } else {
                        contents.rows_below(path.as_str(), depth + 1, collapsed)
                    };
                    let row = TreeRow {
                        item: TreeItem::Directory(path),
                        depth,
                        label,
                    };
                    iter::once(row).chain(children).collect()
                }
            })
            .collect()
    }

    /// Follows directories that hold nothing but one directory, so the chain shows as one row.
    fn merged_chain(&self, name: String) -> (String, &Self) {
        match self.entries.as_slice() {
            [
                Entry::Directory {
                    name: child,
                    contents,
                },
            ] => contents.merged_chain(format!("{name}/{child}")),
            _ => (name, self),
        }
    }
}

#[cfg(test)]
mod tests {
    use review_core::api::{FileEntry, FileFreshness, FileStatus};
    use review_core::ids::RepositoryPath;

    use super::*;

    fn files(paths: &[&str]) -> Vec<FileSlot> {
        paths
            .iter()
            .map(|path| {
                FileSlot::new(FileEntry {
                    path: RepositoryPath::new((*path).to_owned()),
                    status: FileStatus::Modified,
                    freshness: FileFreshness::Unchanged,
                    progress: None,
                })
            })
            .collect()
    }

    fn directory(path: &str, depth: usize, label: &str) -> TreeRow {
        TreeRow {
            item: TreeItem::Directory(DirectoryPath::new(path.to_owned())),
            depth,
            label: label.to_owned(),
        }
    }

    fn file(file: usize, depth: usize, label: &str) -> TreeRow {
        TreeRow {
            item: TreeItem::File(file),
            depth,
            label: label.to_owned(),
        }
    }

    #[test]
    fn files_are_grouped_under_their_directories_and_single_child_chains_merge() {
        // arrange
        let files = files(&[
            "crates/tui/src/app.rs",
            "crates/tui/src/view/pane.rs",
            "crates/tui/Cargo.toml",
            "README.md",
        ]);
        let expected = vec![
            directory("crates/tui", 0, "crates/tui"),
            directory("crates/tui/src", 1, "src"),
            file(0, 2, "app.rs"),
            directory("crates/tui/src/view", 2, "view"),
            file(1, 3, "pane.rs"),
            file(2, 1, "Cargo.toml"),
            file(3, 0, "README.md"),
        ];

        // act
        let rows = FileTree::new(&files).rows(&HashSet::new());

        // assert
        assert_eq!(rows, expected);
    }

    #[test]
    fn a_collapsed_directory_hides_everything_inside_it() {
        // arrange
        let files = files(&["src/a/one.rs", "src/two.rs", "three.rs"]);
        let collapsed = HashSet::from([DirectoryPath::new("src".to_owned())]);
        let expected = vec![directory("src", 0, "src"), file(2, 0, "three.rs")];

        // act
        let rows = FileTree::new(&files).rows(&collapsed);

        // assert
        assert_eq!(rows, expected);
    }

    #[test]
    fn a_directory_contains_only_paths_below_it() {
        // arrange
        let directory = DirectoryPath::new("src/a".to_owned());

        // act
        let contained = [
            directory.contains("src/a/one.rs"),
            directory.contains("src/ab/one.rs"),
            directory.contains("src/a"),
        ];

        // assert
        assert_eq!(contained, [true, false, false]);
    }
}

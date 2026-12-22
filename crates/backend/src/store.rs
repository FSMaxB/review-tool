use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};

use review_core::event::Event;
use review_core::ids::ReviewId;

const EVENTS_FILE: &str = "events.jsonl";
const LOCK_FILE: &str = "lock";

/// The event logs of all reviews of one workspace.
///
/// Layout: `<data_dir>/repositories/<encoded workspace root>/<review id>/events.jsonl`,
/// with a `lock` file next to each log that serializes appends of several processes.
#[derive(Clone, Debug)]
pub struct Store {
    repository_dir: PathBuf,
}

impl Store {
    pub fn new(data_dir: &Path, workspace_root: &Path) -> Self {
        let repository_dir = data_dir
            .join("repositories")
            .join(encode_path(workspace_root));
        Self { repository_dir }
    }

    /// Every review of the workspace with its readable events. Directories
    /// whose name is not a review id are ignored.
    pub fn reviews(&self) -> io::Result<Vec<(ReviewId, Vec<Event>)>> {
        let entries = match fs::read_dir(&self.repository_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        entries
            .filter_map(|entry| {
                let name = entry.as_ref().ok()?.file_name();
                let review = name.to_str()?.parse::<ReviewId>().ok()?;
                Some(review)
            })
            .map(|review| Ok((review, self.read(review)?)))
            .collect()
    }

    /// The readable events of one review. Lines that do not parse are logged
    /// and skipped, and an unterminated last line (a crashed writer) is ignored.
    pub fn read(&self, review: ReviewId) -> io::Result<Vec<Event>> {
        let path = self.review_dir(review).join(EVENTS_FILE);
        let content = match fs::read(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let complete_lines = match content.iter().rposition(|&byte| byte == b'\n') {
            Some(last_newline) => &content[..last_newline],
            None => return Ok(Vec::new()),
        };
        Ok(complete_lines
            .split(|&byte| byte == b'\n')
            .enumerate()
            .filter(|(_, line)| !line.is_empty())
            .filter_map(|(index, line)| {
                serde_json::from_slice::<Event>(line)
                    .inspect_err(|error| {
                        tracing::warn!(
                            path = %path.display(),
                            line_number = index + 1,
                            ?error,
                            "skipping unreadable event line"
                        );
                    })
                    .ok()
            })
            .collect())
    }

    /// Appends the events as one lock-protected write. Blocks while another
    /// process holds the lock, so call it from a blocking thread.
    pub fn append(&self, review: ReviewId, events: &[Event]) -> io::Result<()> {
        let review_dir = self.review_dir(review);
        fs::create_dir_all(&review_dir)?;

        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(review_dir.join(LOCK_FILE))?;
        lock.lock()?;

        let appended = Self::append_locked(&review_dir.join(EVENTS_FILE), events);
        let unlocked = lock.unlock();
        appended.and(unlocked)
    }

    fn append_locked(path: &Path, events: &[Event]) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(path)?;
        let repair = ends_with_partial_line(&mut file)?;
        let lines = events
            .iter()
            .map(serde_json::to_vec)
            .collect::<Result<Vec<_>, _>>()?;
        let bytes = repair
            .then_some(b"\n".to_vec())
            .into_iter()
            .chain(lines.into_iter().map(|mut line| {
                line.push(b'\n');
                line
            }))
            .flatten()
            .collect::<Vec<_>>();
        file.write_all(&bytes)?;
        file.sync_data()
    }

    fn review_dir(&self, review: ReviewId) -> PathBuf {
        self.repository_dir.join(review.to_string())
    }
}

/// Whether the file is non-empty and its last byte is not a newline, which a
/// writer that crashed mid-line leaves behind.
fn ends_with_partial_line(file: &mut File) -> io::Result<bool> {
    let length = file.metadata()?.len();
    if length == 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(length - 1))?;
    let mut last = [0_u8; 1];
    file.read_exact(&mut last)?;
    Ok(last != *b"\n")
}

/// Readable and reversible: `%` becomes `%25` and `/` becomes `%2F`.
fn encode_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('%', "%25")
        .replace('/', "%2F")
}

#[cfg(test)]
mod tests {
    use review_core::event::{Author, EventKind, Target};
    use review_core::ids::{EventId, RevsetText};

    use super::*;

    fn store(data_dir: &Path) -> Store {
        Store::new(data_dir, Path::new("/work/repo"))
    }

    fn event(scope: &str) -> Event {
        Event {
            id: EventId::new(),
            at: jiff::Timestamp::from_second(1).expect("valid timestamp"),
            author: Author::Reviewer,
            kind: EventKind::ScopeAdded(RevsetText::new(scope.to_owned())),
        }
    }

    fn opening() -> Event {
        Event {
            kind: EventKind::ReviewOpened {
                target: Target::Repository {
                    workspace_root: "/work/repo".into(),
                },
            },
            ..event("unused")
        }
    }

    #[test]
    fn appended_events_are_read_back_in_order() {
        // arrange
        let directory = tempfile::tempdir().expect("tempdir");
        let store = store(directory.path());
        let review = ReviewId::new();
        let events = vec![opening(), event("trunk()..@")];

        // act
        store.append(review, &events[..1]).expect("first append");
        store.append(review, &events[1..]).expect("second append");
        let read = store.read(review).expect("read");

        // assert
        assert_eq!(read, events);
    }

    #[test]
    fn reviews_lists_every_review_of_the_workspace_and_ignores_other_directories() {
        // arrange
        let directory = tempfile::tempdir().expect("tempdir");
        let store = store(directory.path());
        let review = ReviewId::new();
        let events = vec![opening()];
        store.append(review, &events).expect("append");
        let stray = directory
            .path()
            .join("repositories")
            .join("%2Fwork%2Frepo")
            .join("not-a-review");
        fs::create_dir_all(stray).expect("stray directory");
        let other_workspace = Store::new(directory.path(), Path::new("/other"));
        let expected = vec![(review, events)];

        // act
        let reviews = store.reviews().expect("reviews");
        let other_reviews = other_workspace.reviews().expect("other reviews");

        // assert
        assert_eq!(reviews, expected);
        assert!(other_reviews.is_empty());
    }

    #[test]
    fn a_partial_last_line_is_ignored_and_the_next_append_repairs_it() {
        // arrange
        let directory = tempfile::tempdir().expect("tempdir");
        let store = store(directory.path());
        let review = ReviewId::new();
        let first = event("one");
        let second = event("two");
        store
            .append(review, std::slice::from_ref(&first))
            .expect("append");
        let log = store.review_dir(review).join(EVENTS_FILE);
        let mut file = OpenOptions::new()
            .append(true)
            .open(&log)
            .expect("open log");
        file.write_all(b"{\"id\":\"truncated")
            .expect("write partial line");
        let expected_before = vec![first.clone()];
        let expected_after = vec![first, second.clone()];

        // act
        let before_repair = store.read(review).expect("read before");
        store.append(review, &[second]).expect("repairing append");
        let after_repair = store.read(review).expect("read after");

        // assert
        assert_eq!(before_repair, expected_before);
        assert_eq!(after_repair, expected_after);
    }

    #[test]
    fn a_corrupt_middle_line_is_skipped() {
        // arrange
        let directory = tempfile::tempdir().expect("tempdir");
        let store = store(directory.path());
        let review = ReviewId::new();
        let (first, last) = (event("one"), event("three"));
        store
            .append(review, std::slice::from_ref(&first))
            .expect("append");
        let log = store.review_dir(review).join(EVENTS_FILE);
        let mut file = OpenOptions::new()
            .append(true)
            .open(&log)
            .expect("open log");
        file.write_all(b"this is not json\n")
            .expect("write corrupt line");
        store
            .append(review, std::slice::from_ref(&last))
            .expect("append");
        let expected = vec![first, last];

        // act
        let read = store.read(review).expect("read");

        // assert
        assert_eq!(read, expected);
    }

    #[test]
    fn a_missing_review_reads_as_empty() {
        // arrange
        let directory = tempfile::tempdir().expect("tempdir");
        let store = store(directory.path());

        // act
        let read = store.read(ReviewId::new()).expect("read");

        // assert
        assert!(read.is_empty());
    }

    #[test]
    fn the_workspace_path_encoding_escapes_percent_and_slash() {
        // arrange
        let path = Path::new("/Users/max/100%/repo");
        let expected = "%2FUsers%2Fmax%2F100%25%2Frepo";

        // act
        let encoded = encode_path(path);

        // assert
        assert_eq!(encoded, expected);
    }
}

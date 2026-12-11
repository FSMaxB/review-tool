//! Messages between the interfaces (TUI, later an agent CLI) and the backend.
//! They travel in process only; serialization comes with a real transport.

use std::ops::Range;

use crate::commits::{CommitList, Progress, Selection};
use crate::ids::{CommitId, RepositoryPath, ReviewId, RevsetText};
use crate::projection::{MarkArea, RowMarkState};
use crate::review::ReviewState;
use crate::text_diff::{Row, RowIndex};

/// Context lines around a changed line in a hunk. Matches git's default.
pub const HUNK_CONTEXT_LINES: usize = 3;

pub trait Transport {
    fn send(&self, request: Request);

    /// `None` once the backend stopped.
    fn receive(&mut self) -> impl Future<Output = Option<Update>> + Send;
}

/// Identifies one computed diff of a selection. Changes on every selection
/// change and every refresh that changes the selection's content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    ChooseReview(ReviewChoice),
    Select(Selection),
    /// Toggles: if every part in the area is reviewed, unmarks them; otherwise marks all.
    ToggleMark {
        view: ViewId,
        path: RepositoryPath,
        area: MarkArea,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewChoice {
    Attach(ReviewId),
    AttachAndAddScope(ReviewId),
    StartNew,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// The candidate overlaps existing reviews; the TUI shows the dialog.
    OverlapFound(Vec<ReviewSummary>),
    ReviewActive(ReviewSummary),
    CommitsChanged(CommitList),
    ProgressChanged(Vec<(CommitId, Progress)>),
    ViewStarted {
        view: ViewId,
        selection: Selection,
        files: Vec<FileEntry>,
    },
    FileReady {
        view: ViewId,
        file: FileView,
    },
    HighlightReady {
        view: ViewId,
        path: RepositoryPath,
        highlights: FileHighlights,
    },
    MarksChanged {
        view: ViewId,
        path: RepositoryPath,
        rows: Vec<(RowIndex, RowMarkState)>,
        progress: Progress,
    },
    Status(StatusMessage),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewSummary {
    pub id: ReviewId,
    pub scopes: Vec<RevsetText>,
    pub last_activity: jiff::Timestamp,
}

impl From<&ReviewState> for ReviewSummary {
    fn from(review: &ReviewState) -> Self {
        Self {
            id: review.id,
            scopes: review.scopes.clone(),
            last_activity: review.last_activity,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: RepositoryPath,
    pub status: FileStatus,
    pub freshness: FileFreshness,
    /// `None` until computed.
    pub progress: Option<Progress>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    /// Changed by a commit of the range, but equal at both ends of the range.
    NoNetChange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileFreshness {
    Unchanged,
    /// Changed since the session started.
    Changed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileView {
    pub entry: FileEntry,
    pub body: FileBody,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FileBody {
    Text { hunks: Vec<HunkView> },
    NonText(NonTextKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NonTextKind {
    Binary,
    Symlink,
    Submodule,
    Conflict,
    TooLarge,
    ModeOnly,
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HunkView {
    pub rows: Vec<RowView>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowView {
    pub index: RowIndex,
    pub row: Row,
    pub text: String,
    pub mark: RowMarkState,
}

/// Highlight spans per shown row, in the same order as the hunks' rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileHighlights {
    pub rows: Vec<Vec<HighlightSpan>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightSpan {
    pub bytes: Range<usize>,
    pub style: TextStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextStyle {
    pub foreground: Rgb,
    pub emphasis: Emphasis,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Emphasis {
    pub weight: Weight,
    pub slant: Slant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Normal,
    Bold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slant {
    Normal,
    Italic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusMessage {
    Info(String),
    Error(String),
}

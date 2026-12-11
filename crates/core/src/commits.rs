/// How many of the changed parts of something are reviewed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Progress {
    pub reviewed: usize,
    pub total: usize,
}

impl Progress {
    /// Something without any changed part counts as complete.
    pub fn is_complete(self) -> bool {
        self.reviewed == self.total
    }
}

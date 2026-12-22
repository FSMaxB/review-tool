use std::num::NonZeroUsize;
use std::str::FromStr;

use derive_more::Display;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! string_newtype {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Clone,
            Debug,
            PartialEq,
            Eq,
            Hash,
            PartialOrd,
            Ord,
            ::serde::Serialize,
            ::serde::Deserialize,
            ::derive_more::Display,
        )]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: String) -> Self {
                Self(value)
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

string_newtype! {
    /// jj change id in jj's display form (reverse hex, letters k-z).
    ChangeId
}

string_newtype! {
    /// Full hex commit id.
    CommitId
}

string_newtype! {
    /// Repository-relative path with `/` separators, as jj's internal file string.
    RepositoryPath
}

string_newtype! {
    /// A revset exactly as the user typed it.
    RevsetText
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Display,
)]
#[serde(transparent)]
pub struct ReviewId(Uuid);

impl ReviewId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for ReviewId {
    fn default() -> Self {
        Self::new()
    }
}

impl FromStr for ReviewId {
    type Err = uuid::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Uuid::from_str(text).map(Self)
    }
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Display,
)]
#[serde(transparent)]
pub struct EventId(Uuid);

impl EventId {
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }
}

impl Default for EventId {
    fn default() -> Self {
        Self::new()
    }
}

/// 1-based line number in one side of a file.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Display,
)]
#[serde(transparent)]
pub struct LineNumber(NonZeroUsize);

impl LineNumber {
    pub fn from_index(index: usize) -> Self {
        let number = index
            .checked_add(1)
            .and_then(NonZeroUsize::new)
            .unwrap_or_else(|| unreachable!("a line index is far below usize::MAX"));
        Self(number)
    }

    pub fn index(self) -> usize {
        self.0.get() - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_number_converts_between_index_and_number() {
        // arrange
        let index = 41;
        let expected_number = "42";

        // act
        let line = LineNumber::from_index(index);

        // assert
        assert_eq!(line.to_string(), expected_number);
        assert_eq!(line.index(), index);
    }

    #[test]
    fn line_number_rejects_zero() {
        // arrange
        let json = "0";

        // act
        let result = serde_json::from_str::<LineNumber>(json);

        // assert
        assert!(result.is_err());
    }

    #[test]
    fn review_id_parses_its_display_form() {
        // arrange
        let expected = ReviewId::new();
        let text = expected.to_string();

        // act
        let parsed = text.parse::<ReviewId>();

        // assert
        assert_eq!(parsed, Ok(expected));
    }

    #[test]
    fn review_id_rejects_other_names() {
        // arrange
        let text = "not-a-uuid";

        // act
        let parsed = text.parse::<ReviewId>();

        // assert
        assert!(parsed.is_err());
    }
}

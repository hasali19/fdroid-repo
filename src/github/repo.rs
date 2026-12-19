use std::fmt;
use std::str::FromStr;

use eyre::bail;
use serde::Deserialize;

/// A lowercase `owner/name`, as GitHub treats repository names case-insensitively.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
pub struct RepoId(String);

impl RepoId {
    pub fn owner(&self) -> &str {
        self.0.split_once('/').map_or("", |(owner, _)| owner)
    }

    pub fn name(&self) -> &str {
        self.0.split_once('/').map_or("", |(_, name)| name)
    }
}

impl FromStr for RepoId {
    type Err = eyre::Report;

    fn from_str(value: &str) -> eyre::Result<Self> {
        let is_valid = |part: &str| {
            !matches!(part, "" | "." | "..")
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };

        match value.split_once('/') {
            Some((owner, name)) if is_valid(owner) && is_valid(name) => {
                Ok(Self(value.to_ascii_lowercase()))
            }
            _ => bail!("invalid repository {value:?}, expected owner/name"),
        }
    }
}

impl TryFrom<String> for RepoId {
    type Error = eyre::Report;

    fn try_from(value: String) -> eyre::Result<Self> {
        value.parse()
    }
}

impl fmt::Display for RepoId {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

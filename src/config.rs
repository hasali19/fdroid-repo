use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use eyre::Context;
use serde::Deserialize;
use tracing::info;

use crate::github;

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub github: github::Config,
}

impl Config {
    /// Uses the defaults if the file doesn't exist.
    pub fn load(path: &Path) -> eyre::Result<Self> {
        let yaml = match fs::read_to_string(path) {
            Ok(yaml) => yaml,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                info!("No config file at {}, using defaults", path.display());
                return Ok(Self::default());
            }
            Err(e) => {
                return Err(e).wrap_err_with(|| format!("failed to read {}", path.display()));
            }
        };
        parse(&yaml).wrap_err_with(|| format!("failed to parse {}", path.display()))
    }
}

fn parse(yaml: &str) -> eyre::Result<Config> {
    // Snippets in error messages could leak the GitHub token into the logs
    let options = serde_saphyr::options! { with_snippet: false };
    Ok(serde_saphyr::from_str_with_options(yaml, options)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_is_valid() {
        parse(include_str!("../config.example.yml")).unwrap();
    }

    #[test]
    fn missing_and_empty_files_use_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yml");
        Config::load(&path).unwrap();
        fs::write(&path, "# nothing\n").unwrap();
        Config::load(&path).unwrap();
    }

    #[test]
    fn errors_do_not_contain_token() {
        for invalid in [
            "github:\n  token: hunter2\n  unknown: 1\n",
            "github:\n  token: hunter2\n  repos: [invalid]\n",
            "github:\n  token: hunter2\n  repos: [\n",
        ] {
            let error = format!("{:?}", parse(invalid).unwrap_err());
            assert!(!error.contains("hunter2"), "{error}");
        }
    }
}

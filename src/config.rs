use std::fs;
use std::path::Path;

use eyre::Context;
use serde::Deserialize;

use crate::fdroid::RepoConfig;
use crate::github;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub repo: RepoConfig,
    #[serde(default)]
    pub github: github::Config,
}

impl Config {
    pub fn load(path: &Path) -> eyre::Result<Self> {
        let yaml = fs::read_to_string(path)
            .wrap_err_with(|| format!("failed to read {}", path.display()))?;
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

    const REPO: &str = "repo: {name: n, description: d, url: u}\n";

    #[test]
    fn example_config_is_valid() {
        parse(include_str!("../config.example.yml")).unwrap();
    }

    #[test]
    fn requires_repo_name_description_and_url() {
        let fields = ["name: n", "description: d", "url: u"];
        let yaml = |fields: &[&str]| format!("repo: {{{}}}", fields.join(", "));
        parse(&yaml(&fields)).unwrap();

        for i in 0..fields.len() {
            let mut fields = fields.to_vec();
            fields.remove(i);
            assert!(parse(&yaml(&fields)).is_err(), "{fields:?}");
        }
        assert!(parse("github: {}").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn errors_do_not_contain_token() {
        for invalid in [
            "github:\n  token: hunter2\n  unknown: 1\n",
            "github:\n  token: hunter2\n  repos: [invalid]\n",
            "github:\n  token: hunter2\n  repos: [\n",
        ] {
            let error = format!("{:?}", parse(&format!("{REPO}{invalid}")).unwrap_err());
            assert!(!error.contains("hunter2"), "{error}");
        }
    }
}

use std::fs;
use std::path::Path;

use eyre::{Context, ensure};
use serde::Deserialize;
use serde_json::{Map, Value};
use tracing::info;

use crate::fdroid;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoConfig {
    name: String,
    description: String,
    /// The public URL that contains the `repo` directory.
    url: String,
    #[serde(default = "default_icon")]
    icon: String,
}

/// Creates fdroid's config.yml and the signing key on first start, then applies our settings.
pub async fn setup_repo(config: RepoConfig, config_path: &Path) -> eyre::Result<()> {
    if !config_path.try_exists()? {
        info!("Initializing F-Droid repo");
        let status = fdroid::exec(&["init"]).await?;
        ensure!(status.success(), "fdroid init failed: {status}");
    }

    let yaml = fs::read_to_string(config_path)
        .wrap_err_with(|| format!("failed to read {}", config_path.display()))?;
    let updated = apply_settings(&yaml, config)
        .wrap_err_with(|| format!("failed to update {}", config_path.display()))?;

    if updated != yaml {
        fs::write(config_path, updated)
            .wrap_err_with(|| format!("failed to write {}", config_path.display()))?;
    }

    Ok(())
}

fn default_icon() -> String {
    "fdroid.svg".into()
}

fn apply_settings(yaml: &str, config: RepoConfig) -> eyre::Result<String> {
    // Snippets in error messages could leak the keystore passwords into the logs
    let options = serde_saphyr::options! {
        legacy_octal_numbers: true,
        with_snippet: false,
    };
    let mut settings: Map<String, Value> = serde_saphyr::from_str_with_options(yaml, options)?;
    ensure!(!settings.is_empty(), "config is empty");

    let repo_url = format!("{}/repo", config.url.trim_end_matches('/'));
    settings.insert("repo_name".into(), config.name.into());
    settings.insert("repo_description".into(), config.description.into());
    settings.insert("repo_url".into(), repo_url.into());
    settings.insert("repo_icon".into(), config.icon.into());
    // Keep every version in repo/ instead of moving older APKs to archive/
    settings.insert("archive_older".into(), 0.into());

    // fdroid reads YAML 1.1, where some unquoted strings would parse as other types
    let options = serde_saphyr::ser_options! { quote_all: true };
    Ok(serde_saphyr::to_string_with_options(&settings, options)?)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn repo_config() -> RepoConfig {
        serde_saphyr::from_str(
            r#"{name: 'New: "quoted" #1', description: My apps, url: "https://example.com/fdroid/"}"#,
        )
        .unwrap()
    }

    #[test]
    fn apply_settings_replaces_and_preserves_keys() {
        let config = r#"
# comment
repo_name: Old
keystorepass: 'a: #b'
keypass: "0123"
serverwebroot: ["yes", '1e3', 'C:\dir', "it's"]
make_current_version_link: no
repo_maxage: 14
mirrors:
  - url: https://example.com
    countryCode: 'NO'
"#;
        let updated = apply_settings(config, repo_config()).unwrap();
        for quoted in ["0123", "yes", "1e3", "NO"] {
            let is_quoted = [format!("'{quoted}'"), format!("\"{quoted}\"")]
                .iter()
                .any(|value| updated.contains(value));
            assert!(is_quoted, "{quoted} is not quoted in {updated}");
        }

        assert_eq!(apply_settings(&updated, repo_config()).unwrap(), updated);

        let updated: Value = serde_saphyr::from_str(&updated).unwrap();
        assert_eq!(
            updated,
            json!({
                "repo_name": "New: \"quoted\" #1",
                "keystorepass": "a: #b",
                "keypass": "0123",
                "serverwebroot": ["yes", "1e3", "C:\\dir", "it's"],
                "make_current_version_link": false,
                "repo_maxage": 14,
                "mirrors": [{"url": "https://example.com", "countryCode": "NO"}],
                "repo_description": "My apps",
                "repo_url": "https://example.com/fdroid/repo",
                "repo_icon": "fdroid.svg",
                "archive_older": 0,
            })
        );
    }

    #[test]
    fn apply_settings_rejects_invalid_config_without_leaking_it() {
        for invalid in [
            "",
            "# comment",
            "[hunter2]",
            "keypass: hunter2\nkeystore: [",
        ] {
            let error = format!("{:?}", apply_settings(invalid, repo_config()).unwrap_err());
            assert!(!error.contains("hunter2"), "{error}");
        }
    }
}

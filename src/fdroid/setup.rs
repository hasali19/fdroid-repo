use std::env;
use std::fs;
use std::path::Path;

use eyre::{Context, ensure};
use serde_json::{Map, Value};
use tracing::info;

use crate::fdroid;

/// Creates config.yml and the signing key on first start, then applies the env settings.
pub async fn setup_repo(config_path: &Path) -> eyre::Result<()> {
    let settings = settings_from_env()?;

    if !config_path.try_exists()? {
        info!("Initializing F-Droid repo");
        let status = fdroid::exec(&["init"]).await?;
        ensure!(status.success(), "fdroid init failed: {status}");
    }

    let config = fs::read_to_string(config_path)
        .wrap_err_with(|| format!("failed to read {}", config_path.display()))?;
    let config = apply_settings(&config, settings)
        .wrap_err_with(|| format!("failed to update {}", config_path.display()))?;
    fs::write(config_path, config)
        .wrap_err_with(|| format!("failed to write {}", config_path.display()))
}

fn settings_from_env() -> eyre::Result<Vec<(&'static str, Value)>> {
    let var = |name| env::var(name).wrap_err_with(|| format!("failed to read {name}"));
    let repo_url = format!("{}/repo", var("FDROID_REPO_URL")?.trim_end_matches('/'));

    Ok(vec![
        ("repo_name", var("FDROID_REPO_NAME")?.into()),
        ("repo_description", var("FDROID_REPO_DESCRIPTION")?.into()),
        ("repo_url", repo_url.into()),
        ("repo_icon", var("FDROID_REPO_ICON")?.into()),
        // Keep every version in repo/ instead of moving older APKs to archive/
        ("archive_older", 0.into()),
    ])
}

fn apply_settings(config: &str, settings: Vec<(&str, Value)>) -> eyre::Result<String> {
    // Snippets in error messages could leak the keystore passwords into the logs
    let options = serde_saphyr::options! {
        legacy_octal_numbers: true,
        with_snippet: false,
    };
    let mut config: Map<String, Value> = serde_saphyr::from_str_with_options(config, options)?;
    ensure!(!config.is_empty(), "config is empty");

    for (key, value) in settings {
        config.insert(key.to_owned(), value);
    }

    // fdroid reads YAML 1.1, where some unquoted strings would parse as other types
    let options = serde_saphyr::ser_options! { quote_all: true };
    Ok(serde_saphyr::to_string_with_options(&config, options)?)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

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
        let settings = vec![
            ("repo_name", "New: \"quoted\" #1".into()),
            ("archive_older", 0.into()),
        ];

        let updated = apply_settings(config, settings).unwrap();
        for quoted in ["0123", "yes", "1e3", "NO"] {
            let is_quoted = [format!("'{quoted}'"), format!("\"{quoted}\"")]
                .iter()
                .any(|value| updated.contains(value));
            assert!(is_quoted, "{quoted} is not quoted in {updated}");
        }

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
            let error = format!("{:?}", apply_settings(invalid, vec![]).unwrap_err());
            assert!(!error.contains("hunter2"), "{error}");
        }
    }
}

use std::env;
use std::fs;
use std::path::Path;

use eyre::{Context, ensure, eyre};
use saphyr::{LoadableYamlNode, Scalar, Yaml, YamlEmitter};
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

fn settings_from_env() -> eyre::Result<Vec<(&'static str, Yaml<'static>)>> {
    let var = |name| env::var(name).wrap_err_with(|| format!("failed to read {name}"));
    let string = |value: String| Yaml::Value(Scalar::String(value.into()));
    let repo_url = format!("{}/repo", var("FDROID_REPO_URL")?.trim_end_matches('/'));

    Ok(vec![
        ("repo_name", string(var("FDROID_REPO_NAME")?)),
        ("repo_description", string(var("FDROID_REPO_DESCRIPTION")?)),
        ("repo_url", string(repo_url)),
        ("repo_icon", string(var("FDROID_REPO_ICON")?)),
        // Keep every version in repo/ instead of moving older APKs to archive/
        ("archive_older", Yaml::Value(Scalar::Integer(0))),
    ])
}

fn apply_settings(config: &str, settings: Vec<(&str, Yaml)>) -> eyre::Result<String> {
    let mut docs = Yaml::load_from_str(config)?;
    let doc = docs.first_mut().ok_or_else(|| eyre!("config is empty"))?;
    let mapping = doc
        .as_mapping_mut()
        .ok_or_else(|| eyre!("config is not a mapping"))?;

    for (key, value) in settings {
        mapping.insert(Yaml::Value(Scalar::String(key.into())), value);
    }

    let mut output = String::new();
    let mut emitter = YamlEmitter::new(&mut output);
    // fdroid reads YAML 1.1, where some unquoted strings would parse as other types
    emitter.quoted_value(true);
    emitter.dump(doc)?;
    output.push('\n');
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_settings_replaces_and_preserves_keys() {
        let config = "# comment\nrepo_name: Old\nkeystorepass: 'a: #b'\nkeypass: \"0123\"\n";
        let settings = vec![
            (
                "repo_name",
                Yaml::Value(Scalar::String("New: \"quoted\" #1".into())),
            ),
            ("archive_older", Yaml::Value(Scalar::Integer(0))),
        ];

        let updated = apply_settings(config, settings).unwrap();
        let docs = Yaml::load_from_str(&updated).unwrap();
        let updated = &docs[0];

        assert_eq!(updated["repo_name"].as_str(), Some("New: \"quoted\" #1"));
        assert_eq!(updated["keystorepass"].as_str(), Some("a: #b"));
        assert_eq!(updated["keypass"].as_str(), Some("0123"));
        assert_eq!(updated["archive_older"].as_integer(), Some(0));
        assert_eq!(updated.as_mapping().unwrap().len(), 4);
    }
}

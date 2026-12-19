use eyre::Context;
use serde::Deserialize;

/// Returns the tags listed in a releases feed, newest first.
pub fn parse_tags(xml: &str) -> eyre::Result<Vec<String>> {
    let feed: Feed = quick_xml::de::from_str(xml).wrap_err("failed to parse releases feed")?;
    feed.entries
        .iter()
        .map(|entry| {
            tag_from_id(&entry.id)
                .map(str::to_owned)
                .ok_or_else(|| eyre::eyre!("unexpected feed entry id {:?}", entry.id))
        })
        .collect()
}

#[derive(Deserialize)]
struct Feed {
    #[serde(rename = "entry", default)]
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
}

/// Entry ids look like `tag:github.com,2008:Repository/<repo id>/<tag>`, where the tag can
/// contain slashes.
fn tag_from_id(id: &str) -> Option<&str> {
    let (_, path) = id.split_once(":Repository/")?;
    let (_, tag) = path.split_once('/')?;
    (!tag.is_empty()).then_some(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tags() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <feed xmlns="http://www.w3.org/2005/Atom" xmlns:media="http://search.yahoo.com/mrss/">
              <id>tag:github.com,2008:https://github.com/a/b/releases</id>
              <entry>
                <id>tag:github.com,2008:Repository/1/@a/b@2.0&amp;x</id>
                <title>2.0</title>
                <content type="html">&lt;p&gt;Notes&lt;/p&gt;</content>
                <author><name>someone</name></author>
                <media:thumbnail height="30" width="30" url="https://example.com"/>
              </entry>
              <entry><id>tag:github.com,2008:Repository/1/v1.0</id></entry>
            </feed>"#;

        assert_eq!(parse_tags(xml).unwrap(), ["@a/b@2.0&x", "v1.0"]);
    }

    #[test]
    fn handles_empty_and_invalid_feeds() {
        assert!(parse_tags("<feed><id>x</id></feed>").unwrap().is_empty());
        assert!(parse_tags("<feed><entry><id>x</id></entry></feed>").is_err());
        assert!(parse_tags("<feed><entry>").is_err());
    }
}

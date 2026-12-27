use std::collections::HashMap;

use serde::{Deserialize, Serialize};

pub const MAX_TOPICS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopicError {
    Malformed,
    Forbidden,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Topic {
    pub collection: String,

    // `Some` for record scoped subscription
    pub record_id: Option<String>,
    pub select: Option<Vec<String>>,
}

impl Topic {
    pub fn wire(&self) -> String {
        match &self.record_id {
            Some(id) => format!("{}:{}", self.collection, id),
            None => self.collection.clone(),
        }
    }

    pub fn parse(raw: &str) -> Result<Self, TopicError> {
        let raw = raw.trim();
        let body = raw.strip_prefix("crabbase:").unwrap_or(raw);

        // Explicit wildcard support (`crabbase:*` or `*`); authorized admin-only later.
        if body == "*" {
            return Ok(Topic {
                collection: "*".into(),
                record_id: None,
                select: None,
            });
        }

        let mut parts = body.splitn(2, ':');

        let collection = parts.next().unwrap_or("").trim();

        if collection.is_empty()
            || !collection
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(TopicError::Malformed);
        }

        let record_id = match parts.next() {
            Some("") => return Err(TopicError::Malformed),
            Some(record) => {
                if record.len() > 128 || record.contains(':') {
                    return Err(TopicError::Malformed);
                }
                Some(record.to_string())
            }
            None => None,
        };

        Ok(Topic {
            collection: collection.to_string(),
            record_id,
            select: None,
        })
    }

    pub fn matches(&self, collection: &str, record_id: Option<&str>) -> bool {
        if self.collection == "*" {
            return true;
        }

        if self.collection != collection {
            return false;
        }

        match (&self.record_id, record_id) {
            (None, _) => true,
            (Some(want), Some(have)) => want == have,
            (Some(_), None) => false,
        }
    }
}

/// Parse a comma-separated `?topics=` list, applying one shared projection.
/// An empty `?topics=` means the admin-only wildcard stream.
pub fn parse_topics(raw: &str, select: Option<&str>) -> Result<Vec<Topic>, TopicError> {
    let projection = select
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty());

    let raw = raw.trim();

    if raw.is_empty() {
        return Ok(vec![Topic {
            collection: "*".to_string(),
            record_id: None,
            select: projection,
        }]);
    }

    let mut out = Vec::new();

    for part in raw.split(',') {
        let part = part.trim();

        if part.is_empty() {
            continue;
        }

        if out.len() >= MAX_TOPICS {
            return Err(TopicError::Malformed);
        }

        let mut t = Topic::parse(part)?;
        t.select = projection.clone();
        out.push(t);
    }

    if out.is_empty() {
        return Err(TopicError::Malformed);
    }

    Ok(out)
}

pub fn index_topics(topics: &[Topic]) -> HashMap<&str, Vec<usize>> {
    let mut m: HashMap<&str, Vec<usize>> = HashMap::new();

    for (i, t) in topics.iter().enumerate() {
        m.entry(t.collection.as_str()).or_default().push(i);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prefixed_and_plain_topics() {
        let plain = Topic::parse("notes:42").unwrap();
        let prefixed = Topic::parse("crabbase:notes:42").unwrap();
        assert_eq!(plain, prefixed);
        assert_eq!(plain.wire(), "notes:42");
        assert_eq!(plain.record_id.as_deref(), Some("42"));
    }

    #[test]
    fn parse_topics_sets_shared_select_and_rejects_bad_input() {
        let topics = parse_topics("notes,orders:42", Some("id,title")).unwrap();
        assert_eq!(topics.len(), 2);
        assert_eq!(topics[0].select, Some(vec!["id".into(), "title".into()]));
        assert_eq!(topics[1].wire(), "orders:42");
        assert!(parse_topics("bad-name", None).is_err());
        assert!(parse_topics("notes:", None).is_err());
    }

    #[test]
    fn wildcard_matches_everything() {
        let t = parse_topics("", None).unwrap();
        assert_eq!(t[0].collection, "*");
        assert!(t[0].matches("notes", Some("1")));
    }
}

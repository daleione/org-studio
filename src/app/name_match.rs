//! Shared ranking for file, buffer and heading names.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum NameMatch {
    EmptyQuery,
    Subsequence,
    PathContains,
    Contains,
    Prefix,
    Exact,
}

pub(super) struct NameQuery(String);

impl NameQuery {
    pub(super) fn new(query: &str) -> Self {
        Self(query.to_lowercase())
    }

    pub(super) fn score(&self, name: &str, path: &str) -> Option<NameMatch> {
        let query = self.0.as_str();
        if query.is_empty() {
            return Some(NameMatch::EmptyQuery);
        }
        let name = name.to_lowercase();
        if name == query {
            return Some(NameMatch::Exact);
        }
        if name.starts_with(query) {
            return Some(NameMatch::Prefix);
        }
        if name.contains(query) {
            return Some(NameMatch::Contains);
        }
        if path.to_lowercase().contains(query) {
            return Some(NameMatch::PathContains);
        }
        let mut chars = name.chars();
        query
            .chars()
            .all(|c| chars.any(|n| n == c))
            .then_some(NameMatch::Subsequence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_unicode_case_and_path_components() {
        use NameMatch::*;
        assert_eq!(
            NameQuery::new("生活").score("生活.org", "笔记/生活.org"),
            Some(Prefix)
        );
        assert_eq!(
            NameQuery::new("README.md").score("readme.md", ""),
            Some(Exact)
        );
        assert_eq!(
            NameQuery::new("工作").score("notes.org", "工作/notes.org"),
            Some(PathContains)
        );
        assert_eq!(
            NameQuery::new("rdlst").score("reading-list.md", ""),
            Some(Subsequence)
        );
        assert_eq!(NameQuery::new("不存在").score("notes.org", ""), None);
    }
}

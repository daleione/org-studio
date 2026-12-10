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

    pub(super) fn match_ranges(&self, name: &str) -> Vec<std::ops::Range<usize>> {
        if self.0.is_empty() {
            return Vec::new();
        }
        // Map lowercased matches back to complete source characters (including
        // lowercase expansions such as İ), so every range is safe for GPUI.
        let folded = name.to_lowercase();
        let contiguous = folded.find(&self.0);
        let mut query = self.0.chars().peekable();
        let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
        let mut lowered = folded.char_indices();
        for (start, c) in name.char_indices() {
            let end = start + c.len_utf8();
            let mut matched = false;
            for (offset, lower) in lowered.by_ref().take(c.to_lowercase().count()) {
                if let Some(from) = contiguous {
                    matched |= (from..from + self.0.len()).contains(&offset);
                } else if query.next_if_eq(&lower).is_some() {
                    matched = true;
                }
            }
            if matched {
                if let Some(last) = ranges.last_mut()
                    && last.end == start
                {
                    last.end = end
                } else {
                    ranges.push(start..end)
                }
            }
        }
        if contiguous.is_none() && query.next().is_some() {
            ranges.clear()
        }
        ranges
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

    pub(super) fn styled_name(&self, name: gpui::SharedString) -> impl gpui::IntoElement {
        let ranges = self.match_ranges(&name);
        if ranges.is_empty() {
            return crate::typography::role_text(name, crate::typography::FontRole::Ui);
        }
        let style = gpui::HighlightStyle {
            underline: Some(gpui::UnderlineStyle {
                thickness: gpui::px(1.),
                ..Default::default()
            }),
            ..Default::default()
        };
        crate::typography::styled_text(
            name,
            crate::typography::FontRole::Ui,
            ranges.into_iter().map(|r| (r, style)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn underline_ranges_follow_contiguous_and_unicode_subsequence_matches() {
        assert_eq!(NameQuery::new("re").match_ranges("rare.md"), vec![2..4]);
        assert_eq!(
            NameQuery::new("计m").match_ranges("计划.md"),
            vec![0..3, 7..8]
        );
        assert_eq!(NameQuery::new("i").match_ranges("İ.md"), vec![0..2]);
        assert_eq!(
            NameQuery::new("οςm").match_ranges("ΟΣ-md"),
            vec![0..4, 5..6]
        );
        assert!(NameQuery::new("absent").match_ranges("archive").is_empty());
    }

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

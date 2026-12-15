use std::collections::BTreeMap;

use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Losses {
    counts: BTreeMap<&'static str, usize>,
}

impl Losses {
    pub fn record(&mut self, kind: &'static str) {
        *self.counts.entry(kind).or_default() += 1;
    }

    pub fn add(&mut self, other: &Losses) {
        for (kind, count) in &other.counts {
            *self.counts.entry(kind).or_default() += count;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }

    pub fn count(&self, kind: &str) -> usize {
        self.counts.get(kind).copied().unwrap_or_default()
    }

    pub fn beyond(&self, other: &Losses) -> Losses {
        let counts = self
            .counts
            .iter()
            .filter(|(kind, count)| **count > other.count(kind))
            .map(|(kind, count)| (*kind, count - other.count(kind)))
            .collect();
        Losses { counts }
    }
}

fn plural(kind: &str) -> String {
    const AFTER_THE_NOUN: [&str; 7] = [
        " in ",
        " inside ",
        " nested ",
        " of ",
        " on ",
        " with ",
        " without ",
    ];
    let noun_end = AFTER_THE_NOUN
        .iter()
        .filter_map(|word| kind.find(word))
        .min()
        .unwrap_or(kind.len());
    let (noun, rest) = kind.split_at(noun_end);
    format!("{}{rest}", plural_noun(noun))
}

fn plural_noun(noun: &str) -> String {
    let ends_in_vowel_and_y = ["ay", "ey", "oy", "uy"]
        .iter()
        .any(|end| noun.ends_with(end));
    match noun.strip_suffix('y') {
        Some(stem) if !ends_in_vowel_and_y => format!("{stem}ies"),
        _ if ["s", "x", "ch", "sh"].iter().any(|end| noun.ends_with(end)) => format!("{noun}es"),
        _ => format!("{noun}s"),
    }
}

impl std::fmt::Display for Losses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = self
            .counts
            .iter()
            .map(|(kind, count)| match count {
                1 => format!("1 {kind}"),
                _ => format!("{count} {}", plural(kind)),
            })
            .collect();
        f.write_str(&parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_add_up_and_read_as_a_list() {
        let mut page = Losses::default();
        page.record("callout");
        page.record("mention");
        let mut all = page.clone();
        all.add(&page);
        all.record("toggle");
        assert_eq!(all.to_string(), "2 callouts, 2 mentions, 1 toggle");
        assert_eq!(all.count("callout"), 2);
        assert!(Losses::default().is_empty());
    }

    #[test]
    fn the_noun_of_a_longer_kind_takes_the_plural() {
        for (one, many) in [
            ("photo gallery", "photo galleries"),
            ("table of contents", "tables of contents"),
            ("table without a header row", "tables without a header row"),
            ("formula in text", "formulas in text"),
            ("part nested too deep", "parts nested too deep"),
            ("comment on text", "comments on text"),
            ("sub-page link", "sub-page links"),
            ("key", "keys"),
            ("box", "boxes"),
        ] {
            assert_eq!(plural(one), many);
        }
    }
}

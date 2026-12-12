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
}

impl std::fmt::Display for Losses {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = self
            .counts
            .iter()
            .map(|(kind, count)| match count {
                1 => format!("1 {kind}"),
                _ => format!("{count} {kind}s"),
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
}

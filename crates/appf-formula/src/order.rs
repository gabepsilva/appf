use std::cmp::Ordering;
use std::sync::OnceLock;

use icu_collator::options::{CollatorOptions, Strength};
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use icu_locale_core::locale;

fn collator(numeric: bool, strength: Strength) -> Option<CollatorBorrowed<'static>> {
    let mut preferences: CollatorPreferences = locale!("en").into();
    if numeric {
        preferences.numeric_ordering = Some(CollationNumericOrdering::True);
    }
    let mut options = CollatorOptions::default();
    options.strength = Some(strength);
    Collator::try_new(preferences, options).ok()
}

fn compare_with(collator: Option<&CollatorBorrowed<'static>>, a: &str, b: &str) -> Ordering {
    collator.map_or_else(|| a.cmp(b), |collator| collator.compare(a, b))
}

pub fn compare_for_sort(a: &str, b: &str) -> Ordering {
    static SORT: OnceLock<Option<CollatorBorrowed<'static>>> = OnceLock::new();
    let collator = SORT.get_or_init(|| collator(true, Strength::Primary));
    compare_with(collator.as_ref(), a, b)
}

pub fn compare_text(a: &str, b: &str) -> Ordering {
    static TEXT: OnceLock<Option<CollatorBorrowed<'static>>> = OnceLock::new();
    let collator = TEXT.get_or_init(|| collator(false, Strength::Tertiary));
    compare_with(collator.as_ref(), a, b)
}

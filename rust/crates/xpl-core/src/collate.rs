//! `String.prototype.localeCompare` as xpl's TypeScript uses it: with no locale argument.
//!
//! Node resolves that to the ICU collation of the process locale, which is `en-US` when `LANG` and `LC_ALL`
//! are unset, `C` or `en_US.UTF-8`. The port always uses `en-US`, so its output does not change with the
//! machine's locale (the TypeScript output does, under `da_DK` for example).
//!
//! The order is not the order of `util::cmp`: punctuation sorts before digits, digits before letters, and
//! `a` < `A` < `b` (`["_x","$x","1","10","9","a","A","a_b","a-b","a.b","a/b","ab","aB","Ab","b","B","é","ø","z","Z"]`).

use std::cmp::Ordering;
use std::sync::LazyLock;

use icu_collator::options::CollatorOptions;
use icu_collator::{Collator, CollatorBorrowed};
use icu_locale_core::locale;

static EN_US: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    Collator::try_new(locale!("en-US").into(), CollatorOptions::default())
        .expect("the en-US collation data is compiled into icu_collator")
});

/// `a.localeCompare(b)` in Node under an English or unset locale.
pub fn locale_compare(a: &str, b: &str) -> Ordering {
    EN_US.compare(a, b)
}

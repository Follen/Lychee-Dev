use crate::intl::{Collation, Icu, NumberStyle};
use std::{cmp::Ordering, ffi::CString};

// Windows' ICU module handles stay on the thread that acquired them.
thread_local! {
    static ICU: Option<Icu> = Icu::load().ok();
    static COLLATION: Option<Collation> = Collation::load().ok();
}

#[derive(Default)]
pub struct WinIcuIntlProvider;

impl lychee_emulate::IntlProvider for WinIcuIntlProvider {
    fn format_number(&self, locale: &str, value: f64) -> Option<String> {
        ICU.with(|icu| {
            icu.as_ref()?
                .format_number(locale, NumberStyle::Decimal, value, None)
                .ok()
        })
    }

    fn format_percent(&self, locale: &str, value: f64) -> Option<String> {
        ICU.with(|icu| {
            icu.as_ref()?
                .format_number(locale, NumberStyle::Percent, value, None)
                .ok()
        })
    }

    fn format_duration_units(
        &self,
        locale: &str,
        parts: &[crate::intl::DurationPart],
        width: crate::intl::Width,
        whitespace: crate::intl::Whitespace,
    ) -> Option<String> {
        ICU.with(|icu| {
            icu.as_ref()?
                .format_duration_units(locale, parts, width, whitespace)
                .ok()
        })
    }
    fn compare_collation(&self, locale: &str, a: &str, b: &str) -> Option<Ordering> {
        COLLATION.with(|api| api.as_ref()?.compare(locale, a, b))
    }
}

impl Collation {
    fn compare(&self, locale: &str, a: &str, b: &str) -> Option<Ordering> {
        let bytes = locale.as_bytes();
        let locale = if bytes.len() == 4
            && bytes[..2].iter().all(u8::is_ascii_lowercase)
            && bytes[2..].iter().all(u8::is_ascii_uppercase)
        {
            format!("{}-{}", &locale[..2], &locale[2..])
        } else {
            locale.into()
        };
        let locale = CString::new(locale).ok()?;
        let (a_len, b_len) = (a.len().try_into().ok()?, b.len().try_into().ok()?);
        let mut status = 0;
        // SAFETY: slices are valid UTF-8, lengths are in bytes, and the collator is local to this call.
        unsafe {
            let collator = (self.ucol_open)(locale.as_ptr(), &mut status);
            if collator.is_null() {
                return None;
            }
            let result = (self.ucol_strcollUTF8)(
                collator,
                a.as_ptr().cast(),
                a_len,
                b.as_ptr().cast(),
                b_len,
                &mut status,
            );
            (self.ucol_close)(collator);
            (status <= 0).then(|| result.cmp(&0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lychee_emulate::IntlProvider;

    #[test]
    fn number_percent_and_locale_specific_collation() {
        let provider = WinIcuIntlProvider;
        assert_eq!(
            provider.format_number("enUS", 1234.5).as_deref(),
            Some("1,234.5")
        );
        assert_eq!(
            provider.format_percent("enUS", 0.25).as_deref(),
            Some("25%")
        );
        assert_eq!(
            provider.compare_collation("deDE", "ä", "z"),
            Some(Ordering::Less)
        );
        assert_eq!(
            provider.compare_collation("svSE", "ä", "z"),
            Some(Ordering::Greater)
        );
    }
}

/// Validate a BCP 47 locale tag shape (`2..=35` ASCII alphanumeric / `-`, non-empty subtags).
pub fn is_valid_locale_tag(tag: &str) -> bool {
    tag.len() >= 2
        && tag.len() <= 35
        && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && tag.split('-').all(|sub| !sub.is_empty())
}

/// RFC 5646 canonical casing for a locale tag (language/variant lowercase, region
/// uppercase, script Titlecase). Total and idempotent on any input.
pub fn canonical_locale_tag(tag: &str) -> String {
    tag.split('-')
        .enumerate()
        .map(|(i, sub)| match sub.len() {
            // Scripts (4 letters) are Titlecase; a 2-letter non-initial subtag is a
            // region; everything else (language, singleton, extlang, variant) is lowercase.
            4 => {
                let mut cased = sub.to_ascii_lowercase();
                if let Some(first) = cased.get_mut(0..1) {
                    first.make_ascii_uppercase();
                }
                cased
            }
            2 if i > 0 => sub.to_ascii_uppercase(),
            _ => sub.to_ascii_lowercase(),
        })
        .collect::<Vec<_>>()
        .join("-")
}

/// Parse an HTTP `Accept-Language` header into `(q_weight, original_index, raw_tag)` entries
/// ordered by descending `q` weight (tie-broken by original header order), skipping empty tags,
/// `q=0`, and invalid weights. Wildcards (`*`) are excluded.
pub fn parse_accept_language_entries(header: &str) -> Vec<(f32, usize, String)> {
    let mut entries: Vec<(f32, usize, String)> = Vec::new();
    for (order, part) in header.split(',').enumerate() {
        let mut segments = part.split(';');
        let raw_tag = segments.next().unwrap_or("").trim();
        if raw_tag.is_empty() || raw_tag == "*" {
            continue;
        }

        let mut quality: f32 = 1.0;
        let mut valid = true;
        for param in segments {
            let trimmed = param.trim();
            if let Some((name, value)) = trimmed.split_once('=')
                && name.trim().eq_ignore_ascii_case("q")
            {
                match value.trim().parse::<f32>() {
                    Ok(q) if q.is_finite() && (0.0..=1.0).contains(&q) => {
                        quality = q;
                    }
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
        }
        if !valid || quality == 0.0 {
            continue;
        }

        entries.push((quality, order, raw_tag.to_string()));
    }
    entries.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    entries
}

/// True when a lowercased BCP 47 tag explicitly denotes Traditional Chinese
/// (`zh-hant`, `zh-tw`, `zh-hk`, `zh-mo`, or any subtag extension thereof).
pub fn is_traditional_chinese_tag(tag_lower: &str) -> bool {
    ["zh-hant", "zh-tw", "zh-hk", "zh-mo"].iter().any(|trad| {
        tag_lower == *trad
            || tag_lower
                .strip_prefix(trad)
                .is_some_and(|rest| rest.starts_with('-'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_locale_tag_applies_rfc5646_casing() {
        assert_eq!(canonical_locale_tag("zh-cn"), "zh-CN");
        assert_eq!(canonical_locale_tag("ZH-CN"), "zh-CN");
        assert_eq!(canonical_locale_tag("en"), "en");
        assert_eq!(canonical_locale_tag("zh-HANS-cn"), "zh-Hans-CN");
        assert_eq!(canonical_locale_tag("fr-LATN-419"), "fr-Latn-419");
        assert_eq!(canonical_locale_tag("zh-CN"), "zh-CN");
    }

    #[test]
    fn locale_tag_validation_enforces_bcp47_shape() {
        assert!(is_valid_locale_tag("en"));
        assert!(is_valid_locale_tag("zh-CN"));
        assert!(is_valid_locale_tag("zh-Hans-CN"));
        assert!(!is_valid_locale_tag("e"));
        assert!(!is_valid_locale_tag(""));
        assert!(!is_valid_locale_tag("-en"));
        assert!(!is_valid_locale_tag("en-"));
        assert!(!is_valid_locale_tag("en--US"));
        assert!(!is_valid_locale_tag("en_US"));
        assert!(!is_valid_locale_tag(&"a".repeat(36)));
    }
}

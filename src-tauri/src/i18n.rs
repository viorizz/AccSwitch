//! Backend side of the UI translations. Same JSON files as the frontend
//! (`src/locales/`); see `src/i18n.ts` for how to add a language.

use std::collections::BTreeMap;
use std::sync::OnceLock;

type Strings = BTreeMap<String, String>;

const LOCALES: &[(&str, &str)] = &[
    ("en", include_str!("../../src/locales/en.json")),
    ("fr", include_str!("../../src/locales/fr.json")),
    ("de", include_str!("../../src/locales/de.json")),
];

fn locales() -> &'static BTreeMap<&'static str, Strings> {
    static L: OnceLock<BTreeMap<&'static str, Strings>> = OnceLock::new();
    L.get_or_init(|| {
        LOCALES
            .iter()
            .map(|(lang, json)| (*lang, serde_json::from_str(json).expect("valid locale file")))
            .collect()
    })
}

/// Translate `key` into the language saved in the settings (English if unset).
pub fn t(key: &str, vars: &[(&str, &str)]) -> String {
    let lang = crate::state::load_settings().language;
    let strings = locales().get(lang.as_str()).unwrap_or(&locales()["en"]);
    let mut out = strings.get(key).cloned().unwrap_or_else(|| key.to_string());
    for (k, v) in vars {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placeholders(s: &str) -> Vec<&str> {
        let mut v: Vec<_> = s.split('{').skip(1).filter_map(|p| p.split_once('}')).map(|p| p.0).collect();
        v.sort();
        v
    }

    #[test]
    fn locales_match_english() {
        let en = &locales()["en"];
        for (lang, strings) in locales() {
            assert!(en.keys().eq(strings.keys()), "{lang}.json: keys differ from en.json");
            for (k, v) in strings {
                assert!(!v.trim().is_empty(), "{lang}.json: {k} is empty");
                assert_eq!(placeholders(v), placeholders(&en[k]), "{lang}.json: {k}");
            }
        }
    }
}

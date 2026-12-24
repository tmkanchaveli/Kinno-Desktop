use super::{Data, LANGUAGE};

// Exact codes from AppLanguage.kt, paired with each locale's own language name.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("device", "Device language"),
    ("ar", "العربية"),
    ("bn", "বাংলা"),
    ("bg", "Български"),
    ("hr", "Hrvatski"),
    ("cs", "Čeština"),
    ("nl", "Nederlands"),
    ("en", "English"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("el", "Ελληνικά"),
    ("he", "עברית"),
    ("hu", "Magyar"),
    ("id", "Indonesia"),
    ("it", "Italiano"),
    ("pl", "Polski"),
    ("pt-BR", "Português (Brasil)"),
    ("pt", "Português (Portugal)"),
    ("ro", "Română"),
    ("ru", "Русский"),
    ("sk", "Slovenčina"),
    ("es", "Español"),
    ("ta", "தமிழ்"),
    ("tr", "Türkçe"),
    ("ur", "اردو"),
    ("nb", "Norsk"),
    ("ja", "日本語"),
    ("vi", "Tiếng Việt"),
];
pub(super) fn exact(code: &str) -> Option<&'static str> {
    LANGUAGES
        .iter()
        .map(|&(c, _)| c)
        .find(|c| c.eq_ignore_ascii_case(code))
}
pub fn language(data: &Data) -> &'static str {
    data.device
        .get(LANGUAGE)
        .and_then(|s| exact(s))
        .unwrap_or("device")
}
/// The stored "device" choice stays intact. Only the rendering locale follows
/// Windows. Unsupported system locales fall back to the base English resources.
pub fn resolve_language(choice: &str, system: &str) -> &'static str {
    if let Some(code) = exact(choice).filter(|s| *s != "device") {
        return code;
    }
    if system.len() > 85 {
        return "en";
    }
    let mut parts = system.split(['-', '_']);
    let Some(first) = parts
        .next()
        .filter(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()))
    else {
        return "en";
    };
    let mut region = parts.next();
    if region.is_some_and(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphabetic())) {
        region = parts.next()
    }
    if first.eq_ignore_ascii_case("pt") && region.is_some_and(|s| s.eq_ignore_ascii_case("br")) {
        return "pt-BR";
    }
    if first.eq_ignore_ascii_case("iw") {
        return "he";
    }
    if first.eq_ignore_ascii_case("in") {
        return "id";
    }
    if first.eq_ignore_ascii_case("no") {
        return "nb";
    }
    exact(first).unwrap_or("en")
}
pub fn effective_language(data: &Data) -> &'static str {
    let code = language(data);
    if code == "device" {
        resolve_language(code, &crate::prefs::system_language())
    } else {
        code
    }
}

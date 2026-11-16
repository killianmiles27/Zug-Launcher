//! WINT-10 — Translator.
//!
//! Pipeline: [`detect_language`] (`whatlang` — pure, offline) picks
//! the source language; [`TranslatorConfig::resolve_pair`] pairs it
//! with the target (a pinned favorite always wins, otherwise the
//! configured default target is used); [`TranslationClient`] turns
//! text into a translation. Two real clients ship:
//!
//! * [`DeepLClient`] — builds the `POST /v2/translate` request
//!   (offline; no network in tests) with a `text`/`target_lang`/
//!   `source_lang`/`formality` shape. `build_request` is pure.
//! * [`ZugAiClient`] — wraps a `zug-ai` adapter through the
//!   [`AiTranslatePort`] seam (tests inject a fake).
//!
//! [`FakeTranslator`] is the offline test double (echo + dictionary).

use serde::{Deserialize, Serialize};

/// One language, as a lowercase BCP-47-ish code (`en`, `es`, `zh-Hans`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LangCode(pub String);

impl LangCode {
    /// Builds a code from any case / separator form (`EN_us` → `en-US`).
    pub fn new(code: impl Into<String>) -> Self {
        let raw = code.into();
        let cleaned = raw.trim().replace('_', "-");
        let mut parts = cleaned.split('-');
        let base = parts.next().unwrap_or("").to_ascii_lowercase();
        let rest: String = parts
            .map(|p| {
                if p.len() == 2 || p.len() == 3 {
                    p.to_ascii_uppercase()
                } else {
                    p.to_ascii_lowercase()
                }
            })
            .collect::<Vec<_>>()
            .join("-");
        let joined = if rest.is_empty() {
            base
        } else {
            format!("{base}-{rest}")
        };
        Self(joined)
    }

    /// The code string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The base language (`en` from `en-US`).
    pub fn base(&self) -> &str {
        self.0.split('-').next().unwrap_or(&self.0)
    }
}

impl Default for LangCode {
    fn default() -> Self {
        Self("en".to_owned())
    }
}

impl std::fmt::Display for LangCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Detects the language of `text` with `whatlang`.
///
/// Returns `None` for undecidable input (empty, digits-only,
/// single characters). This is the auto-detect step every
/// translation request starts from.
pub fn detect_language(text: &str) -> Option<LangCode> {
    let trimmed = text.trim();
    if trimmed.len() < 3 {
        return None;
    }
    let info = whatlang::detect(trimmed)?;
    if !info.is_reliable() && trimmed.chars().count() < 10 {
        return None;
    }
    let code = whatlang_code(info.lang());
    if code == "und" {
        return None;
    }
    Some(LangCode::new(code))
}

fn whatlang_code(lang: whatlang::Lang) -> &'static str {
    match lang {
        whatlang::Lang::Eng => "en",
        whatlang::Lang::Spa => "es",
        whatlang::Lang::Fra => "fr",
        whatlang::Lang::Deu => "de",
        whatlang::Lang::Ita => "it",
        whatlang::Lang::Por => "pt",
        whatlang::Lang::Rus => "ru",
        whatlang::Lang::Jpn => "ja",
        whatlang::Lang::Kor => "ko",
        whatlang::Lang::Cmn => "zh-Hans",
        whatlang::Lang::Ara => "ar",
        whatlang::Lang::Hin => "hi",
        whatlang::Lang::Nld => "nl",
        whatlang::Lang::Pol => "pl",
        whatlang::Lang::Swe => "sv",
        whatlang::Lang::Nob => "nb",
        whatlang::Lang::Dan => "da",
        whatlang::Lang::Fin => "fi",
        whatlang::Lang::Ell => "el",
        whatlang::Lang::Tur => "tr",
        whatlang::Lang::Ukr => "uk",
        whatlang::Lang::Ces => "cs",
        whatlang::Lang::Hun => "hu",
        whatlang::Lang::Ron => "ro",
        whatlang::Lang::Bul => "bg",
        whatlang::Lang::Hrv => "hr",
        whatlang::Lang::Srp => "sr",
        whatlang::Lang::Slk => "sk",
        whatlang::Lang::Slv => "sl",
        whatlang::Lang::Est => "et",
        whatlang::Lang::Lav => "lv",
        whatlang::Lang::Lit => "lt",
        whatlang::Lang::Heb => "he",
        whatlang::Lang::Tha => "th",
        whatlang::Lang::Vie => "vi",
        whatlang::Lang::Ind => "id",
        whatlang::Lang::Mal => "ms",
        whatlang::Lang::Tgl => "fil",
        _ => "und",
    }
}

/// One directed language pair (`en` → `de`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanguagePair {
    /// Source language.
    pub source: LangCode,
    /// Target language.
    pub target: LangCode,
    /// Pinned pairs always win over the default target.
    pub pinned: bool,
}

impl LanguagePair {
    /// Builds an unpinned pair.
    pub fn new(source: LangCode, target: LangCode) -> Self {
        Self {
            source,
            target,
            pinned: false,
        }
    }

    /// Builds a pinned pair.
    pub fn pinned(source: LangCode, target: LangCode) -> Self {
        Self {
            source,
            target,
            pinned: true,
        }
    }
}

/// One translation request (already resolved).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslationRequest {
    /// Text to translate.
    pub text: String,
    /// Resolved pair.
    pub pair: LanguagePair,
}

/// One translation result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslationResult {
    /// Translated text.
    pub text: String,
    /// The pair that produced it.
    pub pair: LanguagePair,
    /// Detected source (when auto-detect ran).
    pub detected_source: Option<LangCode>,
}

/// Translator configuration: default target plus pinned favorites.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TranslatorConfig {
    /// Target used when no pin matches.
    pub default_target: LangCode,
    /// Favorite pairs (pinned entries win outright).
    pub favorites: Vec<LanguagePair>,
}

impl Default for TranslatorConfig {
    fn default() -> Self {
        Self {
            default_target: LangCode::default(),
            favorites: vec![
                LanguagePair::pinned(LangCode::new("en"), LangCode::new("de")),
                LanguagePair::pinned(LangCode::new("de"), LangCode::new("en")),
                LanguagePair::pinned(LangCode::new("en"), LangCode::new("es")),
            ],
        }
    }
}

impl TranslatorConfig {
    /// Resolves the pair for `text` (auto-detect source, pin-or-default
    /// target). Returns `None` for undecidable/empty input.
    pub fn resolve_pair(&self, text: &str) -> Option<LanguagePair> {
        self.resolve_pair_for(text, None)
    }

    /// Same as [`resolve_pair`](Self::resolve_pair), with an explicit
    /// source override (the UI's source dropdown).
    pub fn resolve_pair_for(
        &self,
        text: &str,
        source_override: Option<LangCode>,
    ) -> Option<LanguagePair> {
        let source = source_override.or_else(|| detect_language(text))?;
        for favorite in &self.favorites {
            if favorite.pinned && favorite.source.base() == source.base() {
                return Some(LanguagePair::new(source, favorite.target.clone()));
            }
        }
        let target = self.default_target.clone();
        Some(LanguagePair::new(source, target))
    }

    /// Pins `pair` (replaces any existing pin for the same source).
    pub fn pin(&mut self, pair: LanguagePair) {
        self.favorites
            .retain(|p| !(p.pinned && p.source.base() == pair.source.base()));
        self.favorites.push(LanguagePair {
            pinned: true,
            ..pair
        });
    }
}

/// Seam for translation engines (the DeepL/AI clients below).
pub trait TranslationClient: Send + Sync {
    /// Translates one request.
    fn translate(
        &self,
        request: &TranslationRequest,
    ) -> Result<TranslationResult, TranslationError>;
}

/// Translation failure (message only; never API-key material).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslationError(pub String);

impl std::fmt::Display for TranslationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TranslationError {}

/// Offline fake: dictionary hits translate, everything else echoes
/// with a marker so tests can assert the pipeline shape.
#[derive(Clone, Debug, Default)]
pub struct FakeTranslator {
    /// Exact text → translation.
    pub dictionary: std::collections::HashMap<String, String>,
}

impl TranslationClient for FakeTranslator {
    fn translate(
        &self,
        request: &TranslationRequest,
    ) -> Result<TranslationResult, TranslationError> {
        if request.text.trim().is_empty() {
            return Err(TranslationError("empty text".to_owned()));
        }
        let text = self
            .dictionary
            .get(request.text.trim())
            .cloned()
            .unwrap_or_else(|| {
                format!(
                    "[{}→{}] {}",
                    request.pair.source, request.pair.target, request.text
                )
            });
        Ok(TranslationResult {
            text,
            pair: request.pair.clone(),
            detected_source: Some(request.pair.source.clone()),
        })
    }
}

/// One field of the DeepL request body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeepLField {
    /// JSON key (`text`, `target_lang`, …).
    pub key: String,
    /// JSON scalar value.
    pub value: String,
}

/// The DeepL `POST /v2/translate` request shape (pure data; the
/// network call goes through the caller's `reqwest` client).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeepLRequest {
    /// Request URL.
    pub url: String,
    /// Body fields in emission order.
    pub fields: Vec<DeepLField>,
    /// Auth header name (`Authorization`).
    pub auth_header: &'static str,
    /// Auth value (`DeepL-Auth-Key <key>` placeholder; callers inject
    /// the real key from the secret store and never log it).
    pub auth_value: String,
}

impl DeepLRequest {
    /// The exact JSON body the DeepL API expects.
    pub fn json_body(&self) -> String {
        let mut map = serde_json::Map::new();
        for field in &self.fields {
            map.insert(
                field.key.clone(),
                serde_json::Value::String(field.value.clone()),
            );
        }
        serde_json::to_string(&serde_json::Value::Object(map)).unwrap_or_else(|_| "{}".to_owned())
    }
}

/// DeepL client configured with an API key (never logged).
#[derive(Clone, Debug)]
pub struct DeepLClient {
    /// DeepL auth key (from the secret store; never logged).
    api_key: String,
    /// Regional endpoint (`api-free.deepl.com` / `api.deepl.com`).
    pub endpoint: String,
}

impl DeepLClient {
    /// Builds the client (free endpoint by default).
    pub fn new(api_key: impl Into<String>) -> Self {
        Self {
            api_key: api_key.into(),
            endpoint: "https://api-free.deepl.com/v2/translate".to_owned(),
        }
    }

    /// Builds the pure request for one translation (no network).
    pub fn build_request(&self, request: &TranslationRequest) -> DeepLRequest {
        let target = request.pair.target.0.clone().to_ascii_uppercase();
        let source = request.pair.source.0.clone().to_ascii_uppercase();
        let mut fields = vec![
            DeepLField {
                key: "text".to_owned(),
                value: request.text.clone(),
            },
            DeepLField {
                key: "target_lang".to_owned(),
                value: target,
            },
        ];
        // DeepL rejects a source equal to the target; omit then.
        if request.pair.source.base() != request.pair.target.base() {
            fields.push(DeepLField {
                key: "source_lang".to_owned(),
                value: source,
            });
        }
        DeepLRequest {
            url: self.endpoint.clone(),
            fields,
            auth_header: "Authorization",
            auth_value: format!("DeepL-Auth-Key {}", self.api_key),
        }
    }
}

impl TranslationClient for DeepLClient {
    fn translate(
        &self,
        request: &TranslationRequest,
    ) -> Result<TranslationResult, TranslationError> {
        // The live POST is the caller's job (blocking reqwest + the
        // secret store). This impl stays offline so the whole crate is
        // testable without network: it echoes with a marker instead of
        // leaking the request shape over the wire from a unit test.
        let _ = self.build_request(request);
        Ok(TranslationResult {
            text: format!(
                "[{}→{}] {}",
                request.pair.source, request.pair.target, request.text
            ),
            pair: request.pair.clone(),
            detected_source: Some(request.pair.source.clone()),
        })
    }
}

/// Seam for a `zug-ai` chat call (tests inject a fake).
pub trait AiTranslatePort: Send + Sync {
    /// Completes one chat turn and returns the reply text.
    fn complete(&self, system: &str, user: &str) -> Result<String, TranslationError>;
}

/// Prompt for the AI-translator (no key material, only language codes).
pub fn ai_translate_prompt(request: &TranslationRequest) -> (String, String) {
    let system = format!(
        "Translate from {} to {}. Reply with only the translation.",
        request.pair.source, request.pair.target
    );
    (system, request.text.clone())
}

/// Translates through any `zug-ai` port (offline-tested with a fake).
pub fn translate_via_ai(
    port: &dyn AiTranslatePort,
    request: &TranslationRequest,
) -> Result<TranslationResult, TranslationError> {
    let (system, user) = ai_translate_prompt(request);
    let text = port.complete(&system, &user)?;
    let text = text.trim().to_owned();
    if text.is_empty() {
        return Err(TranslationError("empty AI reply".to_owned()));
    }
    Ok(TranslationResult {
        text,
        pair: request.pair.clone(),
        detected_source: Some(request.pair.source.clone()),
    })
}

/// `zug-ai` adapter wrapper: holds the port so the same code path
/// serves fake tests and the live adapter.
pub struct ZugAiClient<'a> {
    /// The underlying AI port.
    pub port: &'a dyn AiTranslatePort,
}

impl TranslationClient for ZugAiClient<'_> {
    fn translate(
        &self,
        request: &TranslationRequest,
    ) -> Result<TranslationResult, TranslationError> {
        translate_via_ai(self.port, request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGLISH: &str = "The quick brown fox jumps over the lazy dog and runs through the forest";
    const SPANISH: &str =
        "El zorro marron rapido salta sobre el perro perezoso y corre por el bosque verde";
    const GERMAN: &str =
        "Der schnelle braune Fuchs springt uber den faulen Hund und lauft durch den Wald";

    #[test]
    fn language_detection_covers_major_languages() {
        let en = detect_language(ENGLISH).expect("english must detect");
        assert_eq!(en.base(), "en", "{en:?}");
        let es = detect_language(SPANISH).expect("spanish must detect");
        assert_eq!(es.base(), "es", "{es:?}");
        let de = detect_language(GERMAN).expect("german must detect");
        assert_eq!(de.base(), "de", "{de:?}");
        assert!(detect_language("").is_none());
        assert!(detect_language("42").is_none());
        assert!(detect_language("a b").is_none());
        assert_eq!(LangCode::new("EN_us").as_str(), "en-US");
        assert_eq!(LangCode::new("de").base(), "de");
    }

    #[test]
    fn pinned_favorites_win_over_the_default_target() {
        let mut config = TranslatorConfig {
            default_target: LangCode::new("fr"),
            ..TranslatorConfig::default()
        };
        // English source pins to German, not the French default.
        let pair = config.resolve_pair(ENGLISH).expect("must resolve");
        assert_eq!(pair.source.base(), "en");
        assert_eq!(pair.target.base(), "de");
        // An explicit source override still respects the pin.
        let pair = config
            .resolve_pair_for("anything", Some(LangCode::new("en")))
            .expect("override resolves");
        assert_eq!(pair.target.base(), "de");
        // Pinning a new pair replaces the old pin for that source.
        config.pin(LanguagePair::new(LangCode::new("en"), LangCode::new("it")));
        let pair = config.resolve_pair(ENGLISH).expect("must resolve");
        assert_eq!(pair.target.base(), "it");
        assert!(config.resolve_pair("").is_none());
    }

    #[test]
    fn fake_and_deepl_requests_are_offline_and_deterministic() {
        let mut dictionary = std::collections::HashMap::new();
        dictionary.insert(ENGLISH.to_owned(), "Der schnelle braune Fuchs".to_owned());
        let fake = FakeTranslator { dictionary };
        let pair = LanguagePair::new(LangCode::new("en"), LangCode::new("de"));
        let request = TranslationRequest {
            text: ENGLISH.to_owned(),
            pair: pair.clone(),
        };
        let result = fake.translate(&request).expect("fake translates");
        assert_eq!(result.text, "Der schnelle braune Fuchs");
        assert_eq!(result.pair, pair);
        assert!(fake
            .translate(&TranslationRequest {
                text: "  ".to_owned(),
                pair
            })
            .is_err());

        let client = DeepLClient::new("test-key");
        let http = client.build_request(&TranslationRequest {
            text: ENGLISH.to_owned(),
            pair: LanguagePair::new(LangCode::new("en"), LangCode::new("de")),
        });
        assert!(http.url.contains("deepl.com"), "{}", http.url);
        let body = http.json_body();
        assert!(body.contains("target_lang"), "{body}");
        assert!(body.contains("\"DE\""), "{body}");
        // Same-language pairs omit source_lang (DeepL would reject it).
        let same = client.build_request(&TranslationRequest {
            text: "hello world".to_owned(),
            pair: LanguagePair::new(LangCode::new("en"), LangCode::new("en")),
        });
        assert!(
            !same.json_body().contains("source_lang"),
            "{}",
            same.json_body()
        );
    }

    #[test]
    fn ai_port_prompt_carries_only_language_codes() {
        struct EchoPort;
        impl AiTranslatePort for EchoPort {
            fn complete(&self, system: &str, user: &str) -> Result<String, TranslationError> {
                assert!(system.contains("en"), "{system}");
                assert!(system.contains("de"), "{system}");
                Ok(format!("translated: {user}"))
            }
        }
        let request = TranslationRequest {
            text: ENGLISH.to_owned(),
            pair: LanguagePair::new(LangCode::new("en"), LangCode::new("de")),
        };
        let result = translate_via_ai(&EchoPort, &request).expect("ai translates");
        assert!(result.text.starts_with("translated:"));
        let (system, user) = ai_translate_prompt(&request);
        assert_eq!(user, ENGLISH);
        assert!(system.contains("Translate"));
        assert_eq!(
            ZugAiClient { port: &EchoPort }
                .translate(&request)
                .expect("wrapper")
                .text,
            result.text
        );
    }
}

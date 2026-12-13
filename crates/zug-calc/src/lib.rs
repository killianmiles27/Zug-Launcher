//! `zug-calc` — inline arbitrary-precision calculator (CALC-01), unit
//! conversions (CALC-02), currency conversion (CALC-03), time zones
//! & dates (CALC-04) and weather/flight/travel time (CALC-05) for the root search.
//!
//! The engine wraps `fend-core` (arbitrary-precision math plus its unit
//! database) behind a Raycast-ergonomic layer:
//!
//! * pre-normalization for what `fend-core` cannot express ([`normalize`]):
//!   compound interest, `dBm`, musical notes, CSS `rem` <-> `px`,
//!   `px at <ppi>` lengths, two-argument `round`, `to nearest ...`,
//!   `... is what %`, fraction words, `... at <rate>` transfer time,
//!   inch `in`, degree words and degree-mode trig;
//! * currency conversion ([`currency`]): bundled ECB snapshot, frankfurter
//!   fetcher + JSON cache, `10K`/`won`/`zl`/symbol shorthands;
//! * time zones & dates ([`datetime`]): `chrono` + `chrono-tz` for
//!   `5pm ldn in sf`, `time in tokyo`, `days until`, durations, workdays;
//! * a live result card model ([`CalResult`], [`CalcCard`]) with the
//!   `Enter` copies / `Ctrl+Enter` pastes intents ([`CalcIntent`]);
//! * three-month rolling history ([`CalcHistory`], [`HistoryEntry`])
//!   with injectable epoch time;
//! * a [`SearchItem`] conversion so `zug-search`/`zug-app` can rank and
//!   render the calculator row.
//!
//! Trig stays radians by default, matching Raycast's Math Functions
//! default (switchable via [`CalculatorConfig`]).

pub mod card;
pub mod conversions;
pub mod engine;
pub mod history;
pub mod normalize;
pub mod travel;

pub mod currency {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use crate::conversions::{format_money, parse_number, DirectResult};

    /// Date of the bundled ECB reference snapshot.
    pub const BUNDLED_DATE: &str = "2025-01-02";
    /// Origin of the bundled snapshot.
    pub const BUNDLED_SOURCE: &str = "bundled ECB 2025-01-02";
    /// Default frankfurter endpoint (ECB data via frankfurter.app).
    pub const FRANKFURTER_URL: &str = "https://api.frankfurter.app/latest?base=EUR";
    /// Network timeout for a live refresh.
    pub const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

    /// An FX table: units of each currency per 1 EUR.
    #[derive(Clone, Debug, PartialEq)]
    pub struct ExchangeRates {
        pub date: String,
        pub source: String,
        pub rates: BTreeMap<String, f64>,
    }

    impl ExchangeRates {
        pub fn bundled() -> Self {
            let mut rates = BTreeMap::new();
            rates.insert("EUR".to_owned(), 1.0);
            rates.insert("USD".to_owned(), 1.0389);
            rates.insert("GBP".to_owned(), 0.8291);
            rates.insert("JPY".to_owned(), 163.32);
            rates.insert("CHF".to_owned(), 0.9415);
            rates.insert("CAD".to_owned(), 1.4894);
            rates.insert("AUD".to_owned(), 1.6238);
            rates.insert("NZD".to_owned(), 1.8642);
            rates.insert("CNY".to_owned(), 7.5838);
            rates.insert("INR".to_owned(), 88.61);
            rates.insert("KRW".to_owned(), 1529.74);
            rates.insert("PLN".to_owned(), 4.2955);
            rates.insert("SEK".to_owned(), 11.55);
            rates.insert("NOK".to_owned(), 11.81);
            rates.insert("DKK".to_owned(), 7.4602);
            rates.insert("HUF".to_owned(), 411.42);
            rates.insert("CZK".to_owned(), 25.12);
            rates.insert("BRL".to_owned(), 6.38);
            rates.insert("MXN".to_owned(), 21.26);
            rates.insert("ZAR".to_owned(), 19.12);
            rates.insert("HKD".to_owned(), 8.10);
            rates.insert("SGD".to_owned(), 1.41);
            rates.insert("TRY".to_owned(), 36.12);
            rates.insert("ILS".to_owned(), 3.76);
            rates.insert("TWD".to_owned(), 34.12);
            rates.insert("THB".to_owned(), 35.58);
            rates.insert("IDR".to_owned(), 16707.0);
            rates.insert("MYR".to_owned(), 4.66);
            rates.insert("PHP".to_owned(), 60.82);
            Self {
                date: BUNDLED_DATE.to_owned(),
                source: BUNDLED_SOURCE.to_owned(),
                rates,
            }
        }
        pub fn empty() -> Self {
            let mut rates = BTreeMap::new();
            rates.insert("EUR".to_owned(), 1.0);
            Self {
                date: String::new(),
                source: "none".to_owned(),
                rates,
            }
        }
        pub fn rate(&self, code: &str) -> Option<f64> {
            self.rates.get(&code.to_ascii_uppercase()).copied()
        }
        pub fn convert(&self, amount: f64, from: &str, to: &str) -> Option<f64> {
            let from_rate = self.rate(from)?;
            let to_rate = self.rate(to)?;
            if from_rate == 0.0 {
                return None;
            }
            Some(amount * to_rate / from_rate)
        }
        pub fn from_frankfurter_json(body: &str) -> Result<Self, CurrencyError> {
            let value: serde_json::Value =
                serde_json::from_str(body).map_err(|err| CurrencyError::Parse(err.to_string()))?;
            let base = value.get("base").and_then(|f| f.as_str()).unwrap_or("EUR");
            if !base.eq_ignore_ascii_case("eur") {
                return Err(CurrencyError::UnsupportedBase(base.to_owned()));
            }
            let date = value
                .get("date")
                .and_then(|f| f.as_str())
                .unwrap_or("")
                .to_owned();
            let table = value
                .get("rates")
                .and_then(|f| f.as_object())
                .ok_or_else(|| {
                    CurrencyError::Parse("frankfurter response has no `rates`".to_owned())
                })?;
            let mut rates = BTreeMap::new();
            rates.insert("EUR".to_owned(), 1.0);
            for (code, rate) in table {
                let rate = rate.as_f64().ok_or_else(|| {
                    CurrencyError::Parse(format!("rate for {code} is not a number"))
                })?;
                rates.insert(code.to_ascii_uppercase(), rate);
            }
            Ok(Self {
                date,
                source: "frankfurter".to_owned(),
                rates,
            })
        }
        pub fn to_cache_json(&self) -> String {
            let mut view = serde_json::Map::new();
            view.insert(
                "base".to_owned(),
                serde_json::Value::String("EUR".to_owned()),
            );
            view.insert(
                "date".to_owned(),
                serde_json::Value::String(self.date.clone()),
            );
            let mut table = serde_json::Map::new();
            for (code, rate) in &self.rates {
                if let Some(number) = serde_json::Number::from_f64(*rate) {
                    table.insert(code.clone(), serde_json::Value::Number(number));
                }
            }
            view.insert("rates".to_owned(), serde_json::Value::Object(table));
            serde_json::to_string_pretty(&serde_json::Value::Object(view))
                .unwrap_or_else(|_| "{}".to_owned())
        }
        pub fn from_cache_json(body: &str) -> Result<Self, CurrencyError> {
            let mut rates = Self::from_frankfurter_json(body)?;
            rates.source = "cache".to_owned();
            Ok(rates)
        }
    }
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum CurrencyError {
        Fetch(String),
        Parse(String),
        UnsupportedBase(String),
        Cache(String),
        RatesUnavailable,
    }
    impl std::fmt::Display for CurrencyError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Fetch(m) => write!(f, "rate fetch failed: {m}"),
                Self::Parse(m) => write!(f, "rate parse failed: {m}"),
                Self::UnsupportedBase(b) => {
                    write!(f, "unsupported frankfurter base {b} (expected EUR)")
                }
                Self::Cache(m) => write!(f, "rate cache failed: {m}"),
                Self::RatesUnavailable => write!(f, "exchange rates are not available"),
            }
        }
    }
    impl std::error::Error for CurrencyError {}
    pub fn resolve_currency(token: &str) -> Option<String> {
        let cleaned = token.trim().trim_end_matches(['.', ',', ';', ':']);
        if cleaned.is_empty() {
            return None;
        }
        match cleaned {
            "$" => return Some("USD".to_owned()),
            "\u{20ac}" => return Some("EUR".to_owned()),
            "\u{a3}" => return Some("GBP".to_owned()),
            "\u{a5}" => return Some("JPY".to_owned()),
            _ => {}
        }
        let lower = cleaned.to_ascii_lowercase();
        let code = match lower.as_str() {
            "usd" | "us$" | "dollar" | "dollars" | "buck" | "bucks" => "USD",
            "eur" | "euro" | "euros" => "EUR",
            "gbp" | "pound" | "pounds" | "quid" => "GBP",
            "jpy" | "yen" => "JPY",
            "cny" | "yuan" | "rmb" => "CNY",
            "chf" | "franc" | "francs" => "CHF",
            "cad" => "CAD",
            "aud" => "AUD",
            "nzd" => "NZD",
            "krw" | "won" | "wons" => "KRW",
            "pln" | "zl" | "zloty" | "zlotys" | "z\u{141}" => "PLN",
            "inr" | "rupee" | "rupees" => "INR",
            "sek" | "kronor" => "SEK",
            "nok" => "NOK",
            "dkk" => "DKK",
            "huf" | "forint" => "HUF",
            "czk" => "CZK",
            "brl" | "real" | "reais" => "BRL",
            "mxn" | "peso" | "pesos" => "MXN",
            "zar" | "rand" => "ZAR",
            "hkd" => "HKD",
            "sgd" => "SGD",
            "try" | "lira" => "TRY",
            "ils" | "shekel" => "ILS",
            "twd" => "TWD",
            "thb" | "baht" => "THB",
            "idr" | "rupiah" => "IDR",
            "myr" | "ringgit" => "MYR",
            "php" => "PHP",
            _ => {
                if lower.len() == 3 && lower.chars().all(|c| c.is_ascii_alphabetic()) {
                    return Some(lower.to_ascii_uppercase());
                }
                return None;
            }
        };
        Some(code.to_owned())
    }
    pub fn currency_symbol(code: &str) -> Option<&'static str> {
        match code.to_ascii_uppercase().as_str() {
            "USD" => Some("$"),
            "EUR" => Some("\u{20ac}"),
            "GBP" => Some("\u{a3}"),
            "JPY" => Some("\u{a5}"),
            "AUD" => Some("A$"),
            "CAD" => Some("C$"),
            _ => None,
        }
    }
    pub fn is_currency_query(query: &str) -> bool {
        parse_currency_query(query).is_some()
    }
    #[derive(Clone, Debug, PartialEq)]
    struct CurrencyQuery {
        amount: f64,
        from: String,
        to: String,
        is_rate: bool,
    }
    fn split_amount_token(token: &str) -> Option<(f64, Option<String>)> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(sym) = trimmed.chars().next() {
            if matches!(sym, '$' | '\u{20ac}' | '\u{a3}' | '\u{a5}') {
                let code = resolve_currency(&sym.to_string())?;
                let amount = parse_scaled_amount(&trimmed[sym.len_utf8()..])?;
                return Some((amount, Some(code)));
            }
        }
        let lower = trimmed.to_ascii_lowercase();
        for alias in [
            "dollars", "dollar", "euros", "euro", "pounds", "pound", "zloty", "zlotys", "wons",
            "won", "zl", "usd", "eur", "gbp", "jpy", "cny", "chf", "cad", "aud", "nzd", "krw",
            "pln", "inr", "sek", "nok", "dkk",
        ] {
            if let Some(prefix) = lower.strip_suffix(alias) {
                if !prefix.is_empty() {
                    if let Some(amount) = parse_scaled_amount(prefix) {
                        if let Some(code) = resolve_currency(alias) {
                            return Some((amount, Some(code)));
                        }
                    }
                }
            }
        }
        parse_scaled_amount(trimmed).map(|a| (a, None))
    }
    fn parse_scaled_amount(text: &str) -> Option<f64> {
        let cleaned = text.trim().replace(',', "");
        let (mantissa, mult) = match cleaned.chars().last()? {
            'k' | 'K' => (&cleaned[..cleaned.len() - 1], 1_000.0),
            'm' | 'M' => (&cleaned[..cleaned.len() - 1], 1_000_000.0),
            'b' | 'B' => (&cleaned[..cleaned.len() - 1], 1_000_000_000.0),
            _ => (cleaned.as_str(), 1.0),
        };
        if mantissa.is_empty() {
            return None;
        }
        mantissa.parse::<f64>().ok().map(|v| v * mult)
    }
    fn parse_currency_query(query: &str) -> Option<CurrencyQuery> {
        let tokens: Vec<&str> = query.split_whitespace().collect();
        if tokens.len() < 3 || tokens.len() > 4 {
            return None;
        }
        let op = tokens
            .iter()
            .position(|t| t.eq_ignore_ascii_case("in") || t.eq_ignore_ascii_case("to"))?;
        if op == 0 || op + 1 >= tokens.len() {
            return None;
        }
        if tokens.len() - (op + 1) != 1 {
            return None;
        }
        let to = resolve_currency(tokens[op + 1])?;
        let lhs: Vec<&str> = tokens[..op].to_vec();
        if lhs.len() == 1 {
            if let Some((amount, Some(from))) = split_amount_token(lhs[0]) {
                if amount.is_finite() {
                    return Some(CurrencyQuery {
                        amount,
                        from,
                        to,
                        is_rate: false,
                    });
                }
            }
            let from = resolve_currency(lhs[0])?;
            return Some(CurrencyQuery {
                amount: 1.0,
                from,
                to,
                is_rate: true,
            });
        }
        if lhs.len() != 2 {
            return None;
        }
        if let (Some(amount), Some(from)) = (parse_number(lhs[0]), resolve_currency(lhs[1])) {
            if amount.is_finite() {
                return Some(CurrencyQuery {
                    amount,
                    from,
                    to,
                    is_rate: false,
                });
            }
        }
        if let Some((amount, Some(from))) = split_amount_token(lhs[0]) {
            if amount.is_finite() {
                return Some(CurrencyQuery {
                    amount,
                    from,
                    to,
                    is_rate: false,
                });
            }
        }
        if let Some(amount) = parse_scaled_amount(lhs[0]) {
            if let Some(from) = resolve_currency(lhs[1]) {
                return Some(CurrencyQuery {
                    amount,
                    from,
                    to,
                    is_rate: false,
                });
            }
        }
        None
    }
    pub fn convert_query(query: &str, rates: &ExchangeRates) -> Option<DirectResult> {
        let parsed = parse_currency_query(query)?;
        if parsed.is_rate {
            let display = rate_display(rates, &parsed.from, &parsed.to)?;
            return Some(DirectResult {
                copy_text: display.clone(),
                display,
            });
        }
        if parsed.from == parsed.to {
            let display = match currency_symbol(&parsed.to) {
                Some(sym) => format_money(parsed.amount, sym),
                None => format!("{} {}", format_money(parsed.amount, ""), parsed.to),
            };
            return Some(DirectResult {
                copy_text: display.clone(),
                display,
            });
        }
        let converted = rates.convert(parsed.amount, &parsed.from, &parsed.to)?;
        let display = match currency_symbol(&parsed.to) {
            Some(sym) => format_money(converted, sym),
            None => format!("{} {}", format_money(converted, ""), parsed.to),
        };
        Some(DirectResult {
            copy_text: display.clone(),
            display,
        })
    }
    pub fn rate_display(rates: &ExchangeRates, from: &str, to: &str) -> Option<String> {
        let r = rates.convert(1.0, from, to)?;
        Some(format!(
            "1 {from} = {} {to}",
            crate::conversions::format_number(r, 4)
        ))
    }
    pub fn dry_run_from_env(dry_run: Option<&str>, lab: Option<&str>) -> bool {
        let lab_on = lab.is_some_and(|v| !v.is_empty());
        let dry_on = dry_run.is_some_and(|v| {
            v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes")
        });
        lab_on || dry_on
    }
    pub fn should_skip_network() -> bool {
        let dry_run = std::env::var("ZUG_DRY_RUN").ok();
        let lab = std::env::var("ZUG_LAB").ok();
        dry_run_from_env(dry_run.as_deref(), lab.as_deref())
    }
    #[derive(Clone, Debug)]
    pub struct FrankfurterFetcher {
        url: String,
    }
    impl FrankfurterFetcher {
        pub fn new() -> Self {
            Self {
                url: FRANKFURTER_URL.to_owned(),
            }
        }
        pub fn with_url(url: impl Into<String>) -> Self {
            Self { url: url.into() }
        }
        pub fn fetch(&self) -> Result<ExchangeRates, CurrencyError> {
            if should_skip_network() {
                return Err(CurrencyError::RatesUnavailable);
            }
            let client = reqwest::blocking::Client::builder()
                .timeout(FETCH_TIMEOUT)
                .build()
                .map_err(|e| CurrencyError::Fetch(e.to_string()))?;
            let response = client
                .get(&self.url)
                .send()
                .map_err(|e| CurrencyError::Fetch(e.to_string()))?;
            if !response.status().is_success() {
                return Err(CurrencyError::Fetch(format!(
                    "frankfurter returned HTTP {}",
                    response.status()
                )));
            }
            let body = response
                .text()
                .map_err(|e| CurrencyError::Fetch(e.to_string()))?;
            ExchangeRates::from_frankfurter_json(&body)
        }
    }
    impl Default for FrankfurterFetcher {
        fn default() -> Self {
            Self::new()
        }
    }
    #[derive(Clone, Debug)]
    pub struct StubFetcher {
        rates: ExchangeRates,
    }
    impl StubFetcher {
        pub fn new(rates: ExchangeRates) -> Self {
            Self { rates }
        }
        pub fn from_json(body: &str) -> Result<Self, CurrencyError> {
            Ok(Self::new(ExchangeRates::from_frankfurter_json(body)?))
        }
        pub fn fetch(&self) -> Result<ExchangeRates, CurrencyError> {
            Ok(self.rates.clone())
        }
    }
    #[derive(Clone, Debug)]
    pub struct RateCache {
        path: PathBuf,
    }
    impl RateCache {
        pub fn new(path: impl Into<PathBuf>) -> Self {
            Self { path: path.into() }
        }
        pub fn path(&self) -> &Path {
            &self.path
        }
        pub fn load(&self) -> Option<ExchangeRates> {
            let body = std::fs::read_to_string(&self.path).ok()?;
            ExchangeRates::from_cache_json(&body).ok()
        }
        pub fn load_or_bundled(&self) -> ExchangeRates {
            self.load().unwrap_or_else(ExchangeRates::bundled)
        }
        pub fn save(&self, rates: &ExchangeRates) -> Result<(), CurrencyError> {
            if let Some(parent) = self.path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| CurrencyError::Cache(e.to_string()))?;
                }
            }
            std::fs::write(&self.path, rates.to_cache_json())
                .map_err(|e| CurrencyError::Cache(e.to_string()))
        }
    }
    pub fn refresh_rates(
        cache: &RateCache,
        fetcher_fetch: impl FnOnce() -> Result<ExchangeRates, CurrencyError>,
        skip_network: bool,
    ) -> Result<ExchangeRates, CurrencyError> {
        if skip_network || should_skip_network() {
            return Ok(cache.load_or_bundled());
        }
        let rates = fetcher_fetch()?;
        cache.save(&rates)?;
        Ok(rates)
    }
    pub fn bundled_rates() -> &'static ExchangeRates {
        static BUNDLED: std::sync::OnceLock<ExchangeRates> = std::sync::OnceLock::new();
        BUNDLED.get_or_init(ExchangeRates::bundled)
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        fn bundled() -> ExchangeRates {
            ExchangeRates::bundled()
        }
        #[test]
        fn parity_usd_in_gbp_with_bundled_rates() {
            let converted = bundled().convert(100.0, "USD", "GBP").unwrap();
            assert!((converted - 79.8056).abs() < 0.001, "got {converted}");
            let result = convert_query("100 usd in gbp", &bundled()).unwrap();
            assert_eq!(result.display, "\u{a3}79.81");
            assert_eq!(result.copy_text, "\u{a3}79.81");
            assert!(is_currency_query("100 usd in gbp"));
            assert!(is_currency_query("100 USD to EUR"));
        }
        #[test]
        fn shorthands_k_won_zl_and_symbols() {
            let eur = bundled().convert(10_000.0, "USD", "EUR").unwrap();
            assert!((eur - 9625.5655).abs() < 0.001, "got {eur}");
            assert_eq!(
                convert_query("10K usd in eur", &bundled()).unwrap().display,
                "\u{20ac}9,625.57"
            );
            assert_eq!(
                convert_query("10K won in eur", &bundled()).unwrap().display,
                "\u{20ac}6.54"
            );
            assert_eq!(
                convert_query("100 zl in eur", &bundled()).unwrap().display,
                "\u{20ac}23.28"
            );
            assert_eq!(
                convert_query("100 PLN in EUR", &bundled()).unwrap().display,
                "\u{20ac}23.28"
            );
            assert_eq!(
                convert_query("$100 in eur", &bundled()).unwrap().display,
                "\u{20ac}96.26"
            );
            assert_eq!(
                convert_query("\u{20ac}100 in usd", &bundled())
                    .unwrap()
                    .display,
                "$103.89"
            );
            assert_eq!(
                convert_query("\u{a3}20 in usd", &bundled())
                    .unwrap()
                    .display,
                "$25.06"
            );
            assert_eq!(
                convert_query("100usd in eur", &bundled()).unwrap().display,
                "\u{20ac}96.26"
            );
        }
        #[test]
        fn resolve_aliases_and_symbols() {
            assert_eq!(resolve_currency("usd").as_deref(), Some("USD"));
            assert_eq!(resolve_currency("$").as_deref(), Some("USD"));
            assert_eq!(resolve_currency("\u{20ac}").as_deref(), Some("EUR"));
            assert_eq!(resolve_currency("\u{a3}").as_deref(), Some("GBP"));
            assert_eq!(resolve_currency("\u{a5}").as_deref(), Some("JPY"));
            assert_eq!(resolve_currency("won").as_deref(), Some("KRW"));
            assert_eq!(resolve_currency("zl").as_deref(), Some("PLN"));
            assert_eq!(resolve_currency("km"), None);
            assert_eq!(resolve_currency("time"), None);
        }
        #[test]
        fn rate_form_without_amount() {
            let result = convert_query("usd in gbp", &bundled()).unwrap();
            assert!(
                result.display.starts_with("1 USD = 0.798"),
                "got {}",
                result.display
            );
            assert!(is_currency_query("usd in gbp"));
            assert_eq!(
                rate_display(&bundled(), "USD", "EUR").unwrap(),
                "1 USD = 0.9626 EUR"
            );
        }
        #[test]
        fn non_currency_queries_are_not_currency() {
            assert!(!is_currency_query("5 km to miles"));
            assert!(!is_currency_query("5 pm ldn in sf"));
            assert!(!is_currency_query("2+2"));
            assert_eq!(convert_query("5 km to miles", &bundled()), None);
        }
        #[test]
        fn frankfurter_json_parses() {
            let body = r#"{"amount":1,"base":"EUR","date":"2025-01-02","rates":{"USD":1.0389,"GBP":0.8291}}"#;
            let rates = ExchangeRates::from_frankfurter_json(body).unwrap();
            assert_eq!(rates.rate("USD"), Some(1.0389));
            assert_eq!(rates.rate("EUR"), Some(1.0));
            assert_eq!(rates.date, "2025-01-02");
            assert_eq!(rates.source, "frankfurter");
            assert_eq!(
                ExchangeRates::from_frankfurter_json(
                    r#"{"amount":1,"base":"USD","date":"2025-01-02","rates":{"EUR":0.96}}"#
                ),
                Err(CurrencyError::UnsupportedBase("USD".to_owned()))
            );
            assert!(ExchangeRates::from_frankfurter_json("not json").is_err());
        }
        #[test]
        fn stub_fetcher_is_network_free() {
            let body = r#"{"amount":1,"base":"EUR","date":"2025-01-02","rates":{"USD":1.0389,"GBP":0.8291}}"#;
            let stub = StubFetcher::from_json(body).unwrap();
            assert_eq!(stub.fetch().unwrap().rate("USD"), Some(1.0389));
        }
        #[test]
        fn cache_round_trip_json() {
            let dir = std::env::temp_dir().join("zug-calc-currency-test");
            let path = dir.join("rates.json");
            let _ = std::fs::remove_file(&path);
            let cache = RateCache::new(&path);
            cache.save(&bundled()).unwrap();
            let loaded = cache.load().unwrap();
            assert_eq!(loaded.rate("USD"), bundled().rate("USD"));
            assert_eq!(loaded.source, "cache");
            let _ = std::fs::remove_file(&path);
        }
        #[test]
        fn refresh_with_skip_never_calls_fetcher() {
            let dir = std::env::temp_dir().join("zug-calc-refresh-test");
            let cache = RateCache::new(dir.join("rates.json"));
            let called = std::cell::Cell::new(false);
            let rates = refresh_rates(
                &cache,
                || {
                    called.set(true);
                    Err(CurrencyError::Fetch("must not be called".to_owned()))
                },
                true,
            )
            .unwrap();
            assert!(!called.get());
            assert_eq!(rates, ExchangeRates::bundled());
        }
        #[test]
        fn dry_run_rule_matches_platform() {
            assert!(dry_run_from_env(Some("1"), None));
            assert!(dry_run_from_env(Some("true"), None));
            assert!(dry_run_from_env(Some("yes"), None));
            assert!(dry_run_from_env(None, Some("calc-03")));
            assert!(!dry_run_from_env(Some("0"), None));
            assert!(!dry_run_from_env(None, None));
            assert!(!dry_run_from_env(None, Some("")));
        }
    }
}

pub mod datetime {
    use crate::conversions::{parse_number, DirectResult};
    use chrono::{
        Datelike, Duration, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike,
        Utc,
    };
    use chrono_tz::Tz;
    pub fn resolve_zone(token: &str) -> Option<Tz> {
        let trimmed = token.trim().trim_end_matches(['.', ',', ';', ':']);
        if trimmed.contains('/') {
            if let Ok(zone) = trimmed.parse::<Tz>() {
                return Some(zone);
            }
        }
        let lower = trimmed.to_ascii_lowercase().replace('_', " ");
        let phrase = lower.trim();
        let name = match phrase {
            "tokyo" | "osaka" | "kyoto" | "japan" => "Asia/Tokyo",
            "ldn" | "london" | "uk" | "britain" | "england" | "gmt" => "Europe/London",
            "sf" | "san francisco" | "bay area" => "America/Los_Angeles",
            "nyc" | "new york" | "ny" => "America/New_York",
            "paris" => "Europe/Paris",
            "berlin" | "munich" => "Europe/Berlin",
            "sydney" => "Australia/Sydney",
            "melbourne" => "Australia/Melbourne",
            "los angeles" | "la" => "America/Los_Angeles",
            "chicago" => "America/Chicago",
            "denver" => "America/Denver",
            "seattle" => "America/Los_Angeles",
            "houston" | "austin" => "America/Chicago",
            "toronto" => "America/Toronto",
            "vancouver" => "America/Vancouver",
            "dubai" => "Asia/Dubai",
            "mumbai" | "delhi" => "Asia/Kolkata",
            "singapore" => "Asia/Singapore",
            "hong kong" => "Asia/Hong_Kong",
            "beijing" | "shanghai" => "Asia/Shanghai",
            "seoul" => "Asia/Seoul",
            "istanbul" => "Europe/Istanbul",
            "moscow" => "Europe/Moscow",
            "stockholm" => "Europe/Stockholm",
            "oslo" => "Europe/Oslo",
            "copenhagen" => "Europe/Copenhagen",
            "amsterdam" => "Europe/Amsterdam",
            "madrid" => "Europe/Madrid",
            "rome" => "Europe/Rome",
            "warsaw" => "Europe/Warsaw",
            "prague" => "Europe/Prague",
            "honolulu" => "Pacific/Honolulu",
            "anchorage" => "America/Anchorage",
            "utc" | "ut" | "zulu" => "UTC",
            _ => {
                if phrase.contains('/') {
                    let canonical = phrase.replacen(' ', "_", 1);
                    return canonical.parse::<Tz>().ok();
                }
                return None;
            }
        };
        name.parse::<Tz>().ok()
    }
    pub fn zone_name(zone: Tz) -> String {
        zone.name().to_owned()
    }
    pub fn now_in(zone: Tz, now: chrono::DateTime<Utc>) -> chrono::DateTime<Tz> {
        now.with_timezone(&zone)
    }
    pub fn convert_local(
        date: NaiveDate,
        time: NaiveTime,
        src: Tz,
        dst: Tz,
    ) -> Option<chrono::DateTime<Tz>> {
        let local = src.from_local_datetime(&NaiveDateTime::new(date, time));
        let instant = match local {
            LocalResult::Single(value) => value,
            LocalResult::Ambiguous(first, _) => first,
            LocalResult::None => return None,
        };
        Some(instant.with_timezone(&dst))
    }
    pub fn days_until(now_date: NaiveDate, target: NaiveDate) -> i64 {
        (target - now_date).num_days()
    }
    pub fn workdays_between(from: NaiveDate, to: NaiveDate) -> i64 {
        if from == to {
            return 0;
        }
        if to < from {
            return -workdays_between(to, from);
        }
        let mut count = 0i64;
        let mut day = from + Duration::days(1);
        while day <= to {
            if !matches!(day.weekday(), chrono::Weekday::Sat | chrono::Weekday::Sun) {
                count += 1;
            }
            day += Duration::days(1);
        }
        count
    }
    pub fn add_workdays(from: NaiveDate, workdays: i64) -> NaiveDate {
        let mut day = from;
        let step: i64 = if workdays >= 0 { 1 } else { -1 };
        // `unsigned_abs` never panics (unlike `i64::MIN.abs()`). The walk
        // is one calendar day per iteration, so the count is capped: beyond
        // `MAX_WORKDAYS` the answer (~385 years) is meaningless anyway, and
        // an uncapped `i64::MIN` would spin for hours. `checked_add_signed`
        // stops at the end of `NaiveDate`'s range instead of overflowing.
        let mut remaining = workdays.unsigned_abs().min(MAX_WORKDAYS as u64);
        while remaining > 0 {
            let Some(next) = day.checked_add_signed(Duration::days(step)) else {
                break;
            };
            day = next;
            if !matches!(day.weekday(), chrono::Weekday::Sat | chrono::Weekday::Sun) {
                remaining -= 1;
            }
        }
        day
    }
    /// Seconds in one linear duration unit (`minute` … `week`).
    fn linear_unit_seconds(unit: &str) -> Option<i64> {
        match unit {
            "minute" | "minutes" | "min" => Some(60),
            "hour" | "hours" | "hr" => Some(3_600),
            "day" | "days" => Some(86_400),
            "week" | "weeks" => Some(604_800),
            _ => None,
        }
    }
    /// Workday units (walked one calendar day at a time, so they need
    /// their own bound).
    fn is_workday_unit(unit: &str) -> bool {
        matches!(
            unit,
            "workday" | "workdays" | "businessday" | "businessdays"
        )
    }
    /// Longest relative duration these queries answer (10 000 years).
    /// Anything larger is an invalid query rather than a saturating cast.
    pub const MAX_DURATION_SECONDS: i64 = 366 * 86_400 * 10_000;
    /// Longest `N workdays` count accepted (`add_workdays` walks one
    /// calendar day per step, so a huge count must be refused, not run).
    pub const MAX_WORKDAYS: i64 = 100_000;
    pub fn format_time(dt: &chrono::DateTime<Tz>) -> String {
        dt.format("%H:%M").to_string()
    }
    pub fn parse_time_token(token: &str) -> Option<NaiveTime> {
        let lower = token.trim().to_ascii_lowercase();
        let (core, has_ampm, pm) = if let Some(stripped) = lower.strip_suffix("pm") {
            (stripped, true, true)
        } else if let Some(stripped) = lower.strip_suffix("am") {
            (stripped, true, false)
        } else {
            (lower.as_str(), false, false)
        };
        if core.is_empty() {
            return None;
        }
        let (hour, minute) = if let Some((h, m)) = core.split_once(':') {
            (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?)
        } else {
            (core.parse::<u32>().ok()?, 0)
        };
        if minute > 59 {
            return None;
        }
        if has_ampm {
            if hour > 12 {
                return None;
            }
            let hour24 = if pm {
                if hour == 12 {
                    12
                } else {
                    hour + 12
                }
            } else if hour == 12 {
                0
            } else {
                hour
            };
            return NaiveTime::from_hms_opt(hour24, minute, 0);
        }
        if hour > 23 {
            return None;
        }
        NaiveTime::from_hms_opt(hour, minute, 0)
    }
    fn month_number(name: &str) -> Option<u32> {
        match name.to_ascii_lowercase().trim_matches(',') {
            "jan" | "january" => Some(1),
            "feb" | "february" => Some(2),
            "mar" | "march" => Some(3),
            "apr" | "april" => Some(4),
            "may" => Some(5),
            "jun" | "june" => Some(6),
            "jul" | "july" => Some(7),
            "aug" | "august" => Some(8),
            "sep" | "sept" | "september" => Some(9),
            "oct" | "october" => Some(10),
            "nov" | "november" => Some(11),
            "dec" | "december" => Some(12),
            _ => None,
        }
    }
    pub fn parse_date_phrase(phrase: &str, today: NaiveDate) -> Option<NaiveDate> {
        let tokens: Vec<&str> = phrase
            .split_whitespace()
            .map(|t| t.trim_matches(','))
            .filter(|t| !t.is_empty())
            .collect();
        if tokens.is_empty() {
            return None;
        }
        let lower: Vec<String> = tokens.iter().map(|t| t.to_ascii_lowercase()).collect();
        let lower_refs: Vec<&str> = lower.iter().map(String::as_str).collect();
        match lower_refs.as_slice() {
            ["today"] => return Some(today),
            ["tomorrow"] => return Some(today + Duration::days(1)),
            ["yesterday"] => return Some(today - Duration::days(1)),
            _ => {}
        }
        if tokens.len() == 1 {
            if let Ok(date) = NaiveDate::parse_from_str(tokens[0], "%Y-%m-%d") {
                return Some(date);
            }
            if let Ok(date) = NaiveDate::parse_from_str(tokens[0], "%Y/%m/%d") {
                return Some(date);
            }
            return None;
        }
        let (day_tok, month_tok, year_tok): (&str, &str, Option<&str>) = match tokens.len() {
            2 => {
                if tokens[0].parse::<u32>().is_ok() {
                    (tokens[0], tokens[1], None)
                } else {
                    (tokens[1], tokens[0], None)
                }
            }
            3 => {
                if tokens[0].parse::<u32>().is_ok() {
                    (tokens[0], tokens[1], Some(tokens[2]))
                } else {
                    (tokens[1], tokens[0], Some(tokens[2]))
                }
            }
            _ => return None,
        };
        let day: u32 = day_tok.parse().ok()?;
        let month = month_number(month_tok)?;
        let year: i32 = match year_tok {
            Some(y) => y.parse().ok()?,
            None => today.year(),
        };
        let date = NaiveDate::from_ymd_opt(year, month, day)?;
        if year_tok.is_none() && date < today {
            return NaiveDate::from_ymd_opt(year + 1, month, day);
        }
        Some(date)
    }
    pub fn is_datetime_query(query: &str) -> bool {
        convert_datetime_query(query, Utc::now()).is_some()
    }
    pub fn convert_datetime_query(query: &str, now: chrono::DateTime<Utc>) -> Option<DirectResult> {
        let tokens: Vec<&str> = query.split_whitespace().collect();
        if tokens.is_empty() {
            return None;
        }
        let lower: Vec<String> = tokens.iter().map(|t| t.to_ascii_lowercase()).collect();
        if let Some(result) = try_time_now(&tokens, &lower, now) {
            return Some(result);
        }
        if let Some(result) = try_tz_convert(&tokens, &lower, now) {
            return Some(result);
        }
        if let Some(result) = try_days_until(&tokens, &lower, now) {
            return Some(result);
        }
        if let Some(result) = try_workdays_until(&tokens, &lower, now) {
            return Some(result);
        }
        if let Some(result) = try_duration(&tokens, &lower, now) {
            return Some(result);
        }
        if let Some(result) = try_days_between(&tokens, &lower, now) {
            return Some(result);
        }
        None
    }
    fn result(display: String) -> DirectResult {
        DirectResult {
            copy_text: display.clone(),
            display,
        }
    }
    fn try_time_now(
        tokens: &[&str],
        lower: &[String],
        now: chrono::DateTime<Utc>,
    ) -> Option<DirectResult> {
        if !lower.iter().any(|t| t == "time") {
            return None;
        }
        let in_pos = lower.iter().position(|t| t == "in")?;
        let eston = in_pos + 1;
        if eston >= tokens.len() {
            return None;
        }
        let mut est = tokens[eston..].join(" ");
        if let Some(stripped) = est.strip_suffix(" now") {
            est = stripped.to_owned();
        }
        let zone = resolve_zone(&est)?;
        let dt = now_in(zone, now);
        Some(result(format!("{} {}", format_time(&dt), zone_name(zone))))
    }
    fn try_tz_convert(
        tokens: &[&str],
        lower: &[String],
        now: chrono::DateTime<Utc>,
    ) -> Option<DirectResult> {
        let in_pos = lower.iter().position(|t| t == "in")?;
        if in_pos == 0 || in_pos + 1 >= tokens.len() {
            return None;
        }
        let spaced_ampm = tokens.len() >= 2 && (lower[1] == "am" || lower[1] == "pm");
        let (time, time_len) = if spaced_ampm && parse_time_token(tokens[0]).is_some() {
            let base = parse_time_token(tokens[0])?;
            let hour12 = base.hour();
            let hour24 = if lower[1] == "pm" && hour12 < 12 {
                hour12 + 12
            } else if lower[1] == "am" && hour12 == 12 {
                0
            } else {
                hour12
            };
            (NaiveTime::from_hms_opt(hour24, base.minute(), 0)?, 2)
        } else {
            (parse_time_token(tokens[0])?, 1)
        };
        if time_len >= in_pos && !(time_len == in_pos) {
            return None;
        }
        if time_len > in_pos {
            return None;
        }
        let src_phrase = tokens[time_len..in_pos].join(" ");
        let dst_phrase = tokens[in_pos + 1..].join(" ");
        let dst = resolve_zone(&dst_phrase)?;
        let src = if src_phrase.trim().is_empty() {
            "UTC".parse::<Tz>().ok()?
        } else {
            resolve_zone(&src_phrase)?
        };
        let src_date = now_in(src, now).date_naive();
        let converted = convert_local(src_date, time, src, dst)?;
        Some(result(format!(
            "{} {}",
            format_time(&converted),
            zone_name(dst)
        )))
    }
    fn try_days_until(
        tokens: &[&str],
        lower: &[String],
        now: chrono::DateTime<Utc>,
    ) -> Option<DirectResult> {
        let has_days = lower.iter().any(|t| t == "days" || t == "day");
        if !has_days {
            return None;
        }
        if lower.iter().any(|t| t == "workdays" || t == "business") {
            return None;
        }
        let (idx, since) = if let Some(i) = lower.iter().position(|t| t == "until" || t == "till") {
            (i, false)
        } else {
            (lower.iter().position(|t| t == "since")?, true)
        };
        let phrase = tokens[idx + 1..].join(" ");
        let target = parse_date_phrase(&phrase, now.date_naive())?;
        let diff = days_until(now.date_naive(), target);
        let shown = if since { -diff } else { diff };
        Some(result(days_display(shown)))
    }
    fn days_display(days: i64) -> String {
        match days {
            0 => "today".to_owned(),
            1 => "1 day".to_owned(),
            -1 => "1 day ago".to_owned(),
            _ if days > 0 => format!("{days} days"),
            _ => format!("{} days ago", -days),
        }
    }
    fn try_workdays_until(
        tokens: &[&str],
        lower: &[String],
        now: chrono::DateTime<Utc>,
    ) -> Option<DirectResult> {
        let kw = lower
            .iter()
            .any(|t| t == "workdays" || t == "working" || t == "business");
        if !kw {
            return None;
        }
        let idx = lower.iter().position(|t| t == "until" || t == "till")?;
        let phrase = tokens[idx + 1..].join(" ");
        let target = parse_date_phrase(&phrase, now.date_naive())?;
        let count = workdays_between(now.date_naive(), target);
        let display = match count {
            1 => "1 workday".to_owned(),
            _ => format!("{count} workdays"),
        };
        Some(result(display))
    }
    fn try_duration(
        tokens: &[&str],
        lower: &[String],
        now: chrono::DateTime<Utc>,
    ) -> Option<DirectResult> {
        let (amount, unit, explicit) =
            if lower.last().is_some_and(|t| t == "now") && tokens.len() >= 3 {
                (parse_number(tokens[0])?, lower[1].as_str(), true)
            } else if lower.first().is_some_and(|t| t == "in") && tokens.len() == 3 {
                (parse_number(tokens[1])?, lower[2].as_str(), true)
            } else {
                return None;
            };
        let _ = explicit;
        // `parse_number` accepts `NaN`/`inf`; neither is a duration.
        if !amount.is_finite() {
            return None;
        }
        let base_date = now.date_naive();
        let future = if let Some(per_unit) = linear_unit_seconds(unit) {
            // Fractional amounts are honoured (`1.5 hours` = 90 minutes)
            // instead of silently truncated, and the total is bounded
            // before the cast, so huge inputs return `None`.
            let total = amount * per_unit as f64;
            if !total.is_finite() || total.abs() > MAX_DURATION_SECONDS as f64 {
                return None;
            }
            let seconds = total.round() as i64;
            // `checked_add_signed` returns `None` past chrono's calendar
            // range instead of panicking (the old `now + Duration` did).
            now.checked_add_signed(Duration::seconds(seconds))?
        } else if is_workday_unit(unit) {
            if amount.abs() > MAX_WORKDAYS as f64 {
                return None;
            }
            let landed = add_workdays(base_date, amount.round() as i64);
            let naive = NaiveDateTime::new(landed, now.naive_utc().time());
            chrono::DateTime::from_naive_utc_and_offset(naive, Utc)
        } else {
            return None;
        };
        Some(result(future.format("%Y-%m-%d %H:%M UTC").to_string()))
    }
    fn try_days_between(
        tokens: &[&str],
        lower: &[String],
        now: chrono::DateTime<Utc>,
    ) -> Option<DirectResult> {
        if !lower.iter().any(|t| t == "between") {
            return None;
        }
        let and = lower.iter().position(|t| t == "and")?;
        let left: Vec<&str> = tokens
            .iter()
            .copied()
            .skip_while(|t| !t.eq_ignore_ascii_case("between"))
            .skip(1)
            .take(
                and.saturating_sub(
                    tokens
                        .iter()
                        .position(|t| t.eq_ignore_ascii_case("between"))?
                        + 1,
                ),
            )
            .collect();
        let left_phrase = left.join(" ");
        let right_phrase = tokens[and + 1..].join(" ");
        let start = parse_date_phrase(&left_phrase, now.date_naive())?;
        let end = parse_date_phrase(&right_phrase, now.date_naive())?;
        let shown = days_until(start, end);
        Some(result(days_display(shown)))
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        fn fixed_now() -> chrono::DateTime<Utc> {
            chrono::DateTime::parse_from_rfc3339("2025-06-15T12:00:00Z")
                .unwrap()
                .with_timezone(&Utc)
        }
        #[test]
        fn ldn_to_sf_converts_pm_time() {
            // 17:00 London (BST=UTC+1) in June -> 09:00 San Francisco (PDT=UTC-7).
            let result = convert_datetime_query("5pm ldn in sf", fixed_now()).unwrap();
            assert_eq!(result.display, "09:00 America/Los_Angeles");
            let spaced = convert_datetime_query("5 pm ldn in sf", fixed_now()).unwrap();
            assert_eq!(spaced.display, "09:00 America/Los_Angeles");
            let full = convert_datetime_query("5pm london in san francisco", fixed_now()).unwrap();
            assert_eq!(full.display, "09:00 America/Los_Angeles");
        }
        #[test]
        fn time_in_tokyo_uses_fixed_now() {
            // 12:00 UTC -> 21:00 Tokyo (UTC+9).
            let result = convert_datetime_query("time in tokyo", fixed_now()).unwrap();
            assert_eq!(result.display, "21:00 Asia/Tokyo");
        }
        #[test]
        fn days_until_counts_calendar_days() {
            assert_eq!(
                convert_datetime_query("days until 2025-06-20", fixed_now())
                    .unwrap()
                    .display,
                "5 days"
            );
            assert_eq!(
                convert_datetime_query("days until 2025-06-15", fixed_now())
                    .unwrap()
                    .display,
                "today"
            );
            assert_eq!(
                convert_datetime_query("days until 2025-06-14", fixed_now())
                    .unwrap()
                    .display,
                "1 day ago"
            );
            assert_eq!(
                convert_datetime_query("days since 2025-06-10", fixed_now())
                    .unwrap()
                    .display,
                "5 days"
            );
        }
        #[test]
        fn workdays_skip_weekends() {
            // 2025-06-15 is a Sunday; Mon 16 .. Fri 20 is 5 workdays.
            assert_eq!(
                convert_datetime_query("workdays until 2025-06-20", fixed_now())
                    .unwrap()
                    .display,
                "5 workdays"
            );
            assert_eq!(
                convert_datetime_query("workdays until 2025-06-16", fixed_now())
                    .unwrap()
                    .display,
                "1 workday"
            );
            assert_eq!(
                workdays_between(
                    NaiveDate::from_ymd_opt(2025, 6, 13).unwrap(),
                    NaiveDate::from_ymd_opt(2025, 6, 16).unwrap()
                ),
                1
            );
        }
        #[test]
        fn durations_shift_now() {
            assert_eq!(
                convert_datetime_query("3 days from now", fixed_now())
                    .unwrap()
                    .display,
                "2025-06-18 12:00 UTC"
            );
            assert_eq!(
                convert_datetime_query("in 2 hours", fixed_now())
                    .unwrap()
                    .display,
                "2025-06-15 14:00 UTC"
            );
        }
        #[test]
        fn fractional_duration_amounts_are_honoured() {
            // 1.5 hours used to answer "1 hour" (silent `as i64` truncation).
            assert_eq!(
                convert_datetime_query("in 1.5 hours", fixed_now())
                    .unwrap()
                    .display,
                "2025-06-15 13:30 UTC"
            );
            assert_eq!(
                convert_datetime_query("in 0.5 hours", fixed_now())
                    .unwrap()
                    .display,
                "2025-06-15 12:30 UTC"
            );
            assert_eq!(
                convert_datetime_query("1.5 days from now", fixed_now())
                    .unwrap()
                    .display,
                "2025-06-17 00:00 UTC"
            );
            // Workdays round to the nearest whole day (Sun + 2 = Tue).
            assert_eq!(
                convert_datetime_query("in 1.5 workdays", fixed_now())
                    .unwrap()
                    .display,
                "2025-06-17 12:00 UTC"
            );
        }
        #[test]
        fn duration_amounts_that_cannot_be_represented_are_rejected() {
            // `NaN`/`inf` parse as `f64` but are not durations.
            for query in ["in NaN days", "in nan hours", "in inf minutes"] {
                assert_eq!(convert_datetime_query(query, fixed_now()), None, "{query}");
            }
            // Huge amounts used to saturate into a chrono overflow panic on
            // the live-typing preview path.
            for query in [
                "in 99999999999999999999 days",
                "in 1e300 weeks",
                "in 9223372036854775807 hours",
                "in 9999999 workdays",
            ] {
                assert_eq!(convert_datetime_query(query, fixed_now()), None, "{query}");
            }
        }
        #[test]
        fn add_workdays_never_overflows() {
            let base = NaiveDate::from_ymd_opt(2025, 6, 15).unwrap();
            // `i64::MIN.abs()` used to panic here; the capped walk
            // must still move in the right direction and stay finite.
            let far_future = add_workdays(base, i64::MAX);
            let far_past = add_workdays(base, i64::MIN);
            assert!(far_future > base, "{far_future}");
            assert!(far_past < base, "{far_past}");
            assert_eq!(
                add_workdays(base, 1),
                NaiveDate::from_ymd_opt(2025, 6, 16).unwrap()
            );
            assert_eq!(
                add_workdays(base, -5),
                NaiveDate::from_ymd_opt(2025, 6, 9).unwrap()
            );
        }
        #[test]
        fn zones_and_dates_parse() {
            assert_eq!(
                resolve_zone("ldn").map(zone_name).as_deref(),
                Some("Europe/London")
            );
            assert_eq!(
                resolve_zone("sf").map(zone_name).as_deref(),
                Some("America/Los_Angeles")
            );
            assert_eq!(
                resolve_zone("san francisco").map(zone_name).as_deref(),
                Some("America/Los_Angeles")
            );
            assert_eq!(
                parse_date_phrase("25 dec 2025", fixed_now().date_naive()),
                Some(NaiveDate::from_ymd_opt(2025, 12, 25).unwrap())
            );
            assert_eq!(parse_time_token("5pm"), NaiveTime::from_hms_opt(17, 0, 0));
            assert_eq!(parse_time_token("17:00"), NaiveTime::from_hms_opt(17, 0, 0));
        }
        #[test]
        fn non_datetime_queries_are_not_datetime() {
            assert_eq!(convert_datetime_query("5 km to miles", fixed_now()), None);
            assert_eq!(convert_datetime_query("100 usd in gbp", fixed_now()), None);
            assert_eq!(convert_datetime_query("2+2", fixed_now()), None);
        }
    }
}

pub use card::{CalcCard, CalcIntent, IntentKind};
pub use conversions::{
    compound_interest, dbm_to_mw, dbm_to_w, format_mixed_fraction, hz_to_nearest_note, midi_to_hz,
    note_to_hz, note_to_midi, periods_per_year, px_to_rem, rem_to_px, round_to_places,
    DirectResult, LinearPower,
};
pub use currency::{
    bundled_rates, convert_query as convert_currency_query, is_currency_query, ExchangeRates,
    FrankfurterFetcher, RateCache, StubFetcher,
};
pub use datetime::{
    add_workdays, convert_datetime_query, convert_local, days_until, is_datetime_query, now_in,
    parse_date_phrase, parse_time_token, resolve_zone, workdays_between,
};
pub use engine::{
    now_ms, parse_leading_number, strip_approx, swap_units_query, uppercase_base_digits, AngleMode,
    CalError, CalResult, Calculator, CalculatorConfig,
};
pub use history::{
    fake_clock_now_ms, system_now_ms, CalcHistory, HistoryEntry, MAX_HISTORY_ENTRIES,
    THREE_MONTHS_MS,
};
pub use normalize::{
    fix_inch_in, fold_unicode, prepare, prepare_with, NormalizeConfig, PostKind, PreparedQuery,
};

/// Row tag shown on the right of a calculator row (`zug-search` ranks the
/// same string for `ItemKind::Calculator`).
pub const CALC_ROW_TAG: &str = "Calculator";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_data_convert_via_fend() {
        let mut calc = Calculator::new();
        let miles = calc.evaluate("5 km to miles").unwrap();
        assert!((miles.value.unwrap() - 3.1068559612).abs() < 1e-6);
        assert!(miles.display.ends_with("miles"));
        assert!(miles.is_conversion);

        let mb = calc.evaluate("10 GiB to MB").unwrap();
        assert!((mb.value.unwrap() - 10737.41824).abs() < 1e-6);
        assert!(mb.display.ends_with("MB"));

        // Binary vs decimal prefixes stay distinct.
        assert_eq!(calc.evaluate("10 GiB to MiB").unwrap().display, "10240 MiB");
        assert_eq!(calc.evaluate("1 GB to MB").unwrap().display, "1000 MB");
        let gib = calc.evaluate("1 GB to GiB").unwrap();
        assert!((gib.value.unwrap() - 0.9313225746).abs() < 1e-6);
    }

    #[test]
    fn heights_and_combined_units() {
        let mut calc = Calculator::new();
        let metres = calc.evaluate("10ft in m").unwrap();
        assert!((metres.value.unwrap() - 3.048).abs() < 1e-9);
        let newton = calc.evaluate("5 N in kg*m/s^2").unwrap();
        assert_eq!(newton.display, "5 kg m / s^2");
        let height = calc
            .evaluate("6\u{2032}2\u{2033} to m")
            .expect("prime height should fold to ft/in primes");
        assert!((height.value.unwrap() - 1.8796).abs() < 1e-9);
        let inch = calc.evaluate("100 cm to in").unwrap();
        assert!((inch.value.unwrap() - 39.3700787402).abs() < 1e-6);
    }

    #[test]
    fn css_rem_and_ppi_lengths() {
        let mut calc = Calculator::new();
        assert_eq!(calc.evaluate("2 rem to px").unwrap().display, "32 px");
        assert_eq!(calc.evaluate("1.5 rem to px").unwrap().display, "24 px");
        assert_eq!(calc.evaluate("32 px to rem").unwrap().display, "2 rem");
        assert_eq!(
            calc.evaluate("2 inches in px at 72 ppi").unwrap().display,
            "144 px"
        );
    }

    #[test]
    fn dbm_and_music_notes() {
        let mut calc = Calculator::new();
        assert_eq!(calc.evaluate("30 dBm in watts").unwrap().display, "1 W");
        assert_eq!(calc.evaluate("10 dBm to mW").unwrap().display, "10 mW");
        assert_eq!(calc.evaluate("c4 to hz").unwrap().display, "261.63 Hz");
        assert_eq!(calc.evaluate("A4 to Hz").unwrap().display, "440 Hz");
        assert_eq!(calc.evaluate("440 Hz to A4").unwrap().display, "A4");
    }

    #[test]
    fn transfer_time_divides_bytes_by_rate() {
        let mut calc = Calculator::new();
        let result = calc.evaluate("10 GB at 100 Mbps").unwrap();
        assert_eq!(result.display, "800 seconds");
        assert_eq!(result.value, Some(800.0));
        assert!(result.is_conversion);
    }

    #[test]
    fn calculator_row_tag_is_calculator() {
        assert_eq!(CALC_ROW_TAG, "Calculator");
    }
}

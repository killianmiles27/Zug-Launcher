//! Weather / flight / travel time (CALC-05): `weather in <city>`, `flight
//! <code>` and `time from <cityA> to <cityB>`.
//!
//! Parity shape with CALC-03 (currency): the engine path ([`convert_travel_query`])
//! is fully offline — weather resolves from the bundled fixture table (and a
//! JSON cache) and never fetches, travel time is a great-circle estimate, and
//! flight lookup is a graceful "needs an optional API key" hint. Live weather
//! is explicit via [`OpenMeteoFetcher`] / [`refresh_weather`], gated on the
//! same dry-run/lab rule as currency ([`crate::currency::should_skip_network`]).
//! Tests and the lab inject [`StubWeatherFetcher`]; nothing here performs a
//! live HTTP request unless a caller opts into [`refresh_weather`] with
//! `skip_network = false` outside dry-run/lab. Queries that do not match
//! return `None` so currency/datetime/fend paths keep their shape.

use std::path::{Path, PathBuf};

use crate::conversions::DirectResult;

/// Default Open-Meteo geocoding endpoint (keyless).
pub const GEOCODING_URL: &str = "https://geocoding-api.open-meteo.com/v1/search";
/// Default Open-Meteo forecast endpoint (keyless).
pub const FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";
/// Network timeout for a live weather refresh.
pub const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Environment variable holding an optional flight-status API key
/// (AviationStack). The key is read by a future flight provider; CALC-05
/// only hints at it and never reads it in tests/lab.
pub const FLIGHT_API_KEY_ENV: &str = "ZUG_AVIATIONSTACK_API_KEY";

/// Average driving speed for the travel-time estimate (km/h).
pub const DRIVE_KMH: f64 = 80.0;
/// Average fast/rail speed for the travel-time estimate (km/h).
pub const RAIL_KMH: f64 = 170.0;
/// Cruise speed for the flight estimate (km/h).
pub const FLIGHT_KMH: f64 = 750.0;
/// Airport/security overhead added to every flight estimate (hours).
pub const FLIGHT_OVERHEAD_H: f64 = 2.0;

/// One bundled city: display name, coordinates and the offline weather
/// fixture used when no cached/live report exists.
#[derive(Clone, Debug, PartialEq)]
pub struct CityInfo {
    /// Slug key (`new-york`), used for cache files.
    pub key: String,
    /// Display name (`New York`).
    pub display: String,
    /// Latitude in degrees.
    pub lat: f64,
    /// Longitude in degrees.
    pub lon: f64,
    /// Fixture temperature in °C.
    pub temp_c: f64,
    /// Fixture condition label.
    pub condition: String,
    /// Fixture relative humidity in percent.
    pub humidity_pct: u32,
}

type CityRow = (&'static str, &'static str, f64, f64, f64, &'static str, u32);

const CITIES: &[CityRow] = &[
    (
        "london",
        "London",
        51.5072,
        -0.1276,
        18.0,
        "partly cloudy",
        71,
    ),
    (
        "paris",
        "Paris",
        48.8566,
        2.3522,
        21.0,
        "clear sky",
        58,
    ),
    (
        "lyon",
        "Lyon",
        45.7640,
        4.8357,
        22.0,
        "clear sky",
        55,
    ),
    (
        "berlin",
        "Berlin",
        52.52,
        13.405,
        20.0,
        "partly cloudy",
        62,
    ),
    (
        "munich",
        "Munich",
        48.1351,
        11.582,
        19.0,
        "partly cloudy",
        65,
    ),
    (
        "madrid",
        "Madrid",
        40.4168,
        -3.7038,
        24.0,
        "clear sky",
        42,
    ),
    (
        "rome",
        "Rome",
        41.9028,
        12.4964,
        26.0,
        "clear sky",
        48,
    ),
    (
        "amsterdam",
        "Amsterdam",
        52.3676,
        4.9041,
        19.0,
        "light rain",
        76,
    ),
    (
        "warsaw",
        "Warsaw",
        52.2297,
        21.0122,
        21.0,
        "partly cloudy",
        60,
    ),
    (
        "prague",
        "Prague",
        50.0755,
        14.4378,
        20.0,
        "partly cloudy",
        63,
    ),
    (
        "vienna",
        "Vienna",
        48.2082,
        16.3738,
        20.0,
        "partly cloudy",
        61,
    ),
    (
        "budapest",
        "Budapest",
        47.4979,
        19.0402,
        23.0,
        "clear sky",
        52,
    ),
    (
        "stockholm",
        "Stockholm",
        59.3293,
        18.0686,
        17.0,
        "partly cloudy",
        68,
    ),
    (
        "oslo",
        "Oslo",
        59.9139,
        10.7522,
        16.0,
        "light rain",
        74,
    ),
    (
        "copenhagen",
        "Copenhagen",
        55.6761,
        12.5683,
        17.0,
        "partly cloudy",
        70,
    ),
    (
        "helsinki",
        "Helsinki",
        60.1699,
        24.9384,
        16.0,
        "partly cloudy",
        72,
    ),
    (
        "dublin",
        "Dublin",
        53.3498,
        -6.2603,
        17.0,
        "light rain",
        78,
    ),
    (
        "lisbon",
        "Lisbon",
        38.7223,
        -9.1393,
        25.0,
        "clear sky",
        57,
    ),
    (
        "athens",
        "Athens",
        37.9838,
        23.7275,
        28.0,
        "clear sky",
        40,
    ),
    (
        "istanbul",
        "Istanbul",
        41.0082,
        28.9784,
        24.0,
        "clear sky",
        58,
    ),
    (
        "moscow",
        "Moscow",
        55.7558,
        37.6173,
        19.0,
        "partly cloudy",
        64,
    ),
    (
        "new-york",
        "New York",
        40.7128,
        -74.006,
        24.0,
        "clear sky",
        54,
    ),
    (
        "san-francisco",
        "San Francisco",
        37.7749,
        -122.4194,
        18.0,
        "fog",
        82,
    ),
    (
        "los-angeles",
        "Los Angeles",
        34.0522,
        -118.2437,
        25.0,
        "clear sky",
        45,
    ),
    (
        "chicago",
        "Chicago",
        41.8781,
        -87.6298,
        22.0,
        "partly cloudy",
        60,
    ),
    (
        "houston",
        "Houston",
        29.7604,
        -95.3698,
        29.0,
        "thunderstorm",
        74,
    ),
    (
        "seattle",
        "Seattle",
        47.6062,
        -122.3321,
        18.0,
        "light rain",
        72,
    ),
    (
        "denver",
        "Denver",
        39.7392,
        -104.9903,
        23.0,
        "clear sky",
        38,
    ),
    (
        "miami",
        "Miami",
        25.7617,
        -80.1918,
        30.0,
        "clear sky",
        66,
    ),
    (
        "toronto",
        "Toronto",
        43.6532,
        -79.3832,
        22.0,
        "partly cloudy",
        58,
    ),
    (
        "vancouver",
        "Vancouver",
        49.2827,
        -123.1207,
        19.0,
        "light rain",
        75,
    ),
    (
        "mexico-city",
        "Mexico City",
        19.4326,
        -99.1332,
        24.0,
        "partly cloudy",
        50,
    ),
    (
        "sao-paulo",
        "São Paulo",
        -23.5505,
        -46.6333,
        25.0,
        "light rain",
        68,
    ),
    (
        "buenos-aires",
        "Buenos Aires",
        -34.6037,
        -58.3816,
        24.0,
        "clear sky",
        52,
    ),
    (
        "tokyo",
        "Tokyo",
        35.6762,
        139.6503,
        27.0,
        "partly cloudy",
        70,
    ),
    (
        "osaka",
        "Osaka",
        34.6937,
        135.5023,
        27.0,
        "partly cloudy",
        71,
    ),
    (
        "seoul",
        "Seoul",
        37.5665,
        126.978,
        26.0,
        "clear sky",
        55,
    ),
    (
        "beijing",
        "Beijing",
        39.9042,
        116.4074,
        25.0,
        "clear sky",
        46,
    ),
    (
        "shanghai",
        "Shanghai",
        31.2304,
        121.4737,
        28.0,
        "partly cloudy",
        74,
    ),
    (
        "hong-kong",
        "Hong Kong",
        22.3193,
        114.1694,
        29.0,
        "thunderstorm",
        80,
    ),
    (
        "singapore",
        "Singapore",
        1.3521,
        103.8198,
        30.0,
        "clear sky",
        78,
    ),
    (
        "bangkok",
        "Bangkok",
        13.7563,
        100.5018,
        32.0,
        "thunderstorm",
        79,
    ),
    (
        "mumbai",
        "Mumbai",
        19.076,
        72.8777,
        31.0,
        "clear sky",
        62,
    ),
    (
        "delhi",
        "Delhi",
        28.7041,
        77.1025,
        33.0,
        "clear sky",
        30,
    ),
    (
        "dubai",
        "Dubai",
        25.2048,
        55.2708,
        36.0,
        "clear sky",
        28,
    ),
    (
        "sydney",
        "Sydney",
        -33.8688,
        151.2093,
        22.0,
        "clear sky",
        60,
    ),
    (
        "melbourne",
        "Melbourne",
        -37.8136,
        144.9631,
        18.0,
        "light rain",
        68,
    ),
    (
        "perth",
        "Perth",
        -31.9505,
        115.8605,
        24.0,
        "clear sky",
        48,
    ),
    (
        "auckland",
        "Auckland",
        -36.8485,
        174.7633,
        17.0,
        "partly cloudy",
        70,
    ),
    (
        "cairo",
        "Cairo",
        30.0444,
        31.2357,
        33.0,
        "clear sky",
        25,
    ),
    (
        "johannesburg",
        "Johannesburg",
        -26.2041,
        28.0473,
        20.0,
        "clear sky",
        35,
    ),
    (
        "nairobi",
        "Nairobi",
        -1.2921,
        36.8219,
        24.0,
        "clear sky",
        55,
    ),
    (
        "lagos",
        "Lagos",
        6.5244,
        3.3792,
        29.0,
        "light rain",
        81,
    ),
];

/// Resolves a city phrase (case-insensitive, multi-word aware) to its bundled
/// [`CityInfo`]. Accepts a few IATA-style abbreviations (`ldn`, `sf`, ...);
/// unknown cities return `None` — the caller then falls through, never errors.
pub fn resolve_city(phrase: &str) -> Option<CityInfo> {
    let normalized = phrase.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return None;
    }
    let alias = match normalized.as_str() {
        "ldn" => "london",
        "sf" => "san-francisco",
        "nyc" | "ny" => "new-york",
        "la" => "los-angeles",
        "san francisco" => "san-francisco",
        "new york" => "new-york",
        "mexico city" => "mexico-city",
        "sao paulo" | "são paulo" => "sao-paulo",
        "buenos aires" => "buenos-aires",
        "hong kong" => "hong-kong",
        _ => "",
    };
    let key: &str = if alias.is_empty() {
        if normalized.contains(' ') || normalized.contains('-') {
            return None;
        }
        normalized.as_str()
    } else {
        alias
    };
    let row = CITIES.iter().find(|row| row.0 == key)?;
    Some(CityInfo {
        key: row.0.to_owned(),
        display: row.1.to_owned(),
        lat: row.2,
        lon: row.3,
        temp_c: row.4,
        condition: row.5.to_owned(),
        humidity_pct: row.6,
    })
}

/// A weather report: cached/live or bundled, with its provenance.
#[derive(Clone, Debug, PartialEq)]
pub struct WeatherReport {
    /// Display name of the city.
    pub city: String,
    /// Temperature in °C.
    pub temp_c: f64,
    /// Condition label (`partly cloudy`, ...).
    pub condition: String,
    /// Relative humidity in percent, when known.
    pub humidity_pct: Option<u32>,
    /// Provenance: `fixture`, `cache` or `open-meteo`.
    pub source: String,
}

/// Failure modes for weather fetching/caching. `Offline` means the
/// dry-run/lab rule suppressed the network call (not a transport error).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WeatherError {
    /// Network suppressed by the dry-run/lab rule or an explicit skip flag.
    Offline,
    /// Transport/HTTP failure.
    Fetch(String),
    /// Response JSON did not match the Open-Meteo schema.
    Parse(String),
    /// Cache read/write failure.
    Cache(String),
    /// City (or its weather) could not be resolved.
    WeatherUnavailable,
}

impl std::fmt::Display for WeatherError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Offline => write!(f, "weather fetch skipped (offline/lab dry-run)"),
            Self::Fetch(m) => write!(f, "weather fetch failed: {m}"),
            Self::Parse(m) => write!(f, "weather parse failed: {m}"),
            Self::Cache(m) => write!(f, "weather cache failed: {m}"),
            Self::WeatherUnavailable => write!(f, "weather is not available for this city"),
        }
    }
}

impl std::error::Error for WeatherError {}

/// An injectable weather source. The live implementation ([`OpenMeteoFetcher`])
/// honours the dry-run rule; tests/lab inject [`StubWeatherFetcher`].
pub trait WeatherFetcher {
    /// Returns the weather for `city`, or a typed [`WeatherError`].
    fn fetch_weather(&self, city: &CityInfo) -> Result<WeatherReport, WeatherError>;
}

/// The bundled offline snapshot for `city` (the fixture the engine serves).
pub fn bundled_weather(city: &CityInfo) -> WeatherReport {
    WeatherReport {
        city: city.display.clone(),
        temp_c: city.temp_c,
        condition: city.condition.clone(),
        humidity_pct: Some(city.humidity_pct),
        source: "fixture".to_owned(),
    }
}

/// Formats a report for the result card: `London: 18°C, partly cloudy`.
pub fn format_weather(report: &WeatherReport) -> String {
    format!("{}: {:.0}°C, {}", report.city, report.temp_c, report.condition)
}

/// Maps an Open-Meteo `weather_code` (WMO) to a UI label.
pub fn condition_for_code(code: i64) -> &'static str {
    match code {
        0 => "clear sky",
        1..=3 => "partly cloudy",
        45 | 48 => "fog",
        51..=55 => "drizzle",
        61..=65 => "rain",
        66 | 67 => "freezing rain",
        71..=77 => "snow",
        80..=82 => "light rain",
        85 | 86 => "snow showers",
        95..=99 => "thunderstorm",
        _ => "unknown",
    }
}

/// Parses an Open-Meteo forecast response (`current.temperature_2m`,
/// `current.relative_humidity_2m`, `current.weather_code`) into a report.
/// Pure (no I/O): unit tests feed inline JSON, never the network.
pub fn parse_open_meteo_json(
    city_display: &str,
    body: &str,
) -> Result<WeatherReport, WeatherError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|err| WeatherError::Parse(err.to_string()))?;
    let current = value
        .get("current")
        .ok_or_else(|| WeatherError::Parse("forecast response has no `current`".to_owned()))?;
    let temp_c = current
        .get("temperature_2m")
        .and_then(|f| f.as_f64())
        .ok_or_else(|| WeatherError::Parse("forecast has no `current.temperature_2m`".to_owned()))?;
    let code = current
        .get("weather_code")
        .and_then(|f| f.as_i64())
        .ok_or_else(|| WeatherError::Parse("forecast has no `current.weather_code`".to_owned()))?;
    let humidity = current
        .get("relative_humidity_2m")
        .and_then(|f| f.as_u64())
        .map(|h| h.min(100) as u32);
    Ok(WeatherReport {
        city: city_display.to_owned(),
        temp_c,
        condition: condition_for_code(code).to_owned(),
        humidity_pct: humidity,
        source: "open-meteo".to_owned(),
    })
}

/// Parses an Open-Meteo geocoding response (`results[0].latitude/longitude/name`).
/// Pure (no I/O), for the live fetcher and its tests.
pub fn parse_geocoding_json(body: &str) -> Result<(String, f64, f64), WeatherError> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|err| WeatherError::Parse(err.to_string()))?;
    let first = value
        .get("results")
        .and_then(|r| r.as_array())
        .and_then(|r| r.first())
        .ok_or_else(|| WeatherError::Parse("geocoding response has no results".to_owned()))?;
    let name = first
        .get("name")
        .and_then(|f| f.as_str())
        .unwrap_or("")
        .to_owned();
    let lat = first
        .get("latitude")
        .and_then(|f| f.as_f64())
        .ok_or_else(|| WeatherError::Parse("geocoding result has no latitude".to_owned()))?;
    let lon = first
        .get("longitude")
        .and_then(|f| f.as_f64())
        .ok_or_else(|| WeatherError::Parse("geocoding result has no longitude".to_owned()))?;
    Ok((name, lat, lon))
}

/// Builds the forecast URL for `lat`/`lon` (keyless Open-Meteo).
pub fn forecast_url(lat: f64, lon: f64) -> String {
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}&current=temperature_2m,relative_humidity_2m,weather_code&timezone=auto"
    )
}

/// Builds the geocoding URL for `name` (keyless Open-Meteo).
pub fn geocoding_url(name: &str) -> String {
    format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={name}&count=1&language=en&format=json"
    )
}

/// Live keyless Open-Meteo client. [`WeatherFetcher::fetch_weather`] refuses
/// (with [`WeatherError::Offline`]) when the dry-run/lab rule is active.
#[derive(Clone, Debug)]
pub struct OpenMeteoFetcher;

impl OpenMeteoFetcher {
    pub fn new() -> Self {
        Self
    }

    /// Fetch with an explicit skip flag (tests force `skip = true` so they
    /// can prove the offline path without touching the network).
    pub fn fetch_with_skip(
        &self,
        city: &CityInfo,
        skip: bool,
    ) -> Result<WeatherReport, WeatherError> {
        if skip || crate::currency::should_skip_network() {
            return Err(WeatherError::Offline);
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(FETCH_TIMEOUT)
            .build()
            .map_err(|e| WeatherError::Fetch(e.to_string()))?;
        let response = client
            .get(geocoding_url(&city.display))
            .send()
            .map_err(|e| WeatherError::Fetch(e.to_string()))?;
        if !response.status().is_success() {
            return Err(WeatherError::Fetch(format!(
                "geocoding returned HTTP {}",
                response.status()
            )));
        }
        let body = response
            .text()
            .map_err(|e| WeatherError::Fetch(e.to_string()))?;
        let (_name, lat, lon) = parse_geocoding_json(&body)?;
        let response = client
            .get(forecast_url(lat, lon))
            .send()
            .map_err(|e| WeatherError::Fetch(e.to_string()))?;
        if !response.status().is_success() {
            return Err(WeatherError::Fetch(format!(
                "forecast returned HTTP {}",
                response.status()
            )));
        }
        let body = response
            .text()
            .map_err(|e| WeatherError::Fetch(e.to_string()))?;
        parse_open_meteo_json(&city.display, &body)
    }
}

impl Default for OpenMeteoFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl WeatherFetcher for OpenMeteoFetcher {
    fn fetch_weather(&self, city: &CityInfo) -> Result<WeatherReport, WeatherError> {
        self.fetch_with_skip(city, false)
    }
}

/// Network-free injected source (tests/lab): returns a canned report.
#[derive(Clone, Debug)]
pub struct StubWeatherFetcher {
    report: WeatherReport,
}

impl StubWeatherFetcher {
    pub fn new(report: WeatherReport) -> Self {
        Self { report }
    }

    /// Canned report parsed from an Open-Meteo-shaped JSON body.
    pub fn from_json(city_display: &str, body: &str) -> Result<Self, WeatherError> {
        Ok(Self::new(parse_open_meteo_json(city_display, body)?))
    }
}

impl WeatherFetcher for StubWeatherFetcher {
    fn fetch_weather(&self, _city: &CityInfo) -> Result<WeatherReport, WeatherError> {
        Ok(self.report.clone())
    }
}

/// JSON weather cache under `dir`, one `weather-<key>.json` per city.
#[derive(Clone, Debug)]
pub struct WeatherCache {
    dir: PathBuf,
}

impl WeatherCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn file_for(&self, city: &CityInfo) -> PathBuf {
        self.dir.join(format!("weather-{}.json", city.key))
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    pub fn load(&self, city: &CityInfo) -> Option<WeatherReport> {
        let body = std::fs::read_to_string(self.file_for(city)).ok()?;
        let value: serde_json::Value = serde_json::from_str(&body).ok()?;
        let city = value.get("city").and_then(|f| f.as_str())?.to_owned();
        let temp_c = value.get("temp_c").and_then(|f| f.as_f64())?;
        let condition = value.get("condition").and_then(|f| f.as_str())?.to_owned();
        let source = value
            .get("source")
            .and_then(|f| f.as_str())
            .unwrap_or("cache")
            .to_owned();
        let humidity_pct = value.get("humidity_pct").and_then(|f| f.as_u64()).map(|h| h as u32);
        let report = WeatherReport {
            city,
            temp_c,
            condition,
            humidity_pct,
            source,
        };
        Some(report)
    }

    pub fn load_or_bundled(&self, city: &CityInfo) -> WeatherReport {
        self.load(city).unwrap_or_else(|| bundled_weather(city))
    }

    pub fn save(&self, city: &CityInfo, report: &WeatherReport) -> Result<(), WeatherError> {
        let mut view = serde_json::Map::new();
        view.insert(
            "city".to_owned(),
            serde_json::Value::String(report.city.clone()),
        );
        if let Some(number) = serde_json::Number::from_f64(report.temp_c) {
            view.insert("temp_c".to_owned(), serde_json::Value::Number(number));
        }
        view.insert(
            "condition".to_owned(),
            serde_json::Value::String(report.condition.clone()),
        );
        if let Some(humidity) = report.humidity_pct {
            view.insert(
                "humidity_pct".to_owned(),
                serde_json::Value::Number(serde_json::Number::from(humidity)),
            );
        }
        view.insert(
            "source".to_owned(),
            serde_json::Value::String(report.source.clone()),
        );
        std::fs::create_dir_all(&self.dir).map_err(|e| WeatherError::Cache(e.to_string()))?;
        let body = serde_json::to_string_pretty(&serde_json::Value::Object(view))
            .unwrap_or_else(|_| "{}".to_owned());
        std::fs::write(self.file_for(city), body)
            .map_err(|e| WeatherError::Cache(e.to_string()))
    }
}

/// Offline-first refresh: with `skip_network` (or the dry-run/lab rule) this
/// is the cache-or-fixture (and `fetch` is never called); otherwise it fetches,
/// caches and returns the live report.
pub fn refresh_weather(
    cache: &WeatherCache,
    city: &CityInfo,
    fetch: impl FnOnce() -> Result<WeatherReport, WeatherError>,
    skip_network: bool,
) -> Result<WeatherReport, WeatherError> {
    if skip_network || crate::currency::should_skip_network() {
        return Ok(cache.load_or_bundled(city));
    }
    let report = fetch()?;
    cache.save(city, &report)?;
    Ok(report)
}

/// Great-circle distance in km between two lat/lon points (haversine).
pub fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const R: f64 = 6371.0;
    let dlat = (lat2 - lat1).to_radians();
    let dlon = (lon2 - lon1).to_radians();
    let a = (dlat / 2.0).sin().powi(2)
        + lat1.to_radians().cos() * lat2.to_radians().cos() * (dlon / 2.0).sin().powi(2);
    2.0 * R * a.sqrt().asin()
}

/// A travel-time estimate for one city pair.
#[derive(Clone, Debug, PartialEq)]
pub struct TravelEstimate {
    /// Origin display name.
    pub from: String,
    /// Destination display name.
    pub to: String,
    /// Great-circle distance in km.
    pub km: f64,
    /// Drive estimate in hours.
    pub drive_h: f64,
    /// Rail estimate in hours.
    pub rail_h: f64,
    /// Flight estimate in hours (incl. airport overhead).
    pub flight_h: f64,
}

/// Estimates drive/rail/flight durations from the great-circle distance.
/// This is a typical-modes estimate (no routing engine, no live timetables).
pub fn estimate_travel(from: &CityInfo, to: &CityInfo) -> TravelEstimate {
    let km = haversine_km(from.lat, from.lon, to.lat, to.lon);
    TravelEstimate {
        from: from.display.clone(),
        to: to.display.clone(),
        km,
        drive_h: km / DRIVE_KMH,
        rail_h: km / RAIL_KMH,
        flight_h: km / FLIGHT_KMH + FLIGHT_OVERHEAD_H,
    }
}

/// Formats an estimate: `Paris → Lyon: 391 km · ~2.3h by train, ...`.
pub fn format_travel(estimate: &TravelEstimate) -> String {
    format!(
        "{} → {}: {:.0} km · ~{:.1}h by train, ~{:.1}h by car, ~{:.1}h by plane",
        estimate.from,
        estimate.to,
        estimate.km,
        estimate.rail_h,
        estimate.drive_h,
        estimate.flight_h
    )
}

/// A parsed flight code (`BA1444` -> airline `BA`, number `1444`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlightCode {
    /// Normalized uppercase code (`BA1444`).
    pub code: String,
    /// Airline designator (`BA`).
    pub airline: String,
    /// Flight number (`1444`).
    pub number: String,
}

/// Parses a flight-code token: 2–3 letters followed by 1–4 digits
/// (case-insensitive). Anything else is `None` (not a flight query).
pub fn parse_flight_code(token: &str) -> Option<FlightCode> {
    let upper = token.trim().trim_end_matches(['.', ',', ';', ':']).to_ascii_uppercase();
    let split = upper.find(|c: char| c.is_ascii_digit())?;
    let (airline, number) = upper.split_at(split);
    if !(2..=3).contains(&airline.len())
        || !airline.chars().all(|c| c.is_ascii_alphabetic())
        || number.is_empty()
        || number.len() > 4
        || !number.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let airline = airline.to_owned();
    let number = number.to_owned();
    Some(FlightCode {
        code: upper,
        airline,
        number,
    })
}

/// Graceful flight hint: a card, not an error, pointing at the optional key.
pub fn format_flight(code: &FlightCode) -> String {
    format!(
        "{} — live status needs an optional API key. Set {FLIGHT_API_KEY_ENV} (AviationStack).",
        code.code
    )
}

fn direct(display: String) -> DirectResult {
    DirectResult {
        copy_text: display.clone(),
        display,
    }
}

/// `weather in <city>` -> the city phrase, when the shape matches.
fn parse_weather_city(query: &str) -> Option<String> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    if tokens.len() < 3 {
        return None;
    }
    if !tokens[0].eq_ignore_ascii_case("weather") {
        return None;
    }
    if !tokens[1].eq_ignore_ascii_case("in") {
        return None;
    }
    Some(tokens[2..].join(" "))
}

/// `time from <cityA> to <cityB>` -> (`cityA`, `cityB`) phrases.
fn parse_time_from(query: &str) -> Option<(String, String)> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    if tokens.len() < 5 {
        return None;
    }
    if !tokens[0].eq_ignore_ascii_case("time") || !tokens[1].eq_ignore_ascii_case("from") {
        return None;
    }
    let to_pos = tokens.iter().position(|t| t.eq_ignore_ascii_case("to"))?;
    if to_pos < 3 || to_pos + 1 >= tokens.len() {
        return None;
    }
    Some((tokens[2..to_pos].join(" "), tokens[to_pos + 1..].join(" ")))
}

/// `flight <code>` -> the parsed code, when the shape is code-like.
fn parse_flight_query(query: &str) -> Option<FlightCode> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    if tokens.len() != 2 || !tokens[0].eq_ignore_ascii_case("flight") {
        return None;
    }
    parse_flight_code(tokens[1])
}

/// Whether `query` is a CALC-05 travel/weather/flight shape (offline result).
pub fn is_travel_query(query: &str) -> bool {
    convert_travel_query(query).is_some()
}

/// Offline result for weather/flight/travel queries; `None` for everything
/// else. Weather uses the bundled fixture (live weather is via
/// [`convert_weather_with_fetcher`]); flight never touches the network.
pub fn convert_travel_query(query: &str) -> Option<DirectResult> {
    if let Some(city_phrase) = parse_weather_city(query) {
        let city = resolve_city(&city_phrase)?;
        let report = bundled_weather(&city);
        return Some(direct(format_weather(&report)));
    }
    if let Some(code) = parse_flight_query(query) {
        return Some(direct(format_flight(&code)));
    }
    if let Some((from_phrase, to_phrase)) = parse_time_from(query) {
        let from = resolve_city(&from_phrase)?;
        let to = resolve_city(&to_phrase)?;
        let estimate = estimate_travel(&from, &to);
        return Some(direct(format_travel(&estimate)));
    }
    None
}

/// Weather query resolved against an injected fetcher + cache (offline-first):
/// with `skip_network` (or dry-run/lab) this is cache-or-fixture and `fetcher`
/// is never called. Returns `None` for non-weather queries.
pub fn convert_weather_with_fetcher(
    query: &str,
    fetcher: &dyn WeatherFetcher,
    cache: &WeatherCache,
    skip_network: bool,
) -> Option<DirectResult> {
    let city_phrase = parse_weather_city(query)?;
    let city = resolve_city(&city_phrase)?;
    let report = refresh_weather(cache, &city, || fetcher.fetch_weather(&city), skip_network).ok()?;
    Some(direct(format_weather(&report)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn city(name: &str) -> CityInfo {
        resolve_city(name).expect("test city should resolve")
    }

    #[test]
    fn parity_weather_in_london_uses_fixture() {
        let result = convert_travel_query("weather in London").unwrap();
        assert_eq!(result.display, "London: 18°C, partly cloudy");
        assert_eq!(result.copy_text, "London: 18°C, partly cloudy");
        assert!(is_travel_query("weather in London"));
        assert!(is_travel_query("weather in Paris"));
        assert!(is_travel_query("weather in new york"));
    }

    #[test]
    fn parity_time_from_paris_to_lyon_estimates_modes() {
        let result = convert_travel_query("time from Paris to Lyon").unwrap();
        assert!(result.display.contains("Paris"), "got {}", result.display);
        assert!(result.display.contains("Lyon"), "got {}", result.display);
        assert!(result.display.contains("km"), "got {}", result.display);
        assert!(result.display.contains("train"), "got {}", result.display);
        assert!(result.display.contains("car"), "got {}", result.display);
        assert!(result.display.contains("plane"), "got {}", result.display);
        let estimate = estimate_travel(&city("Paris"), &city("Lyon"));
        assert!((estimate.km - 391.0).abs() < 6.0, "got {}", estimate.km);
        assert!((estimate.drive_h - 4.9).abs() < 0.3, "got {}", estimate.drive_h);
        assert!((estimate.rail_h - 2.3).abs() < 0.2, "got {}", estimate.rail_h);
        assert!((estimate.flight_h - 2.5).abs() < 0.3, "got {}", estimate.flight_h);
        assert!(is_travel_query("time from Paris to Lyon"));
        assert!(is_travel_query("time from New York to San Francisco"));
    }

    #[test]
    fn parity_flight_ba1444_hints_api_key_without_network() {
        let result = convert_travel_query("flight BA1444").unwrap();
        assert!(result.display.contains("BA1444"), "got {}", result.display);
        assert!(result.display.contains("API key"), "got {}", result.display);
        assert!(
            result.display.contains(FLIGHT_API_KEY_ENV),
            "got {}",
            result.display
        );
        let code = parse_flight_code("BA1444").unwrap();
        assert_eq!(code.airline, "BA");
        assert_eq!(code.number, "1444");
        assert_eq!(parse_flight_code("ba1444").unwrap().code, "BA1444");
        assert!(is_travel_query("flight BA1444"));
    }

    #[test]
    fn non_travel_queries_are_not_travel() {
        assert_eq!(convert_travel_query("2+2"), None);
        assert_eq!(convert_travel_query("5 km to miles"), None);
        assert_eq!(convert_travel_query("100 usd in gbp"), None);
        assert_eq!(convert_travel_query("5pm ldn in sf"), None);
        assert_eq!(convert_travel_query("time in tokyo"), None);
        assert_eq!(convert_travel_query("weather"), None);
        assert_eq!(convert_travel_query("weather in Nowhere"), None);
        assert_eq!(convert_travel_query("flight"), None);
        assert_eq!(convert_travel_query("flight XYZ"), None);
        assert_eq!(convert_travel_query("flight BA14444"), None);
        assert_eq!(convert_travel_query("time from Nowhere to Lyon"), None);
        assert_eq!(convert_travel_query("time from Paris to Nowhere"), None);
    }

    #[test]
    fn city_resolver_handles_aliases_and_multiword() {
        assert_eq!(city("london").display, "London");
        assert_eq!(city("ldn").display, "London");
        assert_eq!(city("sf").display, "San Francisco");
        assert_eq!(city("san francisco").display, "San Francisco");
        assert_eq!(city("new york").display, "New York");
        assert_eq!(city("hong kong").display, "Hong Kong");
        assert_eq!(resolve_city("nowhere"), None);
        assert_eq!(resolve_city(""), None);
    }

    #[test]
    fn haversine_known_pairs() {
        let london_paris = haversine_km(51.5072, -0.1276, 48.8566, 2.3522);
        assert!((london_paris - 344.0).abs() < 10.0, "got {london_paris}");
        assert_eq!(haversine_km(48.8566, 2.3522, 48.8566, 2.3522), 0.0);
        let same = estimate_travel(&city("London"), &city("London"));
        assert_eq!(same.km, 0.0);
        assert!(same.drive_h == 0.0 && same.rail_h == 0.0);
        assert!((same.flight_h - FLIGHT_OVERHEAD_H).abs() < 1e-9);
    }

    #[test]
    fn open_meteo_json_parses_without_network() {
        let body = r#"{"current":{"temperature_2m":18.2,"relative_humidity_2m":71,"weather_code":2}}"#;
        let report = parse_open_meteo_json("London", body).unwrap();
        assert_eq!(report.city, "London");
        assert!((report.temp_c - 18.2).abs() < 1e-9);
        assert_eq!(report.condition, "partly cloudy");
        assert_eq!(report.humidity_pct, Some(71));
        assert_eq!(report.source, "open-meteo");
        assert_eq!(format_weather(&report), "London: 18°C, partly cloudy");
        assert!(parse_open_meteo_json("London", "not json").is_err());
        assert!(parse_open_meteo_json("London", r#"{"daily":{}}"#).is_err());
        let geocode = r#"{"results":[{"name":"London","latitude":51.5074,"longitude":-0.1278}]}"#;
        let (name, lat, lon) = parse_geocoding_json(geocode).unwrap();
        assert_eq!(name, "London");
        assert!((lat - 51.5074).abs() < 1e-9);
        assert!((lon + 0.1278).abs() < 1e-9);
        assert!(parse_geocoding_json(r#"{"results":[]}"#).is_err());
        assert_eq!(condition_for_code(0), "clear sky");
        assert_eq!(condition_for_code(61), "rain");
        assert_eq!(condition_for_code(95), "thunderstorm");
    }

    #[test]
    fn stub_fetcher_is_network_free() {
        let body = r#"{"current":{"temperature_2m":21.0,"relative_humidity_2m":58,"weather_code":0}}"#;
        let stub = StubWeatherFetcher::from_json("Paris", body).unwrap();
        let report = stub.fetch_weather(&city("Paris")).unwrap();
        assert_eq!(report.condition, "clear sky");
        assert_eq!(format_weather(&report), "Paris: 21°C, clear sky");
    }

    #[test]
    fn open_meteo_fetcher_skip_never_touches_network() {
        let fetcher = OpenMeteoFetcher::new();
        assert_eq!(
            fetcher.fetch_with_skip(&city("London"), true),
            Err(WeatherError::Offline)
        );
    }

    #[test]
    fn engine_evaluates_travel_queries_offline() {
        let mut calc = crate::Calculator::new();
        // The engine path never touches the network (fixture + estimate).
        assert_eq!(
            calc.evaluate("weather in London").unwrap().display,
            "London: 18°C, partly cloudy"
        );
        assert!(calc.evaluate("flight BA1444").unwrap().display.contains("BA1444"));
        let paris_lyon = calc.evaluate("time from Paris to Lyon").unwrap().display;
        assert!(paris_lyon.contains("km"));
        // Non-travel queries still route to fend/currency/datetime.
        assert_eq!(calc.evaluate("2+2").unwrap().display, "4");
    }

    #[test]
    fn cache_round_trip_and_offline_refresh() {
        let dir = std::env::temp_dir().join("zug-calc-weather-test");
        let cache = WeatherCache::new(&dir);
        let london = city("London");
        assert_eq!(cache.load_or_bundled(&london).source, "fixture");
        let report = bundled_weather(&london);
        cache.save(&london, &report).unwrap();
        let loaded = cache.load(&london).unwrap();
        assert_eq!(loaded.city, "London");
        assert_eq!(loaded.source, "fixture");
        assert!(loaded.temp_c - 18.0 < 1e-9);
        let called = std::cell::Cell::new(false);
        let refreshed = refresh_weather(
            &cache,
            &london,
            || {
                called.set(true);
                Err(WeatherError::Fetch("must not be called".to_owned()))
            },
            true,
        )
        .unwrap();
        assert!(!called.get());
        assert_eq!(refreshed.city, "London");
    }

    #[test]
    fn weather_with_fetcher_uses_stub_offline() {
        let dir = std::env::temp_dir().join("zug-calc-weather-stub-test");
        let cache = WeatherCache::new(&dir);
        let body = r#"{"current":{"temperature_2m":21.0,"relative_humidity_2m":58,"weather_code":0}}"#;
        let stub = StubWeatherFetcher::from_json("Paris", body).unwrap();
        let result =
            convert_weather_with_fetcher("weather in Paris", &stub, &cache, true).unwrap();
        // Offline-first: cache-or-fixture wins, stub value is not fetched.
        assert_eq!(result.display, format_weather(&bundled_weather(&city("Paris"))));
        assert_eq!(convert_weather_with_fetcher("2+2", &stub, &cache, true), None);
    }
}

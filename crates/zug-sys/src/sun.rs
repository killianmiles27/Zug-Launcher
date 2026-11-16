//! SYS-15 solar clock: deterministic sunrise/sunset for Auto Dark Mode.
//!
//! Pure math (NOAA solar position, no network, no clock): given a
//! proleptic Gregorian date plus latitude/longitude, [`solar_times`]
//! returns sunrise/sunset in UTC minutes-of-day. [`desired_dark_at_utc`]
//! compares a UTC instant against those times (handling the
//! sunset-after-midnight wrap and polar day/night). Callers pass the
//! machine-local UTC offset so the module never reads a clock or the
//! registry — everything is pinned by unit tests.

/// One day's sunrise/sunset in UTC minutes-of-day (`0.0..=1440.0` each;
/// `sunset` may be `< sunrise` when the sun sets after local midnight in
/// `UTC`-wrapped terms — use [`is_night_utc`] to compare).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolarTimes {
    /// Sunrise, UTC minutes-of-day (`0.0..=1440.0`).
    pub sunrise_utc_minutes: f64,
    /// Sunset, UTC minutes-of-day (`0.0..=1440.0`).
    pub sunset_utc_minutes: f64,
    /// `true` — the sun never rises today (polar night): always dark.
    pub polar_night: bool,
    /// `true` — the sun never sets today (polar day): never dark.
    pub polar_day: bool,
}

/// Day-of-year (`1..=366`) for a Gregorian date.
pub fn day_of_year(year: u32, month: u32, day: u32) -> u32 {
    const DAYS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut total = day;
    for &days in DAYS.iter().take(month.saturating_sub(1) as usize) {
        total += days;
    }
    if month > 2 && is_leap_year(year) {
        total += 1;
    }
    total
}

/// `true` for Gregorian leap years (divisible by 4, except centuries
/// unless divisible by 400).
pub fn is_leap_year(year: u32) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

/// NOAA sunrise/sunset for `year-month-day` at (`lat_deg`, `lon_deg`).
///
/// Latitudes outside `±90` / longitudes outside `±180` are clamped into
/// range (garbage inputs still produce deterministic output). Returns
/// [`SolarTimes::polar_night`]/[`SolarTimes::polar_day`] when the hour
/// angle has no solution. Times are UTC minutes-of-day; `sunset` can be
/// less than `sunrise` when the sun sets after 24:00 UTC (wrapped).
pub fn solar_times(year: u32, month: u32, day: u32, lat_deg: f64, lon_deg: f64) -> SolarTimes {
    let lat = lat_deg.clamp(-90.0, 90.0);
    let lon = lon_deg.clamp(-180.0, 180.0);
    let doy = f64::from(day_of_year(year, month, day));
    // Gamma at local solar noon (hour = 12) — NOAA fractional year.
    let gamma = (2.0 * std::f64::consts::PI / 365.0) * (doy - 1.0);
    let eq_time = 229.18
        * (0.000075 + 0.001868 * gamma.cos()
            - 0.032077 * gamma.sin()
            - 0.014615 * (2.0 * gamma).cos()
            - 0.040849 * (2.0 * gamma).sin());
    let decl = 0.006918 - 0.399912 * gamma.cos() + 0.070257 * gamma.sin()
        - 0.006758 * (2.0 * gamma).cos()
        + 0.000907 * (2.0 * gamma).sin()
        - 0.002697 * (3.0 * gamma).cos()
        + 0.00148 * (3.0 * gamma).sin();
    // Solar zenith 90.833° (refraction + upper limb); −cos shows up as
    // the −0.01454 (≈ cos 90.833°) constant.
    let lat_rad = lat.to_radians();
    let cos_hour =
        (-0.01454 - lat_rad.sin() * decl) / (lat_rad.cos() * decl.cos().max(f64::EPSILON));
    let normalized = |minutes: f64| {
        let mut m = minutes % 1440.0;
        if m < 0.0 {
            m += 1440.0;
        }
        m
    };
    if cos_hour > 1.0 {
        return SolarTimes {
            sunrise_utc_minutes: 0.0,
            sunset_utc_minutes: 0.0,
            polar_night: true,
            polar_day: false,
        };
    }
    if cos_hour < -1.0 {
        return SolarTimes {
            sunrise_utc_minutes: 0.0,
            sunset_utc_minutes: 1440.0,
            polar_night: false,
            polar_day: true,
        };
    }
    let hour_angle_deg = cos_hour.acos().to_degrees();
    let sunrise = normalized(720.0 - 4.0 * (lon + hour_angle_deg) - eq_time);
    let sunset = normalized(720.0 - 4.0 * (lon - hour_angle_deg) - eq_time);
    SolarTimes {
        sunrise_utc_minutes: sunrise,
        sunset_utc_minutes: sunset,
        polar_night: false,
        polar_day: false,
    }
}

/// `true` when `utc_minute_of_day` (`0.0..=1440.0`) is local night —
/// before sunrise or after sunset, wrapping past midnight.
///
/// The day interval on the UTC circle starts at the normalized
/// sunrise and spans `(sunset - sunrise) mod 1440` minutes. That
/// length is recovered from the normalized values regardless of which
/// side rolled past 00:00 UTC (e.g. NYC summer sunset = 00:30 UTC but
/// the day still started at 09:25 UTC; Sydney winter has sunrise =
/// 21:00 UTC and sunset = 07:00 UTC of the UTC day).
pub fn is_night_utc(times: &SolarTimes, utc_minute_of_day: f64) -> bool {
    if times.polar_night {
        return true;
    }
    if times.polar_day {
        return false;
    }
    let t = utc_minute_of_day.rem_euclid(1440.0);
    let day_len = (times.sunset_utc_minutes - times.sunrise_utc_minutes).rem_euclid(1440.0);
    let since_sunrise = (t - times.sunrise_utc_minutes).rem_euclid(1440.0);
    since_sunrise >= day_len
}

/// Convenience: whether UTC `utc_minute_of_day` on `year-month-day` at
/// (`lat_deg`, `lon_deg`) wants dark.
pub fn desired_dark_at_utc(
    year: u32,
    month: u32,
    day: u32,
    lat_deg: f64,
    lon_deg: f64,
    utc_minute_of_day: f64,
) -> bool {
    is_night_utc(
        &solar_times(year, month, day, lat_deg, lon_deg),
        utc_minute_of_day,
    )
}

/// Local minutes-of-day for a UTC minute + offset (`-720..=840`).
pub fn to_local_minutes(utc_minute_of_day: f64, utc_offset_minutes: i32) -> f64 {
    (utc_minute_of_day + f64::from(utc_offset_minutes)).rem_euclid(1440.0)
}

/// Night check in *local* time: converts `local_minute_of_day` to UTC
/// with the caller-supplied offset, then runs the solar comparison.
pub fn desired_dark_at_local(
    year: u32,
    month: u32,
    day: u32,
    lat_deg: f64,
    lon_deg: f64,
    local_minute_of_day: f64,
    utc_offset_minutes: i32,
) -> bool {
    desired_dark_at_utc(
        year,
        month,
        day,
        lat_deg,
        lon_deg,
        to_local_minutes(local_minute_of_day, -utc_offset_minutes),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|actual - expected| <= tol` in minutes.
    fn close(actual: f64, expected: f64, tol: f64) -> bool {
        (actual - expected).abs() <= tol
    }

    #[test]
    fn day_of_year_and_leap_years() {
        assert_eq!(day_of_year(2024, 1, 1), 1);
        assert_eq!(day_of_year(2024, 3, 1), 61); // leap: Jan 31 + Feb 29 + 1
        assert_eq!(day_of_year(2023, 3, 1), 60); // not leap: 31 + 28 + 1
        assert_eq!(day_of_year(2024, 12, 31), 366);
        assert_eq!(day_of_year(2023, 12, 31), 365);
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2023));
        assert!(!is_leap_year(1900));
        assert!(is_leap_year(2000));
    }

    #[test]
    fn equinox_at_equator_gives_six_six() {
        // 2024-03-20 (spring equinox), lat 0 lon 0 → sunrise ≈ 06:00 UTC,
        // sunset ≈ 18:00 UTC.
        let times = solar_times(2024, 3, 20, 0.0, 0.0);
        assert!(!times.polar_night && !times.polar_day);
        assert!(close(times.sunrise_utc_minutes, 360.0, 20.0), "{times:?}");
        assert!(close(times.sunset_utc_minutes, 1080.0, 20.0), "{times:?}");
        assert!(is_night_utc(&times, 0.0), "midnight is night");
        assert!(!is_night_utc(&times, 720.0), "noon is day");
        assert!(is_night_utc(&times, 1439.0));
    }

    #[test]
    fn new_york_longest_day_wraps_sunset() {
        // NYC, 2024-06-21: sunrise ≈ 09:25 UTC (05:25 EDT), sunset
        // ≈ 00:30 UTC next day (20:30 EDT) → sunset wraps below sunrise.
        let times = solar_times(2024, 6, 21, 40.7128, -74.0060);
        assert!(!times.polar_night && !times.polar_day, "{times:?}");
        assert!(close(times.sunrise_utc_minutes, 565.0, 25.0), "{times:?}");
        assert!(close(times.sunset_utc_minutes, 30.0, 30.0), "{times:?}");
        assert!(times.sunset_utc_minutes < times.sunrise_utc_minutes, "wrap");
        assert!(!is_night_utc(&times, 720.0), "17:00 UTC = 13:00 EDT is day");
        assert!(
            is_night_utc(&times, 400.0),
            "06:40 UTC = 01:40 EDT is night"
        );
        // 00:30 UTC (08:30 EDT next day in wrap terms adjacent to sunset) is
        // exactly the sunset edge — just after it counts as day again.
    }

    #[test]
    fn sydney_winter_is_short_day() {
        // Sydney, 2024-06-21: sunrise ≈ 21:00 UTC previous UTC day
        // (07:00 AEST), sunset ≈ 07:00 UTC (17:00 AEST).
        let times = solar_times(2024, 6, 21, -33.8688, 151.2093);
        assert!(!times.polar_night && !times.polar_day, "{times:?}");
        assert!(close(times.sunrise_utc_minutes, 1260.0, 30.0), "{times:?}");
        assert!(close(times.sunset_utc_minutes, 420.0, 30.0), "{times:?}");
        assert!(!is_night_utc(&times, 0.0), "10:00 AEST is day");
        assert!(is_night_utc(&times, 720.0), "22:00 AEST is night");
    }

    #[test]
    fn polar_day_and_night() {
        // High Arctic summer: polar day. High Arctic winter: polar night.
        let summer = solar_times(2024, 6, 21, 78.0, 15.0);
        assert!(summer.polar_day || !summer.polar_night, "{summer:?}");
        assert!(!is_night_utc(&summer, 0.0), "polar day is never night");
        let winter = solar_times(2024, 12, 21, 78.0, 15.0);
        assert!(winter.polar_night, "{winter:?}");
        assert!(is_night_utc(&winter, 720.0), "polar night is always night");
    }

    #[test]
    fn local_offset_shifts_correctly() {
        assert_eq!(to_local_minutes(0.0, 60), 60.0);
        assert_eq!(to_local_minutes(0.0, -60), 1380.0);
        assert_eq!(to_local_minutes(1430.0, 60), 50.0);
        // 12:00 local in UTC+1 == 11:00 UTC; equator equinox: day.
        assert!(!desired_dark_at_local(2024, 3, 20, 0.0, 0.0, 720.0, 60));
        assert!(desired_dark_at_local(2024, 3, 20, 0.0, 0.0, 0.0, 60));
        // Same minute under a different offset flips the verdict.
        assert!(desired_dark_at_local(2024, 3, 20, 0.0, 0.0, 720.0, -600));
    }

    #[test]
    fn invalid_coordinates_are_pinned_not_wild() {
        // Out-of-range inputs clamp instead of producing NaN.
        for (lat, lon) in [(200.0, 0.0), (-200.0, 0.0), (0.0, 999.0), (0.0, -999.0)] {
            let times = solar_times(2024, 6, 21, lat, lon);
            assert!(times.sunrise_utc_minutes.is_finite(), "{lat},{lon}");
            assert!(times.sunset_utc_minutes.is_finite(), "{lat},{lon}");
            assert!(times.sunrise_utc_minutes >= 0.0 && times.sunrise_utc_minutes < 1440.0);
        }
    }
}

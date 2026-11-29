//! Offline solar event estimates. Coordinates are never transmitted.
use chrono::{DateTime, Datelike, Utc};
use std::{
    f64::consts::TAU,
    fs::File,
    io::{self, Read},
    path::Path,
    str::FromStr,
};

const DAY: f64 = 86_400.0;
const MAX_LOCATION_BYTES: u64 = 128;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Location {
    latitude: f64,
    longitude: f64,
}

impl FromStr for Location {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        const INVALID: &str =
            "expected latitude,longitude (latitude −65 to +65, longitude −180 to +180)";
        let (lat, lon) = value.split_once(',').ok_or(INVALID)?;
        let latitude = lat.trim().parse().map_err(|_| INVALID)?;
        let longitude = lon.trim().parse().map_err(|_| INVALID)?;
        if !(-65.0..=65.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
            return Err(INVALID);
        }
        Ok(Self {
            latitude,
            longitude,
        })
    }
}

impl Location {
    pub fn read(path: &Path) -> io::Result<Option<Self>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut input = String::new();
        file.take(MAX_LOCATION_BYTES + 1)
            .read_to_string(&mut input)?;
        let value = input.trim().trim_start_matches('\u{feff}');
        if input.len() as u64 > MAX_LOCATION_BYTES || value.lines().count() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected one latitude,longitude line",
            ));
        }
        value
            .parse()
            .map(Some)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    fn day_key(self, utc_seconds: f64) -> i64 {
        // Use the location's mean solar date instead of the host's time zone or the UTC date.
        ((utc_seconds + self.longitude * 240.0) / DAY).floor() as i64
    }

    pub fn day(self, utc_seconds: f64) -> Option<SolarDay> {
        utc_seconds.is_finite().then_some(())?;
        self.events(self.day_key(utc_seconds))
    }

    fn events(self, key: i64) -> Option<SolarDay> {
        let start = key as f64 * DAY - self.longitude * 240.0;
        let mean_noon = start + DAY / 2.0;
        let latitude = self.latitude.to_radians();
        let crossing = |sign: f64| {
            let mut at = mean_noon;
            // Re-evaluate declination and equation of time at the estimated UTC crossing.
            for _ in 0..3 {
                let (equation_minutes, declination) = terms(at)?;
                let cos_hour = (90.833_f64.to_radians().cos() - latitude.sin() * declination.sin())
                    / (latitude.cos() * declination.cos());
                if !(-1.0..=1.0).contains(&cos_hour) {
                    return None;
                }
                at = mean_noon - 60.0 * equation_minutes
                    + sign * 240.0 * cos_hour.acos().to_degrees();
            }
            Some(at)
        };
        let (rise, set) = (crossing(-1.0)?, crossing(1.0)?);
        (start < rise && rise < set && set < start + DAY).then_some(SolarDay { start, rise, set })
    }
}

fn terms(at: f64) -> Option<(f64, f64)> {
    // NOAA's General Solar Position Calculations (fractional-year approximation).
    // https://gml.noaa.gov/grad/solcalc/solareqns.PDF
    let date = DateTime::<Utc>::from_timestamp(at.floor() as i64, 0)?;
    let year_days = if date.naive_utc().date().leap_year() {
        366.0
    } else {
        365.0
    };
    let year = TAU / year_days * (f64::from(date.ordinal0()) + at.rem_euclid(DAY) / DAY - 0.5);
    let (s1, c1) = year.sin_cos();
    let (s2, c2) = (2.0 * year).sin_cos();
    let (s3, c3) = (3.0 * year).sin_cos();
    let equation =
        229.18 * (0.000075 + 0.001868 * c1 - 0.032077 * s1 - 0.014615 * c2 - 0.040849 * s2);
    let declination = 0.006918 - 0.399912 * c1 + 0.070257 * s1 - 0.006758 * c2 + 0.000907 * s2
        - 0.002697 * c3
        + 0.00148 * s3;
    Some((equation, declination))
}

#[derive(Clone, Copy, Debug)]
pub struct SolarDay {
    pub start: f64,
    pub rise: f64,
    pub set: f64,
}

impl SolarDay {
    pub const FIXED_LOCAL: Self = Self {
        start: 0.0,
        rise: 7.0 * 3600.0,
        set: 19.0 * 3600.0,
    };

    // Clip on short solar days/nights so two fades can't overlap. There is
    // always a night hold on both sides of the cached solar-date rollover.
    pub fn stops(self) -> [f64; 6] {
        const FADE: f64 = 90.0 * 60.0;
        let daylight_fade = FADE.min((self.set - self.rise) * 0.4);
        [
            self.rise - FADE.min((self.rise - self.start) * 0.85),
            self.rise,
            self.rise + daylight_fade,
            self.set - daylight_fade,
            self.set,
            self.set + FADE.min((self.start + DAY - self.set) * 0.85),
        ]
    }
}

#[derive(Default)]
pub struct Clock {
    location: Option<Location>,
    cached: Option<(i64, Option<SolarDay>)>,
}

impl Clock {
    pub fn new(location: Option<Location>) -> Self {
        Self {
            location,
            cached: None,
        }
    }

    pub fn configured(&self) -> bool {
        self.location.is_some()
    }

    pub fn day(&mut self, at: f64) -> Option<SolarDay> {
        let location = self.location?;
        at.is_finite().then_some(())?;
        let key = location.day_key(at);
        if self.cached.is_none_or(|(cached_key, _)| cached_key != key) {
            self.cached = Some((key, location.events(key)));
        }
        self.cached.and_then(|(_, day)| day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(text: &str) -> f64 {
        DateTime::parse_from_rfc3339(text).unwrap().timestamp() as f64
    }

    #[test]
    fn solar_events_agree_with_public_almanac_and_do_not_use_host_zone() {
        // USNO London June 29 2026: 04:46 and 21:21 in UTC+01:00.
        // https://aa.usno.navy.mil/calculated/rstt/oneday?date=2026-06-29&lat=51.5081&lon=-0.1248&label=London&tz=1.00&tz_sign=1&tz_label=false&dst=false&submit=Get+Data
        let london: Location = "51.5081,-0.1248".parse().unwrap();
        let day = london.day(utc("2026-06-29T12:00:00Z")).unwrap();
        assert!(
            (day.rise - utc("2026-06-29T03:46:00Z")).abs() <= 240.0,
            "{:?}",
            day
        );
        assert!(
            (day.set - utc("2026-06-29T20:21:00Z")).abs() <= 240.0,
            "{:?}",
            day
        );
        let tokyo: Location = "35.6762,139.6503".parse().unwrap();
        let mut clock = Clock::new(Some(tokyo));
        let just_before_rise = clock.day(utc("2026-06-20T18:00:00Z")).unwrap();
        let same_solar_date = clock.day(utc("2026-06-21T00:00:00Z")).unwrap();
        assert!(just_before_rise.rise < utc("2026-06-21T00:00:00Z"));
        assert_eq!(just_before_rise.rise, same_solar_date.rise);
        let following = clock.day(utc("2026-06-21T18:00:00Z")).unwrap();
        assert!(following.rise - same_solar_date.rise > DAY - 180.0);
        let before_dst = utc("2026-03-08T06:59:59Z");
        let after_dst = utc("2026-03-08T03:00:00-04:00");
        assert_eq!(after_dst - before_dst, 1.0);
        let mut clock = Clock::new(Some("43.65,-79.38".parse().unwrap()));
        assert_eq!(
            clock.day(before_dst).unwrap().rise,
            clock.day(after_dst).unwrap().rise
        );
    }

    #[test]
    fn short_days_have_ordered_fades_and_boundary_night_holds() {
        for location in ["65,180", "-65,-180", "65,0", "-65,0", "0,0"] {
            let site: Location = location.parse().unwrap();
            for date in [
                "2026-06-21T12:00:00Z",
                "2026-12-21T12:00:00Z",
                "2028-02-29T12:00:00Z",
            ] {
                let day = site.day(utc(date)).unwrap();
                let stops = day.stops();
                assert!(stops.windows(2).all(|pair| pair[0] < pair[1]));
                assert!(stops[0] > day.start && stops[5] < day.start + DAY);
            }
        }
        for bad in ["", "43", "nan,4", "0,inf", "66,0", "0,181", "1,2,3"] {
            assert!(bad.parse::<Location>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn persisted_location_is_opt_in_bounded_and_read_only() {
        let folder =
            std::env::temp_dir().join(format!("corner-lamp-solar-pref-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let cleanup = Cleanup(folder);
        let path = cleanup.0.join("solar-location.txt");
        assert_eq!(Location::read(&path).unwrap(), None);
        assert!(!path.exists());
        std::fs::write(&path, "\u{feff}51.5081, -0.1248\r\n").unwrap();
        assert_eq!(
            Location::read(&path).unwrap(),
            Some("51.5081,-0.1248".parse().unwrap())
        );
        for malformed in ["51,-0.1\n1,2".to_owned(), format!("{}1,2", " ".repeat(129))] {
            std::fs::write(&path, &malformed).unwrap();
            assert_eq!(
                Location::read(&path).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), malformed);
        }
    }
}

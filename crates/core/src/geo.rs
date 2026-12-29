use std::fmt;

/// A validated WGS84 latitude/longitude point.
///
/// GeoPoint columns are stored as canonical `"latitude,longitude"` TEXT for
/// now. Keeping parsing, validation and formatting in one place ensures the
/// API, filters and sorting all agree on the same representation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoPoint {
    pub lat: f64,
    pub lng: f64,
}

impl GeoPoint {
    pub const MIN_LAT: f64 = -90.0;
    pub const MAX_LAT: f64 = 90.0;
    pub const MIN_LNG: f64 = -180.0;
    pub const MAX_LNG: f64 = 180.0;

    pub fn new(lat: f64, lng: f64) -> Result<Self, &'static str> {
        if !lat.is_finite() {
            return Err("latitude must be a finite number");
        }
        if !lng.is_finite() {
            return Err("longitude must be a finite number");
        }
        if !(Self::MIN_LAT..=Self::MAX_LAT).contains(&lat) {
            return Err("latitude must be between -90 and 90");
        }
        if !(Self::MIN_LNG..=Self::MAX_LNG).contains(&lng) {
            return Err("longitude must be between -180 and 180");
        }

        Ok(Self {
            // Normalise -0.0 so equal points always have one representation.
            lat: if lat == 0.0 { 0.0 } else { lat },
            lng: if lng == 0.0 { 0.0 } else { lng },
        })
    }

    /// Parses `"latitude,longitude"`, trimming whitespace around each part.
    pub fn parse(input: &str) -> Result<Self, &'static str> {
        let Some((lat_part, lng_part)) = input.split_once(',') else {
            return Err("expected 'latitude,longitude'");
        };
        if lng_part.contains(',') {
            return Err("expected exactly two comma-separated numbers");
        }

        let lat = lat_part
            .trim()
            .parse::<f64>()
            .map_err(|_| "latitude is not a number")?;
        let lng = lng_part
            .trim()
            .parse::<f64>()
            .map_err(|_| "longitude is not a number")?;

        Self::new(lat, lng)
    }
}

impl fmt::Display for GeoPoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{}", self.lat, self.lng)
    }
}

/// SQL expression extracting latitude as `double precision`.
pub fn lat_sql(quoted_column: &str) -> String {
    format!("(split_part({quoted_column}, ',', 1))::double precision")
}

/// SQL expression extracting longitude as `double precision`.
pub fn lng_sql(quoted_column: &str) -> String {
    format!("(split_part({quoted_column}, ',', 2))::double precision")
}

/// SQL row expression for `(latitude, longitude)` comparisons and ordering.
pub fn tuple_sql(quoted_column: &str) -> String {
    format!("({}, {})", lat_sql(quoted_column), lng_sql(quoted_column))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_canonicalizes() {
        let p = GeoPoint::parse(" 37.7749 , -122.4194 ").unwrap();
        assert_eq!(
            p,
            GeoPoint {
                lat: 37.7749,
                lng: -122.4194
            }
        );
        assert_eq!(p.to_string(), "37.7749,-122.4194");

        assert_eq!(
            GeoPoint::parse("37.0,-122.50").unwrap().to_string(),
            "37,-122.5"
        );
        assert_eq!(GeoPoint::parse("-0,0").unwrap().to_string(), "0,0");
    }

    #[test]
    fn accepts_boundaries() {
        for point in ["0,0", "90,180", "-90,-180", "45.5,-0.5"] {
            assert!(GeoPoint::parse(point).is_ok(), "{point} should parse");
        }
    }

    #[test]
    fn rejects_out_of_range_non_finite_and_malformed() {
        for invalid in [
            "90.1,0", "-90.1,0", "0,180.1", "0,-180.1", "NaN,0", "0,NaN", "inf,0", "0,-inf", "",
            "1", "1,2,3", "abc,def",
        ] {
            assert!(
                GeoPoint::parse(invalid).is_err(),
                "{invalid:?} should be rejected"
            );
        }
    }
}

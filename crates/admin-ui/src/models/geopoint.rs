//! Client-side helpers for the canonical `"latitude,longitude"` GeoPoint format.

pub const PLACEHOLDER: &str = "37.7749,-122.4194";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoPoint {
    pub lat: f64,
    pub lng: f64,
}

/// Parses and validates a `"latitude,longitude"` value.
pub fn parse(value: &str) -> Result<GeoPoint, &'static str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("Enter a latitude and longitude");
    }
    let Some((lat_part, lng_part)) = trimmed.split_once(',') else {
        return Err("Enter coordinates as latitude,longitude");
    };
    if lng_part.contains(',') {
        return Err("Use exactly one latitude and one longitude");
    }

    let lat_part = lat_part.trim();
    let lng_part = lng_part.trim();
    if lat_part.is_empty() && lng_part.is_empty() {
        return Err("Enter a latitude and longitude");
    }
    if lat_part.is_empty() {
        return Err("Latitude is required");
    }
    if lng_part.is_empty() {
        return Err("Longitude is required");
    }

    let lat = lat_part
        .parse::<f64>()
        .map_err(|_| "Latitude must be a number")?;
    let lng = lng_part
        .parse::<f64>()
        .map_err(|_| "Longitude must be a number")?;

    if !lat.is_finite() {
        return Err("Latitude must be a finite number");
    }
    if !lng.is_finite() {
        return Err("Longitude must be a finite number");
    }
    if !(-90.0..=90.0).contains(&lat) {
        return Err("Latitude must be between -90 and 90");
    }
    if !(-180.0..=180.0).contains(&lng) {
        return Err("Longitude must be between -180 and 180");
    }

    Ok(GeoPoint { lat, lng })
}

/// Returns a user-facing error for a non-empty value, or `None` when empty/valid.
pub fn validation_error(value: &str) -> Option<&'static str> {
    if value.trim().is_empty() {
        None
    } else {
        parse(value).err()
    }
}

/// Splits a stored value into editable latitude/longitude input strings.
pub fn split_parts(value: &str) -> (String, String) {
    match value.split_once(',') {
        Some((lat, lng)) => (lat.trim().to_string(), lng.trim().to_string()),
        None => (value.trim().to_string(), String::new()),
    }
}

/// Joins editable input strings back into the stored representation.
pub fn join_parts(lat: &str, lng: &str) -> String {
    let lat = lat.trim();
    let lng = lng.trim();
    if lat.is_empty() && lng.is_empty() {
        String::new()
    } else {
        format!("{lat},{lng}")
    }
}

/// Human-readable `"lat, lng"` display for tables/viewers.
pub fn format_display(value: &str) -> String {
    if parse(value).is_ok() {
        let (lat, lng) = split_parts(value);
        format!("{lat}, {lng}")
    } else {
        value.trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates() {
        assert_eq!(parse("37.7749,-122.4194").unwrap().lat, 37.7749);
        assert!(parse("90,180").is_ok());
        assert!(parse("-90,-180").is_ok());
        assert!(parse("90.1,0").is_err());
        assert!(parse("0,180.1").is_err());
        assert!(parse("NaN,0").is_err());
        assert!(parse("37.7749,").is_err());
        assert!(parse("37.7749").is_err());
        assert!(parse("1,2,3").is_err());
    }

    #[test]
    fn validation_error_ignores_empty_values() {
        assert_eq!(validation_error(""), None);
        assert_eq!(validation_error("   "), None);
        assert_eq!(
            validation_error("91,0"),
            Some("Latitude must be between -90 and 90")
        );
        assert_eq!(
            validation_error("0,181"),
            Some("Longitude must be between -180 and 180")
        );
    }

    #[test]
    fn splits_joins_and_formats() {
        assert_eq!(
            split_parts(" 37.7749 , -122.4194 "),
            ("37.7749".to_string(), "-122.4194".to_string())
        );
        assert_eq!(join_parts("", ""), "");
        assert_eq!(join_parts("37.7749", "-122.4194"), "37.7749,-122.4194");
        assert_eq!(format_display("37.7749,-122.4194"), "37.7749, -122.4194");
        assert_eq!(format_display("not-a-point"), "not-a-point");
    }
}

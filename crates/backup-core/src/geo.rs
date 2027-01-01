//! 100% offline EXIF + QuickTime GPS parser and GeoNames reverse geocoder.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;

use exif::{In, Tag, Value};
use zip::ZipArchive;

const PREFIX_EXIF_BYTES: usize = 128 * 1024;
const VIDEO_SCAN_WINDOW_BYTES: usize = 2 * 1024 * 1024;
const MAX_MATCH_DIST_SQ_DEG: f64 = 0.45 * 0.45; // ~50 km radius

static CITIES_ZIP: &[u8] = include_bytes!("cities15000.zip");

struct CityEntry {
    name: &'static str,
    country: &'static str,
    lat: f64,
    lon: f64,
}

fn city_grid() -> &'static HashMap<(i32, i32), Vec<CityEntry>> {
    static GRID: OnceLock<HashMap<(i32, i32), Vec<CityEntry>>> = OnceLock::new();
    GRID.get_or_init(|| {
        let mut map: HashMap<(i32, i32), Vec<CityEntry>> = HashMap::with_capacity(8192);
        let Ok(mut archive) = ZipArchive::new(Cursor::new(CITIES_ZIP)) else {
            return map;
        };
        let Ok(mut entry) = archive.by_index(0) else {
            return map;
        };
        let mut tsv = String::new();
        if entry.read_to_string(&mut tsv).is_err() {
            return map;
        }
        for line in tsv.lines() {
            let mut cols = line.split('\t');
            let (Some(name), Some(cc), Some(lat_s), Some(lon_s)) =
                (cols.next(), cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            let (Ok(lat), Ok(lon)) = (lat_s.parse::<f64>(), lon_s.parse::<f64>()) else {
                continue;
            };
            let key = (lat.floor() as i32, lon.floor() as i32);
            let name_static: &'static str = Box::leak(name.to_string().into_boxed_str());
            let cc_static: &'static str = Box::leak(cc.to_string().into_boxed_str());
            map.entry(key).or_default().push(CityEntry {
                name: name_static,
                country: cc_static,
                lat,
                lon,
            });
        }
        map
    })
}

/// Parses signed decimal `(lat, lon)` from EXIF (images) or QuickTime `©xyz` (videos).
pub fn parse_exif_gps_from_path(path: &Path) -> Option<(f64, f64)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "mov" | "mp4" | "m4v" | "3gp") {
        if let Some(coords) = parse_quicktime_gps_from_path(path) {
            return Some(coords);
        }
    }
    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; PREFIX_EXIF_BYTES];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    parse_exif_gps_from_bytes(&buf)
}

pub fn parse_exif_gps_from_bytes(bytes: &[u8]) -> Option<(f64, f64)> {
    let exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(bytes))
        .ok()?;
    let lat_field = exif.get_field(Tag::GPSLatitude, In::PRIMARY)?;
    let lon_field = exif.get_field(Tag::GPSLongitude, In::PRIMARY)?;
    let mut lat = dms_value_to_decimal(&lat_field.value)?;
    let mut lon = dms_value_to_decimal(&lon_field.value)?;

    if let Some(r) = exif.get_field(Tag::GPSLatitudeRef, In::PRIMARY) {
        if r.display_value().to_string().trim().starts_with('S') {
            lat = -lat.abs();
        }
    }
    if let Some(r) = exif.get_field(Tag::GPSLongitudeRef, In::PRIMARY) {
        if r.display_value().to_string().trim().starts_with('W') {
            lon = -lon.abs();
        }
    }
    if !lat.is_finite() || !lon.is_finite() || (lat == 0.0 && lon == 0.0) {
        return None;
    }
    Some((lat, lon))
}

fn dms_value_to_decimal(val: &Value) -> Option<f64> {
    let Value::Rational(rats) = val else {
        return None;
    };
    if rats.len() < 3 || rats[0].denom == 0 || rats[1].denom == 0 || rats[2].denom == 0 {
        return None;
    }
    let deg = rats[0].to_f64();
    let min = rats[1].to_f64();
    let sec = rats[2].to_f64();
    Some(deg + min / 60.0 + sec / 3600.0)
}

fn parse_quicktime_gps_from_path(path: &Path) -> Option<(f64, f64)> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len() as usize;
    let head_len = len.min(VIDEO_SCAN_WINDOW_BYTES);
    let mut buf = vec![0u8; head_len];
    file.read_exact(&mut buf).ok()?;
    if let Some(coords) = parse_quicktime_xyz_from_bytes(&buf) {
        return Some(coords);
    }
    if len > VIDEO_SCAN_WINDOW_BYTES {
        let tail_start = len.saturating_sub(VIDEO_SCAN_WINDOW_BYTES);
        let tail_len = len - tail_start;
        file.seek(SeekFrom::Start(tail_start as u64)).ok()?;
        let mut tail = vec![0u8; tail_len];
        file.read_exact(&mut tail).ok()?;
        return parse_quicktime_xyz_from_bytes(&tail);
    }
    None
}

/// Scans QuickTime/MP4 bytes for `©xyz` atom (`\xA9xyz`) or `ISO6709` coordinates.
pub fn parse_quicktime_xyz_from_bytes(bytes: &[u8]) -> Option<(f64, f64)> {
    const TAG: &[u8; 4] = b"\xA9xyz";
    let mut i = 0;
    while i + 8 <= bytes.len() {
        if &bytes[i..i + 4] == TAG {
            let slen = u16::from_be_bytes([bytes[i + 4], bytes[i + 5]]) as usize;
            let start = i + 8;
            let end = start.saturating_add(slen).min(bytes.len());
            if slen >= 8 && end > start {
                if let Ok(s) = std::str::from_utf8(&bytes[start..end]) {
                    if let Some(coords) = parse_iso6709(s) {
                        return Some(coords);
                    }
                }
            }
        }
        i += 1;
    }
    None
}

fn parse_iso6709(s: &str) -> Option<(f64, f64)> {
    let s = s.trim().trim_end_matches('/');
    let bytes = s.as_bytes();
    if bytes.is_empty() || (bytes[0] != b'+' && bytes[0] != b'-') {
        return None;
    }
    let lon_start = bytes[1..]
        .iter()
        .position(|&b| b == b'+' || b == b'-')
        .map(|p| p + 1)?;
    let alt_start = bytes[lon_start + 1..]
        .iter()
        .position(|&b| b == b'+' || b == b'-')
        .map(|p| lon_start + 1 + p)
        .unwrap_or(bytes.len());
    let lat: f64 = s[..lon_start].parse().ok()?;
    let lon: f64 = s[lon_start..alt_start].parse().ok()?;
    if !lat.is_finite()
        || !lon.is_finite()
        || lat.abs() > 90.0
        || lon.abs() > 180.0
        || (lat == 0.0 && lon == 0.0)
    {
        return None;
    }
    Some((lat, lon))
}

/// Finds nearest city within ~50 km of `(lat, lon)` using the GeoNames `cities15000` grid.
pub fn nearest_city(lat: f64, lon: f64) -> Option<(&'static str, &'static str)> {
    let grid = city_grid();
    let base_lat = lat.floor() as i32;
    let base_lon = lon.floor() as i32;
    let cos_lat = lat.to_radians().cos().max(0.1);
    let mut best: Option<(&'static str, &'static str, f64)> = None;
    for dlat_cell in -1..=1 {
        for dlon_cell in -1..=1 {
            let cell_lon = ((base_lon + dlon_cell + 180).rem_euclid(360)) - 180;
            if let Some(entries) = grid.get(&(base_lat + dlat_cell, cell_lon)) {
                for c in entries {
                    let dlat = lat - c.lat;
                    let mut dlon = lon - c.lon;
                    if dlon > 180.0 {
                        dlon -= 360.0;
                    } else if dlon < -180.0 {
                        dlon += 360.0;
                    }
                    let dlon_scaled = dlon * cos_lat;
                    let d2 = dlat * dlat + dlon_scaled * dlon_scaled;
                    if d2 <= MAX_MATCH_DIST_SQ_DEG && best.is_none_or(|b| d2 < b.2) {
                        best = Some((c.name, c.country, d2));
                    }
                }
            }
        }
    }
    best.map(|(c, cc, _)| (c, cc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_city_matches_known_coordinates_and_rejects_ocean() {
        assert_eq!(nearest_city(45.5088, -73.5878), Some(("Montreal", "CA")));
        assert_eq!(nearest_city(43.5890, -79.6441), Some(("Mississauga", "CA")));
        assert_eq!(nearest_city(22.3100, 73.1800), Some(("Vadodara", "IN")));
        assert_eq!(nearest_city(37.7800, -122.4200), Some(("San Francisco", "US")));
        assert_eq!(nearest_city(0.0, -160.0), None);
    }

    #[test]
    fn quicktime_xyz_parses_iso6709_coordinates() {
        let payload = b"+45.5017-073.5673+035.000/";
        let mut atom = Vec::new();
        atom.extend_from_slice(b"\xA9xyz");
        atom.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        atom.extend_from_slice(b"\x15\xc7");
        atom.extend_from_slice(payload);
        let coords = parse_quicktime_xyz_from_bytes(&atom).expect("coords");
        assert!((coords.0 - 45.5017).abs() < 1e-4);
        assert!((coords.1 - (-73.5673)).abs() < 1e-4);
    }
}

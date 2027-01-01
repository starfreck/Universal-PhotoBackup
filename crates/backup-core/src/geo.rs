//! 100% offline EXIF GPS parser and nearest-city reverse geocoder.

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use exif::{In, Tag, Value};

const PREFIX_EXIF_BYTES: usize = 128 * 1024;
const MAX_MATCH_DIST_SQ_DEG: f64 = 1.4 * 1.4; // ~150 km radius

/// Static world city gazetteer `(city, country_code, lat, lon)`.
const CITIES: &[(&str, &str, f64, f64)] = &[
    // Canada
    ("Montreal", "CA", 45.5017, -73.5673),
    ("Toronto", "CA", 43.6532, -79.3832),
    ("Vancouver", "CA", 49.2827, -123.1207),
    ("Ottawa", "CA", 45.4215, -75.6972),
    ("Calgary", "CA", 51.0447, -114.0719),
    ("Edmonton", "CA", 53.5461, -113.4938),
    ("Quebec City", "CA", 46.8139, -71.2080),
    ("Winnipeg", "CA", 49.8951, -97.1384),
    ("Halifax", "CA", 44.6488, -63.5752),
    ("Victoria", "CA", 48.4284, -123.3656),
    ("Hamilton", "CA", 43.2557, -79.8711),
    ("Waterloo", "CA", 43.4643, -80.5204),
    ("Banff", "CA", 51.1784, -115.5708),
    ("Niagara Falls", "CA", 43.0896, -79.0849),
    // United States
    ("New York", "US", 40.7128, -74.0060),
    ("Los Angeles", "US", 34.0522, -118.2437),
    ("San Francisco", "US", 37.7749, -122.4194),
    ("San Jose", "US", 37.3382, -121.8863),
    ("Chicago", "US", 41.8781, -87.6298),
    ("Seattle", "US", 47.6062, -122.3321),
    ("Boston", "US", 42.3601, -71.0589),
    ("Austin", "US", 30.2672, -97.7431),
    ("Dallas", "US", 32.7767, -96.7970),
    ("Houston", "US", 29.7604, -95.3698),
    ("Miami", "US", 25.7617, -80.1918),
    ("Orlando", "US", 28.5383, -81.3792),
    ("Atlanta", "US", 33.7490, -84.3880),
    ("Washington", "US", 38.9072, -77.0369),
    ("Philadelphia", "US", 39.9526, -75.1652),
    ("Phoenix", "US", 33.4484, -112.0740),
    ("Denver", "US", 39.7392, -104.9903),
    ("Las Vegas", "US", 36.1699, -115.1398),
    ("San Diego", "US", 32.7157, -117.1611),
    ("Portland", "US", 45.5152, -122.6784),
    ("Minneapolis", "US", 44.9778, -93.2650),
    ("Detroit", "US", 42.3314, -83.0458),
    ("Honolulu", "US", 21.3069, -157.8583),
    ("Anchorage", "US", 61.2181, -149.9003),
    ("New Orleans", "US", 29.9511, -90.0715),
    ("Nashville", "US", 36.1627, -86.7816),
    ("Salt Lake City", "US", 40.7608, -111.8910),
    // India
    ("Vadodara", "IN", 22.3072, 73.1812),
    ("Ahmedabad", "IN", 23.0225, 72.5714),
    ("Surat", "IN", 21.1702, 72.8311),
    ("Rajkot", "IN", 22.3039, 70.8022),
    ("Gandhinagar", "IN", 23.2156, 72.6369),
    ("Bhavnagar", "IN", 21.7645, 72.1519),
    ("Anand", "IN", 22.5645, 72.9289),
    ("Mumbai", "IN", 19.0760, 72.8777),
    ("Pune", "IN", 18.5204, 73.8567),
    ("Delhi", "IN", 28.7041, 77.1025),
    ("Bengaluru", "IN", 12.9716, 77.5946),
    ("Hyderabad", "IN", 17.3850, 78.4867),
    ("Chennai", "IN", 13.0827, 80.2707),
    ("Kolkata", "IN", 22.5726, 88.3639),
    ("Jaipur", "IN", 26.9124, 75.7873),
    ("Udaipur", "IN", 24.5854, 73.7125),
    ("Goa", "IN", 15.2993, 74.1240),
    ("Kochi", "IN", 9.9312, 76.2673),
    ("Chandigarh", "IN", 30.7333, 76.7794),
    ("Indore", "IN", 22.7196, 75.8577),
    ("Lucknow", "IN", 26.8467, 80.9462),
    ("Nagpur", "IN", 21.1458, 79.0882),
    ("Varanasi", "IN", 25.3176, 82.9739),
    ("Agra", "IN", 27.1767, 78.0081),
    ("Amritsar", "IN", 31.6340, 74.8723),
    ("Srinagar", "IN", 34.0837, 74.7973),
    ("Shimla", "IN", 31.1048, 77.1734),
    // Europe & UK
    ("London", "GB", 51.5074, -0.1278),
    ("Manchester", "GB", 53.4808, -2.2426),
    ("Edinburgh", "GB", 55.9533, -3.1883),
    ("Dublin", "IE", 53.3498, -6.2603),
    ("Paris", "FR", 48.8566, 2.3522),
    ("Nice", "FR", 43.7102, 7.2620),
    ("Lyon", "FR", 45.7640, 4.8357),
    ("Amsterdam", "NL", 52.3676, 4.9041),
    ("Brussels", "BE", 50.8503, 4.3517),
    ("Berlin", "DE", 52.5200, 13.4050),
    ("Munich", "DE", 48.1351, 11.5820),
    ("Frankfurt", "DE", 50.1109, 8.6821),
    ("Zurich", "CH", 47.3769, 8.5417),
    ("Geneva", "CH", 46.2044, 6.1432),
    ("Vienna", "AT", 48.2082, 16.3738),
    ("Prague", "CZ", 50.0755, 14.4378),
    ("Rome", "IT", 41.9028, 12.4964),
    ("Milan", "IT", 45.4642, 9.1900),
    ("Venice", "IT", 45.4408, 12.3155),
    ("Florence", "IT", 43.7696, 11.2558),
    ("Madrid", "ES", 40.4168, -3.7038),
    ("Barcelona", "ES", 41.3874, 2.1686),
    ("Lisbon", "PT", 38.7223, -9.1393),
    ("Athens", "GR", 37.9838, 23.7275),
    ("Istanbul", "TR", 41.0082, 28.9784),
    ("Stockholm", "SE", 59.3293, 18.0686),
    ("Copenhagen", "DK", 55.6761, 12.5683),
    ("Oslo", "NO", 59.9139, 10.7522),
    ("Reykjavik", "IS", 64.1466, -21.9426),
    // Middle East & Africa
    ("Dubai", "AE", 25.2048, 55.2708),
    ("Abu Dhabi", "AE", 24.4539, 54.3773),
    ("Doha", "QA", 25.2854, 51.5310),
    ("Riyadh", "SA", 24.7136, 46.6753),
    ("Muscat", "OM", 23.5880, 58.3829),
    ("Cairo", "EG", 30.0444, 31.2357),
    ("Cape Town", "ZA", -33.9249, 18.4241),
    ("Nairobi", "KE", -1.2921, 36.8219),
    ("Marrakesh", "MA", 31.6295, -7.9811),
    // Asia-Pacific & Oceania
    ("Singapore", "SG", 1.3521, 103.8198),
    ("Bangkok", "TH", 13.7563, 100.5018),
    ("Phuket", "TH", 7.8804, 98.3923),
    ("Kuala Lumpur", "MY", 3.1390, 101.6869),
    ("Bali", "ID", -8.4095, 115.1889),
    ("Jakarta", "ID", -6.2088, 106.8456),
    ("Hanoi", "VN", 21.0278, 105.8342),
    ("Ho Chi Minh City", "VN", 10.8231, 106.6297),
    ("Tokyo", "JP", 35.6762, 139.6503),
    ("Osaka", "JP", 34.6937, 135.5023),
    ("Kyoto", "JP", 35.0116, 135.7681),
    ("Seoul", "KR", 37.5665, 126.9780),
    ("Taipei", "TW", 25.0330, 121.5654),
    ("Hong Kong", "HK", 22.3193, 114.1694),
    ("Beijing", "CN", 39.9042, 116.4074),
    ("Shanghai", "CN", 31.2304, 121.4737),
    ("Kathmandu", "NP", 27.7172, 85.3240),
    ("Colombo", "LK", 6.9271, 79.8612),
    ("Male", "MV", 4.1755, 73.5093),
    ("Sydney", "AU", -33.8688, 151.2093),
    ("Melbourne", "AU", -37.8136, 144.9631),
    ("Auckland", "NZ", -36.8509, 174.7645),
    // Latin America & Caribbean
    ("Mexico City", "MX", 19.4326, -99.1332),
    ("Cancun", "MX", 21.1619, -86.8515),
    ("Havana", "CU", 23.1136, -82.3666),
    ("San Juan", "PR", 18.4655, -66.1057),
    ("Bogota", "CO", 4.7110, -74.0721),
    ("Lima", "PE", -12.0464, -77.0428),
    ("Sao Paulo", "BR", -23.5505, -46.6333),
    ("Rio de Janeiro", "BR", -22.9068, -43.1729),
    ("Buenos Aires", "AR", -34.6037, -58.3816),
    ("Santiago", "CL", -33.4489, -70.6693),
];

/// Parses signed decimal `(lat, lon)` from EXIF metadata in the first 128 KiB of `path`.
pub fn parse_exif_gps_from_path(path: &Path) -> Option<(f64, f64)> {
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

/// Finds nearest city within ~150 km of `(lat, lon)`.
pub fn nearest_city(lat: f64, lon: f64) -> Option<(&'static str, &'static str)> {
    let cos_lat = lat.to_radians().cos().max(0.1);
    let mut best: Option<(&'static str, &'static str, f64)> = None;
    for &(city, country, clat, clon) in CITIES {
        let dlat = lat - clat;
        let dlon = (lon - clon) * cos_lat;
        let d2 = dlat * dlat + dlon * dlon;
        if d2 <= MAX_MATCH_DIST_SQ_DEG && best.is_none_or(|b| d2 < b.2) {
            best = Some((city, country, d2));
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
        assert_eq!(nearest_city(22.3100, 73.1800), Some(("Vadodara", "IN")));
        assert_eq!(nearest_city(37.7800, -122.4200), Some(("San Francisco", "US")));
        assert_eq!(nearest_city(0.0, -160.0), None);
    }
}

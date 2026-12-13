//! BTC Map: places that take bitcoin, searched on the device.
//!
//! The whole list is kept on the device and "near me" is worked out here, so
//! where the user is never leaves it. What BTC Map's server sees:
//!
//! * a download of the list (the first time), then only what changed since
//!   (at most once a day, and only when the module is opened);
//! * the id of a place whose details are opened (not where the user is).
//!
//! Their API is open and needs no key; the maintainers ask for a User-Agent
//! that says who is calling. Shapes below were read from the live server on
//! 2026-12-03 (see the fixtures in `tests/fixtures`).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{now, Result, SpendError};

/// BTC Map's API.
pub const API: &str = "https://api.btcmap.org";
/// A place's own page on BTC Map (reporting a problem, comments, boosts).
pub const SITE: &str = "https://btcmap.org";
/// What the list keeps for every place.
const LIST_FIELDS: &str = "id,lat,lon,icon,name,verified_at,updated_at,deleted_at";
/// What a place's own screen shows.
const DETAIL_FIELDS: &str = "id,lat,lon,icon,name,address,opening_hours,phone,website,verified_at,required_app_url,description,osm:payment:lightning,osm:payment:onchain,osm:payment:lightning_contactless";
/// Asked for at once. The whole world was under 45,000 entries when written.
const PAGE: usize = 100_000;
/// The list is brought up to date no more often than this.
pub const SYNC_EVERY_SECS: u64 = 24 * 60 * 60;
/// A listing checked within this long counts as checked lately.
const FRESH_SECS: u64 = 365 * 24 * 60 * 60;

/// Same stack as the rest of Spend, with a longer wait (the first download
/// is a few megabytes) and a User-Agent BTC Map can reach us through.
pub fn client() -> Result<reqwest::Client> {
    sessions_tor::route::http(reqwest::Client::builder()
        .user_agent(concat!("SessionsWallet/", env!("CARGO_PKG_VERSION"), " (+https://github.com/btcsessions/Sessions-Wallet)"))
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(90))
        ).build()
        .map_err(SpendError::from)
}

/// One place, as kept in the list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub id: u64,
    pub lat: f64,
    pub lon: f64,
    /// BTC Map's icon name (`restaurant`, `local_atm`, …): the only category it gives.
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub name: String,
    /// The day someone last confirmed it takes bitcoin (`2025-12-04`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<String>,
}

/// A place as the server sends it in the list (changes and deletions alike).
#[derive(Debug, Clone, Deserialize)]
pub struct Change {
    pub id: u64,
    #[serde(default)]
    pub lat: Option<f64>,
    #[serde(default)]
    pub lon: Option<f64>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub verified_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub deleted_at: Option<String>,
}

/// The kinds the screen sorts places into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Food,
    Groceries,
    Shops,
    Services,
    Atm,
    Stay,
}

impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Food, Kind::Groceries, Kind::Shops, Kind::Services, Kind::Atm, Kind::Stay];

    /// From BTC Map's icon name. Anything unknown is a service.
    pub fn of(icon: &str) -> Kind {
        match icon {
            "restaurant" | "local_cafe" | "lunch_dining" | "local_bar" | "local_pizza" | "sports_bar" | "bakery_dining" | "icecream" | "wine_bar" | "tapas" | "coffee" | "cooking" | "cake"
            | "nightlife" | "emoji_food_beverage" | "outdoor_grill" | "fastfood" | "ramen_dining" | "set_meal" | "brunch_dining" | "kebab_dining" | "dinner_dining" | "breakfast_dining"
            | "local_dining" | "restaurant_menu" | "bento" | "rice_bowl" | "soup_kitchen" | "egg" | "liquor" => Kind::Food,
            "local_grocery_store" | "shopping_cart" | "shopping_basket" | "agriculture" | "egg_alt" | "set_meal_outlined" => Kind::Groceries,
            "storefront" | "local_mall" | "diamond" | "local_florist" | "card_giftcard" | "palette" | "photo_camera" | "pets" | "chair" | "smartphone" | "hardware" | "toys" | "checkroom"
            | "watch" | "menu_book" | "pedal_bike" | "games" | "videogame_asset" | "music_note" | "computer" | "local_pharmacy" | "smoking_rooms" | "vaping_rooms" | "grass" | "shopping_bag"
            | "store" | "sports" | "two_wheeler" | "window" | "newspaper" | "visibility" | "hive" | "local_convenience_store" => Kind::Shops,
            "local_atm" | "currency_exchange" | "attach_money" | "account_balance" => Kind::Atm,
            "hotel" | "chalet" | "camping" | "beach_access" | "luggage" | "bed" | "cabin" | "cottage" | "bungalow" | "holiday_village" => Kind::Stay,
            _ => Kind::Services,
        }
    }
}

/// The list on the device.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct List {
    /// When it was last brought up to date (Unix seconds); 0 means never.
    pub synced_at: u64,
    /// The newest `updated_at` seen: the next sync asks for changes since.
    pub cursor: String,
    pub places: Vec<Place>,
}

/// A place with how far it is and in which direction.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Near {
    pub id: u64,
    pub name: String,
    pub icon: String,
    pub kind: Kind,
    pub lat: f64,
    pub lon: f64,
    pub distance_m: u32,
    /// Degrees clockwise from north.
    pub bearing: u16,
    pub verified: Option<String>,
    /// Confirmed within the last year.
    pub fresh: bool,
}

/// What's around a point.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Nearby {
    /// How many of the asked-for kind are within the distance.
    pub total: usize,
    /// How many of every kind are within the distance.
    pub kinds: HashMap<Kind, usize>,
    /// The closest ones, closest first.
    pub places: Vec<Near>,
}

/// `2026-12-04T00:05:16.34Z` → something that sorts in time order (the
/// server's fractions of a second vary in length).
fn stamp_key(stamp: &str) -> String {
    let s = stamp.trim_end_matches('Z');
    match s.split_once('.') {
        Some((whole, frac)) => format!("{whole}.{frac:0<9}"),
        None => format!("{s}.000000000"),
    }
}

/// Days since 1970 for `YYYY-MM-DD` (the proleptic Gregorian calendar).
fn day_number(date: &str) -> Option<i64> {
    let mut parts = date.get(..10)?.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Whether a confirmation dated `verified` is within the last year of `at`.
pub fn is_fresh(verified: Option<&str>, at: u64) -> bool {
    verified
        .and_then(day_number)
        .is_some_and(|day| day * 86_400 + FRESH_SECS as i64 >= at as i64)
}

/// Metres between two points (haversine) and the direction from the first.
pub fn distance_and_bearing(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> (f64, f64) {
    const EARTH_M: f64 = 6_371_008.8;
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    let metres = 2.0 * EARTH_M * a.sqrt().min(1.0).asin();
    let y = dl.sin() * p2.cos();
    let x = p1.cos() * p2.sin() - p1.sin() * p2.cos() * dl.cos();
    let bearing = (y.atan2(x).to_degrees() + 360.0) % 360.0;
    (metres, bearing)
}

fn valid(lat: f64, lon: f64) -> bool {
    lat.is_finite() && lon.is_finite() && (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)
}

impl List {
    /// Whether it's due to be brought up to date.
    pub fn stale(&self, at: u64) -> bool {
        self.synced_at == 0 || at.saturating_sub(self.synced_at) >= SYNC_EVERY_SECS
    }

    /// Take in what the server sent: new and changed places replace what's
    /// here, deleted ones go. Returns how many entries were touched.
    pub fn apply(&mut self, changes: Vec<Change>) -> usize {
        if changes.is_empty() {
            return 0;
        }
        let mut by_id: HashMap<u64, Place> = std::mem::take(&mut self.places).into_iter().map(|p| (p.id, p)).collect();
        let mut newest = stamp_key(&self.cursor);
        let mut touched = 0;
        for c in changes {
            if let Some(stamp) = c.updated_at.as_deref() {
                let key = stamp_key(stamp);
                if self.cursor.is_empty() || key > newest {
                    newest = key;
                    self.cursor = stamp.to_string();
                }
            }
            let gone = c.deleted_at.as_deref().is_some_and(|d| !d.is_empty());
            match (gone, c.lat, c.lon) {
                (false, Some(lat), Some(lon)) if valid(lat, lon) => {
                    by_id.insert(
                        c.id,
                        Place {
                            id: c.id,
                            lat,
                            lon,
                            icon: c.icon.unwrap_or_default(),
                            name: c.name.unwrap_or_default().trim().to_string(),
                            verified: c.verified_at.filter(|v| !v.is_empty()),
                        },
                    );
                    touched += 1;
                }
                _ => {
                    if by_id.remove(&c.id).is_some() {
                        touched += 1;
                    }
                }
            }
        }
        self.places = by_id.into_values().collect();
        self.places.sort_by_key(|p| p.id);
        touched
    }

    /// The places around a point, closest first. `radius_km: None` means any
    /// distance. `limit` caps the list, not the counts.
    pub fn near(&self, lat: f64, lon: f64, radius_km: Option<f64>, kind: Option<Kind>, limit: usize, at: u64) -> Nearby {
        let max_m = radius_km.map(|km| km.max(0.0) * 1000.0);
        // A quick box first: most of the world is nowhere near.
        let lat_span = max_m.map(|m| m / 111_000.0 + 0.01);
        let mut kinds: HashMap<Kind, usize> = HashMap::new();
        let mut hits: Vec<(f64, f64, &Place, Kind)> = Vec::new();
        for p in &self.places {
            if lat_span.is_some_and(|span| (p.lat - lat).abs() > span) {
                continue;
            }
            let (metres, bearing) = distance_and_bearing(lat, lon, p.lat, p.lon);
            if max_m.is_some_and(|m| metres > m) {
                continue;
            }
            let k = Kind::of(&p.icon);
            *kinds.entry(k).or_default() += 1;
            if kind.is_none_or(|want| want == k) {
                hits.push((metres, bearing, p, k));
            }
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.id.cmp(&b.2.id)));
        let total = hits.len();
        let places = hits
            .into_iter()
            .take(limit)
            .map(|(metres, bearing, p, k)| Near {
                id: p.id,
                name: p.name.clone(),
                icon: p.icon.clone(),
                kind: k,
                lat: p.lat,
                lon: p.lon,
                distance_m: metres.round().min(u32::MAX as f64) as u32,
                bearing: (bearing.round() as u16) % 360,
                verified: p.verified.clone(),
                fresh: is_fresh(p.verified.as_deref(), at),
            })
            .collect();
        Nearby { total, kinds, places }
    }

    /// One place from the list.
    pub fn get(&self, id: u64) -> Option<&Place> {
        self.places.binary_search_by_key(&id, |p| p.id).ok().map(|i| &self.places[i])
    }
}

/// Ask for everything changed since the list's cursor and take it in.
/// One request, or a few if the server pages. Returns how many entries changed.
pub async fn sync(http: &reqwest::Client, base: &str, list: &mut List) -> Result<usize> {
    let mut touched = 0;
    // Never more than a handful of requests, whatever comes back.
    for _ in 0..4 {
        let since = if list.cursor.is_empty() { "1970-01-01T00:00:00Z" } else { list.cursor.as_str() };
        let limit = PAGE.to_string();
        let response = http
            .get(format!("{base}/v4/places"))
            .query(&[("fields", LIST_FIELDS), ("updated_since", since), ("include_deleted", "true"), ("limit", limit.as_str())])
            .header(reqwest::header::ACCEPT_ENCODING, "gzip")
            .send()
            .await?;
        let changes: Vec<Change> = read(response).await?;
        let full = changes.len() >= PAGE;
        let before = list.cursor.clone();
        touched += list.apply(changes);
        if !full || list.cursor == before {
            break;
        }
    }
    list.synced_at = now();
    Ok(touched)
}

/// The most a list answer may unpack to (the whole world was 7.5 MB when written).
const MAX_BODY: u64 = 64 * 1024 * 1024;

/// The answer's body, unpacked if the server compressed it.
async fn body(response: reqwest::Response) -> Result<Vec<u8>> {
    let status = response.status();
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(SpendError::Server { code: "429".into(), message: "BTC Map is busy. Try again in a minute".into() });
    }
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(SpendError::Server { code: "404".into(), message: "BTC Map no longer lists this place".into() });
    }
    if !status.is_success() {
        return Err(SpendError::Server { code: status.as_u16().to_string(), message: format!("BTC Map answered {}", status.as_u16()) });
    }
    let gzip = response
        .headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("gzip"));
    let bytes = response.bytes().await?;
    if gzip {
        gunzip(&bytes)
    } else {
        Ok(bytes.to_vec())
    }
}

fn gunzip(packed: &[u8]) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(packed)
        .take(MAX_BODY + 1)
        .read_to_end(&mut out)
        .map_err(|e| SpendError::Unreadable(e.to_string()))?;
    if out.len() as u64 > MAX_BODY {
        return Err(SpendError::Unreadable("the list is larger than expected".into()));
    }
    Ok(out)
}

async fn read<T: serde::de::DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    serde_json::from_slice(&body(response).await?).map_err(|e| SpendError::Unreadable(e.to_string()))
}

/// What a place's own screen shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub id: u64,
    pub name: String,
    pub icon: String,
    pub kind: Kind,
    pub lat: f64,
    pub lon: f64,
    pub address: Option<String>,
    /// Opening hours as OpenStreetMap writes them (`Tu-Sa 08:00-17:00`).
    pub hours: Option<String>,
    pub phone: Option<String>,
    pub website: Option<String>,
    pub description: Option<String>,
    pub verified: Option<String>,
    pub fresh: bool,
    /// The place needs its own app to pay (BTC Map's `required_app_url`).
    pub needs_app: Option<String>,
    pub lightning: bool,
    pub onchain: bool,
    /// Tap to pay (Lightning over NFC).
    pub contactless: bool,
}

#[derive(Debug, Deserialize)]
struct RawDetails {
    id: u64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    lat: Option<f64>,
    #[serde(default)]
    lon: Option<f64>,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    opening_hours: Option<String>,
    #[serde(default)]
    phone: Option<String>,
    #[serde(default)]
    website: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    verified_at: Option<String>,
    #[serde(default)]
    required_app_url: Option<String>,
    #[serde(default, rename = "osm:payment:lightning")]
    lightning: Option<String>,
    #[serde(default, rename = "osm:payment:onchain")]
    onchain: Option<String>,
    #[serde(default, rename = "osm:payment:lightning_contactless")]
    contactless: Option<String>,
}

fn text(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Only web links are ever opened from a listing.
fn web(v: Option<String>) -> Option<String> {
    text(v).filter(|s| s.starts_with("https://") || s.starts_with("http://"))
}

fn yes(v: &Option<String>) -> bool {
    v.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("yes"))
}

/// Read a place's details as the server sends them.
pub fn details_from(body: &[u8], at: u64) -> Result<Details> {
    let raw: RawDetails = serde_json::from_slice(body).map_err(|e| SpendError::Unreadable(e.to_string()))?;
    let (Some(lat), Some(lon)) = (raw.lat, raw.lon) else {
        return Err(SpendError::Unreadable("a place without a position".into()));
    };
    let icon = raw.icon.unwrap_or_default();
    let verified = text(raw.verified_at);
    Ok(Details {
        id: raw.id,
        name: text(raw.name).unwrap_or_else(|| "Unnamed place".into()),
        kind: Kind::of(&icon),
        icon,
        lat,
        lon,
        address: text(raw.address),
        hours: text(raw.opening_hours),
        phone: text(raw.phone),
        website: web(raw.website),
        description: text(raw.description),
        fresh: is_fresh(verified.as_deref(), at),
        verified,
        needs_app: web(raw.required_app_url),
        lightning: yes(&raw.lightning),
        onchain: yes(&raw.onchain),
        contactless: yes(&raw.contactless),
    })
}

/// One place's details. BTC Map sees which place, not where the user is.
pub async fn details(http: &reqwest::Client, base: &str, id: u64) -> Result<Details> {
    let response = http.get(format!("{base}/v4/places/{id}")).query(&[("fields", DETAIL_FIELDS)]).send().await?;
    details_from(&body(response).await?, now())
}

/// A place on a map in the browser (computers).
pub fn map_url(lat: f64, lon: f64) -> String {
    format!("https://www.openstreetmap.org/?mlat={lat:.6}&mlon={lon:.6}#map=17/{lat:.6}/{lon:.6}")
}

/// A place for the phone's own maps app (Android's `geo:` links).
pub fn geo_url(lat: f64, lon: f64) -> String {
    format!("geo:{lat:.6},{lon:.6}?q={lat:.6},{lon:.6}")
}

/// The place's page on BTC Map.
pub fn page_url(id: u64) -> String {
    format!("{SITE}/merchant/{id}")
}

/// A phone number as a `tel:` link: digits and a leading plus only.
pub fn tel_url(phone: &str) -> Option<String> {
    // Listings sometimes hold several numbers: the first one.
    let first = phone.split([';', ',', '/']).next().unwrap_or("");
    let digits: String = first.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() < 5 {
        return None;
    }
    Some(format!("tel:{}{digits}", if first.trim_start().starts_with('+') { "+" } else { "" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = include_str!("../tests/fixtures/btcmap-places.json");
    const PLACE: &str = include_str!("../tests/fixtures/btcmap-place.json");

    // 2026-12-04, when the fixtures were taken.
    const AT: u64 = 1_796_342_400;

    fn list() -> List {
        let mut l = List::default();
        l.apply(serde_json::from_str(LIST).unwrap());
        l
    }

    #[test]
    fn reads_the_servers_list_and_drops_deleted_places() {
        let changes: Vec<Change> = serde_json::from_str(LIST).unwrap();
        let deleted = changes.iter().filter(|c| c.deleted_at.is_some()).count();
        assert!(deleted > 0, "the fixture has deleted places in it");
        let l = list();
        assert_eq!(l.places.len(), changes.len() - deleted);
        assert!(l.places.windows(2).all(|w| w[0].id < w[1].id));
        // The newest change, whatever the length of its fraction of a second.
        let newest = changes.iter().filter_map(|c| c.updated_at.as_deref()).max_by_key(|s| stamp_key(s)).unwrap();
        assert_eq!(l.cursor, newest);
    }

    #[test]
    fn a_later_sync_changes_adds_and_removes() {
        let mut l = list();
        let n = l.places.len();
        let first = l.places[0].clone();
        let second = l.places[1].clone();
        let changes: Vec<Change> = serde_json::from_value(serde_json::json!([
            {"id": first.id, "lat": first.lat, "lon": first.lon, "icon": "local_cafe", "name": "Renamed", "updated_at": "2030-01-01T00:00:00.5Z"},
            {"id": second.id, "updated_at": "2030-01-01T00:00:00.25Z", "deleted_at": "2030-01-01T00:00:00Z"},
            {"id": 9_999_999, "lat": 51.05, "lon": -114.07, "icon": "restaurant", "name": " New place ", "verified_at": "2029-12-30", "updated_at": "2030-01-01T00:00:00.123Z"},
            {"id": 9_999_998, "lat": 512.0, "lon": 0.0, "name": "Nowhere", "updated_at": "2030-01-01T00:00:00Z"}
        ]))
        .unwrap();
        assert_eq!(l.apply(changes), 3);
        assert_eq!(l.places.len(), n);
        assert_eq!(l.get(first.id).unwrap().name, "Renamed");
        assert!(l.get(second.id).is_none());
        assert_eq!(l.get(9_999_999).unwrap().name, "New place");
        assert!(l.get(9_999_998).is_none());
        // ".5" is later than ".25" and ".123".
        assert_eq!(l.cursor, "2030-01-01T00:00:00.5Z");
        // The same answer again changes nothing that matters.
        let again = l.clone();
        l.apply(vec![]);
        assert_eq!(l, again);
    }

    #[test]
    fn stamps_sort_in_time_order() {
        assert!(stamp_key("2026-12-04T00:05:16.34Z") > stamp_key("2026-12-04T00:05:16.232Z"));
        assert!(stamp_key("2026-12-04T00:05:16.3Z") < stamp_key("2026-12-04T00:05:16.34Z"));
        assert!(stamp_key("2026-12-04T00:05:17Z") > stamp_key("2026-12-04T00:05:16.999Z"));
    }

    #[test]
    fn distances_and_directions() {
        // Calgary Tower to the Saddledome: about 1.3 km, to the south-east.
        let (m, b) = distance_and_bearing(51.0443, -114.0631, 51.0374, -114.0519);
        assert!((1050.0..1150.0).contains(&m), "{m}");
        assert!((120.0..140.0).contains(&b), "{b}");
        // Due north, one degree of latitude.
        let (m, b) = distance_and_bearing(0.0, 0.0, 1.0, 0.0);
        assert!((111_000.0..111_400.0).contains(&m), "{m}");
        assert!(b.abs() < 0.01);
        // Due west reads 270.
        let (_, b) = distance_and_bearing(51.0, -114.0, 51.0, -115.0);
        assert!((269.0..271.0).contains(&b), "{b}");
        // Across the date line is short, not round the world.
        let (m, _) = distance_and_bearing(0.0, 179.9, 0.0, -179.9);
        assert!(m < 23_000.0, "{m}");
    }

    #[test]
    fn near_is_closest_first_within_the_distance() {
        let l = list();
        let here = l.places[0].clone();
        let all = l.near(here.lat, here.lon, None, None, 5, AT);
        assert_eq!(all.total, l.places.len());
        assert_eq!(all.places.len(), 5);
        assert_eq!(all.places[0].id, here.id);
        assert_eq!(all.places[0].distance_m, 0);
        assert!(all.places.windows(2).all(|w| w[0].distance_m <= w[1].distance_m));
        assert_eq!(all.kinds.values().sum::<usize>(), l.places.len());

        let close = l.near(here.lat, here.lon, Some(5.0), None, 500, AT);
        assert!(close.total >= 1 && close.total < l.places.len());
        assert!(close.places.iter().all(|p| p.distance_m <= 5000));
        // Everything within 5 km by a plain check agrees with the quick box.
        let plain = l.places.iter().filter(|p| distance_and_bearing(here.lat, here.lon, p.lat, p.lon).0 <= 5000.0).count();
        assert_eq!(close.total, plain);

        let kind = Kind::of(&here.icon);
        let same = l.near(here.lat, here.lon, Some(5.0), Some(kind), 500, AT);
        assert!(same.places.iter().all(|p| p.kind == kind));
        assert_eq!(same.total, *close.kinds.get(&kind).unwrap());
        // The counts are for every kind, whichever one was asked for.
        assert_eq!(same.kinds, close.kinds);
    }

    #[test]
    fn kinds_from_icons() {
        assert_eq!(Kind::of("restaurant"), Kind::Food);
        assert_eq!(Kind::of("local_cafe"), Kind::Food);
        assert_eq!(Kind::of("local_grocery_store"), Kind::Groceries);
        assert_eq!(Kind::of("storefront"), Kind::Shops);
        assert_eq!(Kind::of("local_atm"), Kind::Atm);
        assert_eq!(Kind::of("hotel"), Kind::Stay);
        assert_eq!(Kind::of("content_cut"), Kind::Services);
        assert_eq!(Kind::of("question_mark"), Kind::Services);
        assert_eq!(Kind::of(""), Kind::Services);
    }

    #[test]
    fn freshness_is_a_year() {
        assert!(is_fresh(Some("2026-12-04"), AT));
        assert!(is_fresh(Some("2025-12-05"), AT));
        assert!(!is_fresh(Some("2025-12-02"), AT));
        assert!(!is_fresh(Some("2023-03-13"), AT));
        assert!(!is_fresh(None, AT));
        assert!(!is_fresh(Some("soon"), AT));
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(day_number("2026-12-04"), Some(AT as i64 / 86_400));
    }

    #[test]
    fn reads_a_place() {
        let d = details_from(PLACE.as_bytes(), AT).unwrap();
        assert_eq!(d.id, 31729);
        assert_eq!(d.name, "Shady Business Window Tinting");
        assert_eq!(d.kind, Kind::Services);
        assert_eq!(d.address.as_deref(), Some("116 Helton Court Florence 35630"));
        assert_eq!(d.hours.as_deref(), Some("Tu-Sa 08:00-17:00"));
        assert_eq!(d.website.as_deref(), Some("https://www.shadybiztint.com/"));
        assert_eq!(d.verified.as_deref(), Some("2025-12-04"));
        assert!(d.fresh);
        assert!(d.lightning && d.onchain && !d.contactless);
        assert_eq!(d.needs_app, None);
        assert_eq!(tel_url(d.phone.as_deref().unwrap()).as_deref(), Some("tel:+12563945927"));
    }

    #[test]
    fn a_listing_cant_open_anything_but_a_web_page() {
        let body = br#"{"id":1,"lat":1.0,"lon":2.0,"name":" ","website":"javascript:alert(1)","required_app_url":"intent://x","phone":"call me"}"#;
        let d = details_from(body, AT).unwrap();
        assert_eq!(d.name, "Unnamed place");
        assert_eq!(d.website, None);
        assert_eq!(d.needs_app, None);
        assert_eq!(tel_url(d.phone.as_deref().unwrap()), None);
        assert_eq!(tel_url("403 555 0142; 403 555 0199").as_deref(), Some("tel:4035550142"));
        assert!(details_from(br#"{"id":1,"name":"No position"}"#, AT).is_err());
    }

    #[test]
    fn unpacks_a_compressed_answer() {
        use std::io::Write;
        let mut packer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        packer.write_all(LIST.as_bytes()).unwrap();
        let packed = packer.finish().unwrap();
        assert!(packed.len() < LIST.len());
        assert_eq!(gunzip(&packed).unwrap(), LIST.as_bytes());
        assert!(gunzip(b"not gzip").is_err());
    }

    #[test]
    fn links() {
        assert_eq!(page_url(31729), "https://btcmap.org/merchant/31729");
        assert_eq!(map_url(51.0443, -114.0631), "https://www.openstreetmap.org/?mlat=51.044300&mlon=-114.063100#map=17/51.044300/-114.063100");
        assert_eq!(geo_url(51.0443, -114.0631), "geo:51.044300,-114.063100?q=51.044300,-114.063100");
    }

    /// Against the real server: `cargo test -p sessions-spend btcmap -- --ignored`.
    #[tokio::test]
    #[ignore = "talks to api.btcmap.org"]
    async fn live_list_and_place() {
        let http = client().unwrap();
        let mut l = List::default();
        let touched = sync(&http, API, &mut l).await.unwrap();
        assert!(touched > 10_000 && l.places.len() > 10_000, "{touched} {}", l.places.len());
        assert!(!l.cursor.is_empty());
        // Straight after, nothing (or next to nothing) has changed.
        let again = sync(&http, API, &mut l).await.unwrap();
        assert!(again < 500, "{again}");
        let d = details(&http, API, l.places[0].id).await.unwrap();
        assert_eq!(d.id, l.places[0].id);
    }
}

//! Zero-key Weather fetcher via Open-Meteo (with 15-minute cache).

use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::State as TauriState;

use crate::Shared;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherInfo {
    pub city: String,
    pub temperature_c: f64,
    pub temperature_f: f64,
    pub condition_code: i32,
    pub condition_label: String,
    pub wind_kmh: f64,
    pub is_day: bool,
    pub unit: String,
    pub fetched_at: i64,
}

struct WeatherCache {
    key: String,
    data: WeatherInfo,
}

static CACHE: LazyLock<Mutex<Option<WeatherCache>>> = LazyLock::new(|| Mutex::new(None));

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn wmo_label(code: i32) -> &'static str {
    match code {
        0 => "Clear",
        1 | 2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Fog",
        51..=57 => "Drizzle",
        61..=67 => "Rain",
        71..=77 | 85 | 86 => "Snow",
        80..=82 => "Showers",
        95..=99 => "Thunderstorm",
        _ => "Cloudy",
    }
}

#[derive(Deserialize)]
struct GeoResult {
    results: Option<Vec<GeoItem>>,
}

#[derive(Deserialize)]
struct GeoItem {
    name: String,
    latitude: f64,
    longitude: f64,
}

#[derive(Deserialize)]
struct IpGeoItem {
    city: Option<String>,
    latitude: Option<f64>,
    longitude: Option<f64>,
}

#[derive(Deserialize)]
struct ForecastResponse {
    current: Option<ForecastCurrent>,
}

#[derive(Deserialize)]
struct ForecastCurrent {
    temperature_2m: f64,
    weather_code: i32,
    wind_speed_10m: f64,
    is_day: i32,
}

#[tauri::command]
pub async fn weather_fetch(
    state: TauriState<'_, Shared>,
    force: Option<bool>,
) -> Result<Option<WeatherInfo>, String> {
    let cfg = state.settings.lock().unwrap().weather.clone();
    if !cfg.enabled {
        return Ok(None);
    }

    let city_query = cfg.city.trim().to_string();
    let cache_key = format!("{}|{}", city_query.to_lowercase(), cfg.unit);
    let now = now_secs();
    if !force.unwrap_or(false) {
        if let Some(c) = CACHE.lock().unwrap().as_ref() {
            if c.key == cache_key && (now - c.data.fetched_at) < 900 {
                return Ok(Some(c.data.clone()));
            }
        }
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .map_err(|e| e.to_string())?;

    let (city_name, lat, lon) = if !city_query.is_empty() {
        let resp: GeoResult = client
            .get("https://geocoding-api.open-meteo.com/v1/search")
            .query(&[("name", city_query.as_str()), ("count", "1")])
            .send()
            .await
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let item = resp
            .results
            .and_then(|v| v.into_iter().next())
            .ok_or_else(|| "City not found".to_string())?;
        (item.name, item.latitude, item.longitude)
    } else if cfg.auto_locate {
        let mut resolved: Option<(String, f64, f64)> = None;
        if let Ok(resp) = client.get("https://ipwho.is/").send().await {
            if let Ok(ip) = resp.json::<IpGeoItem>().await {
                if let (Some(la), Some(lo)) = (ip.latitude, ip.longitude) {
                    resolved = Some((ip.city.unwrap_or_else(|| "Local".into()), la, lo));
                }
            }
        }
        if resolved.is_none() {
            if let Ok(resp) = client.get("https://ipapi.co/json/").send().await {
                if let Ok(ip) = resp.json::<IpGeoItem>().await {
                    if let (Some(la), Some(lo)) = (ip.latitude, ip.longitude) {
                        resolved = Some((ip.city.unwrap_or_else(|| "Local".into()), la, lo));
                    }
                }
            }
        }
        if resolved.is_none() {
            if let Ok(resp) = client.get("https://get.geojs.io/v1/ip/geo.json").send().await {
                if let Ok(v) = resp.json::<serde_json::Value>().await {
                    if let (Some(la), Some(lo)) = (
                        v["latitude"].as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v["latitude"].as_f64()),
                        v["longitude"].as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v["longitude"].as_f64()),
                    ) {
                        let city = v["city"].as_str().unwrap_or("Local").to_string();
                        resolved = Some((city, la, lo));
                    }
                }
            }
        }
        match resolved {
            Some(loc) => loc,
            None => return Err("Could not auto-locate city. Enter a city in Settings → Weather.".into()),
        }
    } else {
        return Ok(None);
    };

    let forecast: ForecastResponse = client
        .get("https://api.open-meteo.com/v1/forecast")
        .query(&[
            ("latitude", lat.to_string()),
            ("longitude", lon.to_string()),
            (
                "current",
                "temperature_2m,weather_code,wind_speed_10m,is_day".to_string(),
            ),
        ])
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;

    let cur = forecast
        .current
        .ok_or_else(|| "Weather payload missing".to_string())?;
    let temp_c = cur.temperature_2m;
    let info = WeatherInfo {
        city: city_name,
        temperature_c: temp_c,
        temperature_f: (temp_c * 9.0 / 5.0) + 32.0,
        condition_code: cur.weather_code,
        condition_label: wmo_label(cur.weather_code).to_string(),
        wind_kmh: cur.wind_speed_10m,
        is_day: cur.is_day != 0,
        unit: cfg.unit,
        fetched_at: now,
    };

    *CACHE.lock().unwrap() = Some(WeatherCache {
        key: cache_key,
        data: info.clone(),
    });
    Ok(Some(info))
}

use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Debug, Serialize, FromRow)]
pub struct StoreLocation {
    pub id: i32,
    pub title: String,
    pub address: Option<String>,
    pub working_hours: Option<String>,
    pub assortment: Option<String>,
    pub latitude: f64,
    pub longitude: f64,
    pub distance_km: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct StoreLocationQuery {
    pub q: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct NearbyStoreLocationQuery {
    pub lat: f64,
    pub lng: f64,
}

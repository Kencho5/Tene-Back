use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum AltaPricingMode {
    Fixed,
    Margin,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct AltaSettings {
    pub is_enabled: bool,
    pub start_hour: i32,
    pub end_hour: i32,
    pub interval_hours: i32,
}

#[derive(Debug, Serialize, FromRow)]
pub struct AltaSyncRun {
    pub id: i32,
    pub is_manual: bool,
    pub status: String,
    pub created_count: i32,
    pub updated_count: i32,
    pub delisted_count: i32,
    pub errors: Vec<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize)]
pub struct AltaStatusResponse {
    pub is_configured: bool,
    pub is_running: bool,
    pub next_sync_at: Option<DateTime<Utc>>,
    pub settings: AltaSettings,
    pub runs: Vec<AltaSyncRun>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct AltaProduct {
    pub product_id: String,
    pub alta_item: i32,
    pub sku: String,
    pub mpn: Option<String>,
    pub name: String,
    pub brand_name: Option<String>,
    pub alta_price: Decimal,
    pub price: Decimal,
    pub quantity: i32,
    pub enabled: bool,
    pub is_listed: bool,
    pub pricing_mode: Option<AltaPricingMode>,
    pub pricing_value: Option<Decimal>,
    pub image_uuid: Option<Uuid>,
    pub image_extension: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AltaPricingRequest {
    pub pricing_mode: AltaPricingMode,
    pub pricing_value: Decimal,
    pub enabled: bool,
}

use crate::models::ProductSeoRequest;
use crate::models::user::UserRole;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;

fn deserialize_double_option<'de, T, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
pub struct ProductRequest {
    pub id: Option<String>,
    pub sku: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub price: Option<Decimal>,
    pub discount: Option<Decimal>,
    pub discounted_price: Option<Decimal>,
    pub quantity: Option<i32>,
    pub specifications: Option<serde_json::Value>,
    pub brand_id: Option<i32>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub cable_type_id: Option<Option<i32>>,
    pub warranty: Option<String>,
    pub enabled: Option<bool>,
    pub videos: Option<Vec<String>>,
    pub seo: Option<ProductSeoRequest>,
}

#[derive(Debug, Deserialize)]
pub struct ImageUploadRequest {
    pub color: Option<String>,
    pub is_primary: bool,
    pub content_type: String,
    pub quantity: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct ProductImageUrlRequest {
    pub images: Vec<ImageUploadRequest>,
}

#[derive(Debug, Serialize)]
pub struct ImageUploadUrl {
    pub image_uuid: Uuid,
    pub upload_url: String,
    pub public_url: String,
}

#[derive(Debug, Serialize)]
pub struct ProductImageUrlResponse {
    pub images: Vec<ImageUploadUrl>,
}

#[derive(Debug, Deserialize)]
pub struct ImageMetadataUpdate {
    pub color: Option<String>,
    pub is_primary: Option<bool>,
    pub quantity: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct UserRequest {
    pub email: Option<String>,
    pub name: Option<String>,
    pub role: Option<UserRole>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub delivery_price: Option<Option<Decimal>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct UserResponse {
    pub id: i32,
    pub email: String,
    pub name: String,
    pub role: UserRole,
    pub delivery_price: Option<Decimal>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UserQuery {
    pub id: Option<i32>,
    pub email: Option<String>,
    pub role: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct UserSearchResponse {
    pub users: Vec<UserResponse>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Brand {
    pub id: i32,
    pub name: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct BrandRequest {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct CableType {
    pub id: i32,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CableTypeRequest {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct CableVariant {
    pub id: i32,
    pub cable_type_id: i32,
    pub watts: i32,
    pub length_cm: i32,
    pub price: Decimal,
    pub warranty_months: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct CableVariantRequest {
    pub watts: i32,
    pub length_cm: i32,
    pub price: Decimal,
    pub warranty_months: i32,
}

#[derive(Debug, Deserialize)]
pub struct CableVariantUpdate {
    pub watts: Option<i32>,
    pub length_cm: Option<i32>,
    pub price: Option<Decimal>,
    pub warranty_months: Option<i32>,
}

#[derive(Debug, Serialize)]
pub struct CableTypeWithVariants {
    #[serde(flatten)]
    pub cable_type: CableType,
    pub variants: Vec<CableVariant>,
}

#[derive(Debug, Deserialize)]
pub struct OrderStatusUpdate {
    pub status: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OrderQuery {
    pub id: Option<i32>,
    pub search: Option<String>,
    pub user_id: Option<i32>,
    pub status: Option<String>,
    pub source: Option<crate::models::OrderSource>,
    pub created_by_user_id: Option<i32>,
    pub partner_id: Option<i32>,
    pub is_partner: Option<bool>,
    pub referrer_id: Option<i32>,
    pub payment_method: Option<String>,
    pub delivery_type: Option<String>,
    pub fulfillment_method: Option<String>,
    pub city: Option<String>,
    pub is_fina_cleared: Option<bool>,
    pub is_payment_received: Option<bool>,
    pub is_installment_sale: Option<bool>,
    pub is_product_exchange: Option<bool>,
    pub min_amount: Option<Decimal>,
    pub max_amount: Option<Decimal>,
    pub from_date: Option<chrono::DateTime<chrono::Utc>>,
    pub to_date: Option<chrono::DateTime<chrono::Utc>>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    #[serde(skip)]
    pub excluded_statuses: Vec<String>,
}

pub const SOLD_ON_SITE_ORDER_STATUS: &str = "sold_on_site";

pub const HOLIDAY_DELAY_ORDER_STATUS: &str = "holiday_delay";

pub const OPERATOR_HIDDEN_ORDER_STATUSES: [&str; 5] =
    ["created", "pending", "processing", "declined", "expired"];

pub const DEFAULT_HIDDEN_ORDER_STATUSES: [&str; 3] = ["declined", "expired", "refunded"];

#[derive(Debug, Serialize)]
pub struct OrderSearchResponse {
    pub orders: Vec<crate::models::OrderResponse>,
    pub total: i64,
    pub total_amount: i64,
    pub web_amount: i64,
    pub admin_amount: i64,
    pub web_count: i64,
    pub admin_count: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Serialize, FromRow)]
pub struct MostViewedProduct {
    pub product_id: String,
    pub product_name: String,
    pub views: i64,
}

#[derive(Debug, Serialize, FromRow)]
pub struct TrendingProduct {
    pub product_id: String,
    pub product_name: String,
    pub views: i64,
}

#[derive(Debug, Serialize, FromRow)]
pub struct UniqueViewersProduct {
    pub product_id: String,
    pub product_name: String,
    pub logged_in_viewers: i64,
    pub anonymous_views: i64,
    pub total_views: i64,
}

#[derive(Debug, Serialize, FromRow)]
pub struct ViewsByHour {
    pub hour: Decimal,
    pub views: i64,
}

#[derive(Debug, Serialize, FromRow)]
pub struct HighViewsLowSales {
    pub product_id: String,
    pub product_name: String,
    pub views: i64,
    pub sold: i64,
}

#[derive(Debug, Serialize, FromRow)]
pub struct ConversionRate {
    pub product_id: String,
    pub product_name: String,
    pub viewers: i64,
    pub purchases: i64,
    pub conversion_pct: Decimal,
}

#[derive(Debug, Serialize, FromRow)]
pub struct ViewsByDay {
    pub day: chrono::NaiveDate,
    pub views: i64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalyticsPeriod {
    Today,
    Yesterday,
    Last7Days,
    Last30Days,
}

#[derive(Debug, Deserialize)]
pub struct AnalyticsQuery {
    pub from_date: Option<DateTime<Utc>>,
    pub to_date: Option<DateTime<Utc>>,
    pub period: Option<AnalyticsPeriod>,
}

#[derive(Debug, Serialize)]
pub struct AnalyticsResponse {
    pub most_viewed: Vec<MostViewedProduct>,
    pub trending_this_week: Vec<TrendingProduct>,
    pub unique_viewers: Vec<UniqueViewersProduct>,
    pub views_by_hour: Vec<ViewsByHour>,
    pub views_by_day: Vec<ViewsByDay>,
    pub high_views_low_sales: Vec<HighViewsLowSales>,
    pub conversion_rates: Vec<ConversionRate>,
}

#[derive(Debug, Deserialize)]
pub struct TopProductsRequest {
    pub product_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct TopProductsQuery {
    pub limit: Option<i64>,
}

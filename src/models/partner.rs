use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::{
    CableConfig, CustomerInfo, OrderResponse, products::deserialize_string_vec,
};

pub const COMMISSION_EARNED_STATUSES: [&str; 2] = ["delivered", "finance_cleared"];

pub const COMMISSION_VOID_STATUSES: [&str; 5] = [
    "pending",
    "declined",
    "expired",
    "refunded",
    "partially_refunded",
];

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Partner {
    pub user_id: i32,
    pub company_name: String,
    pub website: Option<String>,
    pub phone_number: Option<String>,
    pub iban: Option<String>,
    pub discount_percent: Decimal,
    pub is_active: bool,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, sqlx::FromRow)]
pub struct PartnerBalance {
    pub order_count: i64,
    pub earned: i64,
    pub pending: i64,
    pub paid: i64,
    pub balance: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PartnerOverview {
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub partner: Partner,
    pub name: String,
    pub email: String,
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub balance: PartnerBalance,
}

#[derive(Debug, Deserialize)]
pub struct PartnerRequest {
    #[serde(default)]
    pub user_id: Option<i32>,
    pub company_name: String,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub phone_number: Option<String>,
    #[serde(default)]
    pub iban: Option<String>,
    pub discount_percent: Decimal,
    #[serde(default = "default_true")]
    pub is_active: bool,
    #[serde(default)]
    pub note: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct PartnerQuery {
    pub search: Option<String>,
    pub is_active: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct PartnerSearchResponse {
    pub partners: Vec<PartnerOverview>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PartnerPayout {
    pub id: i32,
    pub partner_id: i32,
    pub amount: i32,
    pub note: Option<String>,
    pub created_by_user_id: Option<i32>,
    pub created_by_name: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct PartnerPayoutRequest {
    #[serde(default)]
    pub amount: Option<Decimal>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PartnerOrderItemRequest {
    pub product_id: String,
    #[serde(default)]
    pub color: Option<String>,
    pub quantity: i32,
    #[serde(default)]
    pub cable_config: Option<CableConfig>,
    #[serde(default)]
    pub sale_price: Option<Decimal>,
}

#[derive(Debug, Deserialize)]
pub struct PartnerDeliveryRequest {
    pub delivery_type: String,
    pub delivery_time: String,
    #[serde(default)]
    pub city: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PartnerQuoteRequest {
    #[serde(flatten)]
    pub delivery: PartnerDeliveryRequest,
    pub items: Vec<PartnerOrderItemRequest>,
}

#[derive(Debug, Deserialize)]
pub struct PartnerOrderRequest {
    #[serde(flatten)]
    pub customer: CustomerInfo,
    #[serde(default)]
    pub email: Option<String>,
    pub phone_number: String,
    #[serde(default)]
    pub secondary_phone_number: Option<String>,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub details: Option<String>,
    #[serde(flatten)]
    pub delivery: PartnerDeliveryRequest,
    #[serde(default)]
    pub comment: Option<String>,
    #[serde(default)]
    pub external_order_id: Option<String>,
    pub items: Vec<PartnerOrderItemRequest>,
}

#[derive(Debug, Serialize)]
pub struct PartnerQuoteLine {
    pub product_id: String,
    pub product_name: String,
    pub color: Option<String>,
    pub quantity: i32,
    pub image: serde_json::Value,
    pub retail_price: Decimal,
    pub partner_price: Decimal,
    pub sale_price: Decimal,
    pub commission: Decimal,
}

#[derive(Debug, Serialize)]
pub struct PartnerQuoteResponse {
    pub lines: Vec<PartnerQuoteLine>,
    pub subtotal: Decimal,
    pub partner_subtotal: Decimal,
    pub delivery_price: Decimal,
    pub cash_on_delivery_fee: Decimal,
    pub total: Decimal,
    pub commission: Decimal,
}

#[derive(Debug, Deserialize)]
pub struct PartnerOrderQuery {
    pub search: Option<String>,
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct PartnerOrderSearchResponse {
    pub orders: Vec<OrderResponse>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Serialize)]
pub struct PartnerCreateOrderResponse {
    pub order_id: String,
    pub commission: Decimal,
    pub total: Decimal,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct PartnerApiKey {
    pub id: i32,
    pub partner_id: i32,
    pub name: String,
    pub key_prefix: String,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct PartnerApiKeyRequest {
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct PartnerApiKeyCreated {
    #[serde(flatten)]
    pub key: PartnerApiKey,
    pub secret: String,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PartnerFeedSort {
    Newest,
    PriceAsc,
    PriceDesc,
    Name,
}

#[derive(Debug, Default, Deserialize)]
pub struct PartnerFeedQuery {
    pub search: Option<String>,
    #[serde(default, deserialize_with = "deserialize_string_vec")]
    pub ids: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_string_vec")]
    pub category: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_string_vec")]
    pub brand: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_string_vec")]
    pub color: Vec<String>,
    pub price_from: Option<Decimal>,
    pub price_to: Option<Decimal>,
    pub in_stock: Option<bool>,
    pub on_sale: Option<bool>,
    pub sort_by: Option<PartnerFeedSort>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PartnerApiCategory {
    pub id: i32,
    pub parent_id: Option<i32>,
    pub name: String,
    pub slug: String,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PartnerApiBrand {
    pub id: i32,
    pub name: String,
}

#[derive(Debug, Clone, Default, sqlx::FromRow)]
pub struct PartnerPriceOverride {
    pub custom_discount_percent: Option<Decimal>,
    pub custom_price: Option<Decimal>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PartnerProductDiscount {
    pub product_id: String,
    pub product_name: String,
    pub sku: String,
    pub cable_type_id: Option<i32>,
    pub image_uuid: Option<Uuid>,
    pub image_extension: Option<String>,
    pub retail_price: Decimal,
    pub discount_percent: Option<Decimal>,
    pub discounted_price: Option<Decimal>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct PartnerProductDiscountRequest {
    #[serde(default)]
    pub discount_percent: Option<Decimal>,
    #[serde(default)]
    pub discounted_price: Option<Decimal>,
}

#[derive(Debug, Serialize)]
pub struct PartnerFeedVariant {
    pub color: Option<String>,
    pub stock: i32,
    pub images: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct PartnerFeedProduct {
    pub id: String,
    pub sku: String,
    pub name: String,
    pub description: Option<String>,
    pub brand: Option<String>,
    pub warranty: Option<String>,
    pub categories: Vec<String>,
    pub specifications: serde_json::Value,
    pub currency: &'static str,
    pub retail_price: Decimal,
    pub partner_price: Decimal,
    pub stock: i32,
    pub in_stock: bool,
    pub images: Vec<String>,
    pub variants: Vec<PartnerFeedVariant>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct PartnerFeedResponse {
    pub products: Vec<PartnerFeedProduct>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Serialize)]
pub struct PartnerApiOrderItem {
    pub product_id: Option<String>,
    pub sku: Option<String>,
    pub name: String,
    pub color: Option<String>,
    pub quantity: i32,
    pub sale_price: Decimal,
    pub partner_price: Option<Decimal>,
}

#[derive(Debug, Serialize)]
pub struct PartnerApiOrder {
    pub order_id: String,
    pub external_order_id: Option<String>,
    pub status: String,
    pub total: Decimal,
    pub delivery_price: Decimal,
    pub commission: Decimal,
    pub items: Vec<PartnerApiOrderItem>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct PartnerApiOrderSearchResponse {
    pub orders: Vec<PartnerApiOrder>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::{Category, CategoryFacetValue};

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Product {
    pub id: String,
    pub sku: String,
    pub name: String,
    pub description: Option<String>,
    pub price: Decimal,
    pub discount: Decimal,
    pub discounted_price: Option<Decimal>,
    pub quantity: i32,
    pub specifications: serde_json::Value,
    pub brand_id: Option<i32>,
    pub brand_name: Option<String>,
    pub cable_type_id: Option<i32>,
    pub warranty: Option<String>,
    #[serde(skip)]
    pub videos: serde_json::Value,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProductVideo {
    pub platform: VideoPlatform,
    pub url: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoPlatform {
    Youtube,
    Facebook,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ProductImage {
    pub product_id: String,
    pub image_uuid: Uuid,
    pub color: Option<String>,
    pub is_primary: bool,
    pub extension: String,
    pub quantity: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Faq {
    pub question: String,
    pub answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct ProductSeo {
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
    pub meta_keywords: Vec<String>,
    pub slug: Option<String>,
    pub search_terms: Vec<String>,
    pub faqs: serde_json::Value,
    pub og_image_uuid: Option<Uuid>,
    pub no_index: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProductSeoRequest {
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
    #[serde(default)]
    pub meta_keywords: Vec<String>,
    pub slug: Option<String>,
    #[serde(default)]
    pub search_terms: Vec<String>,
    #[serde(default)]
    pub faqs: Vec<Faq>,
    pub og_image_uuid: Option<Uuid>,
    #[serde(default)]
    pub no_index: bool,
}

#[derive(Debug, Serialize)]
pub struct ProductResponse {
    pub data: Product,
    pub images: Vec<ProductImage>,
    pub videos: Vec<ProductVideo>,
    pub categories: Vec<Category>,
    pub seo: Option<ProductSeo>,
}

impl ProductResponse {
    pub fn videos_from(product: &Product) -> Vec<ProductVideo> {
        serde_json::from_value(product.videos.clone()).unwrap_or_default()
    }
}

#[derive(Debug, Serialize)]
pub struct ProductSearchResponse {
    pub products: Vec<ProductResponse>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    PriceAsc,
    PriceDesc,
    ViewsDesc,
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SaleType {
    Discount,
    Coins,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProductQuery {
    pub id: Option<String>,
    pub query: Option<String>,
    pub price_from: Option<i32>,
    pub price_to: Option<i32>,
    pub brand: Option<i32>,
    #[serde(default, deserialize_with = "deserialize_string_vec")]
    pub color: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_sale_types")]
    pub sale_type: Vec<SaleType>,
    #[serde(default, deserialize_with = "deserialize_i32_vec")]
    pub parent_category_id: Vec<i32>,
    #[serde(default, deserialize_with = "deserialize_i32_vec")]
    pub child_category_id: Vec<i32>,
    #[serde(default, deserialize_with = "deserialize_i32_vec")]
    pub cable_type_id: Vec<i32>,
    pub sort_by: Option<SortBy>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub enabled: Option<bool>,
    pub in_stock: Option<bool>,
}

pub(super) fn deserialize_string_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s: Option<String> = Option::deserialize(deserializer)?;
    Ok(match s {
        Some(s) => s
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect(),
        None => Vec::new(),
    })
}

fn deserialize_sale_types<'de, D>(deserializer: D) -> Result<Vec<SaleType>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s: Option<String> = Option::deserialize(deserializer)?;
    Ok(match s {
        Some(s) => {
            let mut types = Vec::new();
            for part in s.split(',') {
                let part = part.trim();
                if part.is_empty() {
                    continue;
                }
                match part {
                    "discount" => types.push(SaleType::Discount),
                    "coins" => types.push(SaleType::Coins),
                    _ => {
                        return Err(serde::de::Error::custom(format!(
                            "unknown sale type: {}",
                            part
                        )));
                    }
                }
            }
            types
        }
        None => Vec::new(),
    })
}

fn deserialize_i32_vec<'de, D>(deserializer: D) -> Result<Vec<i32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s: Option<String> = Option::deserialize(deserializer)?;
    Ok(match s {
        Some(s) => s
            .split(',')
            .map(|x| x.trim())
            .filter(|x| !x.is_empty())
            .filter_map(|x| x.parse::<i32>().ok())
            .collect(),
        None => Vec::new(),
    })
}

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct FacetValue {
    pub value: String,
    pub count: i64,
}

#[derive(Debug, Serialize, Deserialize, sqlx::FromRow)]
pub struct BrandFacetValue {
    pub id: i32,
    pub name: String,
    pub count: i64,
}

#[derive(Debug, Serialize)]
pub struct ProductFacets {
    pub brands: Vec<BrandFacetValue>,
    pub colors: Vec<FacetValue>,
    pub categories: Vec<CategoryFacetValue>,
}

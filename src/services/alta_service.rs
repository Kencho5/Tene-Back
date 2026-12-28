use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use aws_sdk_s3 as s3;
use chrono::{DateTime, Days, FixedOffset, NaiveDate, TimeDelta, Utc};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use rust_decimal::Decimal;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::{Mutex, OwnedMutexGuard};
use uuid::Uuid;

use crate::{
    config::{AltaConfig, Environment},
    error::{AppError, Result},
    models::AltaSettings,
    queries::{
        admin_queries,
        alta_queries::{self, LinkedProduct, NewAltaImage, NewAltaProduct},
    },
    services::image_url_service::{
        delete_objects_by_prefix, delete_single_object, put_object_bytes,
    },
};

const BASE_URL: &str = "https://extra.alta.ge/xb2b/xb2bWS";
const SMARTPHONE_CATEGORY: &str = "Smartphone";
const STORE_CATEGORY_SLUG: &str = "mobiluri-telefonebi";
const COLOR_FIELD: &str = "ფერი";
const TBILISI_OFFSET_SECS: i32 = 4 * 60 * 60;
const POLL_INTERVAL: Duration = Duration::from_secs(60);
const RETRY_DELAY: TimeDelta = TimeDelta::minutes(15);
const DETAILS_MAX_AGE: TimeDelta = TimeDelta::hours(23);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const MIN_PRODUCTS_FOR_DROP_CHECK: usize = 10;

const COLOR_KEYWORDS: [(&str, &str); 28] = [
    ("შავი", "black"),
    ("თეთრი", "white"),
    ("ნაცრისფერი", "gray"),
    ("ვერცხლისფერი", "silver"),
    ("ოქროსფერი", "gold"),
    ("მუქი ლურჯი", "navy"),
    ("ლურჯი", "blue"),
    ("ცისფერი", "cyan"),
    ("მწვანე", "green"),
    ("იასამნისფერი", "purple"),
    ("იისფერი", "purple"),
    ("ვარდისფერი", "pink"),
    ("ფორთოხლისფერი", "orange"),
    ("ბორდოსფერი", "maroon"),
    ("burgundy", "maroon"),
    ("brown", "brown"),
    ("black", "black"),
    ("white", "white"),
    ("graphite", "gray"),
    ("grey", "gray"),
    ("gray", "gray"),
    ("silver", "silver"),
    ("gold", "gold"),
    ("green", "green"),
    ("blue", "blue"),
    ("purple", "purple"),
    ("violet", "purple"),
    ("lavander", "purple"),
];

pub struct AltaSync {
    db: PgPool,
    s3_client: s3::Client,
    s3_bucket: String,
    image_prefix: &'static str,
    http: reqwest::Client,
    config: AltaConfig,
    lock: Arc<Mutex<()>>,
}

#[derive(Default)]
struct SyncReport {
    created: i32,
    updated: i32,
    delisted: i32,
    errors: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    token: String,
}

#[derive(Debug, Deserialize)]
struct PriceList {
    items: Vec<AltaItem>,
}

#[derive(Debug, Deserialize)]
struct AltaItem {
    item: i32,
    item_model: String,
    brand: String,
    category: String,
    item_price_name: String,
    qty_text: String,
    price1: Decimal,
    currency: String,
}

#[derive(Debug, Deserialize)]
struct ItemDetails {
    #[serde(default)]
    images: Vec<String>,
    #[serde(default)]
    features: Vec<AltaFeature>,
}

#[derive(Debug, Deserialize)]
struct AltaFeature {
    field_name: String,
    field_value: String,
    group_name: String,
}

pub fn spawn(
    db: PgPool,
    s3_client: s3::Client,
    s3_bucket: String,
    environment: &Environment,
    config: Option<AltaConfig>,
) -> Option<Arc<AltaSync>> {
    let Some(config) = config else {
        tracing::info!("Alta credentials not set, Alta sync disabled");
        return None;
    };

    let sync = Arc::new(AltaSync {
        db,
        s3_client,
        s3_bucket,
        image_prefix: match environment {
            Environment::Staging => "products-staging",
            Environment::Main => "products-main",
        },
        http: reqwest::Client::new(),
        config,
        lock: Arc::new(Mutex::new(())),
    });

    let scheduled = sync.clone();
    tokio::spawn(async move {
        if let Err(e) = alta_queries::fail_interrupted_runs(&scheduled.db).await {
            tracing::error!("Alta run cleanup failed: {}", e);
        }
        loop {
            match scheduled.is_due().await {
                Ok(true) => {
                    if let Ok(guard) = scheduled.lock.clone().try_lock_owned() {
                        scheduled.run(false, guard).await;
                    }
                }
                Ok(false) => {}
                Err(e) => tracing::error!("Alta schedule check failed: {}", e),
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    });

    Some(sync)
}

pub fn start_manual(sync: &Arc<AltaSync>) -> bool {
    let Ok(guard) = sync.lock.clone().try_lock_owned() else {
        return false;
    };
    let sync = sync.clone();
    tokio::spawn(async move { sync.run(true, guard).await });
    true
}

fn tbilisi() -> FixedOffset {
    FixedOffset::east_opt(TBILISI_OFFSET_SECS).unwrap()
}

fn slots_on(date: NaiveDate, settings: &AltaSettings) -> impl Iterator<Item = DateTime<Utc>> {
    (settings.start_hour..=settings.end_hour)
        .step_by(settings.interval_hours.max(1) as usize)
        .filter_map(move |hour| date.and_hms_opt(hour as u32, 0, 0))
        .filter_map(|time| time.and_local_timezone(tbilisi()).single())
        .map(|time| time.to_utc())
}

fn latest_slot(now: DateTime<Utc>, settings: &AltaSettings) -> DateTime<Utc> {
    let today = now.with_timezone(&tbilisi()).date_naive();
    slots_on(today - Days::new(1), settings)
        .chain(slots_on(today, settings))
        .filter(|slot| *slot <= now)
        .last()
        .unwrap_or(now)
}

pub fn next_slot(now: DateTime<Utc>, settings: &AltaSettings) -> DateTime<Utc> {
    let today = now.with_timezone(&tbilisi()).date_naive();
    slots_on(today, settings)
        .chain(slots_on(today + Days::new(1), settings))
        .find(|slot| *slot > now)
        .unwrap_or(now)
}

impl AltaSync {
    pub fn is_running(&self) -> bool {
        self.lock.try_lock().is_err()
    }

    async fn is_due(&self) -> Result<bool> {
        let settings = alta_queries::get_settings(&self.db).await?;
        if !settings.is_enabled {
            return Ok(false);
        }
        let now = Utc::now();
        let slot = latest_slot(now, &settings);
        let succeeded = alta_queries::last_started_at(&self.db, "success").await?;
        if succeeded.is_some_and(|at| at >= slot) {
            return Ok(false);
        }
        let failed = alta_queries::last_started_at(&self.db, "failed").await?;
        Ok(failed.is_none_or(|at| at < slot || now - at >= RETRY_DELAY))
    }

    async fn run(&self, is_manual: bool, _guard: OwnedMutexGuard<()>) {
        let run_id = match alta_queries::start_run(&self.db, is_manual).await {
            Ok(id) => id,
            Err(e) => {
                tracing::error!("Alta sync could not start: {}", e);
                return;
            }
        };

        let mut report = SyncReport::default();
        let status = match self.sync(&mut report).await {
            Ok(()) => "success",
            Err(e) => {
                tracing::error!("Alta sync failed: {}", e);
                report.errors.push(e.to_string());
                "failed"
            }
        };
        tracing::info!(
            "Alta sync {}: {} created, {} updated, {} delisted, {} errors",
            status,
            report.created,
            report.updated,
            report.delisted,
            report.errors.len()
        );

        if let Err(e) = alta_queries::finish_run(
            &self.db,
            run_id,
            status,
            report.created,
            report.updated,
            report.delisted,
            &report.errors,
        )
        .await
        {
            tracing::error!("Alta run result could not be saved: {}", e);
        }
    }

    async fn sync(&self, report: &mut SyncReport) -> Result<()> {
        let category_id = alta_queries::find_category_id(&self.db, STORE_CATEGORY_SLUG)
            .await?
            .ok_or_else(|| {
                AppError::InternalError(format!("Category {STORE_CATEGORY_SLUG} not found"))
            })?;

        let token = self.fetch_token().await?;
        let list: PriceList = self.fetch(&token, "GetPriceList", 0).await?;
        let phones: Vec<AltaItem> = list
            .items
            .into_iter()
            .filter(|i| {
                i.category == SMARTPHONE_CATEGORY && i.currency == "GEL" && i.price1 > Decimal::ZERO
            })
            .collect();
        let linked = alta_queries::linked_products(&self.db).await?;
        ensure_plausible(&phones, &linked)?;

        let listed: Vec<i32> = phones.iter().map(|p| p.item).collect();
        report.delisted = alta_queries::delist_missing(&self.db, &listed).await?;

        let linked: HashMap<i32, LinkedProduct> =
            linked.into_iter().map(|p| (p.alta_item, p)).collect();

        for phone in &phones {
            let result = match linked.get(&phone.item) {
                None => self
                    .import(&token, phone, category_id)
                    .await
                    .map(|()| report.created += 1),
                Some(link) => self.update(&token, phone, link).await.map(|changed| {
                    if changed {
                        report.updated += 1;
                    }
                }),
            };
            if let Err(e) = result {
                tracing::error!("Alta item {} failed: {}", phone.item, e);
                report.errors.push(format!(
                    "{} ({}): {}",
                    product_name(&phone.item_price_name),
                    phone.item,
                    e
                ));
            }
        }
        Ok(())
    }

    async fn update(&self, token: &str, phone: &AltaItem, link: &LinkedProduct) -> Result<bool> {
        let Some(product_id) = link.product_id.as_deref() else {
            return Ok(false);
        };

        let mut changed = alta_queries::update_listing(
            &self.db,
            product_id,
            phone.mpn(),
            product_name(&phone.item_price_name),
            phone.price1,
            parse_quantity(&phone.qty_text),
        )
        .await?;

        if Utc::now() - link.details_checked_at < DETAILS_MAX_AGE {
            return Ok(changed);
        }
        let details: ItemDetails = self.fetch(token, "item_features", phone.item).await?;
        if !details.images.is_empty() && details.images != link.image_urls {
            changed |= self.refresh_images(product_id, &details.images).await?;
        }
        if !details.features.is_empty() {
            changed |= alta_queries::update_specifications(
                &self.db,
                product_id,
                &group_features(&details.features),
            )
            .await?;
        }
        Ok(changed)
    }

    async fn refresh_images(&self, product_id: &str, urls: &[String]) -> Result<bool> {
        if !alta_queries::has_original_images(&self.db, product_id).await? {
            alta_queries::set_image_urls(&self.db, product_id, urls).await?;
            return Ok(false);
        }

        let images = self.copy_images(product_id, urls).await?;
        let removed = alta_queries::replace_images(&self.db, product_id, urls, &images).await?;
        for (uuid, extension) in removed {
            let key = format!("{}/{}/{}.{}", self.image_prefix, product_id, uuid, extension);
            if let Err(e) = delete_single_object(&self.s3_client, &self.s3_bucket, &key).await {
                tracing::error!("Alta image cleanup failed for {}: {}", key, e);
            }
        }
        Ok(true)
    }

    async fn import(&self, token: &str, phone: &AltaItem, category_id: i32) -> Result<()> {
        let details: ItemDetails = self.fetch(token, "item_features", phone.item).await?;
        if details.images.is_empty() {
            return Err(AppError::InternalError("no images".to_string()));
        }

        let product_id = Uuid::new_v4().to_string();
        let result = self.store(phone, &details, &product_id, category_id).await;

        if result.is_err() {
            let prefix = format!("{}/{}/", self.image_prefix, product_id);
            if let Err(e) =
                delete_objects_by_prefix(&self.s3_client, &self.s3_bucket, &prefix).await
            {
                tracing::error!("Alta image cleanup failed for {}: {}", prefix, e);
            }
        }
        result
    }

    async fn store(
        &self,
        phone: &AltaItem,
        details: &ItemDetails,
        product_id: &str,
        category_id: i32,
    ) -> Result<()> {
        let brand_id = self.brand_id(&phone.brand).await?;
        let images = self.copy_images(product_id, &details.images).await?;
        let color = details
            .features
            .iter()
            .find(|f| f.field_name == COLOR_FIELD)
            .map(|f| normalize_color(&f.field_value));

        alta_queries::insert_product(
            &self.db,
            &NewAltaProduct {
                alta_item: phone.item,
                product_id,
                sku: &format!("ALTA-{}", phone.item),
                mpn: phone.mpn(),
                name: product_name(&phone.item_price_name),
                price: phone.price1,
                quantity: parse_quantity(&phone.qty_text),
                specifications: &group_features(&details.features),
                brand_id,
                category_id,
                color: color.as_deref(),
                image_urls: &details.images,
                images: &images,
            },
        )
        .await
    }

    async fn brand_id(&self, alta_brand: &str) -> Result<i32> {
        let name = alta_brand.trim_start_matches("(TP)_").trim();
        match alta_queries::find_brand_id(&self.db, name).await? {
            Some(id) => Ok(id),
            None => Ok(admin_queries::create_brand(&self.db, name).await?.id),
        }
    }

    async fn copy_images(&self, product_id: &str, urls: &[String]) -> Result<Vec<NewAltaImage>> {
        let mut images = Vec::with_capacity(urls.len());
        for url in urls {
            images.push(self.copy_image(product_id, url).await?);
        }
        Ok(images)
    }

    async fn copy_image(&self, product_id: &str, url: &str) -> Result<NewAltaImage> {
        let response = self
            .http
            .get(url)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(request_error)?;

        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let extension = match content_type.as_str() {
            "image/jpeg" | "image/jpg" => "jpg",
            "image/png" => "png",
            "image/webp" => "webp",
            other => {
                return Err(AppError::InternalError(format!(
                    "unsupported image type '{other}' at {url}"
                )));
            }
        };
        let bytes = response.bytes().await.map_err(request_error)?;

        let uuid = Uuid::new_v4();
        let key = format!("{}/{}/{}.{}", self.image_prefix, product_id, uuid, extension);
        put_object_bytes(
            &self.s3_client,
            &self.s3_bucket,
            &key,
            &content_type,
            "public, max-age=31536000, immutable",
            bytes.to_vec(),
        )
        .await
        .map_err(|e| AppError::InternalError(format!("S3 upload failed: {e}")))?;

        Ok(NewAltaImage { uuid, extension })
    }

    async fn fetch_token(&self) -> Result<String> {
        let request = self
            .http
            .post(format!("{BASE_URL}/getToken"))
            .header(AUTHORIZATION, &self.config.api_key)
            .json(&json!({ "user": self.config.user, "password": self.config.password }));
        let response: TokenResponse = send(request).await?;
        Ok(response.token)
    }

    async fn fetch<T: DeserializeOwned>(&self, token: &str, path: &str, item: i32) -> Result<T> {
        let request = self
            .http
            .get(format!("{BASE_URL}/{path}"))
            .bearer_auth(token)
            .json(&json!({ "item": item }));
        send(request).await
    }
}

impl AltaItem {
    fn mpn(&self) -> Option<&str> {
        let model = self.item_model.trim();
        (!model.is_empty() && model != self.item.to_string()).then_some(model)
    }
}

fn ensure_plausible(phones: &[AltaItem], linked: &[LinkedProduct]) -> Result<()> {
    if phones.is_empty() {
        return Err(AppError::InternalError(
            "Alta returned no smartphones".to_string(),
        ));
    }
    let received: HashSet<i32> = phones.iter().map(|p| p.item).collect();
    let current: Vec<&LinkedProduct> = linked.iter().filter(|p| p.is_listed).collect();
    let missing = current
        .iter()
        .filter(|p| !received.contains(&p.alta_item))
        .count();
    if current.len() >= MIN_PRODUCTS_FOR_DROP_CHECK && missing * 2 > current.len() {
        return Err(AppError::InternalError(format!(
            "Alta list is missing {missing} of {} products, nothing was changed",
            current.len()
        )));
    }
    Ok(())
}

async fn send<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T> {
    let body: Value = request
        .timeout(REQUEST_TIMEOUT)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(request_error)?
        .json()
        .await
        .map_err(request_error)?;

    if body["error_id"].as_i64().is_some_and(|id| id != 0) {
        return Err(AppError::InternalError(format!(
            "Alta error {}: {}",
            body["error_id"],
            body["error_desc"].as_str().unwrap_or_default()
        )));
    }
    Ok(serde_json::from_value(body)?)
}

fn request_error(e: reqwest::Error) -> AppError {
    AppError::InternalError(format!("Alta request failed: {e}"))
}

fn product_name(raw: &str) -> &str {
    raw.rsplit("/ ").next().unwrap_or(raw).trim()
}

fn parse_quantity(raw: &str) -> i32 {
    raw.chars()
        .filter(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

fn normalize_color(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    COLOR_KEYWORDS
        .iter()
        .find(|(keyword, _)| lower.contains(keyword))
        .map(|(_, color)| color.to_string())
        .unwrap_or_else(|| raw.trim().to_string())
}

fn group_features(features: &[AltaFeature]) -> Value {
    let mut groups = serde_json::Map::new();
    for feature in features {
        let entry =
            json!({ "name": feature.field_name.trim(), "value": feature.field_value.trim() });
        if let Value::Array(entries) = groups
            .entry(feature.group_name.trim())
            .or_insert_with(|| json!([]))
        {
            entries.push(entry);
        }
    }
    Value::Object(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(value: &str) -> DateTime<Utc> {
        value.parse().unwrap()
    }

    fn settings(start_hour: i32, end_hour: i32, interval_hours: i32) -> AltaSettings {
        AltaSettings {
            is_enabled: true,
            start_hour,
            end_hour,
            interval_hours,
        }
    }

    #[test]
    fn schedules_every_two_hours_inside_the_window() {
        let window = settings(7, 20, 2);
        let slots: Vec<String> = slots_on("2026-12-28".parse().unwrap(), &window)
            .map(|s| s.with_timezone(&tbilisi()).format("%H:%M").to_string())
            .collect();
        assert_eq!(
            slots,
            ["07:00", "09:00", "11:00", "13:00", "15:00", "17:00", "19:00"]
        );

        let morning = utc("2026-12-28T05:30:00Z");
        assert_eq!(latest_slot(morning, &window), utc("2026-12-28T05:00:00Z"));
        assert_eq!(next_slot(morning, &window), utc("2026-12-28T07:00:00Z"));

        let night = utc("2026-12-28T18:00:00Z");
        assert_eq!(latest_slot(night, &window), utc("2026-12-28T15:00:00Z"));
        assert_eq!(next_slot(night, &window), utc("2026-12-29T03:00:00Z"));

        let before_opening = utc("2026-12-28T02:59:00Z");
        assert_eq!(
            latest_slot(before_opening, &window),
            utc("2026-12-27T15:00:00Z")
        );
        assert_eq!(
            next_slot(before_opening, &window),
            utc("2026-12-28T03:00:00Z")
        );
    }

    #[test]
    fn supports_single_daily_slot() {
        let daily = settings(7, 7, 24);
        let now = utc("2026-12-28T03:00:00Z");
        assert_eq!(latest_slot(now, &daily), now);
        assert_eq!(next_slot(now, &daily), utc("2026-12-29T03:00:00Z"));
    }

    #[test]
    fn parses_alta_fields() {
        assert_eq!(
            product_name("Mobile and Smartphones/ Apple/ Apple iPhone 18 Pro 256GB Black E-sim/TP"),
            "Apple iPhone 18 Pro 256GB Black E-sim/TP"
        );
        assert_eq!(parse_quantity("10"), 10);
        assert_eq!(parse_quantity(""), 0);
        assert_eq!(normalize_color("მუქი ლურჯი"), "navy");
        assert_eq!(normalize_color("Midnight Black"), "black");
        assert_eq!(normalize_color("Glacier"), "Glacier");
    }
}

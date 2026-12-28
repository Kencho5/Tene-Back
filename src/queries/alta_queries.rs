use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    error::Result,
    models::{AltaPricingMode, AltaProduct, AltaSettings, AltaSyncRun},
};

const PRODUCT_COLUMNS: &str = r#"
    SELECT ap.product_id, ap.alta_item, p.sku, ap.mpn, p.name, b.name AS brand_name,
           ap.alta_price, p.price,
           COALESCE((SELECT MAX(quantity) FROM product_images WHERE product_id = p.id), 0) AS quantity,
           p.enabled, ap.is_listed, ap.pricing_mode, ap.pricing_value,
           img.image_uuid, img.extension AS image_extension
    FROM alta_products ap
    JOIN products p ON p.id = ap.product_id
    LEFT JOIN brands b ON b.id = p.brand_id
    LEFT JOIN LATERAL (
        SELECT image_uuid, extension FROM product_images
        WHERE product_id = p.id
        ORDER BY is_primary DESC, created_at ASC
        LIMIT 1
    ) img ON TRUE
"#;

pub struct NewAltaProduct<'a> {
    pub alta_item: i32,
    pub product_id: &'a str,
    pub sku: &'a str,
    pub mpn: Option<&'a str>,
    pub name: &'a str,
    pub price: Decimal,
    pub quantity: i32,
    pub specifications: &'a serde_json::Value,
    pub brand_id: i32,
    pub category_id: i32,
    pub color: Option<&'a str>,
    pub image_urls: &'a [String],
    pub images: &'a [NewAltaImage],
}

pub struct NewAltaImage {
    pub uuid: Uuid,
    pub extension: &'static str,
}

#[derive(FromRow)]
pub struct LinkedProduct {
    pub alta_item: i32,
    pub product_id: Option<String>,
    pub image_urls: Vec<String>,
    pub is_listed: bool,
    pub details_checked_at: DateTime<Utc>,
}

pub async fn get_settings(pool: &PgPool) -> Result<AltaSettings> {
    let settings = sqlx::query_as(
        "SELECT is_enabled, start_hour, end_hour, interval_hours FROM alta_settings",
    )
    .fetch_one(pool)
    .await?;
    Ok(settings)
}

pub async fn update_settings(pool: &PgPool, settings: &AltaSettings) -> Result<()> {
    sqlx::query(
        "UPDATE alta_settings
         SET is_enabled = $1, start_hour = $2, end_hour = $3, interval_hours = $4",
    )
    .bind(settings.is_enabled)
    .bind(settings.start_hour)
    .bind(settings.end_hour)
    .bind(settings.interval_hours)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_runs(pool: &PgPool, limit: i64) -> Result<Vec<AltaSyncRun>> {
    let runs = sqlx::query_as("SELECT * FROM alta_sync_runs ORDER BY started_at DESC LIMIT $1")
        .bind(limit)
        .fetch_all(pool)
        .await?;
    Ok(runs)
}

pub async fn last_started_at(pool: &PgPool, status: &str) -> Result<Option<DateTime<Utc>>> {
    let started_at =
        sqlx::query_scalar("SELECT MAX(started_at) FROM alta_sync_runs WHERE status = $1")
            .bind(status)
            .fetch_one(pool)
            .await?;
    Ok(started_at)
}

pub async fn start_run(pool: &PgPool, is_manual: bool) -> Result<i32> {
    let id = sqlx::query_scalar("INSERT INTO alta_sync_runs (is_manual) VALUES ($1) RETURNING id")
        .bind(is_manual)
        .fetch_one(pool)
        .await?;
    Ok(id)
}

pub async fn finish_run(
    pool: &PgPool,
    id: i32,
    status: &str,
    created: i32,
    updated: i32,
    delisted: i32,
    errors: &[String],
) -> Result<()> {
    sqlx::query(
        "UPDATE alta_sync_runs
         SET status = $2, created_count = $3, updated_count = $4, delisted_count = $5,
             errors = $6, finished_at = NOW()
         WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(created)
    .bind(updated)
    .bind(delisted)
    .bind(errors)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn fail_interrupted_runs(pool: &PgPool) -> Result<()> {
    sqlx::query(
        "UPDATE alta_sync_runs
         SET status = 'failed', errors = ARRAY['სერვერი გადაიტვირთა'], finished_at = NOW()
         WHERE status = 'running'",
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_products(pool: &PgPool) -> Result<Vec<AltaProduct>> {
    let products = sqlx::query_as(&format!(
        "{PRODUCT_COLUMNS} ORDER BY ap.created_at DESC, p.name ASC"
    ))
    .fetch_all(pool)
    .await?;
    Ok(products)
}

pub async fn find_product(pool: &PgPool, product_id: &str) -> Result<Option<AltaProduct>> {
    let product = sqlx::query_as(&format!("{PRODUCT_COLUMNS} WHERE ap.product_id = $1"))
        .bind(product_id)
        .fetch_optional(pool)
        .await?;
    Ok(product)
}

pub async fn linked_products(pool: &PgPool) -> Result<Vec<LinkedProduct>> {
    let products = sqlx::query_as(
        "SELECT alta_item, product_id, image_urls, is_listed, details_checked_at
         FROM alta_products",
    )
    .fetch_all(pool)
    .await?;
    Ok(products)
}

pub async fn find_category_id(pool: &PgPool, slug: &str) -> Result<Option<i32>> {
    let id = sqlx::query_scalar("SELECT id FROM categories WHERE slug = $1")
        .bind(slug)
        .fetch_optional(pool)
        .await?;
    Ok(id)
}

pub async fn find_brand_id(pool: &PgPool, name: &str) -> Result<Option<i32>> {
    let id = sqlx::query_scalar(
        "SELECT id FROM brands WHERE LOWER(name) = LOWER($1) ORDER BY id LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await?;
    Ok(id)
}

pub async fn insert_product(pool: &PgPool, product: &NewAltaProduct<'_>) -> Result<()> {
    let mut tx = pool.begin().await?;

    sqlx::query(
        "INSERT INTO products (id, sku, name, price, specifications, brand_id, enabled)
         VALUES ($1, $2, $3, $4, $5, $6, FALSE)",
    )
    .bind(product.product_id)
    .bind(product.sku)
    .bind(product.name)
    .bind(product.price)
    .bind(product.specifications)
    .bind(product.brand_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query("INSERT INTO product_categories (product_id, category_id) VALUES ($1, $2)")
        .bind(product.product_id)
        .bind(product.category_id)
        .execute(&mut *tx)
        .await?;

    insert_images(
        &mut tx,
        product.product_id,
        product.color,
        product.quantity,
        product.images,
    )
    .await?;

    let uuids: Vec<Uuid> = product.images.iter().map(|i| i.uuid).collect();
    sqlx::query(
        "INSERT INTO alta_products
            (alta_item, product_id, mpn, alta_name, alta_price, alta_specifications,
             image_urls, image_uuids)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(product.alta_item)
    .bind(product.product_id)
    .bind(product.mpn)
    .bind(product.name)
    .bind(product.price)
    .bind(product.specifications)
    .bind(product.image_urls)
    .bind(uuids)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

async fn insert_images(
    tx: &mut Transaction<'_, Postgres>,
    product_id: &str,
    color: Option<&str>,
    quantity: i32,
    images: &[NewAltaImage],
) -> Result<()> {
    for (index, image) in images.iter().enumerate() {
        sqlx::query(
            "INSERT INTO product_images
                (product_id, image_uuid, color, is_primary, extension, quantity, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, NOW() + make_interval(secs => $7::float8 / 1000))",
        )
        .bind(product_id)
        .bind(image.uuid)
        .bind(color)
        .bind(index == 0)
        .bind(image.extension)
        .bind(quantity)
        .bind(index as f64)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

pub async fn update_listing(
    pool: &PgPool,
    product_id: &str,
    mpn: Option<&str>,
    name: &str,
    alta_price: Decimal,
    quantity: i32,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let mut changed = 0;

    changed += sqlx::query(
        "UPDATE products p
         SET name = $2, updated_at = NOW()
         FROM alta_products ap
         WHERE p.id = $1 AND ap.product_id = p.id AND p.name = ap.alta_name AND p.name <> $2",
    )
    .bind(product_id)
    .bind(name)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    changed += sqlx::query(
        "UPDATE products p
         SET enabled = TRUE, updated_at = NOW()
         FROM alta_products ap
         WHERE p.id = $1 AND ap.product_id = p.id AND NOT ap.is_listed AND ap.enable_when_listed",
    )
    .bind(product_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    changed += sqlx::query(
        "UPDATE alta_products
         SET mpn = $2, alta_name = $3, alta_price = $4, is_listed = TRUE,
             enable_when_listed = FALSE
         WHERE product_id = $1
           AND (mpn, alta_name, alta_price, is_listed)
               IS DISTINCT FROM ($2::text, $3::text, $4::numeric, TRUE)",
    )
    .bind(product_id)
    .bind(mpn)
    .bind(name)
    .bind(alta_price)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    changed += apply_price(&mut tx, product_id).await?;

    changed += sqlx::query(
        "UPDATE product_images SET quantity = $2 WHERE product_id = $1 AND quantity <> $2",
    )
    .bind(product_id)
    .bind(quantity)
    .execute(&mut *tx)
    .await?
    .rows_affected();

    tx.commit().await?;
    Ok(changed > 0)
}

async fn apply_price(tx: &mut Transaction<'_, Postgres>, product_id: &str) -> Result<u64> {
    let result = sqlx::query(
        "UPDATE products p
         SET price = e.price,
             discount = CASE WHEN p.discounted_price < e.price
                 THEN ROUND((e.price - p.discounted_price) * 100 / e.price, 2) ELSE 0 END,
             discounted_price = CASE WHEN p.discounted_price < e.price
                 THEN p.discounted_price END,
             updated_at = NOW()
         FROM (
             SELECT product_id, CASE pricing_mode
                 WHEN 'fixed' THEN pricing_value
                 WHEN 'margin' THEN ROUND(alta_price * (1 + pricing_value / 100), 2)
                 ELSE alta_price END AS price
             FROM alta_products
             WHERE product_id = $1
             FOR UPDATE
         ) e
         WHERE p.id = e.product_id AND p.price <> e.price",
    )
    .bind(product_id)
    .execute(&mut **tx)
    .await?;
    Ok(result.rows_affected())
}

pub async fn update_specifications(
    pool: &PgPool,
    product_id: &str,
    specifications: &serde_json::Value,
) -> Result<bool> {
    let mut tx = pool.begin().await?;

    let result = sqlx::query(
        "UPDATE products p
         SET specifications = $2, updated_at = NOW()
         FROM alta_products ap
         WHERE p.id = $1 AND ap.product_id = p.id
           AND p.specifications = ap.alta_specifications AND p.specifications <> $2",
    )
    .bind(product_id)
    .bind(specifications)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE alta_products SET alta_specifications = $2, details_checked_at = NOW()
         WHERE product_id = $1",
    )
    .bind(product_id)
    .bind(specifications)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(result.rows_affected() > 0)
}

pub async fn has_original_images(pool: &PgPool, product_id: &str) -> Result<bool> {
    let is_original = sqlx::query_scalar(
        "SELECT (SELECT array_agg(image_uuid ORDER BY image_uuid)
                 FROM product_images WHERE product_id = $1)
              = (SELECT array_agg(u ORDER BY u) FROM unnest(ap.image_uuids) u)
         FROM alta_products ap
         WHERE ap.product_id = $1",
    )
    .bind(product_id)
    .fetch_optional(pool)
    .await?
    .flatten()
    .unwrap_or(false);
    Ok(is_original)
}

pub async fn set_image_urls(pool: &PgPool, product_id: &str, urls: &[String]) -> Result<()> {
    sqlx::query("UPDATE alta_products SET image_urls = $2 WHERE product_id = $1")
        .bind(product_id)
        .bind(urls)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn replace_images(
    pool: &PgPool,
    product_id: &str,
    urls: &[String],
    images: &[NewAltaImage],
) -> Result<Vec<(Uuid, String)>> {
    let mut tx = pool.begin().await?;

    let (color, quantity): (Option<String>, i32) = sqlx::query_as(
        "SELECT color, quantity FROM product_images
         WHERE product_id = $1 ORDER BY is_primary DESC, created_at ASC LIMIT 1",
    )
    .bind(product_id)
    .fetch_one(&mut *tx)
    .await?;

    let removed = sqlx::query_as(
        "DELETE FROM product_images WHERE product_id = $1 RETURNING image_uuid, extension",
    )
    .bind(product_id)
    .fetch_all(&mut *tx)
    .await?;

    insert_images(&mut tx, product_id, color.as_deref(), quantity, images).await?;

    let uuids: Vec<Uuid> = images.iter().map(|i| i.uuid).collect();
    sqlx::query("UPDATE alta_products SET image_urls = $2, image_uuids = $3 WHERE product_id = $1")
        .bind(product_id)
        .bind(urls)
        .bind(uuids)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(removed)
}

pub async fn delist_missing(pool: &PgPool, listed_items: &[i32]) -> Result<i32> {
    let mut tx = pool.begin().await?;

    let product_ids: Vec<String> = sqlx::query_scalar(
        "UPDATE alta_products ap
         SET is_listed = FALSE, enable_when_listed = p.enabled
         FROM products p
         WHERE p.id = ap.product_id AND ap.is_listed AND NOT (ap.alta_item = ANY($1))
         RETURNING p.id",
    )
    .bind(listed_items)
    .fetch_all(&mut *tx)
    .await?;

    sqlx::query("UPDATE products SET enabled = FALSE, updated_at = NOW() WHERE id = ANY($1)")
        .bind(&product_ids)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "UPDATE product_images SET quantity = 0 WHERE product_id = ANY($1) AND quantity <> 0",
    )
    .bind(&product_ids)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(product_ids.len() as i32)
}

pub async fn set_pricing(
    pool: &PgPool,
    product_id: &str,
    mode: AltaPricingMode,
    value: Decimal,
    enabled: Option<bool>,
) -> Result<()> {
    let mut tx = pool.begin().await?;

    sqlx::query(
        "UPDATE alta_products SET pricing_mode = $2, pricing_value = $3 WHERE product_id = $1",
    )
    .bind(product_id)
    .bind(mode)
    .bind(value)
    .execute(&mut *tx)
    .await?;

    apply_price(&mut tx, product_id).await?;

    if let Some(enabled) = enabled {
        sqlx::query(
            "UPDATE products SET enabled = $2, updated_at = NOW() WHERE id = $1 AND enabled <> $2",
        )
        .bind(product_id)
        .bind(enabled)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(())
}

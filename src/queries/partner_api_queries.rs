use sqlx::{PgPool, Postgres, QueryBuilder};

use crate::{
    error::{AppError, Result},
    models::{
        Partner, PartnerApiBrand, PartnerApiCategory, PartnerApiKey, PartnerFeedQuery,
        PartnerFeedSort, PartnerPriceOverride, Product,
    },
    queries::{partner_queries::RETAIL_PRICE_SQL, products_queries::escape_like},
};

const MAX_ACTIVE_KEYS: i64 = 10;

const KEY_COLUMNS: &str =
    "id, partner_id, name, key_prefix, last_used_at, revoked_at, created_at";

#[derive(sqlx::FromRow)]
pub struct FeedRow {
    #[sqlx(flatten)]
    pub product: Product,
    #[sqlx(flatten)]
    pub price_override: PartnerPriceOverride,
    pub categories: Vec<String>,
    pub total_count: i64,
}

pub async fn list_api_keys(pool: &PgPool, partner_id: i32) -> Result<Vec<PartnerApiKey>> {
    let keys = sqlx::query_as::<_, PartnerApiKey>(&format!(
        "SELECT {KEY_COLUMNS} FROM partner_api_keys
         WHERE partner_id = $1
         ORDER BY revoked_at IS NOT NULL, created_at DESC"
    ))
    .bind(partner_id)
    .fetch_all(pool)
    .await?;

    Ok(keys)
}

pub async fn create_api_key(
    pool: &PgPool,
    partner_id: i32,
    name: &str,
    key_prefix: &str,
    key_hash: &str,
) -> Result<PartnerApiKey> {
    let mut tx = pool.begin().await?;

    sqlx::query("SELECT 1 FROM partners WHERE user_id = $1 FOR UPDATE")
        .bind(partner_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("პარტნიორი ვერ მოიძებნა".to_string()))?;

    let active: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM partner_api_keys WHERE partner_id = $1 AND revoked_at IS NULL",
    )
    .bind(partner_id)
    .fetch_one(&mut *tx)
    .await?;

    if active >= MAX_ACTIVE_KEYS {
        return Err(AppError::BadRequest(format!(
            "მაქსიმუმ {MAX_ACTIVE_KEYS} აქტიური გასაღებია დაშვებული"
        )));
    }

    let key = sqlx::query_as::<_, PartnerApiKey>(&format!(
        "INSERT INTO partner_api_keys (partner_id, name, key_prefix, key_hash)
         VALUES ($1, $2, $3, $4)
         RETURNING {KEY_COLUMNS}"
    ))
    .bind(partner_id)
    .bind(name)
    .bind(key_prefix)
    .bind(key_hash)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(key)
}

pub async fn revoke_api_key(pool: &PgPool, partner_id: i32, key_id: i32) -> Result<u64> {
    let result = sqlx::query(
        "UPDATE partner_api_keys SET revoked_at = NOW()
         WHERE id = $1 AND partner_id = $2 AND revoked_at IS NULL",
    )
    .bind(key_id)
    .bind(partner_id)
    .execute(pool)
    .await?;

    Ok(result.rows_affected())
}

pub async fn find_partner_by_key_hash(pool: &PgPool, key_hash: &str) -> Result<Option<Partner>> {
    let partner = sqlx::query_as::<_, Partner>(
        "WITH k AS (
             UPDATE partner_api_keys SET last_used_at = NOW()
             WHERE key_hash = $1 AND revoked_at IS NULL
             RETURNING partner_id
         )
         SELECT p.* FROM partners p JOIN k ON k.partner_id = p.user_id",
    )
    .bind(key_hash)
    .fetch_optional(pool)
    .await?;

    Ok(partner)
}

pub async fn list_categories(pool: &PgPool) -> Result<Vec<PartnerApiCategory>> {
    let categories = sqlx::query_as::<_, PartnerApiCategory>(
        "SELECT id, parent_id, name, slug FROM categories
         WHERE enabled
         ORDER BY parent_id NULLS FIRST, display_order, name",
    )
    .fetch_all(pool)
    .await?;

    Ok(categories)
}

pub async fn list_brands(pool: &PgPool) -> Result<Vec<PartnerApiBrand>> {
    let brands = sqlx::query_as::<_, PartnerApiBrand>(
        "SELECT b.id, b.name FROM brands b
         WHERE EXISTS (
             SELECT 1 FROM products p
             WHERE p.brand_id = b.id AND p.enabled AND p.cable_type_id IS NULL
         )
         ORDER BY b.name",
    )
    .fetch_all(pool)
    .await?;

    Ok(brands)
}

pub async fn feed_products(
    pool: &PgPool,
    partner_id: i32,
    params: &PartnerFeedQuery,
    page: Option<(i64, i64)>,
) -> Result<Vec<FeedRow>> {
    let search = params
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut builder = QueryBuilder::<Postgres>::new(
        "SELECT p.*, b.name AS brand_name, COUNT(*) OVER() AS total_count,
            d.discount_percent AS custom_discount_percent, d.discounted_price AS custom_price,
            COALESCE((
                SELECT array_agg(c.name ORDER BY c.display_order, c.name)
                FROM product_categories pc
                JOIN categories c ON c.id = pc.category_id
                WHERE pc.product_id = p.id AND c.enabled
            ), '{}') AS categories
         FROM products p
         LEFT JOIN brands b ON b.id = p.brand_id
         LEFT JOIN partner_product_discounts d ON d.product_id = p.id AND d.partner_id = ",
    );
    builder.push_bind(partner_id);
    builder.push(" WHERE p.enabled AND p.cable_type_id IS NULL");

    if !params.ids.is_empty() {
        builder.push(" AND (p.id = ANY(");
        builder.push_bind(&params.ids);
        builder.push(") OR p.sku = ANY(");
        builder.push_bind(&params.ids);
        builder.push("))");
    }

    if let Some(search) = search {
        let pattern = format!("%{}%", escape_like(search));
        builder.push(" AND (p.name ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR p.description ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR p.sku ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR b.name ILIKE ");
        builder.push_bind(pattern);
        builder.push(" OR p.name % ");
        builder.push_bind(search);
        builder.push(")");
    }

    if !params.category.is_empty() {
        builder.push(
            " AND EXISTS (
                SELECT 1 FROM product_categories pc
                WHERE pc.product_id = p.id AND pc.category_id IN (
                    WITH RECURSIVE ct(id) AS (
                        SELECT id FROM categories WHERE id::TEXT = ANY(",
        );
        builder.push_bind(&params.category);
        builder.push(") OR slug = ANY(");
        builder.push_bind(&params.category);
        builder.push(
            ")
                        UNION
                        SELECT c.id FROM categories c JOIN ct ON c.parent_id = ct.id
                    )
                    SELECT id FROM ct
                )
            )",
        );
    }

    if !params.brand.is_empty() {
        let names: Vec<String> = params.brand.iter().map(|b| b.to_lowercase()).collect();
        builder.push(" AND (b.id::TEXT = ANY(");
        builder.push_bind(&params.brand);
        builder.push(") OR LOWER(b.name) = ANY(");
        builder.push_bind(names);
        builder.push("))");
    }

    if !params.color.is_empty() {
        builder.push(
            " AND EXISTS (
                SELECT 1 FROM product_images pi
                WHERE pi.product_id = p.id AND pi.color = ANY(",
        );
        builder.push_bind(&params.color);
        builder.push("))");
    }

    if let Some(price_from) = params.price_from {
        builder.push(format!(" AND {RETAIL_PRICE_SQL} >= "));
        builder.push_bind(price_from);
    }
    if let Some(price_to) = params.price_to {
        builder.push(format!(" AND {RETAIL_PRICE_SQL} <= "));
        builder.push_bind(price_to);
    }

    match params.in_stock {
        Some(true) => {
            builder.push(" AND p.quantity > 0");
        }
        Some(false) => {
            builder.push(" AND p.quantity <= 0");
        }
        None => {}
    }

    match params.on_sale {
        Some(true) => {
            builder.push(" AND p.discounted_price < p.price");
        }
        Some(false) => {
            builder.push(" AND (p.discounted_price < p.price) IS NOT TRUE");
        }
        None => {}
    }

    builder.push(" ORDER BY ");
    match (params.sort_by, search) {
        (Some(PartnerFeedSort::Newest), _) => {
            builder.push("p.created_at DESC, ");
        }
        (Some(PartnerFeedSort::PriceAsc), _) => {
            builder.push(format!("{RETAIL_PRICE_SQL}, "));
        }
        (Some(PartnerFeedSort::PriceDesc), _) => {
            builder.push(format!("{RETAIL_PRICE_SQL} DESC, "));
        }
        (Some(PartnerFeedSort::Name), _) => {
            builder.push("p.name, ");
        }
        (None, Some(search)) => {
            builder.push("similarity(p.name, ");
            builder.push_bind(search);
            builder.push(") DESC, ");
        }
        (None, None) => {
            builder.push("p.created_at, ");
        }
    }
    builder.push("p.id");

    if let Some((limit, offset)) = page {
        builder.push(" LIMIT ");
        builder.push_bind(limit);
        builder.push(" OFFSET ");
        builder.push_bind(offset);
    }

    Ok(builder.build_query_as::<FeedRow>().fetch_all(pool).await?)
}

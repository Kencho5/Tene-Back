use sqlx::{PgPool, Postgres, QueryBuilder};

use crate::{
    error::{AppError, Result},
    models::{Partner, PartnerApiKey, PartnerFeedQuery, Product},
};

const MAX_ACTIVE_KEYS: i64 = 10;

const KEY_COLUMNS: &str =
    "id, partner_id, name, key_prefix, last_used_at, revoked_at, created_at";

#[derive(sqlx::FromRow)]
pub struct FeedRow {
    #[sqlx(flatten)]
    pub product: Product,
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

pub async fn feed_products(
    pool: &PgPool,
    params: &PartnerFeedQuery,
    product_id: Option<&str>,
    page: Option<(i64, i64)>,
) -> Result<Vec<FeedRow>> {
    let mut builder = QueryBuilder::<Postgres>::new(
        "SELECT p.*, b.name AS brand_name, COUNT(*) OVER() AS total_count,
            COALESCE((
                SELECT array_agg(c.name ORDER BY c.display_order, c.name)
                FROM product_categories pc
                JOIN categories c ON c.id = pc.category_id
                WHERE pc.product_id = p.id AND c.enabled
            ), '{}') AS categories
         FROM products p
         LEFT JOIN brands b ON b.id = p.brand_id
         WHERE p.enabled AND p.cable_type_id IS NULL",
    );

    if let Some(id) = product_id {
        builder.push(" AND (p.id = ");
        builder.push_bind(id.to_string());
        builder.push(" OR p.sku = ");
        builder.push_bind(id.to_string());
        builder.push(")");
    }

    if params.in_stock == Some(true) {
        builder.push(" AND p.quantity > 0");
    }

    builder.push(" ORDER BY p.created_at, p.id");

    if let Some((limit, offset)) = page {
        builder.push(" LIMIT ");
        builder.push_bind(limit);
        builder.push(" OFFSET ");
        builder.push_bind(offset);
    }

    Ok(builder.build_query_as::<FeedRow>().fetch_all(pool).await?)
}

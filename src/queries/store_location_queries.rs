use sqlx::PgPool;

use crate::{error::Result, models::StoreLocation};

const SEARCH_LIMIT: i64 = 50;
const NEARBY_LIMIT: i64 = 20;

pub async fn search(pool: &PgPool, patterns: &[String]) -> Result<Vec<StoreLocation>> {
    let locations = sqlx::query_as::<_, StoreLocation>(
        "SELECT id, title, address, working_hours, assortment, latitude, longitude,
                NULL::float8 AS distance_km
         FROM store_locations
         WHERE search_text LIKE ALL($1::text[])
         ORDER BY address NULLS LAST, title
         LIMIT $2",
    )
    .bind(patterns)
    .bind(SEARCH_LIMIT)
    .fetch_all(pool)
    .await?;

    Ok(locations)
}

pub async fn nearby(pool: &PgPool, lat: f64, lng: f64) -> Result<Vec<StoreLocation>> {
    let locations = sqlx::query_as::<_, StoreLocation>(
        "SELECT id, title, address, working_hours, assortment, latitude, longitude, distance_km
         FROM (
             SELECT *,
                    6371 * 2 * asin(sqrt(
                        power(sin(radians(latitude - $1) / 2), 2)
                        + cos(radians($1)) * cos(radians(latitude))
                          * power(sin(radians(longitude - $2) / 2), 2)
                    )) AS distance_km
             FROM store_locations
         ) s
         ORDER BY distance_km
         LIMIT $3",
    )
    .bind(lat)
    .bind(lng)
    .bind(NEARBY_LIMIT)
    .fetch_all(pool)
    .await?;

    Ok(locations)
}

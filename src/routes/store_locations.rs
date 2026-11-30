use axum::{
    Json,
    extract::{Query, State},
};

use crate::{
    AppState,
    error::{AppError, Result},
    models::{NearbyStoreLocationQuery, StoreLocation, StoreLocationQuery},
    queries::store_location_queries,
};

pub async fn nearby_store_locations(
    State(state): State<AppState>,
    Query(params): Query<NearbyStoreLocationQuery>,
) -> Result<Json<Vec<StoreLocation>>> {
    if !(-90.0..=90.0).contains(&params.lat) || !(-180.0..=180.0).contains(&params.lng) {
        return Err(AppError::BadRequest("არასწორი კოორდინატები".to_string()));
    }

    let locations = store_location_queries::nearby(&state.db, params.lat, params.lng).await?;
    Ok(Json(locations))
}

pub async fn search_store_locations(
    State(state): State<AppState>,
    Query(params): Query<StoreLocationQuery>,
) -> Result<Json<Vec<StoreLocation>>> {
    let patterns = search_patterns(params.q.as_deref().unwrap_or(""));
    if patterns.is_empty() {
        return Ok(Json(Vec::new()));
    }

    let locations = store_location_queries::search(&state.db, &patterns).await?;
    Ok(Json(locations))
}

fn search_patterns(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split_whitespace()
        .map(|word| {
            let escaped = word
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            format!("%{}%", escaped)
        })
        .collect()
}

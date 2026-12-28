use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::Utc;
use rust_decimal::Decimal;

use crate::{
    AppState,
    error::{AppError, Result},
    models::{
        AltaPricingMode, AltaPricingRequest, AltaProduct, AltaSettings, AltaStatusResponse,
    },
    queries::alta_queries,
    services::alta_service,
};

const RUNS_LIMIT: i64 = 20;
const MAX_VALUE: i64 = 99_999;

async fn load_status(state: &AppState) -> Result<AltaStatusResponse> {
    let settings = alta_queries::get_settings(&state.db).await?;
    let next_sync_at = (state.alta.is_some() && settings.is_enabled)
        .then(|| alta_service::next_slot(Utc::now(), &settings));

    Ok(AltaStatusResponse {
        is_configured: state.alta.is_some(),
        is_running: state.alta.as_ref().is_some_and(|sync| sync.is_running()),
        next_sync_at,
        runs: alta_queries::list_runs(&state.db, RUNS_LIMIT).await?,
        settings,
    })
}

pub async fn get_status(State(state): State<AppState>) -> Result<Json<AltaStatusResponse>> {
    Ok(Json(load_status(&state).await?))
}

pub async fn update_settings(
    State(state): State<AppState>,
    Json(payload): Json<AltaSettings>,
) -> Result<Json<AltaStatusResponse>> {
    let hours = 0..=23;
    if !hours.contains(&payload.start_hour)
        || !hours.contains(&payload.end_hour)
        || payload.start_hour > payload.end_hour
    {
        return Err(AppError::BadRequest("არასწორი დროის შუალედი".to_string()));
    }
    if !(1..=24).contains(&payload.interval_hours) {
        return Err(AppError::BadRequest(
            "ინტერვალი უნდა იყოს 1-დან 24 საათამდე".to_string(),
        ));
    }

    alta_queries::update_settings(&state.db, &payload).await?;
    Ok(Json(load_status(&state).await?))
}

pub async fn start_sync(State(state): State<AppState>) -> Result<StatusCode> {
    let sync = state
        .alta
        .as_ref()
        .ok_or_else(|| AppError::BadRequest("Alta-ს მონაცემები არ არის მითითებული".to_string()))?;
    if !alta_service::start_manual(sync) {
        return Err(AppError::Conflict(
            "სინქრონიზაცია უკვე მიმდინარეობს".to_string(),
        ));
    }
    Ok(StatusCode::ACCEPTED)
}

pub async fn list_products(State(state): State<AppState>) -> Result<Json<Vec<AltaProduct>>> {
    Ok(Json(alta_queries::list_products(&state.db).await?))
}

pub async fn update_pricing(
    State(state): State<AppState>,
    Path(product_id): Path<String>,
    Json(payload): Json<AltaPricingRequest>,
) -> Result<Json<AltaProduct>> {
    let not_found = || AppError::NotFound("პროდუქტი ვერ მოიძებნა".to_string());
    let product = alta_queries::find_product(&state.db, &product_id)
        .await?
        .ok_or_else(not_found)?;

    let value = payload.pricing_value.round_dp(2);
    let is_valid = match payload.pricing_mode {
        AltaPricingMode::Fixed => value > Decimal::ZERO && value <= Decimal::from(MAX_VALUE),
        AltaPricingMode::Margin => value >= Decimal::ZERO && value <= Decimal::ONE_THOUSAND,
    };
    if !is_valid {
        return Err(AppError::BadRequest("არასწორი ფასი ან მარჟა".to_string()));
    }
    if payload.enabled && !product.is_listed {
        return Err(AppError::BadRequest(
            "პროდუქტი Alta-ს კატალოგში აღარ არის".to_string(),
        ));
    }

    alta_queries::set_pricing(
        &state.db,
        &product_id,
        payload.pricing_mode,
        value,
        Some(payload.enabled),
    )
    .await?;

    let updated = alta_queries::find_product(&state.db, &product_id)
        .await?
        .ok_or_else(not_found)?;
    Ok(Json(updated))
}

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::IntoResponse,
};

use crate::{
    AppState,
    error::{AppError, Result},
    models::{
        Order, Partner, PartnerApiBrand, PartnerApiCategory, PartnerApiOrder,
        PartnerApiOrderSearchResponse, PartnerFeedProduct, PartnerFeedQuery, PartnerFeedResponse,
        PartnerOrderQuery, PartnerOrderRequest, PartnerQuoteRequest, PartnerQuoteResponse,
    },
    queries::{partner_api_queries, partner_queries},
    services::{partner_api_service, partner_service},
    utils::extractors::PartnerApiAuth,
};

fn order_not_found() -> AppError {
    AppError::NotFound("შეკვეთა ვერ მოიძებნა".to_string())
}

async fn single_order(state: &AppState, order: Order) -> Result<PartnerApiOrder> {
    partner_api_service::to_api_orders(state, vec![order])
        .await?
        .pop()
        .ok_or_else(order_not_found)
}

async fn existing_external_order(
    state: &AppState,
    partner: &Partner,
    external_order_id: Option<&str>,
) -> Result<Option<Order>> {
    match external_order_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(external_id) => {
            partner_queries::find_by_external_order_id(&state.db, partner.user_id, external_id)
                .await
        }
        None => Ok(None),
    }
}

pub async fn list_products(
    State(state): State<AppState>,
    PartnerApiAuth(partner): PartnerApiAuth,
    Query(params): Query<PartnerFeedQuery>,
) -> Result<Json<PartnerFeedResponse>> {
    Ok(Json(
        partner_api_service::build_feed(&state, &partner, &params, true).await?,
    ))
}

pub async fn get_product(
    State(state): State<AppState>,
    PartnerApiAuth(partner): PartnerApiAuth,
    Path(id): Path<String>,
) -> Result<Json<PartnerFeedProduct>> {
    Ok(Json(
        partner_api_service::find_feed_product(&state, &partner, &id).await?,
    ))
}

pub async fn list_categories(
    State(state): State<AppState>,
    PartnerApiAuth(_): PartnerApiAuth,
) -> Result<Json<Vec<PartnerApiCategory>>> {
    Ok(Json(partner_api_queries::list_categories(&state.db).await?))
}

pub async fn list_brands(
    State(state): State<AppState>,
    PartnerApiAuth(_): PartnerApiAuth,
) -> Result<Json<Vec<PartnerApiBrand>>> {
    Ok(Json(partner_api_queries::list_brands(&state.db).await?))
}

pub async fn feed_json(
    State(state): State<AppState>,
    PartnerApiAuth(partner): PartnerApiAuth,
    Query(params): Query<PartnerFeedQuery>,
) -> Result<Json<PartnerFeedResponse>> {
    Ok(Json(
        partner_api_service::build_feed(&state, &partner, &params, false).await?,
    ))
}

pub async fn feed_xml(
    State(state): State<AppState>,
    PartnerApiAuth(partner): PartnerApiAuth,
    Query(params): Query<PartnerFeedQuery>,
) -> Result<impl IntoResponse> {
    let feed = partner_api_service::build_feed(&state, &partner, &params, false).await?;

    Ok((
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        partner_api_service::render_feed_xml(&feed.products),
    ))
}

pub async fn quote(
    State(state): State<AppState>,
    PartnerApiAuth(partner): PartnerApiAuth,
    Json(payload): Json<PartnerQuoteRequest>,
) -> Result<Json<PartnerQuoteResponse>> {
    let priced =
        partner_service::price_order(&state, &partner, &payload.delivery, &payload.items).await?;

    Ok(Json(priced.quote))
}

pub async fn create_order(
    State(state): State<AppState>,
    PartnerApiAuth(partner): PartnerApiAuth,
    Json(payload): Json<PartnerOrderRequest>,
) -> Result<(StatusCode, Json<PartnerApiOrder>)> {
    let external_order_id = payload.external_order_id.clone();

    if let Some(order) =
        existing_external_order(&state, &partner, external_order_id.as_deref()).await?
    {
        return Ok((StatusCode::OK, Json(single_order(&state, order).await?)));
    }

    match partner_service::place_order(&state, &partner, payload).await {
        Ok((order, _)) => Ok((
            StatusCode::CREATED,
            Json(single_order(&state, order).await?),
        )),
        Err(AppError::DatabaseError(err))
            if err
                .as_database_error()
                .is_some_and(|db| db.is_unique_violation()) =>
        {
            let order = existing_external_order(&state, &partner, external_order_id.as_deref())
                .await?
                .ok_or(AppError::DatabaseError(err))?;
            Ok((StatusCode::OK, Json(single_order(&state, order).await?)))
        }
        Err(err) => Err(err),
    }
}

pub async fn list_orders(
    State(state): State<AppState>,
    PartnerApiAuth(partner): PartnerApiAuth,
    Query(params): Query<PartnerOrderQuery>,
) -> Result<Json<PartnerApiOrderSearchResponse>> {
    let (orders, total, limit, offset) =
        partner_queries::search_partner_orders(&state.db, partner.user_id, &params).await?;

    Ok(Json(PartnerApiOrderSearchResponse {
        orders: partner_api_service::to_api_orders(&state, orders).await?,
        total,
        limit,
        offset,
    }))
}

pub async fn get_order(
    State(state): State<AppState>,
    PartnerApiAuth(partner): PartnerApiAuth,
    Path(order_id): Path<String>,
) -> Result<Json<PartnerApiOrder>> {
    let order = partner_queries::get_partner_order(&state.db, partner.user_id, &order_id)
        .await?
        .ok_or_else(order_not_found)?;

    Ok(Json(single_order(&state, order).await?))
}

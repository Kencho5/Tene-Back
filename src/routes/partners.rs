use std::collections::HashMap;

use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use rust_decimal::{Decimal, prelude::ToPrimitive};

use crate::{
    AppState,
    error::{AppError, Result},
    models::{
        Order, OrderResponse, PartnerApiKey, PartnerApiKeyCreated, PartnerApiKeyRequest,
        PartnerCreateOrderResponse, PartnerOrderQuery, PartnerOrderRequest,
        PartnerOrderSearchResponse, PartnerOverview, PartnerPayout, PartnerPayoutRequest,
        PartnerProductDiscount, PartnerProductDiscountRequest, PartnerQuery, PartnerQuoteRequest,
        PartnerQuoteResponse, PartnerRequest, PartnerSearchResponse,
    },
    queries::{order_queries, partner_api_queries, partner_queries},
    services::{partner_api_service, partner_service},
    utils::{extractors::extract_user_id, jwt::Claims},
};

fn partner_not_found() -> AppError {
    AppError::NotFound("პარტნიორი ვერ მოიძებნა".to_string())
}

fn validate_partner_request(req: &PartnerRequest) -> Result<()> {
    if req.company_name.trim().is_empty() {
        return Err(AppError::BadRequest(
            "კომპანიის დასახელება აუცილებელია".to_string(),
        ));
    }
    if req.discount_percent < Decimal::ZERO || req.discount_percent >= Decimal::ONE_HUNDRED {
        return Err(AppError::BadRequest(
            "ფასდაკლება უნდა იყოს 0-დან 100%-მდე".to_string(),
        ));
    }
    Ok(())
}

async fn with_items(state: &AppState, orders: Vec<Order>) -> Result<Vec<OrderResponse>> {
    let ids: Vec<i32> = orders.iter().map(|o| o.id).collect();
    let mut items_map: HashMap<i32, Vec<_>> = HashMap::new();
    for item in order_queries::get_items_for_orders(&state.db, &ids).await? {
        items_map.entry(item.order_id).or_default().push(item);
    }

    Ok(orders
        .into_iter()
        .map(|order| OrderResponse {
            items: items_map.remove(&order.id).unwrap_or_default(),
            order,
            comment_images: Vec::new(),
            created_by: None,
            partner: None,
            referrer: None,
        })
        .collect())
}

pub async fn get_me(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<PartnerOverview>> {
    let user_id = extract_user_id(&claims)?;
    let overview = partner_queries::get_overview(&state.db, user_id)
        .await?
        .ok_or_else(|| AppError::Forbidden("პარტნიორის პროფილი არ არის კონფიგურირებული".to_string()))?;

    Ok(Json(overview))
}

pub async fn list_my_product_discounts(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<Vec<PartnerProductDiscount>>> {
    let user_id = extract_user_id(&claims)?;
    Ok(Json(
        partner_queries::list_product_discounts(&state.db, user_id).await?,
    ))
}

pub async fn list_product_discounts(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<Vec<PartnerProductDiscount>>> {
    Ok(Json(
        partner_queries::list_product_discounts(&state.db, id).await?,
    ))
}

pub async fn set_product_discount(
    State(state): State<AppState>,
    Path((id, product_id)): Path<(i32, String)>,
    Json(payload): Json<PartnerProductDiscountRequest>,
) -> Result<StatusCode> {
    partner_service::set_product_discount(&state, id, &product_id, &payload).await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_product_discount(
    State(state): State<AppState>,
    Path((id, product_id)): Path<(i32, String)>,
) -> Result<StatusCode> {
    if partner_queries::delete_product_discount(&state.db, id, &product_id).await? == 0 {
        return Err(AppError::NotFound("ფასდაკლება ვერ მოიძებნა".to_string()));
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn quote(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(payload): Json<PartnerQuoteRequest>,
) -> Result<Json<PartnerQuoteResponse>> {
    let partner = partner_service::load_active_partner(&state, extract_user_id(&claims)?).await?;
    let priced =
        partner_service::price_order(&state, &partner, &payload.delivery, &payload.items).await?;

    Ok(Json(priced.quote))
}

pub async fn create_order(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(payload): Json<PartnerOrderRequest>,
) -> Result<(StatusCode, Json<PartnerCreateOrderResponse>)> {
    let partner = partner_service::load_active_partner(&state, extract_user_id(&claims)?).await?;
    let (order, quote) = partner_service::place_order(&state, &partner, payload).await?;

    Ok((
        StatusCode::CREATED,
        Json(PartnerCreateOrderResponse {
            order_id: order.order_id,
            commission: quote.commission,
            total: quote.total,
        }),
    ))
}

pub async fn list_orders(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(params): Query<PartnerOrderQuery>,
) -> Result<Json<PartnerOrderSearchResponse>> {
    let user_id = extract_user_id(&claims)?;
    let (orders, total, limit, offset) =
        partner_queries::search_partner_orders(&state.db, user_id, &params).await?;

    Ok(Json(PartnerOrderSearchResponse {
        orders: with_items(&state, orders).await?,
        total,
        limit,
        offset,
    }))
}

pub async fn get_order(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(order_id): Path<String>,
) -> Result<Json<OrderResponse>> {
    let user_id = extract_user_id(&claims)?;
    let order = partner_queries::get_partner_order(&state.db, user_id, &order_id)
        .await?
        .ok_or_else(|| AppError::NotFound("შეკვეთა ვერ მოიძებნა".to_string()))?;

    let response = with_items(&state, vec![order])
        .await?
        .pop()
        .ok_or_else(|| AppError::NotFound("შეკვეთა ვერ მოიძებნა".to_string()))?;

    Ok(Json(response))
}

pub async fn list_my_payouts(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<Vec<PartnerPayout>>> {
    let user_id = extract_user_id(&claims)?;
    Ok(Json(partner_queries::list_payouts(&state.db, user_id).await?))
}

pub async fn search_partners(
    State(state): State<AppState>,
    Query(params): Query<PartnerQuery>,
) -> Result<Json<PartnerSearchResponse>> {
    Ok(Json(partner_queries::search_partners(&state.db, params).await?))
}

pub async fn get_partner(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<PartnerOverview>> {
    let overview = partner_queries::get_overview(&state.db, id)
        .await?
        .ok_or_else(partner_not_found)?;

    Ok(Json(overview))
}

pub async fn create_partner(
    State(state): State<AppState>,
    Json(payload): Json<PartnerRequest>,
) -> Result<(StatusCode, Json<PartnerOverview>)> {
    validate_partner_request(&payload)?;
    let user_id = payload
        .user_id
        .ok_or_else(|| AppError::BadRequest("მომხმარებელი აუცილებელია".to_string()))?;

    partner_queries::create_partner(&state.db, user_id, &payload).await?;
    let overview = partner_queries::get_overview(&state.db, user_id)
        .await?
        .ok_or_else(partner_not_found)?;

    Ok((StatusCode::CREATED, Json(overview)))
}

pub async fn update_partner(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<PartnerRequest>,
) -> Result<Json<PartnerOverview>> {
    validate_partner_request(&payload)?;

    partner_queries::update_partner(&state.db, id, &payload)
        .await?
        .ok_or_else(partner_not_found)?;
    let overview = partner_queries::get_overview(&state.db, id)
        .await?
        .ok_or_else(partner_not_found)?;

    Ok(Json(overview))
}

pub async fn list_payouts(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<Vec<PartnerPayout>>> {
    Ok(Json(partner_queries::list_payouts(&state.db, id).await?))
}

pub async fn create_payout(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<i32>,
    Json(payload): Json<PartnerPayoutRequest>,
) -> Result<(StatusCode, Json<PartnerPayout>)> {
    let amount = payload
        .amount
        .map(|amount| {
            (amount * Decimal::ONE_HUNDRED)
                .round()
                .to_i32()
                .ok_or_else(|| AppError::BadRequest("არასწორი თანხა".to_string()))
        })
        .transpose()?;

    let note = payload
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let payout =
        partner_queries::create_payout(&state.db, id, amount, note, extract_user_id(&claims)?)
            .await?;

    Ok((StatusCode::CREATED, Json(payout)))
}

async fn revoke_key(state: &AppState, partner_id: i32, key_id: i32) -> Result<StatusCode> {
    if partner_api_queries::revoke_api_key(&state.db, partner_id, key_id).await? == 0 {
        return Err(AppError::NotFound("გასაღები ვერ მოიძებნა".to_string()));
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_my_api_keys(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<Vec<PartnerApiKey>>> {
    let user_id = extract_user_id(&claims)?;
    Ok(Json(
        partner_api_queries::list_api_keys(&state.db, user_id).await?,
    ))
}

pub async fn create_my_api_key(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(payload): Json<PartnerApiKeyRequest>,
) -> Result<(StatusCode, Json<PartnerApiKeyCreated>)> {
    let partner = partner_service::load_active_partner(&state, extract_user_id(&claims)?).await?;
    let created = partner_api_service::create_key(&state, partner.user_id, &payload.name).await?;

    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn revoke_my_api_key(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(key_id): Path<i32>,
) -> Result<StatusCode> {
    revoke_key(&state, extract_user_id(&claims)?, key_id).await
}

pub async fn list_api_keys(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<Vec<PartnerApiKey>>> {
    Ok(Json(partner_api_queries::list_api_keys(&state.db, id).await?))
}

pub async fn create_api_key(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<PartnerApiKeyRequest>,
) -> Result<(StatusCode, Json<PartnerApiKeyCreated>)> {
    let created = partner_api_service::create_key(&state, id, &payload.name).await?;

    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn revoke_api_key(
    State(state): State<AppState>,
    Path((id, key_id)): Path<(i32, i32)>,
) -> Result<StatusCode> {
    revoke_key(&state, id, key_id).await
}

pub async fn delete_payout(
    State(state): State<AppState>,
    Path((id, payout_id)): Path<(i32, i32)>,
) -> Result<StatusCode> {
    if partner_queries::delete_payout(&state.db, id, payout_id).await? == 0 {
        return Err(AppError::NotFound("გადახდა ვერ მოიძებნა".to_string()));
    }

    Ok(StatusCode::NO_CONTENT)
}

use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use rust_decimal::Decimal;

use crate::{
    AppState,
    error::{AppError, Result},
    models::{
        ReferralBankDetailsRequest, ReferralCreateRequest, ReferralOrder, ReferralOverview,
        ReferralPayout, ReferralPayoutRequest, ReferralProfile, ReferralProgram, ReferralQuery,
        ReferralQuoteRequest, ReferralQuoteResponse, ReferralSearchResponse, ReferralSettings,
        ReferralSettingsRequest, ReferralSummary, ReferralUpdateRequest, ReferralUserPayout,
    },
    queries::{referral_queries, user_queries},
    routes::orders,
    services::referral_service,
    utils::{
        extractors::{OptionalClaims, extract_user_id},
        jwt::Claims,
        phone::normalize_phone,
    },
};

fn validate_percent(percent: Decimal) -> Result<Decimal> {
    if percent < Decimal::ZERO || percent >= Decimal::ONE_HUNDRED {
        return Err(AppError::BadRequest(
            "პროცენტი უნდა იყოს 0-დან 100-მდე".to_string(),
        ));
    }
    Ok(percent.round_dp(2).min(Decimal::new(9999, 2)))
}

fn validate_code(code: String) -> Result<String> {
    let code = code.trim().to_uppercase();
    if !(4..=16).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(AppError::BadRequest(
            "კოდი უნდა შედგებოდეს 4-16 ლათინური ასოსგან ან ციფრისგან".to_string(),
        ));
    }
    Ok(code)
}

async fn load_overview(state: &AppState, user_id: i32) -> Result<ReferralOverview> {
    referral_queries::get_overview(&state.db, user_id)
        .await?
        .ok_or_else(|| AppError::NotFound("პრომო კოდი ვერ მოიძებნა".to_string()))
}

pub async fn get_program(State(state): State<AppState>) -> Result<Json<ReferralProgram>> {
    let settings = referral_queries::get_settings(&state.db).await?;

    Ok(Json(ReferralProgram {
        is_enabled: settings.is_enabled,
    }))
}

pub async fn quote(
    State(state): State<AppState>,
    OptionalClaims(claims): OptionalClaims,
    Json(payload): Json<ReferralQuoteRequest>,
) -> Result<Json<ReferralQuoteResponse>> {
    let user_id = claims.as_ref().and_then(|c| extract_user_id(c).ok());
    let phone_number = payload
        .phone_number
        .as_deref()
        .map(normalize_phone)
        .transpose()?;
    let phone_verified = match &phone_number {
        Some(phone_number) => {
            orders::is_checkout_phone_verified(
                &state,
                user_id,
                phone_number,
                payload.phone_verification_token.as_deref(),
            )
            .await?
        }
        None => false,
    };

    let (items, _) = orders::build_order_items(&state, &payload.items).await?;
    let referral = referral_service::apply(
        &state,
        &payload.code,
        &referral_service::ReferralBuyer {
            user_id,
            email: claims.as_ref().map(|c| c.email.as_str()),
            phone_number: phone_number.as_deref().unwrap_or_default(),
            phone_verified,
        },
        &items,
    )
    .await?;

    Ok(Json(ReferralQuoteResponse {
        code: referral.code,
        discount_percent: referral.discount_percent,
        discount: referral.discount,
    }))
}

pub async fn get_my_referral(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<ReferralProfile>> {
    let user_id = extract_user_id(&claims)?;
    Ok(Json(referral_service::get_profile(&state, user_id).await?))
}

pub async fn create_my_referral(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<ReferralProfile>> {
    let user_id = extract_user_id(&claims)?;
    referral_service::ensure_account(&state, user_id).await?;

    Ok(Json(referral_service::get_profile(&state, user_id).await?))
}

pub async fn save_my_bank_details(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(payload): Json<ReferralBankDetailsRequest>,
) -> Result<Json<ReferralProfile>> {
    let user_id = extract_user_id(&claims)?;
    referral_service::save_bank_details(&state, user_id, &payload).await?;

    Ok(Json(referral_service::get_profile(&state, user_id).await?))
}

pub async fn list_my_orders(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<Vec<ReferralOrder>>> {
    let user_id = extract_user_id(&claims)?;
    Ok(Json(referral_queries::list_orders(&state.db, user_id).await?))
}

pub async fn list_my_payouts(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<Vec<ReferralUserPayout>>> {
    let user_id = extract_user_id(&claims)?;
    let payouts = referral_queries::list_payouts(&state.db, user_id).await?;

    Ok(Json(payouts.into_iter().map(Into::into).collect()))
}

pub async fn get_settings(State(state): State<AppState>) -> Result<Json<ReferralSettings>> {
    Ok(Json(referral_queries::get_settings(&state.db).await?))
}

pub async fn update_settings(
    State(state): State<AppState>,
    Json(mut payload): Json<ReferralSettingsRequest>,
) -> Result<Json<ReferralSettings>> {
    payload.discount_percent = validate_percent(payload.discount_percent)?;
    payload.reward_percent = validate_percent(payload.reward_percent)?;

    Ok(Json(
        referral_queries::update_settings(&state.db, &payload).await?,
    ))
}

pub async fn get_summary(State(state): State<AppState>) -> Result<Json<ReferralSummary>> {
    Ok(Json(referral_queries::get_summary(&state.db).await?))
}

pub async fn delete_referral(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<StatusCode> {
    referral_queries::delete_account(&state.db, id).await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn search_referrals(
    State(state): State<AppState>,
    Query(params): Query<ReferralQuery>,
) -> Result<Json<ReferralSearchResponse>> {
    Ok(Json(referral_queries::search(&state.db, params).await?))
}

pub async fn create_referral(
    State(state): State<AppState>,
    Json(payload): Json<ReferralCreateRequest>,
) -> Result<Json<ReferralOverview>> {
    if user_queries::find_by_id(&state.db, payload.user_id)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound("მომხმარებელი ვერ მოიძებნა".to_string()));
    }
    referral_service::ensure_account(&state, payload.user_id).await?;

    Ok(Json(load_overview(&state, payload.user_id).await?))
}

pub async fn get_referral(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<ReferralOverview>> {
    Ok(Json(load_overview(&state, id).await?))
}

pub async fn update_referral(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(mut payload): Json<ReferralUpdateRequest>,
) -> Result<Json<ReferralOverview>> {
    payload.discount_percent = payload.discount_percent.map(validate_percent).transpose()?;
    payload.reward_percent = payload.reward_percent.map(validate_percent).transpose()?;
    payload.code = payload.code.map(validate_code).transpose()?;
    referral_queries::update_account(&state.db, id, &payload).await?;

    Ok(Json(load_overview(&state, id).await?))
}

pub async fn list_orders(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<Vec<ReferralOrder>>> {
    Ok(Json(referral_queries::list_orders(&state.db, id).await?))
}

pub async fn list_payouts(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<Vec<ReferralPayout>>> {
    Ok(Json(referral_queries::list_payouts(&state.db, id).await?))
}

pub async fn create_payout(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<i32>,
    Json(payload): Json<ReferralPayoutRequest>,
) -> Result<(StatusCode, Json<ReferralPayout>)> {
    let amount = referral_service::to_tetri(payload.amount)?;
    if amount <= 0 {
        return Err(AppError::BadRequest(
            "გასაცემი თანხა უნდა იყოს დადებითი".to_string(),
        ));
    }

    let note = payload
        .note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let payout =
        referral_queries::create_payout(&state.db, id, amount, note, extract_user_id(&claims)?)
            .await?;

    Ok((StatusCode::CREATED, Json(payout)))
}

pub async fn delete_payout(
    State(state): State<AppState>,
    Path((id, payout_id)): Path<(i32, i32)>,
) -> Result<StatusCode> {
    if referral_queries::delete_payout(&state.db, id, payout_id).await? == 0 {
        return Err(AppError::NotFound("გადახდა ვერ მოიძებნა".to_string()));
    }

    Ok(StatusCode::NO_CONTENT)
}

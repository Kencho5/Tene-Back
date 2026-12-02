use axum::{
    Extension, Json,
    extract::{Path, Query, State},
};
use http::StatusCode;
use rust_decimal::Decimal;
use std::collections::HashMap;
use uuid::Uuid;

use crate::{
    AppState,
    error::{AppError, Result},
    models::{
        Company, CompanyInvoice, CompanyInvoiceDetail, CompanyPickup, CompanyPickupRequest,
        InvoiceDelivery, InvoicePaymentRequest, InvoiceQuery, InvoiceSearchResponse,
        PickupCompanyOption, PickupConfirmResponse, PickupPhoto, PickupPhotoResponse,
        PickupPhotoUploadRequest, PickupPhotoUploadResponse, PickupPhotoUploadUrl, PickupQuery,
        PickupSearchResponse, PickupStatus, UserRole,
    },
    queries::{
        company_pickup_queries::{self, NewPickup},
        company_queries,
    },
    services::{
        company_invoice_service::{self, PickupPricing},
        company_storage::photo_key,
        image_url_service::{delete_single_object, get_object_url, put_object_url},
    },
    utils::jwt::Claims,
};

const PHOTO_URL_TTL_SECS: u64 = 900;
const MAX_PHOTOS_PER_UPLOAD: usize = 10;

fn pickup_not_found() -> AppError {
    AppError::NotFound("გატანა ვერ მოიძებნა".to_string())
}

fn photo_ext(content_type: &str) -> Option<&'static str> {
    match content_type {
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/webp" => Some("webp"),
        "image/heic" => Some("heic"),
        "image/heif" => Some("heif"),
        _ => None,
    }
}

async fn attach_photos(state: &AppState, pickups: &mut [CompanyPickup]) -> Result<()> {
    if pickups.is_empty() {
        return Ok(());
    }
    let ids: Vec<i32> = pickups.iter().map(|p| p.id).collect();
    let company_of: HashMap<i32, i32> = pickups.iter().map(|p| (p.id, p.company_id)).collect();

    let mut by_pickup: HashMap<i32, Vec<PickupPhotoResponse>> = HashMap::new();
    for photo in company_pickup_queries::photos_for_pickups(&state.db, &ids).await? {
        let key = photo_key(
            state,
            company_of[&photo.pickup_id],
            photo.pickup_id,
            photo.photo_uuid,
            &photo.extension,
        );
        let url = get_object_url(&state.s3_client, &state.s3_bucket, &key, None, PHOTO_URL_TTL_SECS)
            .await
            .map_err(|e| tracing::error!("Pickup photo URL presign failed: {}", e))
            .ok();
        by_pickup
            .entry(photo.pickup_id)
            .or_default()
            .push(PickupPhotoResponse {
                id: photo.id,
                url,
                uploaded_by_name: photo.uploaded_by_name,
                created_at: photo.created_at,
            });
    }

    for pickup in pickups.iter_mut() {
        pickup.photos = by_pickup.remove(&pickup.id).unwrap_or_default();
    }
    Ok(())
}

async fn load_pickup(state: &AppState, id: i32) -> Result<CompanyPickup> {
    let pickup = company_pickup_queries::find_pickup(&state.db, id)
        .await?
        .ok_or_else(pickup_not_found)?;
    let mut pickups = [pickup];
    attach_photos(state, &mut pickups).await?;
    let [pickup] = pickups;
    Ok(pickup)
}

async fn remove_photo_object(state: &AppState, company_id: i32, photo: &PickupPhoto) {
    let key = photo_key(
        state,
        company_id,
        photo.pickup_id,
        photo.photo_uuid,
        &photo.extension,
    );
    if let Err(e) = delete_single_object(&state.s3_client, &state.s3_bucket, &key).await {
        tracing::error!("Pickup photo delete failed for {}: {}", key, e);
    }
}

fn is_logistics(claims: &Claims) -> bool {
    claims.role == UserRole::Logistics
}

fn invoice_not_found() -> AppError {
    AppError::NotFound("ინვოისი ვერ მოიძებნა".to_string())
}

struct PreparedPickup {
    company: Company,
    address_snapshot: Option<String>,
    pricing: PickupPricing,
}

async fn prepare_pickup(
    state: &AppState,
    req: &CompanyPickupRequest,
    manual_amount: Option<Decimal>,
) -> Result<PreparedPickup> {
    if req.quantity_kg <= Decimal::ZERO {
        return Err(AppError::BadRequest(
            "რაოდენობა 0-ზე მეტი უნდა იყოს".to_string(),
        ));
    }
    if req.pickup_date > company_invoice_service::today() {
        return Err(AppError::BadRequest(
            "გატანის თარიღი მომავალში ვერ იქნება".to_string(),
        ));
    }

    let company = company_queries::find_company(&state.db, req.company_id)
        .await?
        .ok_or_else(|| AppError::BadRequest("კომპანია ვერ მოიძებნა".to_string()))?;

    let address_snapshot = match req.address_id {
        Some(address_id) => Some(
            company_queries::find_address(&state.db, company.id, address_id)
                .await?
                .ok_or_else(|| {
                    AppError::BadRequest("მისამართი ამ კომპანიას არ ეკუთვნის".to_string())
                })?
                .display(),
        ),
        None => None,
    };

    let pricing = company_invoice_service::price_pickup(
        &state.db,
        company.id,
        req.waste_type,
        req.pickup_date,
        manual_amount,
    )
    .await?;

    Ok(PreparedPickup {
        company,
        address_snapshot,
        pricing,
    })
}

fn new_pickup<'a>(req: &'a CompanyPickupRequest, prepared: &'a PreparedPickup) -> NewPickup<'a> {
    NewPickup {
        company_id: prepared.company.id,
        address_id: req.address_id,
        address_snapshot: prepared.address_snapshot.as_deref(),
        pickup_date: req.pickup_date,
        waste_type: req.waste_type,
        quantity_kg: req.quantity_kg.round_dp(2),
        tariff_id: prepared.pricing.tariff_id,
        fixed_fee: prepared.pricing.fixed_fee,
        amount: prepared.pricing.amount,
        amount_overridden: prepared.pricing.amount_overridden,
        notes: req.notes.as_deref().filter(|n| !n.trim().is_empty()),
    }
}

pub async fn search_pickups(
    State(state): State<AppState>,
    Query(params): Query<PickupQuery>,
) -> Result<Json<PickupSearchResponse>> {
    let (mut pickups, total, total_quantity_kg, total_amount, limit, offset) =
        company_pickup_queries::search_pickups(&state.db, &params, true).await?;
    attach_photos(&state, &mut pickups).await?;
    Ok(Json(PickupSearchResponse {
        pickups,
        total,
        total_quantity_kg,
        total_amount,
        limit,
        offset,
    }))
}

pub async fn create_pickup(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(payload): Json<CompanyPickupRequest>,
) -> Result<(StatusCode, Json<PickupConfirmResponse>)> {
    let manual_amount = if is_logistics(&claims) {
        None
    } else {
        payload.amount
    };
    let prepared = prepare_pickup(&state, &payload, manual_amount).await?;
    let id = company_pickup_queries::insert_pickup(
        &state.db,
        &new_pickup(&payload, &prepared),
        claims.user_id,
    )
    .await?;

    if !prepared.company.requires_confirmation {
        let mut confirmed = company_invoice_service::confirm_pickup(
            &state,
            id,
            claims.user_id,
            !payload.defer_invoice_email,
        )
        .await?;
        attach_photos(&state, std::slice::from_mut(&mut confirmed.pickup)).await?;
        return Ok((StatusCode::CREATED, Json(confirmed)));
    }

    let pickup = load_pickup(&state, id).await?;
    Ok((
        StatusCode::CREATED,
        Json(PickupConfirmResponse {
            pickup,
            invoice: None,
            delivery: None,
        }),
    ))
}

async fn ensure_pending(state: &AppState, id: i32) -> Result<CompanyPickup> {
    let pickup = company_pickup_queries::find_pickup(&state.db, id)
        .await?
        .ok_or_else(pickup_not_found)?;
    if pickup.status == PickupStatus::Confirmed {
        return Err(AppError::Conflict(
            "დადასტურებული გატანის შეცვლა შეუძლებელია".to_string(),
        ));
    }
    Ok(pickup)
}

pub async fn update_pickup(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<i32>,
    Json(payload): Json<CompanyPickupRequest>,
) -> Result<Json<PickupConfirmResponse>> {
    let existing = ensure_pending(&state, id).await?;
    let manual_amount = if !is_logistics(&claims) {
        payload.amount
    } else if existing.amount_overridden {
        Some(existing.amount)
    } else {
        None
    };
    let prepared = prepare_pickup(&state, &payload, manual_amount).await?;
    if !company_pickup_queries::update_pending_pickup(
        &state.db,
        id,
        &new_pickup(&payload, &prepared),
    )
    .await?
    {
        ensure_pending(&state, id).await?;
    }
    let pickup = load_pickup(&state, id).await?;
    Ok(Json(PickupConfirmResponse {
        pickup,
        invoice: None,
        delivery: None,
    }))
}

pub async fn delete_pickup(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<StatusCode> {
    let existing = ensure_pending(&state, id).await?;
    let photos = company_pickup_queries::photos_for_pickups(&state.db, &[id]).await?;
    if company_pickup_queries::delete_pending_pickup(&state.db, id).await? == 0 {
        ensure_pending(&state, id).await?;
        return Err(pickup_not_found());
    }
    for photo in &photos {
        remove_photo_object(&state, existing.company_id, photo).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_company_options(
    State(state): State<AppState>,
) -> Result<Json<Vec<PickupCompanyOption>>> {
    Ok(Json(
        company_pickup_queries::pickup_company_options(&state.db).await?,
    ))
}

pub async fn generate_photo_urls(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<i32>,
    Json(payload): Json<PickupPhotoUploadRequest>,
) -> Result<Json<PickupPhotoUploadResponse>> {
    if payload.content_types.is_empty() || payload.content_types.len() > MAX_PHOTOS_PER_UPLOAD {
        return Err(AppError::BadRequest(format!(
            "ერთდროულად შესაძლებელია 1-დან {} ფოტომდე ატვირთვა",
            MAX_PHOTOS_PER_UPLOAD
        )));
    }
    let extensions = payload
        .content_types
        .iter()
        .map(|ct| photo_ext(ct).map(|ext| (ct.as_str(), ext)))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            AppError::BadRequest("დასაშვებია მხოლოდ JPG, PNG, WEBP ან HEIC ფოტო".to_string())
        })?;

    let pickup = company_pickup_queries::find_pickup(&state.db, id)
        .await?
        .ok_or_else(pickup_not_found)?;

    let mut photos = Vec::with_capacity(extensions.len());
    for (content_type, ext) in extensions {
        let photo_uuid = Uuid::new_v4();
        let key = photo_key(&state, pickup.company_id, id, photo_uuid, ext);
        let upload_url = put_object_url(
            &state.s3_client,
            &state.s3_bucket,
            &key,
            content_type,
            "private, max-age=0",
            PHOTO_URL_TTL_SECS,
        )
        .await
        .map_err(|e| {
            AppError::InternalError(format!(
                "წინასწარ ხელმოწერილი URL-ის გენერაცია ვერ მოხერხდა: {}",
                e
            ))
        })?;
        let photo_id =
            company_pickup_queries::insert_photo(&state.db, id, photo_uuid, ext, claims.user_id)
                .await?;
        photos.push(PickupPhotoUploadUrl {
            id: photo_id,
            upload_url,
        });
    }

    Ok(Json(PickupPhotoUploadResponse { photos }))
}

pub async fn delete_photo(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path((id, photo_id)): Path<(i32, i32)>,
) -> Result<StatusCode> {
    let pickup = if is_logistics(&claims) {
        ensure_pending(&state, id).await?
    } else {
        company_pickup_queries::find_pickup(&state.db, id)
            .await?
            .ok_or_else(pickup_not_found)?
    };
    let photo = company_pickup_queries::delete_photo(&state.db, id, photo_id)
        .await?
        .ok_or_else(|| AppError::NotFound("ფოტო ვერ მოიძებნა".to_string()))?;
    remove_photo_object(&state, pickup.company_id, &photo).await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn confirm_pickup(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<i32>,
) -> Result<Json<PickupConfirmResponse>> {
    let mut confirmed =
        company_invoice_service::confirm_pickup(&state, id, claims.user_id, true).await?;
    attach_photos(&state, std::slice::from_mut(&mut confirmed.pickup)).await?;
    Ok(Json(confirmed))
}

pub async fn send_deferred_invoice(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<i32>,
) -> Result<Json<InvoiceDelivery>> {
    let pickup = company_pickup_queries::find_pickup(&state.db, id)
        .await?
        .ok_or_else(pickup_not_found)?;
    let invoice_id = pickup.invoice_id.ok_or_else(invoice_not_found)?;
    if !company_pickup_queries::list_deliveries(&state.db, invoice_id)
        .await?
        .is_empty()
    {
        return Err(AppError::Conflict("ინვოისი უკვე გაგზავნილია".to_string()));
    }
    let delivery =
        company_invoice_service::deliver_invoice(&state, invoice_id, Some(claims.user_id)).await?;
    Ok(Json(delivery))
}

pub async fn search_invoices(
    State(state): State<AppState>,
    Query(params): Query<InvoiceQuery>,
) -> Result<Json<InvoiceSearchResponse>> {
    let (invoices, total, limit, offset) =
        company_pickup_queries::search_invoices(&state.db, &params, true).await?;
    Ok(Json(InvoiceSearchResponse {
        invoices,
        total,
        limit,
        offset,
    }))
}

pub async fn get_invoice(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<CompanyInvoiceDetail>> {
    let invoice = company_pickup_queries::find_invoice(&state.db, id)
        .await?
        .ok_or_else(invoice_not_found)?;
    let html = company_pickup_queries::invoice_html(&state.db, id)
        .await?
        .unwrap_or_default();
    let deliveries = company_pickup_queries::list_deliveries(&state.db, id).await?;
    Ok(Json(CompanyInvoiceDetail {
        invoice,
        html,
        deliveries,
    }))
}

pub async fn send_invoice(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<i32>,
) -> Result<Json<InvoiceDelivery>> {
    let delivery =
        company_invoice_service::deliver_invoice(&state, id, Some(claims.user_id)).await?;
    Ok(Json(delivery))
}

pub async fn set_invoice_payment(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<InvoicePaymentRequest>,
) -> Result<Json<CompanyInvoice>> {
    if !company_pickup_queries::set_invoice_paid(&state.db, id, payload.paid).await? {
        return Err(invoice_not_found());
    }
    company_pickup_queries::find_invoice(&state.db, id)
        .await?
        .map(Json)
        .ok_or_else(invoice_not_found)
}

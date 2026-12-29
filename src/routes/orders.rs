use std::collections::{HashMap, HashSet};

use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Redirect},
};
use rand::Rng;
use rust_decimal::{Decimal, prelude::ToPrimitive};
use serde_json::json;
use uuid::Uuid;

use crate::{
    AppState,
    error::{AppError, Result, SESSION_EXPIRED},
    models::{
        CableVariant, CartItem, CheckoutAnalyticsEvent, CheckoutPaymentMethod, CheckoutRequest,
        CheckoutResponse, CommentImage, CommentImageUploadUrl, CommentImageUrlRequest,
        CommentImageUrlResponse, OrderCommentImage, OrderItemCombo, OrderItemData, OrderResponse,
        UserRole,
    },
    routes::combo_offers,
    queries::{order_queries, phone_queries, products_queries, user_queries},
    services::{
        delivery_service, email_service, flitt_service, image_url_service, referral_service,
        sms_service,
    },
    utils::extractors::{LenientClaims, OptionalClaims, extract_user_id},
    utils::jwt::{Claims, verify_phone_verification_token},
    utils::phone::normalize_phone,
};

const ORDER_ID_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const ORDER_ID_LEN: usize = 8;

pub(crate) fn generate_order_id() -> String {
    let mut rng = rand::rng();
    (0..ORDER_ID_LEN)
        .map(|_| ORDER_ID_ALPHABET[rng.random_range(0..ORDER_ID_ALPHABET.len())] as char)
        .collect()
}

pub async fn track_checkout_analytics(
    State(state): State<AppState>,
    LenientClaims(claims): LenientClaims,
    Json(event): Json<CheckoutAnalyticsEvent>,
) -> StatusCode {
    let user_id = claims.as_ref().and_then(|c| extract_user_id(c).ok());

    if let Err(e) = order_queries::insert_checkout_event(&state.db, &event, user_id).await {
        tracing::warn!("failed to store checkout analytics event: {e}");
    }

    StatusCode::NO_CONTENT
}

const MAX_COMMENT_IMAGES: usize = 5;

fn comment_image_extension(content_type: &str) -> Result<&'static str> {
    match content_type {
        "image/jpeg" | "image/jpg" => Ok("jpg"),
        "image/png" => Ok("png"),
        "image/webp" => Ok("webp"),
        "image/gif" => Ok("gif"),
        _ => Err(AppError::BadRequest(format!(
            "სურათის ფორმატი არ არის დაშვებული: {content_type}"
        ))),
    }
}

fn comment_images_prefix(state: &AppState) -> &'static str {
    match state.environment {
        crate::config::Environment::Staging => "order-comments-staging",
        crate::config::Environment::Main => "order-comments-main",
    }
}

pub async fn generate_comment_image_urls(
    State(state): State<AppState>,
    Json(payload): Json<CommentImageUrlRequest>,
) -> Result<Json<CommentImageUrlResponse>> {
    if payload.images.is_empty() {
        return Err(AppError::BadRequest(
            "სურათები არ არის მითითებული".to_string(),
        ));
    }
    if payload.images.len() > MAX_COMMENT_IMAGES {
        return Err(AppError::BadRequest(format!(
            "მაქსიმუმ {MAX_COMMENT_IMAGES} სურათია დაშვებული"
        )));
    }

    let env_prefix = comment_images_prefix(&state);
    let mut images = Vec::with_capacity(payload.images.len());

    for req in &payload.images {
        let extension = comment_image_extension(&req.content_type)?;
        let image_uuid = Uuid::new_v4();
        let key = format!("{env_prefix}/{image_uuid}.{extension}");

        let upload_url = image_url_service::put_object_url(
            &state.s3_client,
            &state.s3_bucket,
            &key,
            &req.content_type,
            "public, max-age=31536000, immutable",
            900,
        )
        .await
        .map_err(|e| {
            AppError::InternalError(format!(
                "წინასწარ ხელმოწერილი URL-ის გენერაცია ვერ მოხერხდა: {e}"
            ))
        })?;

        let public_url = format!("{}/{}", state.assets_url, key);

        order_queries::add_comment_image(&state.db, image_uuid, extension).await?;

        images.push(CommentImageUploadUrl {
            image_uuid,
            upload_url,
            public_url,
        });
    }

    Ok(Json(CommentImageUrlResponse { images }))
}

pub(crate) async fn is_checkout_phone_verified(
    state: &AppState,
    user_id: Option<i32>,
    phone_number: &str,
    token: Option<&str>,
) -> Result<bool> {
    if token.is_some_and(|t| verify_phone_verification_token(t, phone_number).is_ok()) {
        return Ok(true);
    }
    match user_id {
        Some(user_id) => phone_queries::is_phone_verified(&state.db, user_id, phone_number).await,
        None => Ok(false),
    }
}

pub async fn checkout(
    State(state): State<AppState>,
    OptionalClaims(claims): OptionalClaims,
    Json(mut payload): Json<CheckoutRequest>,
) -> Result<Json<CheckoutResponse>> {
    if claims.as_ref().is_some_and(|c| c.role == UserRole::Partner) {
        return Err(AppError::Forbidden(
            "პარტნიორის შეკვეთა ფორმდება პარტნიორის კაბინეტიდან".to_string(),
        ));
    }

    let user_id = claims.as_ref().and_then(|c| extract_user_id(c).ok());

    validate_checkout_request(&payload)?;

    payload.phone_number = normalize_phone(&payload.phone_number)?;

    let phone_already_verified = match user_id {
        Some(user_id) => {
            phone_queries::is_phone_verified(&state.db, user_id, &payload.phone_number).await?
        }
        None => false,
    };

    if !phone_already_verified {
        let token = payload.phone_verification_token.as_deref().ok_or_else(|| {
            AppError::PhoneVerificationRequired("საჭიროა ტელეფონის ნომრის დადასტურება".to_string())
        })?;
        verify_phone_verification_token(token, &payload.phone_number)?;
    }

    let (order_items, subtotal) = build_order_items(&state, &payload.items).await?;

    let referral = match payload
        .referral_code
        .as_deref()
        .map(str::trim)
        .filter(|code| !code.is_empty())
    {
        Some(code) => Some(
            referral_service::apply(
                &state,
                code,
                &referral_service::ReferralBuyer {
                    user_id,
                    email: Some(&payload.email),
                    phone_number: &payload.phone_number,
                    phone_verified: true,
                },
                &order_items,
            )
            .await?,
        ),
        None => None,
    };
    let subtotal = subtotal - referral.as_ref().map_or(Decimal::ZERO, |r| r.discount);

    let delivery = delivery_service::calculate_delivery(
        &payload.delivery_type,
        &payload.delivery_time,
        payload.city.as_deref(),
        payload.region.as_deref(),
    )?;

    let cash_on_delivery_fee = if payload.payment_method == CheckoutPaymentMethod::CashOnDelivery
        && payload.delivery_type != "pickup"
    {
        delivery_service::calculate_cash_on_delivery_fee(subtotal)
    } else {
        Decimal::ZERO
    };

    let amount_tetri = ((subtotal + delivery + cash_on_delivery_fee) * Decimal::from(100))
        .trunc()
        .to_i32()
        .ok_or_else(|| AppError::InternalError("თანხის გამოთვლა ვერ მოხერხდა".to_string()))?;

    if amount_tetri <= 0 {
        return Err(AppError::BadRequest(
            "შეკვეთის თანხა უნდა იყოს დადებითი".to_string(),
        ));
    }

    let order_id = generate_order_id();

    let order = order_queries::create_order_with_items(
        &state.db,
        user_id,
        &order_id,
        amount_tetri,
        "pending",
        &payload,
        &order_items,
        referral.as_ref(),
    )
    .await?;

    if !phone_already_verified {
        if let Some(user_id) = user_id {
            phone_queries::mark_phone_verified(&state.db, user_id, &payload.phone_number).await?;
        }
    }

    if !payload.comment_image_uuids.is_empty() {
        order_queries::attach_comment_images(&state.db, order.id, &payload.comment_image_uuids)
            .await?;
    }

    if payload.payment_method == CheckoutPaymentMethod::CashOnDelivery {
        let approved = order_queries::update_order_status_and_deduct_stock(
            &state.db, &order_id, "approved", None,
        )
        .await?;

        match approved {
            Some((order, true)) => {
                send_order_notifications(&state, &order).await;
            }
            _ => {
                tracing::warn!("cash on delivery order {} could not be approved", order_id);
                return Err(AppError::BadRequest(
                    "შეკვეთის დადასტურება ვერ მოხერხდა, პროდუქტი აღარ არის მარაგში".to_string(),
                ));
            }
        }

        return Ok(Json(CheckoutResponse {
            order_id,
            checkout_url: None,
        }));
    }

    let server_callback_url = format!("{}/payments/callback", state.backend_url);
    let response_url = format!("{}/payments/redirect", state.backend_url);

    let checkout_url = flitt_service::create_checkout_url(
        state.flitt_merchant_id,
        &state.flitt_secret_key,
        &order_id,
        amount_tetri,
        &format!("Tene order {}", order_id),
        &server_callback_url,
        &response_url,
    )
    .await?;

    order_queries::update_order_checkout_url(&state.db, &order_id, &checkout_url).await?;

    Ok(Json(CheckoutResponse {
        order_id,
        checkout_url: Some(checkout_url),
    }))
}

pub(crate) async fn send_order_notifications(state: &AppState, order: &crate::models::Order) {
    send_order_sms(state, order).await;
    send_order_emails(state, order).await;
}

fn order_sms_phone(order: &crate::models::Order) -> Option<String> {
    match normalize_phone(&order.phone_number) {
        Ok(phone_number) => Some(phone_number),
        Err(_) => {
            tracing::warn!(
                "Skipping order SMS for {}: invalid phone {}",
                order.order_id,
                order.phone_number
            );
            None
        }
    }
}

pub(crate) async fn send_order_shipped_sms(state: &AppState, order: &crate::models::Order) {
    let Some(phone_number) = order_sms_phone(order) else {
        return;
    };

    if let Err(e) = sms_service::send_order_shipped(
        &state.sms_api_key,
        &state.sms_sender,
        &phone_number,
        order,
    )
    .await
    {
        tracing::error!("Failed to send shipped SMS for {}: {:?}", order.order_id, e);
    }
}

pub(crate) async fn send_order_holiday_delay_sms(state: &AppState, order: &crate::models::Order) {
    let Some(phone_number) = order_sms_phone(order) else {
        return;
    };

    if let Err(e) = sms_service::send_order_holiday_delay(
        &state.sms_api_key,
        &state.sms_sender,
        &phone_number,
    )
    .await
    {
        tracing::error!(
            "Failed to send holiday delay SMS for {}: {:?}",
            order.order_id,
            e
        );
    }
}

pub(crate) async fn send_order_sms(state: &AppState, order: &crate::models::Order) {
    let Some(phone_number) = order_sms_phone(order) else {
        return;
    };

    if let Err(e) = sms_service::send_order_confirmation(
        &state.sms_api_key,
        &state.sms_sender,
        &phone_number,
        order,
    )
    .await
    {
        tracing::error!("Failed to send order SMS for {}: {:?}", order.order_id, e);
    }
}

async fn send_order_emails(state: &AppState, order: &crate::models::Order) {
    let items = match order_queries::get_items_for_orders(&state.db, &[order.id]).await {
        Ok(items) => items,
        Err(e) => {
            tracing::error!(
                "Failed to load items for confirmation email {}: {:?}",
                order.order_id,
                e
            );
            return;
        }
    };

    if let Err(e) =
        email_service::send_order_confirmation_email(&state.ses_client, order, &items).await
    {
        tracing::error!(
            "Failed to send order confirmation for {}: {:?}",
            order.order_id,
            e
        );
    }

    if let Err(e) =
        email_service::send_operator_order_notification(&state.ses_client, order, &items).await
    {
        tracing::error!(
            "Failed to send operator notification for {}: {:?}",
            order.order_id,
            e
        );
    }
}

fn validate_checkout_request(payload: &CheckoutRequest) -> Result<()> {
    if payload.items.is_empty() {
        return Err(AppError::BadRequest("კალათა ცარიელია".to_string()));
    }

    if payload.email.is_empty() || !payload.email.contains('@') {
        return Err(AppError::BadRequest("არასწორი ელფოსტა".to_string()));
    }

    if payload.comment_image_uuids.len() > MAX_COMMENT_IMAGES {
        return Err(AppError::BadRequest(format!(
            "მაქსიმუმ {MAX_COMMENT_IMAGES} სურათია დაშვებული"
        )));
    }

    if payload.delivery_type != "pickup" {
        if payload.address.is_empty() {
            return Err(AppError::BadRequest("მისამართი აუცილებელია".to_string()));
        }
        let city = payload.city.as_deref().unwrap_or("").trim();
        if city.is_empty() {
            return Err(AppError::BadRequest("ქალაქი აუცილებელია".to_string()));
        }
        if city.eq_ignore_ascii_case("tbilisi")
            && payload.region.as_deref().unwrap_or("").trim().is_empty()
        {
            return Err(AppError::BadRequest("რაიონი აუცილებელია".to_string()));
        }
    }

    for item in &payload.items {
        if item.quantity <= 0 {
            return Err(AppError::BadRequest(format!(
                "არასწორი რაოდენობა პროდუქტისთვის {}",
                item.product_id
            )));
        }
    }

    Ok(())
}

pub(crate) async fn build_order_items(
    state: &AppState,
    cart: &[CartItem],
) -> Result<(Vec<OrderItemData>, Decimal)> {
    let mut order_items = build_cart_items(state, cart).await?;

    apply_combo_pricing(state, cart, &mut order_items).await?;

    let subtotal = order_items
        .iter()
        .map(|item| item.price * Decimal::from(item.quantity))
        .sum();

    Ok((order_items, subtotal))
}

pub(crate) async fn build_cart_items(
    state: &AppState,
    items: &[CartItem],
) -> Result<Vec<OrderItemData>> {
    let mut demand: HashMap<(&str, Option<&str>), i32> = HashMap::new();
    for item in items {
        *demand
            .entry((item.product_id.as_str(), item.color.as_deref()))
            .or_insert(0) += item.quantity;
    }

    let requested_ids: Vec<String> = items.iter().map(|i| i.product_id.clone()).collect();
    let all_products = products_queries::find_by_ids(&state.db, &requested_ids).await?;
    let all_images =
        products_queries::find_images_by_product_ids(&state.db, &requested_ids).await?;

    let cable_type_ids: Vec<i32> = all_products
        .values()
        .filter_map(|p| p.cable_type_id)
        .collect();
    let cable_variants =
        products_queries::find_cable_variants_by_type_ids(&state.db, &cable_type_ids).await?;

    let mut order_items = Vec::with_capacity(items.len());

    for item in items {
        let product = all_products.get(&item.product_id).ok_or_else(|| {
            AppError::NotFound(format!("პროდუქტი {} ვერ მოიძებნა", item.product_id))
        })?;

        if !product.enabled {
            return Err(AppError::BadRequest(format!(
                "პროდუქტი {} მიუწვდომელია",
                item.product_id
            )));
        }

        let images = all_images
            .get(&item.product_id)
            .map(|v| v.as_slice())
            .unwrap_or_default();

        let distinct_colors: HashSet<_> = images
            .iter()
            .filter_map(|img| img.color.as_deref())
            .collect();

        if distinct_colors.len() > 1 && item.color.is_none() {
            return Err(AppError::BadRequest(format!(
                "ფერი აუცილებელია პროდუქტისთვის {}",
                item.product_id
            )));
        }

        let image = match &item.color {
            Some(color) => images
                .iter()
                .find(|img| img.color.as_deref() == Some(color.as_str())),
            None => images.iter().find(|img| img.is_primary).or(images.first()),
        }
        .ok_or_else(|| {
            AppError::BadRequest(format!(
                "ფერი მიუწვდომელია პროდუქტისთვის {}",
                item.product_id
            ))
        })?;

        let total_demand = demand[&(item.product_id.as_str(), item.color.as_deref())];
        let stock: i32 = match &item.color {
            Some(color) => images
                .iter()
                .filter(|img| img.color.as_deref() == Some(color.as_str()))
                .map(|img| img.quantity)
                .max()
                .unwrap_or(0),
            None => image.quantity,
        };

        if stock < total_demand {
            return Err(AppError::BadRequest(format!(
                "არასაკმარისი მარაგი პროდუქტისთვის {}",
                item.product_id
            )));
        }

        let variant = match &item.cable_config {
            Some(cfg) => {
                let cable_type_id = product.cable_type_id.ok_or_else(|| {
                    AppError::BadRequest(format!("პროდუქტი {} არ არის კაბელი", item.product_id))
                })?;
                let v = cable_variants
                    .get(&(cable_type_id, cfg.watts, cfg.length_cm))
                    .ok_or_else(|| {
                        AppError::BadRequest(format!(
                            "არასწორი კაბელის კონფიგურაცია პროდუქტისთვის {}",
                            item.product_id
                        ))
                    })?;
                Some(v)
            }
            None => None,
        };

        let price = item_price(product.price, product.discounted_price, variant);

        let cable_config_json = item
            .cable_config
            .as_ref()
            .map(|c| json!({ "watts": c.watts, "length_cm": c.length_cm }));

        order_items.push(OrderItemData {
            product_id: Some(item.product_id.clone()),
            color: item.color.clone(),
            quantity: item.quantity,
            price,
            product_name: product.name.clone(),
            image: serde_json::to_value(image)?,
            cable_config: cable_config_json,
            combo: None,
            partner_price: None,
        });
    }

    Ok(order_items)
}

async fn apply_combo_pricing(
    state: &AppState,
    cart: &[CartItem],
    order_items: &mut [OrderItemData],
) -> Result<()> {
    let mut groups: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, item) in cart.iter().enumerate() {
        if let Some(combo) = &item.combo {
            groups.entry(combo.group.as_str()).or_default().push(index);
        }
    }
    if groups.is_empty() {
        return Ok(());
    }

    let mut offer_ids: Vec<i32> = cart
        .iter()
        .filter_map(|i| i.combo.as_ref().map(|c| c.offer_id))
        .collect();
    offer_ids.sort_unstable();
    offer_ids.dedup();

    let (offers, offer_items) = combo_offers::load_offers(state, &offer_ids).await?;

    for (group, indexes) in groups {
        let offer_id = cart[indexes[0]].combo.as_ref().map(|c| c.offer_id);
        let mixed = indexes
            .iter()
            .any(|&i| cart[i].combo.as_ref().map(|c| c.offer_id) != offer_id);
        let offer_id = offer_id.unwrap_or_default();
        if mixed || group.is_empty() || group.len() > 64 {
            return Err(AppError::BadRequest(
                "კომბო შეთავაზების მონაცემები არასწორია".to_string(),
            ));
        }

        let lines: Vec<combo_offers::ComboLine> = indexes
            .iter()
            .map(|&i| combo_offers::ComboLine {
                index: i,
                product_id: cart[i].product_id.clone(),
                quantity: cart[i].quantity,
                regular_price: order_items[i].price,
                has_cable_config: cart[i].cable_config.is_some(),
            })
            .collect();

        let priced = combo_offers::price_combo_group(
            offers.get(&offer_id),
            offer_items.get(&offer_id).map(|v| v.as_slice()).unwrap_or_default(),
            &lines,
        )?;

        for p in priced {
            let item = &mut order_items[p.index];
            item.combo = Some(OrderItemCombo {
                offer_id: p.offer_id,
                title: p.title,
                group: group.to_string(),
                regular_price: item.price,
            });
            item.price = p.price;
        }
    }

    Ok(())
}

pub(crate) fn item_price(
    base_price: Decimal,
    discounted_price: Option<Decimal>,
    variant: Option<&CableVariant>,
) -> Decimal {
    if let Some(v) = variant {
        return v.price;
    }
    match discounted_price {
        Some(dp) if dp < base_price => dp,
        _ => base_price,
    }
}

pub async fn flitt_callback(
    State(state): State<AppState>,
    Json(payload): Json<serde_json::Value>,
) -> impl IntoResponse {
    if !flitt_service::verify_callback_signature(&state.flitt_secret_key, &payload) {
        tracing::warn!("Invalid Flitt callback signature");
        return StatusCode::BAD_REQUEST;
    }

    let order_id = match payload.get("order_id").and_then(|v| v.as_str()) {
        Some(id) => id,
        None => {
            tracing::warn!("Flitt callback missing order_id");
            return StatusCode::BAD_REQUEST;
        }
    };

    let order_status = payload
        .get("order_status")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");

    let payment_id = payload
        .get("payment_id")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);

    tracing::info!(
        "Flitt callback: order_id={}, status={}, payment_id={:?}",
        order_id,
        order_status,
        payment_id
    );

    match order_queries::update_order_status_and_deduct_stock(
        &state.db,
        order_id,
        order_status,
        payment_id,
    )
    .await
    {
        Ok(Some((order, stock_ok))) => {
            if !stock_ok {
                tracing::warn!("Insufficient stock for approved order {}", order_id);
            } else if order_status == "approved" {
                send_order_notifications(&state, &order).await;
            }
            StatusCode::OK
        }
        Ok(None) => {
            tracing::warn!(
                "Flitt callback: order {} not found or already processed",
                order_id
            );
            StatusCode::OK
        }
        Err(e) => {
            tracing::error!("Failed to update order status: {:?}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

pub async fn payment_redirect(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Redirect {
    let order_id = params.get("order_id").cloned().unwrap_or_default();
    let order_status = params.get("order_status").cloned().unwrap_or_default();
    let target = format!(
        "{}/checkout/result?order_id={}&order_status={}",
        state.frontend_url, order_id, order_status
    );
    Redirect::to(&target)
}

pub async fn get_order(
    State(state): State<AppState>,
    OptionalClaims(claims): OptionalClaims,
    Path(order_id): Path<String>,
) -> Result<Json<OrderResponse>> {
    let order = order_queries::get_order_by_order_id(&state.db, &order_id)
        .await?
        .ok_or_else(|| AppError::NotFound("შეკვეთა ვერ მოიძებნა".to_string()))?;

    if let Some(owner_id) = order.user_id {
        let viewer_id = claims
            .as_ref()
            .and_then(|c| extract_user_id(c).ok())
            .ok_or_else(|| {
                AppError::Unauthorized("შეკვეთის სანახავად გთხოვთ შეხვიდეთ სისტემაში".to_string())
            })?;
        if viewer_id != owner_id {
            return Err(AppError::NotFound("შეკვეთა ვერ მოიძებნა".to_string()));
        }
    } else if let Some(viewer_id) = claims.as_ref().and_then(|c| extract_user_id(c).ok()) {
        let viewer = user_queries::find_by_id(&state.db, viewer_id)
            .await?
            .ok_or_else(|| AppError::TokenInvalid(SESSION_EXPIRED.to_string()))?;
        if !viewer.email.eq_ignore_ascii_case(&order.email) {
            return Err(AppError::NotFound("შეკვეთა ვერ მოიძებნა".to_string()));
        }
    }

    let items = order_queries::get_items_for_orders(&state.db, &[order.id]).await?;
    let comment_image_rows =
        order_queries::get_comment_images_for_orders(&state.db, &[order.id]).await?;
    let comment_images = build_comment_images(&state, comment_image_rows);

    Ok(Json(OrderResponse {
        order,
        items,
        comment_images,
        created_by: None,
        partner: None,
        referrer: None,
    }))
}

pub(crate) fn build_comment_images(
    state: &AppState,
    rows: Vec<OrderCommentImage>,
) -> Vec<CommentImage> {
    let env_prefix = comment_images_prefix(state);
    rows.into_iter()
        .map(|img| CommentImage {
            url: format!(
                "{}/{}/{}.{}",
                state.assets_url, env_prefix, img.image_uuid, img.extension
            ),
            image_uuid: img.image_uuid,
        })
        .collect()
}

pub async fn get_orders(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<Vec<OrderResponse>>> {
    let user_id = extract_user_id(&claims)?;
    let user = user_queries::find_by_id(&state.db, user_id)
        .await?
        .ok_or_else(|| AppError::TokenInvalid(SESSION_EXPIRED.to_string()))?;
    let orders = order_queries::get_user_orders(&state.db, user_id, &user.email).await?;

    let order_db_ids: Vec<i32> = orders.iter().map(|o| o.id).collect();
    let all_items = order_queries::get_items_for_orders(&state.db, &order_db_ids).await?;
    let all_comment_images =
        order_queries::get_comment_images_for_orders(&state.db, &order_db_ids).await?;

    let mut items_map: HashMap<i32, Vec<_>> = HashMap::new();
    for item in all_items {
        items_map.entry(item.order_id).or_default().push(item);
    }

    let mut comment_images_map: HashMap<i32, Vec<OrderCommentImage>> = HashMap::new();
    for img in all_comment_images {
        if let Some(oid) = img.order_id {
            comment_images_map.entry(oid).or_default().push(img);
        }
    }

    let response = orders
        .into_iter()
        .map(|order| {
            let items = items_map.remove(&order.id).unwrap_or_default();
            let comment_images = build_comment_images(
                &state,
                comment_images_map.remove(&order.id).unwrap_or_default(),
            );
            OrderResponse {
                order,
                items,
                comment_images,
                created_by: None,
                partner: None,
                referrer: None,
            }
        })
        .collect();

    Ok(Json(response))
}

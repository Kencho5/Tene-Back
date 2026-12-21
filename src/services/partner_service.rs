use rust_decimal::{Decimal, prelude::ToPrimitive};

use crate::{
    AppState,
    error::{AppError, Result},
    models::{
        CartItem, CheckoutPaymentMethod, Order, OrderItemData, Partner, PartnerDeliveryRequest,
        PartnerOrderItemRequest, PartnerOrderRequest, PartnerPriceOverride,
        PartnerProductDiscountRequest, PartnerQuoteLine, PartnerQuoteResponse,
    },
    queries::{order_queries, partner_queries, products_queries, user_queries},
    routes::orders::{build_cart_items, generate_order_id, item_price, send_order_notifications},
    services::delivery_service,
    utils::phone::normalize_phone,
};

const MAX_ITEMS: usize = 50;

pub struct PricedOrder {
    pub items: Vec<OrderItemData>,
    pub quote: PartnerQuoteResponse,
}

pub fn partner_price(
    retail_price: Decimal,
    global_discount_percent: Decimal,
    price_override: &PartnerPriceOverride,
) -> Decimal {
    if let Some(price) = price_override.custom_price {
        return price.min(retail_price);
    }
    let discount_percent = price_override
        .custom_discount_percent
        .unwrap_or(global_discount_percent);
    (retail_price * (Decimal::ONE_HUNDRED - discount_percent) / Decimal::ONE_HUNDRED).round_dp(2)
}

pub async fn set_product_discount(
    state: &AppState,
    partner_id: i32,
    product_id: &str,
    req: &PartnerProductDiscountRequest,
) -> Result<()> {
    partner_queries::find_partner(&state.db, partner_id)
        .await?
        .ok_or_else(|| AppError::NotFound("პარტნიორი ვერ მოიძებნა".to_string()))?;
    let product = products_queries::find_by_id(&state.db, product_id)
        .await?
        .ok_or_else(|| AppError::NotFound("პროდუქტი ვერ მოიძებნა".to_string()))?;

    let discount_percent = req.discount_percent.map(|d| d.round_dp(2));
    let discounted_price = req.discounted_price.map(|p| p.round_dp(2));

    match (discount_percent, discounted_price) {
        (Some(discount), None) => {
            if discount < Decimal::ZERO || discount >= Decimal::ONE_HUNDRED {
                return Err(AppError::BadRequest(
                    "ფასდაკლება უნდა იყოს 0-დან 100%-მდე".to_string(),
                ));
            }
        }
        (None, Some(price)) => {
            if product.cable_type_id.is_some() {
                return Err(AppError::BadRequest(
                    "კაბელისთვის შესაძლებელია მხოლოდ პროცენტული ფასდაკლება".to_string(),
                ));
            }
            let retail_price = item_price(product.price, product.discounted_price, None);
            if price <= Decimal::ZERO || price > retail_price {
                return Err(AppError::BadRequest(format!(
                    "ფასი უნდა იყოს 0-ზე მეტი და არაუმეტეს საცალო ფასისა ({retail_price} ₾)"
                )));
            }
        }
        _ => {
            return Err(AppError::BadRequest(
                "მიუთითეთ ან ფასდაკლების პროცენტი, ან ფასი".to_string(),
            ));
        }
    }

    partner_queries::upsert_product_discount(
        &state.db,
        partner_id,
        product_id,
        discount_percent,
        discounted_price,
    )
    .await
}

pub async fn load_active_partner(state: &AppState, user_id: i32) -> Result<Partner> {
    let partner = partner_queries::find_partner(&state.db, user_id)
        .await?
        .ok_or_else(|| AppError::Forbidden("პარტნიორის პროფილი არ არის კონფიგურირებული".to_string()))?;

    if !partner.is_active {
        return Err(AppError::Forbidden(
            "პარტნიორის ანგარიში დროებით შეჩერებულია".to_string(),
        ));
    }

    Ok(partner)
}

fn validate_items(items: &[PartnerOrderItemRequest]) -> Result<()> {
    if items.is_empty() {
        return Err(AppError::BadRequest("კალათა ცარიელია".to_string()));
    }
    if items.len() > MAX_ITEMS {
        return Err(AppError::BadRequest(format!(
            "მაქსიმუმ {MAX_ITEMS} პოზიციაა დაშვებული"
        )));
    }
    for item in items {
        if item.quantity <= 0 {
            return Err(AppError::BadRequest(format!(
                "არასწორი რაოდენობა პროდუქტისთვის {}",
                item.product_id
            )));
        }
    }
    Ok(())
}

pub async fn price_order(
    state: &AppState,
    partner: &Partner,
    delivery: &PartnerDeliveryRequest,
    requested: &[PartnerOrderItemRequest],
) -> Result<PricedOrder> {
    validate_items(requested)?;

    let codes: Vec<String> = requested.iter().map(|i| i.product_id.clone()).collect();
    let products = products_queries::find_by_ids_or_skus(&state.db, &codes).await?;
    let product_id = |code: &str| {
        products
            .get(code)
            .map(|p| p.id.clone())
            .unwrap_or_else(|| code.to_string())
    };

    let cart: Vec<CartItem> = requested
        .iter()
        .map(|item| CartItem {
            product_id: product_id(&item.product_id),
            color: item.color.clone(),
            quantity: item.quantity,
            cable_config: item.cable_config.clone(),
            combo: None,
        })
        .collect();

    let cart_ids: Vec<String> = cart.iter().map(|i| i.product_id.clone()).collect();
    let overrides =
        partner_queries::find_price_overrides(&state.db, partner.user_id, &cart_ids).await?;
    let no_override = PartnerPriceOverride::default();

    let mut items = build_cart_items(state, &cart).await?;
    let mut lines = Vec::with_capacity(items.len());
    let mut subtotal = Decimal::ZERO;
    let mut partner_subtotal = Decimal::ZERO;
    let mut commission = Decimal::ZERO;

    for (item, request) in items.iter_mut().zip(requested) {
        let retail_price = item.price;
        let price_override = item
            .product_id
            .as_ref()
            .and_then(|id| overrides.get(id))
            .unwrap_or(&no_override);
        let dealer_price = partner_price(retail_price, partner.discount_percent, price_override);
        let sale_price = request
            .sale_price
            .map(|p| p.round_dp(2))
            .unwrap_or(retail_price);

        if sale_price < dealer_price {
            return Err(AppError::BadRequest(format!(
                "გასაყიდი ფასი ვერ იქნება პარტნიორის ფასზე ({dealer_price} ₾) ნაკლები: {}",
                item.product_name
            )));
        }

        let quantity = Decimal::from(item.quantity);
        let line_commission = (sale_price - dealer_price) * quantity;

        subtotal += sale_price * quantity;
        partner_subtotal += dealer_price * quantity;
        commission += line_commission;

        item.price = sale_price;
        item.partner_price = Some(dealer_price);

        lines.push(PartnerQuoteLine {
            product_id: product_id(&request.product_id),
            product_name: item.product_name.clone(),
            color: item.color.clone(),
            quantity: item.quantity,
            image: item.image.clone(),
            retail_price,
            partner_price: dealer_price,
            sale_price,
            commission: line_commission,
        });
    }

    let delivery_price = delivery_service::calculate_delivery(
        &delivery.delivery_type,
        &delivery.delivery_time,
        delivery.city.as_deref(),
        delivery.region.as_deref(),
    )?;
    let cash_on_delivery_fee = delivery_service::calculate_cash_on_delivery_fee(subtotal);

    Ok(PricedOrder {
        items,
        quote: PartnerQuoteResponse {
            lines,
            subtotal,
            partner_subtotal,
            delivery_price,
            cash_on_delivery_fee,
            total: subtotal + delivery_price + cash_on_delivery_fee,
            commission,
        },
    })
}

fn to_tetri(amount: Decimal) -> Result<i32> {
    (amount * Decimal::ONE_HUNDRED)
        .round()
        .to_i32()
        .ok_or_else(|| AppError::InternalError("თანხის გამოთვლა ვერ მოხერხდა".to_string()))
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn validate_order_request(req: &PartnerOrderRequest) -> Result<()> {
    if req.delivery.delivery_type == "pickup" {
        return Err(AppError::BadRequest(
            "პარტნიორის შეკვეთა უნდა გაიგზავნოს კლიენტის მისამართზე".to_string(),
        ));
    }
    if req.address.trim().is_empty() {
        return Err(AppError::BadRequest("მისამართი აუცილებელია".to_string()));
    }
    let city = req.delivery.city.as_deref().unwrap_or("").trim();
    if city.is_empty() {
        return Err(AppError::BadRequest("ქალაქი აუცილებელია".to_string()));
    }
    if city.eq_ignore_ascii_case("tbilisi") && non_empty(req.delivery.region.as_deref()).is_none() {
        return Err(AppError::BadRequest("რაიონი აუცილებელია".to_string()));
    }
    if let Some(email) = non_empty(req.email.as_deref())
        && !email.contains('@')
    {
        return Err(AppError::BadRequest("არასწორი ელფოსტა".to_string()));
    }
    if let Some(external_id) = req.external_order_id.as_deref()
        && external_id.len() > 255
    {
        return Err(AppError::BadRequest(
            "გარე შეკვეთის ნომერი ძალიან გრძელია".to_string(),
        ));
    }
    Ok(())
}

pub async fn place_order(
    state: &AppState,
    partner: &Partner,
    req: PartnerOrderRequest,
) -> Result<(Order, PartnerQuoteResponse)> {
    validate_order_request(&req)?;

    let external_order_id = non_empty(req.external_order_id.as_deref());
    if let Some(external_id) = external_order_id
        && partner_queries::find_by_external_order_id(&state.db, partner.user_id, external_id)
            .await?
            .is_some()
    {
        return Err(AppError::Conflict(format!(
            "შეკვეთა გარე ნომრით {external_id} უკვე არსებობს"
        )));
    }

    let phone_number = normalize_phone(&req.phone_number)?;
    let secondary_phone_number = non_empty(req.secondary_phone_number.as_deref())
        .map(normalize_phone)
        .transpose()?;

    let email = match non_empty(req.email.as_deref()) {
        Some(email) => email.to_string(),
        None => user_queries::find_by_id(&state.db, partner.user_id)
            .await?
            .map(|u| u.email)
            .ok_or_else(|| AppError::NotFound("პარტნიორი ვერ მოიძებნა".to_string()))?,
    };

    let priced = price_order(state, partner, &req.delivery, &req.items).await?;

    let amount = to_tetri(priced.quote.total)?;
    if amount <= 0 {
        return Err(AppError::BadRequest(
            "შეკვეთის თანხა უნდა იყოს დადებითი".to_string(),
        ));
    }

    let order_id = generate_order_id();

    let new_order = partner_queries::NewPartnerOrder {
        partner_id: partner.user_id,
        order_id: &order_id,
        amount,
        delivery_price: to_tetri(priced.quote.delivery_price)?,
        commission: to_tetri(priced.quote.commission)?,
        customer: &req.customer,
        email: &email,
        phone_number: &phone_number,
        secondary_phone_number: secondary_phone_number.as_deref(),
        address: req.address.trim(),
        city: non_empty(req.delivery.city.as_deref()),
        region: non_empty(req.delivery.region.as_deref()),
        details: non_empty(req.details.as_deref()),
        delivery_type: &req.delivery.delivery_type,
        delivery_time: &req.delivery.delivery_time,
        comment: non_empty(req.comment.as_deref()),
        payment_method: CheckoutPaymentMethod::CashOnDelivery.as_str(),
        external_order_id,
    };

    partner_queries::create_partner_order(&state.db, &new_order, &priced.items).await?;

    let approved =
        order_queries::update_order_status_and_deduct_stock(&state.db, &order_id, "approved", None)
            .await?;

    match approved {
        Some((order, true)) => {
            send_order_notifications(state, &order).await;
            Ok((order, priced.quote))
        }
        _ => {
            tracing::warn!("partner order {} could not be approved", order_id);
            Err(AppError::BadRequest(
                "შეკვეთის დადასტურება ვერ მოხერხდა, პროდუქტი აღარ არის მარაგში".to_string(),
            ))
        }
    }
}

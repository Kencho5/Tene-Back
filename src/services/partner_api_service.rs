use std::{collections::HashMap, fmt::Write};

use chrono::Utc;
use rand::{Rng, distr::Alphanumeric};
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};

use crate::{
    AppState,
    config::Environment,
    error::{AppError, Result},
    models::{
        Order, OrderItem, Partner, PartnerApiKeyCreated, PartnerApiOrder, PartnerApiOrderItem,
        PartnerFeedProduct, PartnerFeedQuery, PartnerFeedResponse, PartnerFeedVariant,
        ProductImage,
    },
    queries::{
        order_queries,
        partner_api_queries::{self, FeedRow},
        products_queries,
    },
    routes::orders::item_price,
    services::partner_service::partner_price,
};

pub const KEY_PREFIX: &str = "tp_";
const KEY_RANDOM_LENGTH: usize = 40;
const KEY_VISIBLE_LENGTH: usize = 8;
const MAX_KEY_NAME_LENGTH: usize = 100;
const DEFAULT_PAGE_SIZE: i64 = 100;
const MAX_PAGE_SIZE: i64 = 500;
const CURRENCY: &str = "GEL";

fn hash_key(secret: &str) -> String {
    format!("{:x}", Sha256::digest(secret.as_bytes()))
}

pub async fn create_key(
    state: &AppState,
    partner_id: i32,
    name: &str,
) -> Result<PartnerApiKeyCreated> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_KEY_NAME_LENGTH {
        return Err(AppError::BadRequest(format!(
            "გასაღების დასახელება უნდა იყოს 1-დან {MAX_KEY_NAME_LENGTH} სიმბოლომდე"
        )));
    }

    let random: String = rand::rng()
        .sample_iter(Alphanumeric)
        .take(KEY_RANDOM_LENGTH)
        .map(char::from)
        .collect();
    let secret = format!("{KEY_PREFIX}{random}");
    let visible = &secret[..KEY_PREFIX.len() + KEY_VISIBLE_LENGTH];

    let key = partner_api_queries::create_api_key(
        &state.db,
        partner_id,
        name,
        visible,
        &hash_key(&secret),
    )
    .await?;

    Ok(PartnerApiKeyCreated { key, secret })
}

pub async fn authenticate(state: &AppState, secret: &str) -> Result<Partner> {
    let invalid = || AppError::Unauthorized("არასწორი ან გაუქმებული API გასაღები".to_string());

    if !secret.starts_with(KEY_PREFIX) {
        return Err(invalid());
    }

    let partner = partner_api_queries::find_partner_by_key_hash(&state.db, &hash_key(secret))
        .await?
        .ok_or_else(invalid)?;

    if !partner.is_active {
        return Err(AppError::Forbidden(
            "პარტნიორის ანგარიში დროებით შეჩერებულია".to_string(),
        ));
    }

    Ok(partner)
}

fn products_prefix(state: &AppState) -> &'static str {
    match state.environment {
        Environment::Staging => "products-staging",
        Environment::Main => "products-main",
    }
}

fn image_url(state: &AppState, image: &ProductImage) -> String {
    format!(
        "{}/{}/{}/{}.{}",
        state.assets_url,
        products_prefix(state),
        image.product_id,
        image.image_uuid,
        image.extension
    )
}

fn to_feed_product(
    state: &AppState,
    partner: &Partner,
    row: FeedRow,
    images: Vec<ProductImage>,
) -> PartnerFeedProduct {
    let product = row.product;
    let retail_price = item_price(product.price, product.discounted_price, None);

    let mut variants: Vec<PartnerFeedVariant> = Vec::new();
    for image in &images {
        let Some(color) = image.color.as_deref() else {
            continue;
        };
        let url = image_url(state, image);
        match variants
            .iter_mut()
            .find(|v| v.color.as_deref() == Some(color))
        {
            Some(variant) => {
                variant.stock = variant.stock.max(image.quantity);
                variant.images.push(url);
            }
            None => variants.push(PartnerFeedVariant {
                color: Some(color.to_string()),
                stock: image.quantity,
                images: vec![url],
            }),
        }
    }

    PartnerFeedProduct {
        stock: product.quantity,
        in_stock: product.quantity > 0,
        images: images.iter().map(|img| image_url(state, img)).collect(),
        partner_price: partner_price(retail_price, partner.discount_percent, &row.price_override),
        retail_price,
        currency: CURRENCY,
        categories: row.categories,
        variants,
        id: product.id,
        sku: product.sku,
        name: product.name,
        description: product.description,
        brand: product.brand_name,
        warranty: product.warranty,
        specifications: product.specifications,
        updated_at: product.updated_at,
    }
}

pub async fn build_feed(
    state: &AppState,
    partner: &Partner,
    params: &PartnerFeedQuery,
    paginate: bool,
) -> Result<PartnerFeedResponse> {
    let limit = params
        .limit
        .unwrap_or(DEFAULT_PAGE_SIZE)
        .clamp(1, MAX_PAGE_SIZE);
    let offset = params.offset.unwrap_or(0).max(0);

    let rows = partner_api_queries::feed_products(
        &state.db,
        partner.user_id,
        params,
        paginate.then_some((limit, offset)),
    )
    .await?;
    let total = rows.first().map(|r| r.total_count).unwrap_or(0);
    let (limit, offset) = if paginate {
        (limit, offset)
    } else {
        (total, 0)
    };

    Ok(PartnerFeedResponse {
        products: with_images(state, partner, rows).await?,
        total,
        limit,
        offset,
    })
}

pub async fn find_feed_product(
    state: &AppState,
    partner: &Partner,
    product_id: &str,
) -> Result<PartnerFeedProduct> {
    let params = PartnerFeedQuery {
        ids: vec![product_id.to_string()],
        ..Default::default()
    };
    let rows =
        partner_api_queries::feed_products(&state.db, partner.user_id, &params, Some((1, 0)))
            .await?;

    with_images(state, partner, rows)
        .await?
        .pop()
        .ok_or_else(|| AppError::NotFound("პროდუქტი ვერ მოიძებნა".to_string()))
}

async fn with_images(
    state: &AppState,
    partner: &Partner,
    rows: Vec<FeedRow>,
) -> Result<Vec<PartnerFeedProduct>> {
    let ids: Vec<String> = rows.iter().map(|r| r.product.id.clone()).collect();
    let mut images = products_queries::find_images_by_product_ids(&state.db, &ids).await?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let product_images = images.remove(&row.product.id).unwrap_or_default();
            to_feed_product(state, partner, row, product_images)
        })
        .collect())
}

fn escape_xml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if c < ' ' => {}
            c => out.push(c),
        }
    }
    out
}

fn push_element(xml: &mut String, indent: &str, tag: &str, value: &str) {
    let _ = writeln!(xml, "{indent}<{tag}>{}</{tag}>", escape_xml(value));
}

fn push_specifications(xml: &mut String, specifications: &serde_json::Value) {
    let Some(groups) = specifications.as_object().filter(|g| !g.is_empty()) else {
        return;
    };

    xml.push_str("    <specifications>\n");
    for (group, entries) in groups {
        let _ = writeln!(xml, "      <group name=\"{}\">", escape_xml(group));
        for entry in entries.as_array().into_iter().flatten() {
            let name = entry.get("name").and_then(|v| v.as_str()).unwrap_or_default();
            let value = entry
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let _ = writeln!(
                xml,
                "        <spec name=\"{}\">{}</spec>",
                escape_xml(name),
                escape_xml(value)
            );
        }
        xml.push_str("      </group>\n");
    }
    xml.push_str("    </specifications>\n");
}

pub fn render_feed_xml(products: &[PartnerFeedProduct]) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        xml,
        "<catalog generated_at=\"{}\" currency=\"{CURRENCY}\" count=\"{}\">",
        Utc::now().to_rfc3339(),
        products.len()
    );

    for product in products {
        xml.push_str("  <product>\n");
        push_element(&mut xml, "    ", "id", &product.id);
        push_element(&mut xml, "    ", "sku", &product.sku);
        push_element(&mut xml, "    ", "name", &product.name);
        push_element(
            &mut xml,
            "    ",
            "description",
            product.description.as_deref().unwrap_or_default(),
        );
        push_element(
            &mut xml,
            "    ",
            "brand",
            product.brand.as_deref().unwrap_or_default(),
        );
        push_element(
            &mut xml,
            "    ",
            "warranty",
            product.warranty.as_deref().unwrap_or_default(),
        );
        push_element(
            &mut xml,
            "    ",
            "retail_price",
            &product.retail_price.to_string(),
        );
        push_element(
            &mut xml,
            "    ",
            "partner_price",
            &product.partner_price.to_string(),
        );
        push_element(&mut xml, "    ", "stock", &product.stock.to_string());
        push_element(&mut xml, "    ", "in_stock", &product.in_stock.to_string());
        push_element(
            &mut xml,
            "    ",
            "updated_at",
            &product.updated_at.to_rfc3339(),
        );

        xml.push_str("    <categories>\n");
        for category in &product.categories {
            push_element(&mut xml, "      ", "category", category);
        }
        xml.push_str("    </categories>\n");

        xml.push_str("    <images>\n");
        for image in &product.images {
            push_element(&mut xml, "      ", "image", image);
        }
        xml.push_str("    </images>\n");

        xml.push_str("    <variants>\n");
        for variant in &product.variants {
            let _ = writeln!(
                xml,
                "      <variant color=\"{}\" stock=\"{}\">",
                escape_xml(variant.color.as_deref().unwrap_or_default()),
                variant.stock
            );
            for image in &variant.images {
                push_element(&mut xml, "        ", "image", image);
            }
            xml.push_str("      </variant>\n");
        }
        xml.push_str("    </variants>\n");

        push_specifications(&mut xml, &product.specifications);
        xml.push_str("  </product>\n");
    }

    xml.push_str("</catalog>\n");
    xml
}

fn from_tetri(amount: Option<i32>) -> Decimal {
    Decimal::new(amount.unwrap_or(0).into(), 2)
}

pub async fn to_api_orders(state: &AppState, orders: Vec<Order>) -> Result<Vec<PartnerApiOrder>> {
    let ids: Vec<i32> = orders.iter().map(|o| o.id).collect();
    let mut items: HashMap<i32, Vec<OrderItem>> = HashMap::new();
    for item in order_queries::get_items_for_orders(&state.db, &ids).await? {
        items.entry(item.order_id).or_default().push(item);
    }

    Ok(orders
        .into_iter()
        .map(|order| PartnerApiOrder {
            items: items
                .remove(&order.id)
                .unwrap_or_default()
                .into_iter()
                .map(|item| PartnerApiOrderItem {
                    product_id: item.product_id,
                    sku: item.product_sku,
                    name: item.product_name,
                    color: item.color,
                    quantity: item.quantity,
                    sale_price: item.price_at_purchase,
                    partner_price: item.partner_price,
                })
                .collect(),
            total: from_tetri(Some(order.amount)),
            delivery_price: from_tetri(order.delivery_price),
            commission: from_tetri(order.partner_commission),
            order_id: order.order_id,
            external_order_id: order.external_order_id,
            status: order.status,
            created_at: order.created_at,
            updated_at: order.updated_at,
        })
        .collect())
}

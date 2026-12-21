use std::collections::HashMap;

use rust_decimal::Decimal;
use sqlx::{PgPool, Postgres, QueryBuilder};

use crate::{
    error::{AppError, Result},
    models::{
        COMMISSION_EARNED_STATUSES, COMMISSION_VOID_STATUSES, CustomerInfo, Order, OrderItemData,
        OrderPartner, OrderSource, Partner, PartnerOrderQuery, PartnerOverview, PartnerPayout,
        PartnerPriceOverride, PartnerProductDiscount, PartnerQuery, PartnerRequest,
        PartnerSearchResponse, UserRole,
    },
    queries::{order_queries, products_queries::escape_like},
};

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

pub const RETAIL_PRICE_SQL: &str =
    "(CASE WHEN p.discounted_price < p.price THEN p.discounted_price ELSE p.price END)";

fn owned(statuses: &[&str]) -> Vec<String> {
    statuses.iter().map(|s| s.to_string()).collect()
}

fn push_overview_select(builder: &mut QueryBuilder<'_, Postgres>) {
    builder.push(
        "SELECT p.*, u.name, u.email, s.order_count, s.earned, s.pending, pp.paid,
            s.earned - pp.paid AS balance",
    );
}

fn push_overview_from(builder: &mut QueryBuilder<'_, Postgres>) {
    builder.push(
        " FROM partners p
          JOIN users u ON u.id = p.user_id
          CROSS JOIN LATERAL (
              SELECT COUNT(*) AS order_count,
                  COALESCE(SUM(o.partner_commission) FILTER (WHERE o.status = ANY(",
    );
    builder.push_bind(owned(&COMMISSION_EARNED_STATUSES));
    builder.push(
        ")), 0)::BIGINT AS earned,
                  COALESCE(SUM(o.partner_commission) FILTER (WHERE o.status <> ALL(",
    );
    builder.push_bind(owned(&COMMISSION_EARNED_STATUSES));
    builder.push(") AND o.status <> ALL(");
    builder.push_bind(owned(&COMMISSION_VOID_STATUSES));
    builder.push(
        ")), 0)::BIGINT AS pending
              FROM orders o
              WHERE o.partner_id = p.user_id
          ) s
          CROSS JOIN LATERAL (
              SELECT COALESCE(SUM(amount), 0)::BIGINT AS paid
              FROM partner_payouts
              WHERE partner_id = p.user_id
          ) pp
          WHERE 1=1",
    );
}

pub async fn find_partner(pool: &PgPool, user_id: i32) -> Result<Option<Partner>> {
    let partner = sqlx::query_as::<_, Partner>("SELECT * FROM partners WHERE user_id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await?;

    Ok(partner)
}

pub async fn get_overview(pool: &PgPool, user_id: i32) -> Result<Option<PartnerOverview>> {
    let mut builder = QueryBuilder::<Postgres>::new("");
    push_overview_select(&mut builder);
    push_overview_from(&mut builder);
    builder.push(" AND p.user_id = ");
    builder.push_bind(user_id);

    let overview = builder
        .build_query_as::<PartnerOverview>()
        .fetch_optional(pool)
        .await?;

    Ok(overview)
}

pub async fn search_partners(pool: &PgPool, params: PartnerQuery) -> Result<PartnerSearchResponse> {
    let limit = params.limit.unwrap_or(DEFAULT_PAGE_SIZE).clamp(1, MAX_PAGE_SIZE);
    let offset = params.offset.unwrap_or(0).max(0);

    let mut builder = QueryBuilder::<Postgres>::new("");
    push_overview_select(&mut builder);
    builder.push(", COUNT(*) OVER() AS total_count");
    push_overview_from(&mut builder);

    if let Some(search) = params
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pattern = format!("%{}%", escape_like(search));
        builder.push(" AND (p.company_name ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR u.name ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR u.email ILIKE ");
        builder.push_bind(pattern);
        builder.push(")");
    }

    if let Some(is_active) = params.is_active {
        builder.push(" AND p.is_active = ");
        builder.push_bind(is_active);
    }

    builder.push(" ORDER BY p.created_at DESC LIMIT ");
    builder.push_bind(limit);
    builder.push(" OFFSET ");
    builder.push_bind(offset);

    #[derive(sqlx::FromRow)]
    struct Row {
        #[sqlx(flatten)]
        overview: PartnerOverview,
        total_count: i64,
    }

    let rows = builder.build_query_as::<Row>().fetch_all(pool).await?;
    let total = rows.first().map(|r| r.total_count).unwrap_or(0);

    Ok(PartnerSearchResponse {
        partners: rows.into_iter().map(|r| r.overview).collect(),
        total,
        limit,
        offset,
    })
}

pub async fn create_partner(pool: &PgPool, user_id: i32, req: &PartnerRequest) -> Result<Partner> {
    let mut tx = pool.begin().await?;

    let role = sqlx::query_scalar::<_, UserRole>("SELECT role FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("მომხმარებელი id-ით {} ვერ მოიძებნა", user_id)))?;

    if !matches!(role, UserRole::User | UserRole::Partner) {
        return Err(AppError::Conflict(
            "პარტნიორად შესაძლებელია მხოლოდ რიგითი მომხმარებლის დანიშვნა".to_string(),
        ));
    }

    let partner = sqlx::query_as::<_, Partner>(
        "INSERT INTO partners (user_id, company_name, website, phone_number, iban, discount_percent, is_active, note)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (user_id) DO NOTHING
         RETURNING *",
    )
    .bind(user_id)
    .bind(req.company_name.trim())
    .bind(req.website.as_deref())
    .bind(req.phone_number.as_deref())
    .bind(req.iban.as_deref())
    .bind(req.discount_percent)
    .bind(req.is_active)
    .bind(req.note.as_deref())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| AppError::Conflict("ეს მომხმარებელი უკვე პარტნიორია".to_string()))?;

    sqlx::query("UPDATE users SET role = 'partner', updated_at = NOW() WHERE id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(partner)
}

pub async fn update_partner(
    pool: &PgPool,
    user_id: i32,
    req: &PartnerRequest,
) -> Result<Option<Partner>> {
    let partner = sqlx::query_as::<_, Partner>(
        "UPDATE partners SET company_name = $1, website = $2, phone_number = $3, iban = $4,
            discount_percent = $5, is_active = $6, note = $7, updated_at = NOW()
         WHERE user_id = $8
         RETURNING *",
    )
    .bind(req.company_name.trim())
    .bind(req.website.as_deref())
    .bind(req.phone_number.as_deref())
    .bind(req.iban.as_deref())
    .bind(req.discount_percent)
    .bind(req.is_active)
    .bind(req.note.as_deref())
    .bind(user_id)
    .fetch_optional(pool)
    .await?;

    Ok(partner)
}

pub async fn list_product_discounts(
    pool: &PgPool,
    partner_id: i32,
) -> Result<Vec<PartnerProductDiscount>> {
    let discounts = sqlx::query_as::<_, PartnerProductDiscount>(&format!(
        "SELECT d.product_id, p.name AS product_name, p.sku, p.cable_type_id,
                img.image_uuid, img.extension AS image_extension,
                {RETAIL_PRICE_SQL} AS retail_price,
                d.discount_percent, d.discounted_price, d.updated_at
         FROM partner_product_discounts d
         JOIN products p ON p.id = d.product_id
         LEFT JOIN LATERAL (
             SELECT pi.image_uuid, pi.extension
             FROM product_images pi
             WHERE pi.product_id = p.id
             ORDER BY pi.is_primary DESC, pi.created_at
             LIMIT 1
         ) img ON TRUE
         WHERE d.partner_id = $1
         ORDER BY d.created_at DESC, d.product_id"
    ))
    .bind(partner_id)
    .fetch_all(pool)
    .await?;

    Ok(discounts)
}

pub async fn find_price_overrides(
    pool: &PgPool,
    partner_id: i32,
    product_ids: &[String],
) -> Result<HashMap<String, PartnerPriceOverride>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        product_id: String,
        #[sqlx(flatten)]
        price_override: PartnerPriceOverride,
    }

    let rows = sqlx::query_as::<_, Row>(
        "SELECT product_id, discount_percent AS custom_discount_percent,
                discounted_price AS custom_price
         FROM partner_product_discounts
         WHERE partner_id = $1 AND product_id = ANY($2)",
    )
    .bind(partner_id)
    .bind(product_ids)
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .map(|r| (r.product_id, r.price_override))
        .collect())
}

pub async fn upsert_product_discount(
    pool: &PgPool,
    partner_id: i32,
    product_id: &str,
    discount_percent: Option<Decimal>,
    discounted_price: Option<Decimal>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO partner_product_discounts (partner_id, product_id, discount_percent, discounted_price)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (partner_id, product_id) DO UPDATE
         SET discount_percent = EXCLUDED.discount_percent,
             discounted_price = EXCLUDED.discounted_price,
             updated_at = NOW()",
    )
    .bind(partner_id)
    .bind(product_id)
    .bind(discount_percent)
    .bind(discounted_price)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn delete_product_discount(
    pool: &PgPool,
    partner_id: i32,
    product_id: &str,
) -> Result<u64> {
    let result = sqlx::query(
        "DELETE FROM partner_product_discounts WHERE partner_id = $1 AND product_id = $2",
    )
    .bind(partner_id)
    .bind(product_id)
    .execute(pool)
    .await?;

    Ok(result.rows_affected())
}

pub async fn list_payouts(pool: &PgPool, partner_id: i32) -> Result<Vec<PartnerPayout>> {
    let payouts = sqlx::query_as::<_, PartnerPayout>(
        "SELECT pp.*, u.name AS created_by_name
         FROM partner_payouts pp
         LEFT JOIN users u ON u.id = pp.created_by_user_id
         WHERE pp.partner_id = $1
         ORDER BY pp.created_at DESC, pp.id DESC",
    )
    .bind(partner_id)
    .fetch_all(pool)
    .await?;

    Ok(payouts)
}

pub async fn create_payout(
    pool: &PgPool,
    partner_id: i32,
    amount: Option<i32>,
    note: Option<&str>,
    created_by_user_id: i32,
) -> Result<PartnerPayout> {
    let mut tx = pool.begin().await?;

    sqlx::query("SELECT 1 FROM partners WHERE user_id = $1 FOR UPDATE")
        .bind(partner_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("პარტნიორი ვერ მოიძებნა".to_string()))?;

    let balance: i64 = sqlx::query_scalar(
        "SELECT
            COALESCE((SELECT SUM(partner_commission) FROM orders
                      WHERE partner_id = $1 AND status = ANY($2)), 0)::BIGINT
          - COALESCE((SELECT SUM(amount) FROM partner_payouts WHERE partner_id = $1), 0)::BIGINT",
    )
    .bind(partner_id)
    .bind(owned(&COMMISSION_EARNED_STATUSES))
    .fetch_one(&mut *tx)
    .await?;

    let amount = match amount {
        Some(amount) => amount as i64,
        None if balance <= 0 => {
            return Err(AppError::BadRequest(
                "პარტნიორს გასაცემი ბალანსი არ აქვს".to_string(),
            ));
        }
        None => balance,
    };

    if amount <= 0 {
        return Err(AppError::BadRequest(
            "გასაცემი თანხა უნდა იყოს დადებითი".to_string(),
        ));
    }
    if amount > balance {
        return Err(AppError::BadRequest(
            "გასაცემი თანხა აღემატება პარტნიორის ბალანსს".to_string(),
        ));
    }

    let id: i32 = sqlx::query_scalar(
        "INSERT INTO partner_payouts (partner_id, amount, note, created_by_user_id)
         VALUES ($1, $2, $3, $4)
         RETURNING id",
    )
    .bind(partner_id)
    .bind(amount as i32)
    .bind(note)
    .bind(created_by_user_id)
    .fetch_one(&mut *tx)
    .await?;

    let payout = sqlx::query_as::<_, PartnerPayout>(
        "SELECT pp.*, u.name AS created_by_name
         FROM partner_payouts pp
         LEFT JOIN users u ON u.id = pp.created_by_user_id
         WHERE pp.id = $1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(payout)
}

pub async fn delete_payout(pool: &PgPool, partner_id: i32, payout_id: i32) -> Result<u64> {
    let result = sqlx::query("DELETE FROM partner_payouts WHERE id = $1 AND partner_id = $2")
        .bind(payout_id)
        .bind(partner_id)
        .execute(pool)
        .await?;

    Ok(result.rows_affected())
}

pub async fn get_order_partners(
    pool: &PgPool,
    partner_ids: &[i32],
) -> Result<HashMap<i32, OrderPartner>> {
    if partner_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let partners = sqlx::query_as::<_, OrderPartner>(
        "SELECT p.user_id AS id, p.company_name, u.name, u.email, p.phone_number
         FROM partners p
         JOIN users u ON u.id = p.user_id
         WHERE p.user_id = ANY($1)",
    )
    .bind(partner_ids)
    .fetch_all(pool)
    .await?;

    Ok(partners.into_iter().map(|p| (p.id, p)).collect())
}

pub struct NewPartnerOrder<'a> {
    pub partner_id: i32,
    pub order_id: &'a str,
    pub amount: i32,
    pub delivery_price: i32,
    pub commission: i32,
    pub customer: &'a CustomerInfo,
    pub email: &'a str,
    pub phone_number: &'a str,
    pub secondary_phone_number: Option<&'a str>,
    pub address: &'a str,
    pub city: Option<&'a str>,
    pub region: Option<&'a str>,
    pub details: Option<&'a str>,
    pub delivery_type: &'a str,
    pub delivery_time: &'a str,
    pub comment: Option<&'a str>,
    pub payment_method: &'a str,
    pub external_order_id: Option<&'a str>,
}

pub async fn create_partner_order(
    pool: &PgPool,
    order: &NewPartnerOrder<'_>,
    items: &[OrderItemData],
) -> Result<Order> {
    let mut tx = pool.begin().await?;
    let customer = order.customer.columns();

    let created = sqlx::query_as::<_, Order>(
        "INSERT INTO orders (user_id, order_id, amount, status, customer_type, customer_name, customer_surname,
         organization_type, organization_name, organization_code, email, phone_number, secondary_phone_number,
         address, city, region, details, delivery_type, delivery_time, delivery_price, comment, payment_method,
         source, created_by_user_id, partner_id, partner_commission, external_order_id)
         VALUES ($1, $2, $3, 'pending', $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18,
                 $19, $20, $21, $22, $1, $1, $23, $24)
         RETURNING *",
    )
    .bind(order.partner_id)
    .bind(order.order_id)
    .bind(order.amount)
    .bind(customer.customer_type)
    .bind(customer.customer_name)
    .bind(customer.customer_surname)
    .bind(customer.organization_type)
    .bind(customer.organization_name)
    .bind(customer.organization_code)
    .bind(order.email)
    .bind(order.phone_number)
    .bind(order.secondary_phone_number)
    .bind(order.address)
    .bind(order.city)
    .bind(order.region)
    .bind(order.details)
    .bind(order.delivery_type)
    .bind(order.delivery_time)
    .bind(order.delivery_price)
    .bind(order.comment)
    .bind(order.payment_method)
    .bind(OrderSource::Web.as_str())
    .bind(order.commission)
    .bind(order.external_order_id)
    .fetch_one(&mut *tx)
    .await?;

    order_queries::insert_order_items(&mut tx, created.id, items).await?;

    tx.commit().await?;
    Ok(created)
}

pub async fn find_by_external_order_id(
    pool: &PgPool,
    partner_id: i32,
    external_order_id: &str,
) -> Result<Option<Order>> {
    let order = sqlx::query_as::<_, Order>(
        "SELECT * FROM orders WHERE partner_id = $1 AND external_order_id = $2",
    )
    .bind(partner_id)
    .bind(external_order_id)
    .fetch_optional(pool)
    .await?;

    Ok(order)
}

pub async fn get_partner_order(
    pool: &PgPool,
    partner_id: i32,
    order_id: &str,
) -> Result<Option<Order>> {
    let order = sqlx::query_as::<_, Order>(
        "SELECT * FROM orders
         WHERE partner_id = $1 AND (order_id = $2 OR external_order_id = $2)
         ORDER BY order_id = $2 DESC
         LIMIT 1",
    )
    .bind(partner_id)
    .bind(order_id)
    .fetch_optional(pool)
    .await?;

    Ok(order)
}

pub async fn search_partner_orders(
    pool: &PgPool,
    partner_id: i32,
    params: &PartnerOrderQuery,
) -> Result<(Vec<Order>, i64, i64, i64)> {
    let limit = params.limit.unwrap_or(DEFAULT_PAGE_SIZE).clamp(1, MAX_PAGE_SIZE);
    let offset = params.offset.unwrap_or(0).max(0);

    let mut builder = QueryBuilder::<Postgres>::new(
        "SELECT *, COUNT(*) OVER() AS total_count FROM orders WHERE partner_id = ",
    );
    builder.push_bind(partner_id);

    if let Some(search) = params
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pattern = format!("%{}%", escape_like(search));
        builder.push(" AND (order_id ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR external_order_id ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR customer_name ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR customer_surname ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR phone_number ILIKE ");
        builder.push_bind(pattern);
        builder.push(")");
    }

    if let Some(status) = params.status.as_deref() {
        let statuses: Vec<String> = status
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
        if !statuses.is_empty() {
            builder.push(" AND status = ANY(");
            builder.push_bind(statuses);
            builder.push(")");
        }
    }

    builder.push(" ORDER BY created_at DESC LIMIT ");
    builder.push_bind(limit);
    builder.push(" OFFSET ");
    builder.push_bind(offset);

    #[derive(sqlx::FromRow)]
    struct Row {
        #[sqlx(flatten)]
        order: Order,
        total_count: i64,
    }

    let rows = builder.build_query_as::<Row>().fetch_all(pool).await?;
    let total = rows.first().map(|r| r.total_count).unwrap_or(0);

    Ok((rows.into_iter().map(|r| r.order).collect(), total, limit, offset))
}

use std::collections::HashMap;

use rust_decimal::Decimal;
use sqlx::{PgPool, Postgres, QueryBuilder};

use crate::{
    error::{AppError, Result},
    models::{
        Order, OrderReferrer, REFERRAL_EARNED_STATUSES, REFERRAL_UNPAID_STATUSES,
        REFERRAL_VOID_STATUSES, ReferralAccount, ReferralOrder, ReferralOverview, ReferralPayout,
        ReferralPayoutStatus, ReferralQuery, ReferralSearchResponse, ReferralSettings,
        ReferralSettingsRequest, ReferralSummary, ReferralUpdateRequest,
    },
    queries::products_queries::escape_like,
};

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;
const ORDER_LIST_LIMIT: i64 = 200;

fn owned(statuses: &[&str]) -> Vec<String> {
    statuses.iter().map(|s| s.to_string()).collect()
}

fn not_found() -> AppError {
    AppError::NotFound("რეფერალი ვერ მოიძებნა".to_string())
}

fn push_overview_from(builder: &mut QueryBuilder<'_, Postgres>) {
    builder.push(
        " FROM referral_accounts r
          JOIN users u ON u.id = r.user_id
          CROSS JOIN LATERAL (
              SELECT COUNT(*) FILTER (WHERE o.status <> ALL(",
    );
    builder.push_bind(owned(&REFERRAL_UNPAID_STATUSES));
    builder.push(
        ")) AS order_count,
                  COALESCE(SUM(o.referral_reward) FILTER (WHERE o.status = ANY(",
    );
    builder.push_bind(owned(&REFERRAL_EARNED_STATUSES));
    builder.push(
        ")), 0)::BIGINT AS earned,
                  COALESCE(SUM(o.referral_reward) FILTER (WHERE o.status <> ALL(",
    );
    builder.push_bind(owned(&REFERRAL_EARNED_STATUSES));
    builder.push(") AND o.status <> ALL(");
    builder.push_bind(owned(&REFERRAL_VOID_STATUSES));
    builder.push(
        ")), 0)::BIGINT AS pending
              FROM orders o
              WHERE o.referrer_id = r.user_id
          ) s
          CROSS JOIN LATERAL (
              SELECT COALESCE(SUM(amount), 0)::BIGINT AS paid, MAX(created_at) AS last_paid_at
              FROM referral_payouts
              WHERE referrer_id = r.user_id
          ) rp
          WHERE 1=1",
    );
}

const OVERVIEW_COLUMNS: &str = "SELECT r.*, u.name, u.email, s.order_count, s.earned, s.pending,
    rp.paid, rp.last_paid_at, s.earned - rp.paid AS balance";

const DUE_CONDITION: &str = "s.earned > rp.paid";
const PAID_CONDITION: &str = "rp.paid > 0 AND s.earned <= rp.paid";

pub async fn get_settings(pool: &PgPool) -> Result<ReferralSettings> {
    let settings = sqlx::query_as::<_, ReferralSettings>(
        "SELECT is_enabled, discount_percent, reward_percent, updated_at FROM referral_settings",
    )
    .fetch_one(pool)
    .await?;

    Ok(settings)
}

pub async fn update_settings(
    pool: &PgPool,
    req: &ReferralSettingsRequest,
) -> Result<ReferralSettings> {
    let settings = sqlx::query_as::<_, ReferralSettings>(
        "UPDATE referral_settings
         SET is_enabled = $1, discount_percent = $2, reward_percent = $3, updated_at = NOW()
         RETURNING is_enabled, discount_percent, reward_percent, updated_at",
    )
    .bind(req.is_enabled)
    .bind(req.discount_percent)
    .bind(req.reward_percent)
    .fetch_one(pool)
    .await?;

    Ok(settings)
}

pub async fn find_by_code(pool: &PgPool, code: &str) -> Result<Option<ReferralAccount>> {
    let account =
        sqlx::query_as::<_, ReferralAccount>("SELECT * FROM referral_accounts WHERE code = $1")
            .bind(code)
            .fetch_optional(pool)
            .await?;

    Ok(account)
}

pub async fn find_by_user_id(pool: &PgPool, user_id: i32) -> Result<Option<ReferralAccount>> {
    let account =
        sqlx::query_as::<_, ReferralAccount>("SELECT * FROM referral_accounts WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await?;

    Ok(account)
}

pub async fn insert_account(pool: &PgPool, user_id: i32, code: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO referral_accounts (user_id, code) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(code)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn update_bank_details(
    pool: &PgPool,
    user_id: i32,
    iban: &str,
    account_holder: &str,
) -> Result<()> {
    let result = sqlx::query(
        "UPDATE referral_accounts
         SET iban = $1, account_holder = $2, updated_at = NOW()
         WHERE user_id = $3",
    )
    .bind(iban)
    .bind(account_holder)
    .bind(user_id)
    .execute(pool)
    .await?;

    if result.rows_affected() == 0 {
        return Err(not_found());
    }
    Ok(())
}

pub async fn update_account(
    pool: &PgPool,
    user_id: i32,
    req: &ReferralUpdateRequest,
) -> Result<()> {
    let result = sqlx::query(
        "UPDATE referral_accounts
         SET discount_percent = $1, reward_percent = $2, is_active = $3,
             code = COALESCE($4, code), updated_at = NOW()
         WHERE user_id = $5",
    )
    .bind(req.discount_percent)
    .bind(req.reward_percent)
    .bind(req.is_active)
    .bind(req.code.as_deref())
    .bind(user_id)
    .execute(pool)
    .await
    .map_err(|e| match e.as_database_error() {
        Some(db_error) if db_error.is_unique_violation() => {
            AppError::Conflict("ეს კოდი უკვე დაკავებულია".to_string())
        }
        _ => AppError::DatabaseError(e),
    })?;

    if result.rows_affected() == 0 {
        return Err(not_found());
    }
    Ok(())
}

pub async fn delete_account(pool: &PgPool, user_id: i32) -> Result<()> {
    let result = sqlx::query("DELETE FROM referral_accounts WHERE user_id = $1")
        .bind(user_id)
        .execute(pool)
        .await?;

    if result.rows_affected() == 0 {
        return Err(not_found());
    }
    Ok(())
}

pub async fn get_summary(pool: &PgPool) -> Result<ReferralSummary> {
    let mut builder = QueryBuilder::<Postgres>::new(format!(
        "SELECT COUNT(*) AS total_count,
                COUNT(*) FILTER (WHERE {DUE_CONDITION}) AS due_count,
                COUNT(*) FILTER (WHERE {PAID_CONDITION}) AS paid_count,
                COALESCE(SUM(s.earned - rp.paid) FILTER (WHERE {DUE_CONDITION}), 0)::BIGINT AS due_amount,
                COALESCE(SUM(s.pending), 0)::BIGINT AS pending_amount,
                COALESCE(SUM(rp.paid), 0)::BIGINT AS paid_amount"
    ));
    push_overview_from(&mut builder);

    let summary = builder
        .build_query_as::<ReferralSummary>()
        .fetch_one(pool)
        .await?;

    Ok(summary)
}

pub async fn get_overview(pool: &PgPool, user_id: i32) -> Result<Option<ReferralOverview>> {
    let mut builder = QueryBuilder::<Postgres>::new(OVERVIEW_COLUMNS);
    push_overview_from(&mut builder);
    builder.push(" AND r.user_id = ");
    builder.push_bind(user_id);

    let overview = builder
        .build_query_as::<ReferralOverview>()
        .fetch_optional(pool)
        .await?;

    Ok(overview)
}

pub async fn search(pool: &PgPool, params: ReferralQuery) -> Result<ReferralSearchResponse> {
    let limit = params.limit.unwrap_or(DEFAULT_PAGE_SIZE).clamp(1, MAX_PAGE_SIZE);
    let offset = params.offset.unwrap_or(0).max(0);

    let mut builder = QueryBuilder::<Postgres>::new(OVERVIEW_COLUMNS);
    builder.push(", COUNT(*) OVER() AS total_count");
    push_overview_from(&mut builder);

    if let Some(search) = params
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pattern = format!("%{}%", escape_like(search));
        builder.push(" AND (u.name ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR u.email ILIKE ");
        builder.push_bind(pattern.clone());
        builder.push(" OR r.code ILIKE ");
        builder.push_bind(pattern);
        builder.push(")");
    }

    if let Some(status) = params.status {
        builder.push(" AND ");
        builder.push(match status {
            ReferralPayoutStatus::Due => DUE_CONDITION,
            ReferralPayoutStatus::Paid => PAID_CONDITION,
        });
    }

    builder.push(
        " ORDER BY GREATEST(s.earned - rp.paid, 0) DESC, rp.last_paid_at DESC NULLS LAST,
          r.created_at DESC, r.user_id LIMIT ",
    );
    builder.push_bind(limit);
    builder.push(" OFFSET ");
    builder.push_bind(offset);

    #[derive(sqlx::FromRow)]
    struct Row {
        #[sqlx(flatten)]
        overview: ReferralOverview,
        total_count: i64,
    }

    let rows = builder.build_query_as::<Row>().fetch_all(pool).await?;
    let total = rows.first().map(|r| r.total_count).unwrap_or(0);

    Ok(ReferralSearchResponse {
        referrals: rows.into_iter().map(|r| r.overview).collect(),
        total,
        limit,
        offset,
    })
}

pub async fn list_orders(pool: &PgPool, user_id: i32) -> Result<Vec<ReferralOrder>> {
    let orders = sqlx::query_as::<_, ReferralOrder>(
        "SELECT id, COALESCE(referral_reward, 0) AS reward, created_at,
                CASE WHEN status = ANY($2) THEN 'earned'
                     WHEN status = ANY($3) THEN 'void'
                     ELSE 'pending' END AS state
         FROM orders
         WHERE referrer_id = $1 AND status <> ALL($4)
         ORDER BY created_at DESC, id DESC
         LIMIT $5",
    )
    .bind(user_id)
    .bind(owned(&REFERRAL_EARNED_STATUSES))
    .bind(owned(&REFERRAL_VOID_STATUSES))
    .bind(owned(&REFERRAL_UNPAID_STATUSES))
    .bind(ORDER_LIST_LIMIT)
    .fetch_all(pool)
    .await?;

    Ok(orders)
}

pub async fn is_own_referral(
    pool: &PgPool,
    referrer_id: i32,
    user_id: Option<i32>,
    email: Option<&str>,
    phone_number: &str,
) -> Result<bool> {
    let own = sqlx::query_scalar::<_, bool>(
        "SELECT COALESCE($2 = $1, FALSE)
             OR EXISTS (SELECT 1 FROM users WHERE id = $1 AND lower(email) = lower($3))
             OR EXISTS (SELECT 1 FROM user_phone_numbers WHERE user_id = $1 AND phone_number = $4)",
    )
    .bind(referrer_id)
    .bind(user_id)
    .bind(email)
    .bind(phone_number)
    .fetch_one(pool)
    .await?;

    Ok(own)
}

pub async fn has_previous_order(
    pool: &PgPool,
    user_id: Option<i32>,
    phone_number: &str,
) -> Result<bool> {
    let exists = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (
            SELECT 1 FROM orders
            WHERE partner_id IS NULL
              AND status <> ALL($3)
              AND (user_id = $1
                   OR RIGHT(regexp_replace(phone_number, '[^0-9]', '', 'g'), 9) = RIGHT($2, 9))
        )",
    )
    .bind(user_id)
    .bind(phone_number)
    .bind(owned(&REFERRAL_VOID_STATUSES))
    .fetch_one(pool)
    .await?;

    Ok(exists)
}

const PAYOUT_COLUMNS: &str = "rp.id, rp.referrer_id, rp.amount, rp.iban, rp.account_holder,
    rp.note, u.name AS created_by_name, rp.created_at";

pub async fn list_payouts(pool: &PgPool, user_id: i32) -> Result<Vec<ReferralPayout>> {
    let payouts = sqlx::query_as::<_, ReferralPayout>(&format!(
        "SELECT {PAYOUT_COLUMNS}
         FROM referral_payouts rp
         LEFT JOIN users u ON u.id = rp.created_by_user_id
         WHERE rp.referrer_id = $1
         ORDER BY rp.created_at DESC, rp.id DESC"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await?;

    Ok(payouts)
}

pub async fn create_payout(
    pool: &PgPool,
    user_id: i32,
    amount: i32,
    note: Option<&str>,
    created_by_user_id: i32,
) -> Result<ReferralPayout> {
    let mut tx = pool.begin().await?;

    let account = sqlx::query_as::<_, ReferralAccount>(
        "SELECT * FROM referral_accounts WHERE user_id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(not_found)?;

    let (Some(iban), Some(account_holder)) = (account.iban, account.account_holder) else {
        return Err(AppError::BadRequest(
            "მომხმარებელს საბანკო რეკვიზიტები არ აქვს მითითებული".to_string(),
        ));
    };

    let balance: i64 = sqlx::query_scalar(
        "SELECT
            COALESCE((SELECT SUM(referral_reward) FROM orders
                      WHERE referrer_id = $1 AND status = ANY($2)), 0)::BIGINT
          - COALESCE((SELECT SUM(amount) FROM referral_payouts WHERE referrer_id = $1), 0)::BIGINT",
    )
    .bind(user_id)
    .bind(owned(&REFERRAL_EARNED_STATUSES))
    .fetch_one(&mut *tx)
    .await?;

    if i64::from(amount) > balance {
        return Err(AppError::BadRequest(
            "გასაცემი თანხა აღემატება ბალანსს".to_string(),
        ));
    }

    let id: i32 = sqlx::query_scalar(
        "INSERT INTO referral_payouts
            (referrer_id, amount, iban, account_holder, note, created_by_user_id)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING id",
    )
    .bind(user_id)
    .bind(amount)
    .bind(iban)
    .bind(account_holder)
    .bind(note)
    .bind(created_by_user_id)
    .fetch_one(&mut *tx)
    .await?;

    let payout = sqlx::query_as::<_, ReferralPayout>(&format!(
        "SELECT {PAYOUT_COLUMNS}
         FROM referral_payouts rp
         LEFT JOIN users u ON u.id = rp.created_by_user_id
         WHERE rp.id = $1"
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(payout)
}

pub async fn delete_payout(pool: &PgPool, user_id: i32, payout_id: i32) -> Result<u64> {
    let result = sqlx::query("DELETE FROM referral_payouts WHERE id = $1 AND referrer_id = $2")
        .bind(payout_id)
        .bind(user_id)
        .execute(pool)
        .await?;

    Ok(result.rows_affected())
}

pub async fn attach_order_referrers(
    pool: &PgPool,
    orders: &[&Order],
) -> Result<HashMap<i32, OrderReferrer>> {
    let user_ids: Vec<i32> = orders.iter().filter_map(|o| o.referrer_id).collect();
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let users: HashMap<i32, (String, String)> =
        sqlx::query_as::<_, (i32, String, String)>(
            "SELECT id, name, email FROM users WHERE id = ANY($1)",
        )
        .bind(&user_ids)
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(|(id, name, email)| (id, (name, email)))
        .collect();

    Ok(orders
        .iter()
        .filter_map(|order| {
            let id = order.referrer_id?;
            let (name, email) = users.get(&id)?.clone();
            let reward = order.referral_reward.unwrap_or(0);
            Some((order.id, OrderReferrer { id, name, email, reward }))
        })
        .collect())
}

pub fn percent_of(amount: Decimal, percent: Decimal) -> Decimal {
    (amount * percent / Decimal::ONE_HUNDRED).round_dp(2)
}

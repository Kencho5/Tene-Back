use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::models::CartItem;

pub const REFERRAL_EARNED_STATUSES: [&str; 3] = ["delivered", "finance_cleared", "sold_on_site"];

pub const REFERRAL_UNPAID_STATUSES: [&str; 5] =
    ["pending", "created", "processing", "declined", "expired"];

pub const REFERRAL_VOID_STATUSES: [&str; 8] = [
    "pending",
    "created",
    "processing",
    "declined",
    "expired",
    "cancelled",
    "refunded",
    "partially_refunded",
];

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReferralSettings {
    pub is_enabled: bool,
    pub discount_percent: Decimal,
    pub reward_percent: Decimal,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
pub struct ReferralSettingsRequest {
    pub is_enabled: bool,
    pub discount_percent: Decimal,
    pub reward_percent: Decimal,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReferralAccount {
    pub user_id: i32,
    pub code: String,
    pub iban: Option<String>,
    pub account_holder: Option<String>,
    pub discount_percent: Option<Decimal>,
    pub reward_percent: Option<Decimal>,
    pub is_active: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReferralBalance {
    pub order_count: i64,
    pub earned: i64,
    pub pending: i64,
    pub paid: i64,
    pub balance: i64,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReferralOverview {
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub account: ReferralAccount,
    pub name: String,
    pub email: String,
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub balance: ReferralBalance,
    pub last_paid_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ReferralSummary {
    pub total_count: i64,
    pub due_count: i64,
    pub paid_count: i64,
    pub due_amount: i64,
    pub pending_amount: i64,
    pub paid_amount: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferralPayoutStatus {
    Due,
    Paid,
}

#[derive(Debug, Serialize)]
pub struct ReferralProgram {
    pub is_enabled: bool,
}

#[derive(Debug, Serialize)]
pub struct ReferralProfile {
    pub is_enabled: bool,
    pub discount_percent: Decimal,
    pub reward_percent: Decimal,
    pub account: Option<ReferralProfileAccount>,
}

#[derive(Debug, Serialize)]
pub struct ReferralProfileAccount {
    pub code: String,
    pub iban: Option<String>,
    pub account_holder: Option<String>,
    pub is_active: bool,
    #[serde(flatten)]
    pub balance: ReferralBalance,
}

#[derive(Debug, Deserialize)]
pub struct ReferralBankDetailsRequest {
    pub iban: String,
    pub account_holder: String,
}

#[derive(Debug, Deserialize)]
pub struct ReferralCreateRequest {
    pub user_id: i32,
}

#[derive(Debug, Deserialize)]
pub struct ReferralUpdateRequest {
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub discount_percent: Option<Decimal>,
    #[serde(default)]
    pub reward_percent: Option<Decimal>,
    pub is_active: bool,
}

#[derive(Debug, Deserialize)]
pub struct ReferralQuery {
    pub search: Option<String>,
    pub status: Option<ReferralPayoutStatus>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct ReferralSearchResponse {
    pub referrals: Vec<ReferralOverview>,
    pub total: i64,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct ReferralOrder {
    pub id: i32,
    pub state: String,
    pub reward: i32,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ReferralPayout {
    pub id: i32,
    pub referrer_id: i32,
    pub amount: i32,
    pub iban: String,
    pub account_holder: String,
    pub note: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct ReferralUserPayout {
    pub id: i32,
    pub amount: i32,
    pub iban: String,
    pub created_at: DateTime<Utc>,
}

impl From<ReferralPayout> for ReferralUserPayout {
    fn from(payout: ReferralPayout) -> Self {
        Self {
            id: payout.id,
            amount: payout.amount,
            iban: payout.iban,
            created_at: payout.created_at,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ReferralPayoutRequest {
    pub amount: Decimal,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ReferralQuoteRequest {
    pub code: String,
    #[serde(default)]
    pub phone_number: Option<String>,
    #[serde(default)]
    pub phone_verification_token: Option<String>,
    pub items: Vec<CartItem>,
}

#[derive(Debug, Serialize)]
pub struct ReferralQuoteResponse {
    pub code: String,
    pub discount_percent: Decimal,
    pub discount: Decimal,
}

pub struct AppliedReferral {
    pub referrer_id: i32,
    pub code: String,
    pub discount_percent: Decimal,
    pub discount: Decimal,
    pub reward: Decimal,
}

#[derive(Debug, Clone, Serialize)]
pub struct OrderReferrer {
    pub id: i32,
    pub name: String,
    pub email: String,
    pub reward: i32,
}

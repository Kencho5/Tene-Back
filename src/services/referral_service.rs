use rust_decimal::{Decimal, prelude::ToPrimitive};

use crate::{
    AppState,
    error::{AppError, Result},
    models::{
        AppliedReferral, OrderItemData, ReferralAccount, ReferralBankDetailsRequest,
        ReferralProfile, ReferralProfileAccount,
    },
    queries::referral_queries,
    routes::orders::generate_order_id,
};

const MAX_CODE_ATTEMPTS: usize = 5;
const MAX_ACCOUNT_HOLDER_LEN: usize = 255;
const GEORGIAN_IBAN_LEN: usize = 22;

pub struct ReferralBuyer<'a> {
    pub user_id: Option<i32>,
    pub email: Option<&'a str>,
    pub phone_number: &'a str,
    pub phone_verified: bool,
}

fn invalid(message: &str) -> AppError {
    AppError::ReferralInvalid(message.to_string())
}

pub async fn get_profile(state: &AppState, user_id: i32) -> Result<ReferralProfile> {
    let settings = referral_queries::get_settings(&state.db).await?;
    let overview = referral_queries::get_overview(&state.db, user_id).await?;

    let custom_discount = overview.as_ref().and_then(|o| o.account.discount_percent);
    let custom_reward = overview.as_ref().and_then(|o| o.account.reward_percent);

    Ok(ReferralProfile {
        is_enabled: settings.is_enabled,
        discount_percent: custom_discount.unwrap_or(settings.discount_percent),
        reward_percent: custom_reward.unwrap_or(settings.reward_percent),
        account: overview.map(|o| ReferralProfileAccount {
            code: o.account.code,
            iban: o.account.iban,
            account_holder: o.account.account_holder,
            is_active: o.account.is_active,
            balance: o.balance,
        }),
    })
}

pub async fn ensure_account(state: &AppState, user_id: i32) -> Result<ReferralAccount> {
    for _ in 0..MAX_CODE_ATTEMPTS {
        if let Some(account) = referral_queries::find_by_user_id(&state.db, user_id).await? {
            return Ok(account);
        }
        referral_queries::insert_account(&state.db, user_id, &generate_order_id()).await?;
    }

    referral_queries::find_by_user_id(&state.db, user_id)
        .await?
        .ok_or_else(|| AppError::InternalError("რეფერალური კოდი ვერ შეიქმნა".to_string()))
}

pub async fn save_bank_details(
    state: &AppState,
    user_id: i32,
    req: &ReferralBankDetailsRequest,
) -> Result<()> {
    let iban = normalize_iban(&req.iban)?;
    let account_holder = req.account_holder.trim();
    if account_holder.is_empty() || account_holder.chars().count() > MAX_ACCOUNT_HOLDER_LEN {
        return Err(AppError::BadRequest(
            "ანგარიშის მფლობელის სახელი აუცილებელია".to_string(),
        ));
    }

    referral_queries::update_bank_details(&state.db, user_id, &iban, account_holder).await
}

fn normalize_iban(input: &str) -> Result<String> {
    let iban: String = input
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase();

    let bytes = iban.as_bytes();
    let well_formed = bytes.len() == GEORGIAN_IBAN_LEN
        && bytes.starts_with(b"GE")
        && bytes[2..4].iter().all(u8::is_ascii_digit)
        && bytes[4..6].iter().all(u8::is_ascii_uppercase)
        && bytes[6..].iter().all(u8::is_ascii_digit);

    if !well_formed || iban_checksum(bytes) != 1 {
        return Err(AppError::BadRequest("არასწორი IBAN".to_string()));
    }

    Ok(iban)
}

fn iban_checksum(iban: &[u8]) -> u32 {
    iban[4..]
        .iter()
        .chain(&iban[..4])
        .fold(0, |remainder, &byte| match byte {
            b'0'..=b'9' => (remainder * 10 + u32::from(byte - b'0')) % 97,
            _ => (remainder * 100 + u32::from(byte - b'A') + 10) % 97,
        })
}

pub async fn apply(
    state: &AppState,
    code: &str,
    buyer: &ReferralBuyer<'_>,
    items: &[OrderItemData],
) -> Result<AppliedReferral> {
    let settings = referral_queries::get_settings(&state.db).await?;
    if !settings.is_enabled {
        return Err(invalid("რეფერალური პროგრამა დროებით შეჩერებულია"));
    }

    let account = referral_queries::find_by_code(&state.db, &code.trim().to_uppercase())
        .await?
        .filter(|account| account.is_active)
        .ok_or_else(|| invalid("რეფერალური კოდი ვერ მოიძებნა"))?;

    if buyer.phone_verified {
        if referral_queries::is_own_referral(
            &state.db,
            account.user_id,
            buyer.user_id,
            buyer.email,
            buyer.phone_number,
        )
        .await?
        {
            return Err(invalid("საკუთარი რეფერალური კოდის გამოყენება შეუძლებელია"));
        }

        if referral_queries::has_previous_order(&state.db, buyer.user_id, buyer.phone_number)
            .await?
        {
            return Err(invalid("რეფერალური კოდი მოქმედებს მხოლოდ პირველ შეკვეთაზე"));
        }
    }

    let eligible: Decimal = items
        .iter()
        .filter(|item| item.combo.is_none())
        .map(|item| item.price * Decimal::from(item.quantity))
        .sum();

    if eligible <= Decimal::ZERO {
        return Err(invalid("რეფერალური კოდი კომბო შეთავაზებებზე არ მოქმედებს"));
    }

    let discount_percent = account.discount_percent.unwrap_or(settings.discount_percent);
    let reward_percent = account.reward_percent.unwrap_or(settings.reward_percent);
    let discount = referral_queries::percent_of(eligible, discount_percent);
    let reward = referral_queries::percent_of(eligible - discount, reward_percent);

    Ok(AppliedReferral {
        referrer_id: account.user_id,
        code: account.code,
        discount_percent,
        discount,
        reward,
    })
}

pub fn to_tetri(amount: Decimal) -> Result<i32> {
    (amount * Decimal::ONE_HUNDRED)
        .round()
        .to_i32()
        .ok_or_else(|| AppError::BadRequest("არასწორი თანხა".to_string()))
}

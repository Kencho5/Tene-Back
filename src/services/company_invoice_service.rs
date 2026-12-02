use chrono::{Duration, FixedOffset, NaiveDate, Utc};
use rust_decimal::{Decimal, RoundingStrategy};
use sqlx::PgExecutor;

use crate::{
    AppState,
    error::{AppError, Result},
    models::{
        Company, CompanyInvoice, InvoiceDelivery, PickupConfirmResponse, PickupStatus, WasteType,
    },
    queries::{
        company_pickup_queries::{self, LockedPickup},
        company_queries,
    },
    services::{
        company_storage::photo_key,
        email_service::{
            EmailAttachment, format_money, html_escape, send_html_email_with_attachments,
        },
        image_url_service::get_object_bytes,
    },
};

const NO_RECIPIENTS: &str = "ინვოისის მიმღები ელფოსტა მონიშნული არ არის";
const MAX_ATTACHMENTS_BYTES: usize = 15 * 1024 * 1024;

pub struct PickupPricing {
    pub tariff_id: Option<i32>,
    pub fixed_fee: Decimal,
    pub amount: Decimal,
    pub amount_overridden: bool,
}

fn round_money(amount: Decimal) -> Decimal {
    amount.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

pub fn today() -> NaiveDate {
    let tbilisi = FixedOffset::east_opt(4 * 3600).unwrap();
    Utc::now().with_timezone(&tbilisi).date_naive()
}

pub async fn price_pickup<'e>(
    ex: impl PgExecutor<'e>,
    company_id: i32,
    waste_type: WasteType,
    pickup_date: NaiveDate,
    manual_amount: Option<Decimal>,
) -> Result<PickupPricing> {
    let tariff =
        company_queries::tariff_for_date(ex, company_id, waste_type, pickup_date).await?;

    if let Some(amount) = manual_amount {
        if amount < Decimal::ZERO {
            return Err(AppError::BadRequest(
                "ღირებულება უარყოფითი ვერ იქნება".to_string(),
            ));
        }
        return Ok(PickupPricing {
            tariff_id: tariff.as_ref().map(|t| t.id),
            fixed_fee: Decimal::ZERO,
            amount: round_money(amount),
            amount_overridden: true,
        });
    }

    let tariff = tariff.ok_or_else(|| {
        AppError::BadRequest(format!(
            "{} — ამ თარიღისთვის ტარიფი განსაზღვრული არ არის. დაამატეთ ტარიფი ან მიუთითეთ ღირებულება",
            waste_type.label()
        ))
    })?;

    Ok(PickupPricing {
        tariff_id: Some(tariff.id),
        fixed_fee: tariff.fixed_fee,
        amount: round_money(tariff.fixed_fee),
        amount_overridden: false,
    })
}

pub async fn confirm_pickup(
    state: &AppState,
    pickup_id: i32,
    confirmed_by: i32,
    send_email: bool,
) -> Result<PickupConfirmResponse> {
    let mut tx = state.db.begin().await?;

    let mut pickup = company_pickup_queries::lock_pickup(&mut *tx, pickup_id)
        .await?
        .ok_or_else(|| AppError::NotFound("გატანა ვერ მოიძებნა".to_string()))?;

    if pickup.status == PickupStatus::Confirmed {
        return Err(AppError::Conflict("გატანა უკვე დადასტურებულია".to_string()));
    }

    if !pickup.amount_overridden {
        let pricing = price_pickup(
            &mut *tx,
            pickup.company_id,
            pickup.waste_type,
            pickup.pickup_date,
            None,
        )
        .await?;
        pickup.tariff_id = pricing.tariff_id;
        pickup.fixed_fee = pricing.fixed_fee;
        pickup.amount = pricing.amount;
    }

    company_pickup_queries::mark_pickup_confirmed(&mut *tx, &pickup, confirmed_by).await?;

    let company = company_queries::find_company(&mut *tx, pickup.company_id)
        .await?
        .ok_or_else(|| AppError::NotFound("კომპანია ვერ მოიძებნა".to_string()))?;

    let issue_date = today();
    let due_date = issue_date + Duration::days(company.payment_terms_days as i64);

    let (invoice_id, invoice_number) = company_pickup_queries::insert_invoice(
        &mut *tx,
        company.id,
        pickup.id,
        issue_date,
        due_date,
        pickup.amount,
    )
    .await?;

    let html = render_invoice(&company, &pickup, &invoice_number, issue_date, due_date);
    company_pickup_queries::set_invoice_html(&mut *tx, invoice_id, &html).await?;

    tx.commit().await?;

    let delivery = if send_email {
        deliver_invoice(state, invoice_id, Some(confirmed_by))
            .await
            .map_err(|e| tracing::error!("Invoice {} delivery failed: {}", invoice_number, e))
            .ok()
    } else {
        None
    };

    let pickup = company_pickup_queries::find_pickup(&state.db, pickup_id)
        .await?
        .ok_or_else(|| AppError::NotFound("გატანა ვერ მოიძებნა".to_string()))?;
    let invoice = company_pickup_queries::find_invoice(&state.db, invoice_id).await?;

    Ok(PickupConfirmResponse {
        pickup,
        invoice,
        delivery,
    })
}

pub async fn deliver_invoice(
    state: &AppState,
    invoice_id: i32,
    sent_by: Option<i32>,
) -> Result<InvoiceDelivery> {
    let invoice = company_pickup_queries::find_invoice(&state.db, invoice_id)
        .await?
        .ok_or_else(|| AppError::NotFound("ინვოისი ვერ მოიძებნა".to_string()))?;
    let html = company_pickup_queries::invoice_html(&state.db, invoice_id)
        .await?
        .unwrap_or_default();
    let recipients = company_queries::invoice_recipients(&state.db, invoice.company_id).await?;

    if recipients.is_empty() {
        return company_pickup_queries::record_delivery(
            &state.db,
            invoice_id,
            &recipients,
            Some(NO_RECIPIENTS),
            sent_by,
        )
        .await;
    }

    let to: Vec<&str> = recipients.iter().map(String::as_str).collect();
    let subject = format!("ინვოისი {} · Tene", invoice.invoice_number);
    let error = send_invoice_email(state, &invoice, &to, &subject, &html)
        .await
        .err()
        .map(|e| e.to_string());

    company_pickup_queries::record_delivery(
        &state.db,
        invoice_id,
        &recipients,
        error.as_deref(),
        sent_by,
    )
    .await
}

async fn send_invoice_email(
    state: &AppState,
    invoice: &CompanyInvoice,
    to: &[&str],
    subject: &str,
    html: &str,
) -> Result<()> {
    let photos = pickup_photo_attachments(state, invoice).await?;
    let mut batches = batch_attachments(photos).into_iter();

    send_html_email_with_attachments(
        &state.ses_client,
        to,
        subject,
        html,
        batches.next().unwrap_or_default(),
    )
    .await?;

    for batch in batches {
        let subject = format!("{} · ფოტოები", subject);
        let html = format!(
            "<p>ინვოისი {} — მიღება-ჩაბარების დამატებითი ფოტოები</p>",
            html_escape(&invoice.invoice_number)
        );
        send_html_email_with_attachments(&state.ses_client, to, &subject, &html, batch).await?;
    }
    Ok(())
}

async fn pickup_photo_attachments(
    state: &AppState,
    invoice: &CompanyInvoice,
) -> Result<Vec<EmailAttachment>> {
    let photos =
        company_pickup_queries::photos_for_pickups(&state.db, &[invoice.pickup_id]).await?;
    let mut attachments = Vec::with_capacity(photos.len());
    for photo in photos {
        let key = photo_key(
            state,
            invoice.company_id,
            photo.pickup_id,
            photo.photo_uuid,
            &photo.extension,
        );
        let data = get_object_bytes(&state.s3_client, &state.s3_bucket, &key)
            .await
            .map_err(|e| {
                tracing::error!("Pickup photo download failed for {}: {}", key, e);
                AppError::InternalError("ფოტოს ჩატვირთვა ვერ მოხერხდა".to_string())
            })?;
        let Some(data) = data else {
            tracing::warn!("Pickup photo {} was never uploaded, skipping", key);
            continue;
        };
        attachments.push(EmailAttachment {
            file_name: format!(
                "{}-{}.{}",
                invoice.invoice_number,
                attachments.len() + 1,
                photo.extension
            ),
            content_type: photo_content_type(&photo.extension),
            data,
        });
    }
    Ok(attachments)
}

fn photo_content_type(extension: &str) -> &'static str {
    match extension {
        "png" => "image/png",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        _ => "image/jpeg",
    }
}

fn batch_attachments(attachments: Vec<EmailAttachment>) -> Vec<Vec<EmailAttachment>> {
    let mut batches: Vec<Vec<EmailAttachment>> = Vec::new();
    let mut batch_size = 0;
    for attachment in attachments {
        let size = attachment.data.len();
        match batches.last_mut() {
            Some(batch) if batch_size + size <= MAX_ATTACHMENTS_BYTES => {
                batch_size += size;
                batch.push(attachment);
            }
            _ => {
                batch_size = size;
                batches.push(vec![attachment]);
            }
        }
    }
    batches
}

fn format_date(date: NaiveDate) -> String {
    date.format("%d.%m.%Y").to_string()
}

fn format_kg(quantity: Decimal) -> String {
    format!("{} კგ", quantity.normalize())
}

fn render_invoice(
    company: &Company,
    pickup: &LockedPickup,
    invoice_number: &str,
    issue_date: NaiveDate,
    due_date: NaiveDate,
) -> String {
    let service = format!("{} ნარჩენის გატანა", pickup.waste_type.label());
    let pickup_date = format_date(pickup.pickup_date);

    let rows = format!(
        "<tr><td>{}</td><td>{}</td><td class=\"num\">{}</td><td class=\"num\">{} ₾</td><td class=\"num\">{} ₾</td></tr>",
        html_escape(&service),
        pickup_date,
        format_kg(pickup.quantity_kg),
        format_money(pickup.amount),
        format_money(pickup.amount),
    );

    let address_block = pickup
        .address_snapshot
        .as_deref()
        .filter(|a| !a.trim().is_empty())
        .map(|a| format!("<div class=\"sub\">{}</div>", html_escape(a)))
        .unwrap_or_default();

    let payment_terms_block = company
        .payment_terms
        .as_deref()
        .filter(|t| !t.trim().is_empty())
        .map(|t| {
            format!(
                "<div class=\"note\"><strong>გადახდის პირობები:</strong> {}</div>",
                html_escape(t)
            )
        })
        .unwrap_or_default();

    include_str!("../utils/company_invoice.html")
        .replace("{{invoice_number}}", &html_escape(invoice_number))
        .replace("{{company_name}}", &html_escape(&company.name))
        .replace("{{company_type}}", company.company_type.label())
        .replace(
            "{{identification_code}}",
            &html_escape(&company.identification_code),
        )
        .replace("{{address_block}}", &address_block)
        .replace("{{issue_date}}", &format_date(issue_date))
        .replace("{{due_date}}", &format_date(due_date))
        .replace("{{items_rows}}", &rows)
        .replace("{{total}}", &format_money(pickup.amount))
        .replace("{{payment_terms_block}}", &payment_terms_block)
}

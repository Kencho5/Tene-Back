use chrono::{Datelike, FixedOffset, NaiveDateTime, Timelike, Utc, Weekday};
use serde::Deserialize;

use crate::error::{AppError, Result};
use crate::models::Order;

const SMS_SEND_URL: &str = "https://smsoffice.ge/api/v2/send/";
const ONE_HOUR_DELIVERY_CONTENT: &str =
    "თქვენი შეკვეთა დადასტურებულია, შეკვეთას მიიღებთ ერთი საათის განმავლობაში.";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SmsResponse {
    success: bool,
    message: Option<String>,
    error_code: i32,
}

pub async fn send_verification_code(
    api_key: &str,
    sender: &str,
    destination: &str,
    code: i32,
) -> Result<()> {
    let content = format!("თქვენი დამადასტურებელი კოდია {code}");
    send_sms(api_key, sender, destination, &content).await
}

pub async fn send_order_confirmation(
    api_key: &str,
    sender: &str,
    destination: &str,
    order: &Order,
) -> Result<()> {
    if is_one_hour_delivery(order) {
        return send_sms(api_key, sender, destination, ONE_HOUR_DELIVERY_CONTENT).await;
    }

    let tbilisi = FixedOffset::east_opt(4 * 3600).unwrap();
    let now = Utc::now().with_timezone(&tbilisi).naive_local();
    let content = order_confirmation_content(now);
    send_sms(api_key, sender, destination, &content).await
}

pub fn is_one_hour_delivery(order: &Order) -> bool {
    order.delivery_type != "pickup" && order.delivery_time == "same_day"
}

fn order_confirmation_content(now: NaiveDateTime) -> String {
    const MORNING_END_MINUTE: u32 = 11 * 60;
    const EVENING_START_MINUTE: u32 = 17 * 60 + 30;

    let minute = now.hour() * 60 + now.minute();
    let timing = if minute < MORNING_END_MINUTE {
        "დღეს,"
    } else if minute < EVENING_START_MINUTE {
        "მომდევნო სამუშაო დღეს,"
    } else if now.weekday() == Weekday::Sat {
        "ორშაბათს, დღის პირველ ნახევარში"
    } else {
        "მომდევნო სამუშაო დღის პირველ ნახევარში"
    };

    format!(
        "თქვენი შეკვეთა დადასტურებულია.\n\nამანათის სტატუსისა და მიწოდების ვადის შესახებ დამატებით ინფორმაციას მიიღებთ {timing} ოპერატორის მიერ შეკვეთის დამუშავების შემდეგ."
    )
}

pub async fn send_order_holiday_delay(
    api_key: &str,
    sender: &str,
    destination: &str,
) -> Result<()> {
    let content = "საახალწლო დასვენების პერიოდში, შეკვეთების მიწოდება განახლდება 4 იანვრიდან.\n\nსამუშაო პროცესის განახლების შემდეგ მიიღებთ დამატებით ინფორმაციას, თქვენი ამანათის სტატუსის შესახებ.";
    send_sms(api_key, sender, destination, content).await
}

pub async fn send_order_shipped(
    api_key: &str,
    sender: &str,
    destination: &str,
    order: &Order,
) -> Result<()> {
    let content = match order.status.as_str() {
        "shipped_location" => format!(
            "თქვენი შეკვეთა #{} გადაეცა საკურიერო კომპანიას და მოგეწოდებათ 1-2 სამუშაო დღეში",
            order.order_id
        ),
        "shipped_location_same_day" => {
            "თქვენი ამანათი გადაეცა საკურიერო კომპანია „ლოკაციას“. მიწოდება განხორციელდება დღეს, დღის ბოლომდე."
                .to_string()
        }
        "shipped_location_next_day" => {
            "თქვენი ამანათი გადაეცა საკურიერო კომპანია „ლოკაციას“. მიწოდება განხორციელდება მომდევნო სამუშაო დღეს."
                .to_string()
        }
        "shipped_location_rustavi_ponichala" => {
            "თქვენი ამანათი გადაეცა საკურიერო კომპანია ლოკაციას, მიწოდება განხორციელდება ორშაბათს."
                .to_string()
        }
        "shipped_same_day" => format!(
            "თქვენი შეკვეთა #{} გადაეცა საკურიერო კომპანიას და მოგეწოდებათ დღესვე",
            order.order_id
        ),
        "shipped_one_hour" => ONE_HOUR_DELIVERY_CONTENT.to_string(),
        "shipped_onway" => {
            "თქვენს მიერ ტენეში შეძენილი ამანათი გადაეცა საკურიერო კომპანია Onway-ს.\n\nმიწოდება განხორციელდება 2–3 სამუშაო დღის განმავლობაში.\n\nამანათის ადგილმდებარეობის და სტატუსის შესახებ დამატებით მიიღებთ SMS შეტყობინებას კომპანია Onway-სგან.\n\nმიწოდებასთან დაკავშირებული დამატებითი კითხვების ან ამანათის სტატუსის სატელეფონოდ გადასამოწმებლად დაუკავშირდით Onway-ს:\n\nტელეფონი: 0322 00 48 48\nვებგვერდი: https://onway.ge/"
                .to_string()
        }
        _ => format!(
            "თქვენი შეკვეთა #{} გადაეცა საკურიერო კომპანიას",
            order.order_id
        ),
    };
    send_sms(api_key, sender, destination, &content).await
}

async fn send_sms(api_key: &str, sender: &str, destination: &str, content: &str) -> Result<()> {
    let response = reqwest::Client::new()
        .post(SMS_SEND_URL)
        .form(&[
            ("key", api_key),
            ("destination", destination),
            ("sender", sender),
            ("content", content),
        ])
        .send()
        .await
        .map_err(|e| AppError::InternalError(format!("SMS მოთხოვნა ვერ მოხერხდა: {e}")))?;

    let body: SmsResponse = response
        .json()
        .await
        .map_err(|e| AppError::InternalError(format!("SMS პასუხის გარჩევა ვერ მოხერხდა: {e}")))?;

    if !body.success || body.error_code != 0 {
        tracing::error!(
            "SMS send failed: code={} message={:?}",
            body.error_code,
            body.message
        );
        return Err(match body.error_code {
            10 | 75 | 76 | 77 => {
                AppError::BadRequest("ამ ნომერზე SMS-ის გაგზავნა ვერ მოხერხდა".to_string())
            }
            _ => AppError::InternalError("SMS-ის გაგზავნა ვერ მოხერხდა".to_string()),
        });
    }

    Ok(())
}

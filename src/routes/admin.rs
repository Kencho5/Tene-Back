use axum::{
    Extension, Json,
    extract::{Path, Query, State},
};

use http::StatusCode;
use uuid::Uuid;

use rust_decimal::{Decimal, prelude::ToPrimitive};

use crate::{
    AppState,
    error::{AppError, Result},
    models::*,
    queries::{
        admin_queries, alta_queries, category_queries, order_queries, partner_queries,
        products_queries, referral_queries, user_queries,
    },
    services::{
        flitt_service,
        image_url_service::{delete_objects_by_prefix, delete_single_object, put_object_url},
    },
    utils::jwt::Claims,
};

fn resolve_discount(
    price: Option<Decimal>,
    discount: Option<Decimal>,
    discounted_price: Option<Decimal>,
) -> Result<Option<(Decimal, Option<Decimal>)>> {
    if discount.is_some() && discounted_price.is_some() {
        return Err(AppError::BadRequest(
            "discount და discounted_price ერთდროულად ვერ მიეთითება".to_string(),
        ));
    }

    if let Some(d) = discount {
        if d < Decimal::ZERO || d > Decimal::from(100) {
            return Err(AppError::BadRequest(
                "discount უნდა იყოს 0-დან 100-მდე".to_string(),
            ));
        }
        if d == Decimal::ZERO {
            return Ok(Some((Decimal::ZERO, None)));
        }
        let p = price
            .ok_or_else(|| AppError::BadRequest("discount-ისთვის price აუცილებელია".to_string()))?;
        if p <= Decimal::ZERO {
            return Err(AppError::BadRequest("price უნდა იყოს დადებითი".to_string()));
        }
        let dp = (p * (Decimal::ONE - d / Decimal::from(100))).round_dp(2);
        return Ok(Some((discount_percent(p, dp), Some(dp))));
    }

    if let Some(dp) = discounted_price {
        let p = price.ok_or_else(|| {
            AppError::BadRequest("discounted_price-ისთვის price აუცილებელია".to_string())
        })?;
        if p <= Decimal::ZERO {
            return Err(AppError::BadRequest("price უნდა იყოს დადებითი".to_string()));
        }
        if dp < Decimal::ZERO || dp > p {
            return Err(AppError::BadRequest(
                "discounted_price უნდა იყოს 0-დან price-მდე".to_string(),
            ));
        }
        let dp = dp.round_dp(2);
        if dp == p {
            return Ok(Some((Decimal::ZERO, None)));
        }
        return Ok(Some((discount_percent(p, dp), Some(dp))));
    }

    Ok(None)
}

fn discount_percent(price: Decimal, discounted_price: Decimal) -> Decimal {
    ((price - discounted_price) * Decimal::from(100) / price).round_dp(2)
}

fn detect_video_platform(url: &str) -> Option<VideoPlatform> {
    let host = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim_start_matches("www.")
        .to_ascii_lowercase();

    match host.as_str() {
        "youtube.com" | "m.youtube.com" | "youtu.be" => Some(VideoPlatform::Youtube),
        "facebook.com" | "m.facebook.com" | "fb.watch" | "fb.com" => Some(VideoPlatform::Facebook),
        _ => None,
    }
}

fn validate_videos(urls: &[String]) -> Result<serde_json::Value> {
    let mut videos = Vec::with_capacity(urls.len());
    for url in urls {
        let url = url.trim();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Err(AppError::BadRequest(format!("არასწორი ვიდეო URL: {}", url)));
        }
        let platform = detect_video_platform(url).ok_or_else(|| {
            AppError::BadRequest(format!(
                "მხოლოდ YouTube ან Facebook ვიდეო URL-ებია დაშვებული: {}",
                url
            ))
        })?;
        videos.push(ProductVideo {
            platform,
            url: url.to_string(),
        });
    }
    serde_json::to_value(videos)
        .map_err(|e| AppError::InternalError(format!("ვიდეოების სერიალიზაცია ვერ მოხერხდა: {}", e)))
}

// products
pub async fn create_product(
    State(state): State<AppState>,
    Json(mut payload): Json<ProductRequest>,
) -> Result<Json<ProductResponse>> {
    let sku = payload
        .sku
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::BadRequest("SKU აუცილებელია".to_string()))?;
    payload.sku = Some(sku.clone());

    if payload.name.is_none() {
        return Err(AppError::BadRequest("სახელი აუცილებელია".to_string()));
    }

    if payload.price.is_none() {
        return Err(AppError::BadRequest("ფასი აუცილებელია".to_string()));
    }

    if admin_queries::find_product_by_sku(&state.db, &sku)
        .await?
        .is_some()
    {
        return Err(AppError::Conflict(format!(
            "პროდუქტი SKU-ით {} უკვე არსებობს",
            sku
        )));
    }

    let id = uuid::Uuid::new_v4().to_string();

    if let Some((discount, discounted_price)) =
        resolve_discount(payload.price, payload.discount, payload.discounted_price)?
    {
        payload.discount = Some(discount);
        payload.discounted_price = discounted_price;
    } else {
        payload.discount = None;
        payload.discounted_price = None;
    }

    if let Some(ref seo) = payload.seo {
        if let Some(ref slug) = seo.slug {
            if let Some(other_id) = admin_queries::find_product_seo_by_slug(&state.db, slug).await?
            {
                if other_id != id {
                    return Err(AppError::Conflict(format!(
                        "slug '{}' უკვე გამოყენებულია",
                        slug
                    )));
                }
            }
        }
    }

    let videos = match payload.videos {
        Some(ref urls) => validate_videos(urls)?,
        None => serde_json::json!([]),
    };

    let product = admin_queries::create_product(&state.db, &id, &payload, &videos).await?;

    let seo = if let Some(ref seo_req) = payload.seo {
        Some(admin_queries::upsert_product_seo(&state.db, &product.id, seo_req).await?)
    } else {
        None
    };

    let images = products_queries::find_images_by_product_id(&state.db, &product.id).await?;
    let categories = category_queries::get_product_categories(&state.db, &product.id).await?;

    Ok(Json(ProductResponse {
        videos: ProductResponse::videos_from(&product),
        data: product,
        images,
        categories,
        seo,
    }))
}

pub async fn update_product(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(mut payload): Json<ProductRequest>,
) -> Result<Json<ProductResponse>> {
    let existing = products_queries::find_by_id(&state.db, &id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("პროდუქტი id-ით {} ვერ მოიძებნა", id)))?;

    if let Some(sku) = payload.sku.as_ref().map(|s| s.trim().to_string()) {
        if sku.is_empty() {
            return Err(AppError::BadRequest("SKU არ უნდა იყოს ცარიელი".to_string()));
        }
        if let Some(other_id) = admin_queries::find_product_by_sku(&state.db, &sku).await? {
            if other_id != id {
                return Err(AppError::Conflict(format!(
                    "პროდუქტი SKU-ით {} უკვე არსებობს",
                    sku
                )));
            }
        }
        payload.sku = Some(sku);
    }

    let effective_price = payload.price.unwrap_or(existing.price);
    match resolve_discount(
        Some(effective_price),
        payload.discount,
        payload.discounted_price,
    )? {
        Some((discount, discounted_price)) => {
            payload.discount = Some(discount);
            payload.discounted_price = discounted_price;
        }
        None => {
            payload.discount = match existing.discounted_price {
                Some(dp) if dp < effective_price => {
                    payload.discounted_price = Some(dp);
                    Some(discount_percent(effective_price, dp))
                }
                Some(_) => {
                    payload.discounted_price = None;
                    Some(Decimal::ZERO)
                }
                None => None,
            };
        }
    }

    if let Some(ref seo) = payload.seo {
        if let Some(ref slug) = seo.slug {
            if let Some(other_id) = admin_queries::find_product_seo_by_slug(&state.db, slug).await?
            {
                if other_id != id {
                    return Err(AppError::Conflict(format!(
                        "slug '{}' უკვე გამოყენებულია",
                        slug
                    )));
                }
            }
        }
    }

    let videos = match payload.videos {
        Some(ref urls) => Some(validate_videos(urls)?),
        None => None,
    };

    let price_changed = effective_price != existing.price;
    let alta_product = alta_queries::find_product(&state.db, &id).await?;
    if let Some(ref alta) = alta_product
        && payload.enabled == Some(true)
        && !existing.enabled
    {
        if !alta.is_listed {
            return Err(AppError::BadRequest(
                "პროდუქტი Alta-ს კატალოგში აღარ არის".to_string(),
            ));
        }
        if alta.pricing_mode.is_none() && !price_changed {
            return Err(AppError::BadRequest(
                "ჯერ მიუთითეთ გასაყიდი ფასი ან მარჟა Alta-ს გვერდზე".to_string(),
            ));
        }
    }

    let product = admin_queries::update_product(&state.db, &id, &payload, videos.as_ref()).await?;

    if alta_product.is_some() && price_changed {
        alta_queries::set_pricing(
            &state.db,
            &id,
            AltaPricingMode::Fixed,
            effective_price,
            None,
        )
        .await?;
    }

    let seo = if let Some(ref seo_req) = payload.seo {
        Some(admin_queries::upsert_product_seo(&state.db, &product.id, seo_req).await?)
    } else {
        admin_queries::get_product_seo(&state.db, &product.id).await?
    };

    let images = products_queries::find_images_by_product_id(&state.db, &product.id).await?;
    let categories = category_queries::get_product_categories(&state.db, &product.id).await?;

    Ok(Json(ProductResponse {
        videos: ProductResponse::videos_from(&product),
        data: product,
        images,
        categories,
        seo,
    }))
}

pub async fn delete_product(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode> {
    if products_queries::find_by_id(&state.db, &id)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound("პროდუქტი ვერ მოიძებნა".to_string()));
    }

    let env_prefix = match state.environment {
        crate::config::Environment::Staging => "products-staging",
        crate::config::Environment::Main => "products-main",
    };

    let s3_prefix = format!("{}/{}/", env_prefix, id);

    delete_objects_by_prefix(&state.s3_client, &state.s3_bucket, &s3_prefix)
        .await
        .map_err(|e| {
            AppError::InternalError(format!("S3-დან სურათების წაშლა ვერ მოხერხდა: {}", e))
        })?;

    admin_queries::delete_product(&state.db, &id).await?;

    Ok(StatusCode::NO_CONTENT)
}
pub async fn generate_product_urls(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(payload): Json<ProductImageUrlRequest>,
) -> Result<Json<ProductImageUrlResponse>> {
    let mut responses = Vec::new();

    for req in payload.images {
        let image_uuid = Uuid::new_v4();
        let extension = match req.content_type.as_str() {
            "image/jpeg" | "image/jpg" => "jpg",
            "image/png" => "png",
            "image/webp" => "webp",
            _ => "jpg",
        };

        let env_prefix = match state.environment {
            crate::config::Environment::Staging => "products-staging",
            crate::config::Environment::Main => "products-main",
        };

        let key = format!("{}/{}/{}.{}", env_prefix, id, image_uuid, extension);

        let upload_url = put_object_url(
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
                "წინასწარ ხელმოწერილი URL-ის გენერაცია ვერ მოხერხდა: {}",
                e
            ))
        })?;

        let public_url = format!("{}/{}", state.assets_url, key);

        admin_queries::add_product_image(
            &state.db,
            &id,
            image_uuid,
            req.color,
            req.is_primary,
            extension,
            req.quantity.unwrap_or(0),
        )
        .await?;

        responses.push(ImageUploadUrl {
            image_uuid,
            upload_url,
            public_url,
        });
    }

    Ok(Json(ProductImageUrlResponse { images: responses }))
}

pub async fn delete_product_image(
    State(state): State<AppState>,
    Path((product_id, image_uuid)): Path<(String, Uuid)>,
) -> Result<StatusCode> {
    let deleted_image = admin_queries::delete_product_image(&state.db, &product_id, image_uuid)
        .await?
        .ok_or_else(|| {
            AppError::NotFound(format!(
                "სურათი {} ვერ მოიძებნა პროდუქტისთვის {}",
                image_uuid, product_id
            ))
        })?;

    let env_prefix = match state.environment {
        crate::config::Environment::Staging => "products-staging",
        crate::config::Environment::Main => "products-main",
    };

    let key = format!(
        "{}/{}/{}.{}",
        env_prefix, product_id, deleted_image.image_uuid, deleted_image.extension
    );

    delete_single_object(&state.s3_client, &state.s3_bucket, &key)
        .await
        .map_err(|e| {
            AppError::InternalError(format!("S3-დან სურათის წაშლა ვერ მოხერხდა: {}", e))
        })?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn update_product_image_metadata(
    State(state): State<AppState>,
    Path((product_id, image_uuid)): Path<(String, Uuid)>,
    Json(payload): Json<ImageMetadataUpdate>,
) -> Result<Json<ProductImage>> {
    if payload.color.is_none() && payload.is_primary.is_none() && payload.quantity.is_none() {
        return Err(AppError::BadRequest(
            "მინიმუმ ერთი ველი (ფერი, is_primary ან რაოდენობა) უნდა იყოს მითითებული".to_string(),
        ));
    }

    let updated_image = admin_queries::update_product_image_metadata(
        &state.db,
        &product_id,
        image_uuid,
        payload.color,
        payload.is_primary,
        payload.quantity,
    )
    .await?
    .ok_or_else(|| {
        AppError::NotFound(format!(
            "სურათი {} ვერ მოიძებნა პროდუქტისთვის {}",
            image_uuid, product_id
        ))
    })?;

    Ok(Json(updated_image))
}

pub async fn search_products(
    State(state): State<AppState>,
    Query(params): Query<ProductQuery>,
) -> Result<Json<ProductSearchResponse>> {
    let response = products_queries::search_products(&state.db, params).await?;

    Ok(Json(response))
}

// users
pub async fn search_users(
    State(state): State<AppState>,
    Query(params): Query<UserQuery>,
) -> Result<Json<UserSearchResponse>> {
    let response = admin_queries::search_users(&state.db, params).await?;

    Ok(Json(response))
}

pub async fn update_user(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<UserRequest>,
) -> Result<Json<UserResponse>> {
    if user_queries::find_by_id(&state.db, id).await?.is_none() {
        return Err(AppError::NotFound(format!(
            "მომხმარებელი id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    let user = admin_queries::update_user(&state.db, id, &payload).await?;

    Ok(Json(user))
}

pub async fn delete_user(State(state): State<AppState>, Path(id): Path<i32>) -> Result<StatusCode> {
    if user_queries::find_by_id(&state.db, id).await?.is_none() {
        return Err(AppError::NotFound(format!(
            "მომხმარებელი id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    admin_queries::delete_user(&state.db, id).await?;

    Ok(StatusCode::NO_CONTENT)
}

// categories
pub async fn get_all_categories_admin(
    State(state): State<AppState>,
) -> Result<Json<Vec<CategoryResponse>>> {
    let categories = category_queries::get_all(&state.db, false).await?;

    let category_ids: Vec<i32> = categories.iter().map(|c| c.id).collect();
    let images = category_queries::get_category_images(&state.db, &category_ids).await?;

    let env_prefix = match state.environment {
        crate::config::Environment::Staging => "categories-staging",
        crate::config::Environment::Main => "categories-main",
    };

    let response: Vec<CategoryResponse> = categories
        .into_iter()
        .map(|category| {
            let image_url = images.get(&category.id).map(|img| {
                format!(
                    "{}/{}/{}/{}.{}",
                    state.assets_url, env_prefix, category.id, img.image_uuid, img.extension
                )
            });

            CategoryResponse {
                category,
                image_url,
            }
        })
        .collect();

    Ok(Json(response))
}

pub async fn get_category_tree_admin(
    State(state): State<AppState>,
) -> Result<Json<CategoryTreeResponse>> {
    let tree = category_queries::get_category_tree(&state.db, false).await?;

    fn collect_ids(nodes: &[crate::models::CategoryWithChildren], ids: &mut Vec<i32>) {
        for node in nodes {
            ids.push(node.category.id);
            collect_ids(&node.children, ids);
        }
    }

    let mut category_ids = Vec::new();
    collect_ids(&tree.categories, &mut category_ids);

    let images = category_queries::get_category_images(&state.db, &category_ids).await?;

    let env_prefix = match state.environment {
        crate::config::Environment::Staging => "categories-staging",
        crate::config::Environment::Main => "categories-main",
    };

    let build_image_url = |category_id: i32| -> Option<String> {
        images.get(&category_id).map(|img| {
            format!(
                "{}/{}/{}/{}.{}",
                state.assets_url, env_prefix, category_id, img.image_uuid, img.extension
            )
        })
    };

    fn build_response_tree(
        nodes: Vec<crate::models::CategoryWithChildren>,
        build_url: &dyn Fn(i32) -> Option<String>,
    ) -> Vec<CategoryResponseWithChildren> {
        nodes
            .into_iter()
            .map(|node| CategoryResponseWithChildren {
                image_url: build_url(node.category.id),
                children: build_response_tree(node.children, build_url),
                category: node.category,
            })
            .collect()
    }

    let response_categories = build_response_tree(tree.categories, &build_image_url);

    Ok(Json(CategoryTreeResponse {
        categories: response_categories,
    }))
}

pub async fn get_category(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<CategoryResponse>> {
    let category = category_queries::find_by_id(&state.db, id)
        .await?
        .ok_or(AppError::NotFound(format!(
            "კატეგორია id-ით {} ვერ მოიძებნა",
            id
        )))?;

    let image = category_queries::get_category_image(&state.db, id).await?;

    let env_prefix = match state.environment {
        crate::config::Environment::Staging => "categories-staging",
        crate::config::Environment::Main => "categories-main",
    };

    let image_url = image.map(|img| {
        format!(
            "{}/{}/{}/{}.{}",
            state.assets_url, env_prefix, id, img.image_uuid, img.extension
        )
    });

    Ok(Json(CategoryResponse {
        category,
        image_url,
    }))
}

pub async fn create_category(
    State(state): State<AppState>,
    Json(payload): Json<CreateCategoryRequest>,
) -> Result<Json<Category>> {
    if category_queries::find_by_slug(&state.db, &payload.slug)
        .await?
        .is_some()
    {
        return Err(AppError::Conflict(format!(
            "კატეგორია slug-ით '{}' უკვე არსებობს",
            payload.slug
        )));
    }

    if let Some(parent_id) = payload.parent_id {
        if category_queries::find_by_id(&state.db, parent_id)
            .await?
            .is_none()
        {
            return Err(AppError::NotFound(format!(
                "მშობელი კატეგორია id-ით {} ვერ მოიძებნა",
                parent_id
            )));
        }
    }

    let category = category_queries::create_category(&state.db, payload).await?;
    Ok(Json(category))
}

pub async fn update_category(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<UpdateCategoryRequest>,
) -> Result<Json<Category>> {
    if category_queries::find_by_id(&state.db, id).await?.is_none() {
        return Err(AppError::NotFound(format!(
            "კატეგორია id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    if let Some(ref new_slug) = payload.slug {
        if let Some(existing) = category_queries::find_by_slug(&state.db, new_slug).await? {
            if existing.id != id {
                return Err(AppError::Conflict(format!(
                    "სხვა კატეგორია slug-ით '{}' უკვე არსებობს",
                    new_slug
                )));
            }
        }
    }

    if let Some(parent_id) = payload.parent_id {
        if parent_id == id {
            return Err(AppError::BadRequest(
                "კატეგორია არ შეიძლება იყოს საკუთარი მშობელი".to_string(),
            ));
        }
        if category_queries::find_by_id(&state.db, parent_id)
            .await?
            .is_none()
        {
            return Err(AppError::NotFound(format!(
                "მშობელი კატეგორია id-ით {} ვერ მოიძებნა",
                parent_id
            )));
        }
    }

    let category = category_queries::update_category(&state.db, id, payload)
        .await?
        .ok_or(AppError::NotFound(format!(
            "კატეგორია id-ით {} ვერ მოიძებნა",
            id
        )))?;

    Ok(Json(category))
}

pub async fn move_category(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<MoveCategoryRequest>,
) -> Result<StatusCode> {
    if !category_queries::move_category(&state.db, id, payload.direction).await? {
        return Err(AppError::NotFound(format!(
            "კატეგორია id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_category(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<StatusCode> {
    if category_queries::find_by_id(&state.db, id).await?.is_none() {
        return Err(AppError::NotFound(format!(
            "კატეგორია id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    category_queries::delete_category(&state.db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(serde::Deserialize)]
pub struct AssignCategoriesRequest {
    pub category_ids: Vec<i32>,
}

pub async fn assign_categories_to_product(
    State(state): State<AppState>,
    Path(product_id): Path<String>,
    Json(payload): Json<AssignCategoriesRequest>,
) -> Result<StatusCode> {
    if products_queries::find_by_id(&state.db, &product_id)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound(format!(
            "პროდუქტი id-ით {} ვერ მოიძებნა",
            product_id
        )));
    }

    for category_id in &payload.category_ids {
        if category_queries::find_by_id(&state.db, *category_id)
            .await?
            .is_none()
        {
            return Err(AppError::NotFound(format!(
                "კატეგორია id-ით {} ვერ მოიძებნა",
                category_id
            )));
        }
    }

    category_queries::assign_categories_to_product(&state.db, &product_id, &payload.category_ids)
        .await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn generate_category_image_url(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<CategoryImageUploadRequest>,
) -> Result<Json<CategoryImageUploadUrl>> {
    if category_queries::find_by_id(&state.db, id).await?.is_none() {
        return Err(AppError::NotFound(format!(
            "კატეგორია id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    let image_uuid = Uuid::new_v4();
    let extension = match payload.content_type.as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        _ => "jpg",
    };

    let env_prefix = match state.environment {
        crate::config::Environment::Staging => "categories-staging",
        crate::config::Environment::Main => "categories-main",
    };

    if let Some(existing) = category_queries::get_category_image(&state.db, id).await? {
        let old_key = format!(
            "{}/{}/{}.{}",
            env_prefix, id, existing.image_uuid, existing.extension
        );
        delete_single_object(&state.s3_client, &state.s3_bucket, &old_key)
            .await
            .map_err(|e| {
                AppError::InternalError(format!("S3-დან ძველი სურათის წაშლა ვერ მოხერხდა: {}", e))
            })?;
    }

    let key = format!("{}/{}/{}.{}", env_prefix, id, image_uuid, extension);

    let upload_url = put_object_url(
        &state.s3_client,
        &state.s3_bucket,
        &key,
        &payload.content_type,
        "public, max-age=31536000, immutable",
        900,
    )
    .await
    .map_err(|e| {
        AppError::InternalError(format!(
            "წინასწარ ხელმოწერილი URL-ის გენერაცია ვერ მოხერხდა: {}",
            e
        ))
    })?;

    let public_url = format!("{}/{}", state.assets_url, key);

    category_queries::add_category_image(&state.db, id, image_uuid, extension).await?;

    Ok(Json(CategoryImageUploadUrl {
        image_uuid,
        upload_url,
        public_url,
    }))
}

pub async fn delete_category_image(
    State(state): State<AppState>,
    Path((id, image_uuid)): Path<(i32, Uuid)>,
) -> Result<StatusCode> {
    if category_queries::find_by_id(&state.db, id).await?.is_none() {
        return Err(AppError::NotFound(format!(
            "კატეგორია id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    let image = category_queries::get_category_image(&state.db, id)
        .await?
        .ok_or(AppError::NotFound(
            "კატეგორიის სურათი ვერ მოიძებნა".to_string(),
        ))?;

    if image.image_uuid != image_uuid {
        return Err(AppError::NotFound(
            "კატეგორიის სურათი ვერ მოიძებნა".to_string(),
        ));
    }

    let env_prefix = match state.environment {
        crate::config::Environment::Staging => "categories-staging",
        crate::config::Environment::Main => "categories-main",
    };

    let key = format!("{}/{}/{}.{}", env_prefix, id, image_uuid, image.extension);

    delete_single_object(&state.s3_client, &state.s3_bucket, &key)
        .await
        .map_err(|e| {
            AppError::InternalError(format!("S3-დან სურათის წაშლა ვერ მოხერხდა: {}", e))
        })?;

    category_queries::delete_category_image(&state.db, id, image_uuid).await?;

    Ok(StatusCode::NO_CONTENT)
}

// brands
pub async fn get_brands(State(state): State<AppState>) -> Result<Json<Vec<Brand>>> {
    let brands = admin_queries::get_brands(&state.db).await?;
    Ok(Json(brands))
}

pub async fn create_brand(
    State(state): State<AppState>,
    Json(payload): Json<BrandRequest>,
) -> Result<Json<Brand>> {
    if admin_queries::find_brand_by_name(&state.db, &payload.name)
        .await?
        .is_some()
    {
        return Err(AppError::Conflict(format!(
            "ბრენდი '{}' უკვე არსებობს",
            payload.name
        )));
    }

    let brand = admin_queries::create_brand(&state.db, &payload.name).await?;
    Ok(Json(brand))
}

pub async fn update_brand(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<BrandRequest>,
) -> Result<Json<Brand>> {
    if admin_queries::find_brand_by_id(&state.db, id)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound(format!(
            "ბრენდი id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    if let Some(existing) = admin_queries::find_brand_by_name(&state.db, &payload.name).await? {
        if existing.id != id {
            return Err(AppError::Conflict(format!(
                "ბრენდი '{}' უკვე არსებობს",
                payload.name
            )));
        }
    }

    let brand = admin_queries::update_brand(&state.db, id, &payload.name).await?;
    Ok(Json(brand))
}

pub async fn delete_brand(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<StatusCode> {
    if admin_queries::find_brand_by_id(&state.db, id)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound(format!(
            "ბრენდი id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    admin_queries::delete_brand(&state.db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// cable types
pub async fn get_cable_types(
    State(state): State<AppState>,
) -> Result<Json<Vec<CableTypeWithVariants>>> {
    let types = admin_queries::get_cable_types(&state.db).await?;
    let mut result = Vec::with_capacity(types.len());
    for t in types {
        let variants = admin_queries::get_cable_variants_by_type(&state.db, t.id).await?;
        result.push(CableTypeWithVariants {
            cable_type: t,
            variants,
        });
    }
    Ok(Json(result))
}

pub async fn create_cable_type(
    State(state): State<AppState>,
    Json(payload): Json<CableTypeRequest>,
) -> Result<Json<CableType>> {
    if payload.name.trim().is_empty() {
        return Err(AppError::BadRequest("name აუცილებელია".to_string()));
    }

    if admin_queries::find_cable_type_by_name(&state.db, &payload.name)
        .await?
        .is_some()
    {
        return Err(AppError::Conflict(format!(
            "cable type '{}' უკვე არსებობს",
            payload.name
        )));
    }

    let t = admin_queries::create_cable_type(&state.db, &payload).await?;
    Ok(Json(t))
}

pub async fn update_cable_type(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<CableTypeRequest>,
) -> Result<Json<CableType>> {
    if payload.name.trim().is_empty() {
        return Err(AppError::BadRequest("name აუცილებელია".to_string()));
    }
    if admin_queries::find_cable_type_by_id(&state.db, id)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound(format!(
            "cable type id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    if let Some(existing) = admin_queries::find_cable_type_by_name(&state.db, &payload.name).await?
    {
        if existing.id != id {
            return Err(AppError::Conflict(format!(
                "cable type '{}' უკვე არსებობს",
                payload.name
            )));
        }
    }

    let t = admin_queries::update_cable_type(&state.db, id, &payload).await?;
    Ok(Json(t))
}

pub async fn delete_cable_type(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<StatusCode> {
    if admin_queries::find_cable_type_by_id(&state.db, id)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound(format!(
            "cable type id-ით {} ვერ მოიძებნა",
            id
        )));
    }

    admin_queries::delete_cable_type(&state.db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// cable variants
pub async fn get_cable_variants(
    State(state): State<AppState>,
    Path(type_id): Path<i32>,
) -> Result<Json<Vec<CableVariant>>> {
    if admin_queries::find_cable_type_by_id(&state.db, type_id)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound(format!(
            "cable type id-ით {} ვერ მოიძებნა",
            type_id
        )));
    }
    let variants = admin_queries::get_cable_variants_by_type(&state.db, type_id).await?;
    Ok(Json(variants))
}

pub async fn create_cable_variant(
    State(state): State<AppState>,
    Path(type_id): Path<i32>,
    Json(payload): Json<CableVariantRequest>,
) -> Result<Json<CableVariant>> {
    if admin_queries::find_cable_type_by_id(&state.db, type_id)
        .await?
        .is_none()
    {
        return Err(AppError::NotFound(format!(
            "cable type id-ით {} ვერ მოიძებნა",
            type_id
        )));
    }
    if payload.watts <= 0 || payload.length_cm <= 0 {
        return Err(AppError::BadRequest(
            "watts და length_cm უნდა იყოს დადებითი".to_string(),
        ));
    }
    if payload.warranty_months < 0 {
        return Err(AppError::BadRequest(
            "warranty_months არ შეიძლება იყოს უარყოფითი".to_string(),
        ));
    }

    if admin_queries::find_cable_variant_by_combo(
        &state.db,
        type_id,
        payload.watts,
        payload.length_cm,
    )
    .await?
    .is_some()
    {
        return Err(AppError::Conflict(
            "ასეთი ვარიაცია უკვე არსებობს".to_string(),
        ));
    }

    let v = admin_queries::create_cable_variant(&state.db, type_id, &payload).await?;
    Ok(Json(v))
}

pub async fn update_cable_variant(
    State(state): State<AppState>,
    Path((type_id, variant_id)): Path<(i32, i32)>,
    Json(payload): Json<CableVariantUpdate>,
) -> Result<Json<CableVariant>> {
    let existing = admin_queries::find_cable_variant_by_id(&state.db, variant_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("ვარიაცია id-ით {} ვერ მოიძებნა", variant_id)))?;

    if existing.cable_type_id != type_id {
        return Err(AppError::NotFound(
            "ვარიაცია არ ეკუთვნის ამ cable type-ს".to_string(),
        ));
    }

    if payload.watts.is_none()
        && payload.length_cm.is_none()
        && payload.price.is_none()
        && payload.warranty_months.is_none()
    {
        return Err(AppError::BadRequest(
            "მინიმუმ ერთი ველი უნდა იყოს მითითებული".to_string(),
        ));
    }

    if let Some(w) = payload.watts {
        if w <= 0 {
            return Err(AppError::BadRequest("watts უნდა იყოს დადებითი".to_string()));
        }
    }
    if let Some(l) = payload.length_cm {
        if l <= 0 {
            return Err(AppError::BadRequest(
                "length_cm უნდა იყოს დადებითი".to_string(),
            ));
        }
    }
    if let Some(wm) = payload.warranty_months {
        if wm < 0 {
            return Err(AppError::BadRequest(
                "warranty_months არ შეიძლება იყოს უარყოფითი".to_string(),
            ));
        }
    }

    let new_watts = payload.watts.unwrap_or(existing.watts);
    let new_len = payload.length_cm.unwrap_or(existing.length_cm);

    if let Some(other) =
        admin_queries::find_cable_variant_by_combo(&state.db, type_id, new_watts, new_len).await?
    {
        if other.id != variant_id {
            return Err(AppError::Conflict(
                "ასეთი ვარიაცია უკვე არსებობს".to_string(),
            ));
        }
    }

    let v = admin_queries::update_cable_variant(&state.db, variant_id, &payload).await?;
    Ok(Json(v))
}

pub async fn delete_cable_variant(
    State(state): State<AppState>,
    Path((type_id, variant_id)): Path<(i32, i32)>,
) -> Result<StatusCode> {
    let existing = admin_queries::find_cable_variant_by_id(&state.db, variant_id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("ვარიაცია id-ით {} ვერ მოიძებნა", variant_id)))?;

    if existing.cable_type_id != type_id {
        return Err(AppError::NotFound(
            "ვარიაცია არ ეკუთვნის ამ cable type-ს".to_string(),
        ));
    }

    admin_queries::delete_cable_variant(&state.db, variant_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn get_order_creators(State(state): State<AppState>) -> Result<Json<Vec<OrderCreator>>> {
    let creators = admin_queries::list_order_creators(&state.db).await?;
    Ok(Json(creators))
}

fn apply_status_scope(claims: &Claims, params: &mut OrderQuery) {
    let has_status_filter = params
        .status
        .as_deref()
        .is_some_and(|value| value.split(',').any(|s| !s.trim().is_empty()));

    let mut excluded: Vec<&str> = Vec::new();
    if claims.role == UserRole::Operator {
        excluded.extend(OPERATOR_HIDDEN_ORDER_STATUSES);
    }
    if !has_status_filter {
        excluded.extend(DEFAULT_HIDDEN_ORDER_STATUSES);
    }
    params.excluded_statuses = excluded.into_iter().map(String::from).collect();
}

pub async fn get_orders(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(mut params): Query<OrderQuery>,
) -> Result<Json<OrderSearchResponse>> {
    apply_status_scope(&claims, &mut params);
    let mut response = admin_queries::get_orders(&state.db, params).await?;

    let order_db_ids: Vec<i32> = response.orders.iter().map(|o| o.order.id).collect();
    let all_comment_images =
        order_queries::get_comment_images_for_orders(&state.db, &order_db_ids).await?;

    let mut images_map: std::collections::HashMap<i32, Vec<_>> = std::collections::HashMap::new();
    for img in all_comment_images {
        if let Some(oid) = img.order_id {
            images_map.entry(oid).or_default().push(img);
        }
    }

    for order in &mut response.orders {
        order.comment_images = super::orders::build_comment_images(
            &state,
            images_map.remove(&order.order.id).unwrap_or_default(),
        );
    }

    Ok(Json(response))
}

pub async fn update_order_status(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<OrderStatusUpdate>,
) -> Result<Json<Order>> {
    let status = payload.status.trim();
    if status.is_empty() {
        return Err(AppError::BadRequest("სტატუსი აუცილებელია".to_string()));
    }

    let previous_status = get_order_status(&state, id).await?;

    let order = admin_queries::update_order_status(&state.db, id, status)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("შეკვეთა id-ით {} ვერ მოიძებნა", id)))?;

    notify_status_change(&state, Some(&previous_status), &order).await;

    Ok(Json(order))
}

async fn get_order_status(state: &AppState, id: i32) -> Result<String> {
    admin_queries::get_order(&state.db, id)
        .await?
        .map(|order| order.status)
        .ok_or_else(|| AppError::NotFound(format!("შეკვეთა id-ით {} ვერ მოიძებნა", id)))
}

async fn notify_status_change(state: &AppState, previous_status: Option<&str>, order: &Order) {
    const SHIPPED_STATUSES: [&str; 8] = [
        "shipped",
        "shipped_location",
        "shipped_location_same_day",
        "shipped_location_next_day",
        "shipped_location_rustavi_ponichala",
        "shipped_onway",
        "shipped_same_day",
        "shipped_one_hour",
    ];
    let is_shipped = |s: &str| SHIPPED_STATUSES.contains(&s);
    let already_notified = order.status == "shipped_one_hour"
        && crate::services::sms_service::is_one_hour_delivery(order);
    if is_shipped(&order.status)
        && !previous_status.is_some_and(is_shipped)
        && !already_notified
    {
        super::orders::send_order_shipped_sms(state, order).await;
    }

    let is_holiday_delay = |s: &str| s == crate::models::HOLIDAY_DELAY_ORDER_STATUS;
    if is_holiday_delay(&order.status) && !previous_status.is_some_and(is_holiday_delay) {
        super::orders::send_order_holiday_delay_sms(state, order).await;
    }
}

pub async fn update_order(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<OrderUpdateRequest>,
) -> Result<Json<OrderResponse>> {
    if let Some(status) = payload.status.as_deref()
        && status.trim().is_empty()
    {
        return Err(AppError::BadRequest("სტატუსი აუცილებელია".to_string()));
    }

    let previous_status = get_order_status(&state, id).await?;

    let order = admin_queries::update_order(&state.db, id, &payload)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("შეკვეთა id-ით {} ვერ მოიძებნა", id)))?;

    notify_status_change(&state, Some(&previous_status), &order).await;

    Ok(Json(build_order_response(&state, order).await?))
}

pub async fn delete_order(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<StatusCode> {
    if admin_queries::delete_order(&state.db, id).await? == 0 {
        return Err(AppError::NotFound(format!("შეკვეთა id-ით {} ვერ მოიძებნა", id)));
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn export_orders(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Query(mut params): Query<OrderQuery>,
) -> Result<axum::response::Response> {
    use axum::response::IntoResponse;
    use rust_xlsxwriter::{Format, Workbook};

    apply_status_scope(&claims, &mut params);

    params.limit = Some(i64::MAX);
    params.offset = Some(0);

    let response = admin_queries::get_orders(&state.db, params).await?;

    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();

    const AMOUNT_COL: usize = 4;
    let header = Format::new().set_bold();
    let headers = [
        "ID",
        "შეკვეთის ნომერი",
        "სტატუსი",
        "ფინა",
        "თანხა (₾)",
        "ვალუტა",
        "მომხმარებელი",
        "ელფოსტა",
        "ტელეფონი",
        "მისამართი",
        "ქალაქი",
        "მიწოდების ტიპი",
        "მიწოდების დრო",
        "კომენტარი",
        "პროდუქტები",
        "გადახდის ფორმა",
        "წყარო",
        "ვინ დაამატა",
        "შექმნის თარიღი",
    ];
    for (col, title) in headers.iter().enumerate() {
        sheet
            .write_string_with_format(0, col as u16, *title, &header)
            .map_err(|e| {
                AppError::InternalError(format!("excel-ის გენერაცია ვერ მოხერხდა: {}", e))
            })?;
    }

    for (i, o) in response.orders.iter().enumerate() {
        let row = (i + 1) as u32;
        let order = &o.order;

        let customer = match (&order.customer_name, &order.customer_surname) {
            (Some(n), Some(s)) => format!("{} {}", n, s),
            (Some(n), None) => n.clone(),
            (None, Some(s)) => s.clone(),
            (None, None) => order.organization_name.clone().unwrap_or_default(),
        };

        let items = o
            .items
            .iter()
            .map(|it| {
                let color = it
                    .color
                    .as_deref()
                    .map(|c| format!(" ({})", c))
                    .unwrap_or_default();
                format!("{}{} x{}", it.product_name, color, it.quantity)
            })
            .collect::<Vec<_>>()
            .join(", ");

        let payment_method = match order.payment_method.as_deref() {
            Some("pos") => "პოს ტერმინალი",
            Some("pos_bog") => "პოს ტერმინალი (BOG)",
            Some("pos_tbc") => "პოს ტერმინალი (TBC)",
            Some("pos_liberty") => "პოს ტერმინალი (Liberty)",
            Some("installment_tbc") => "განვადება (TBC)",
            Some("installment_bog") => "განვადება (BOG)",
            Some("installment_credo") => "განვადება (Credo)",
            Some("part_by_part_bog") => "ნაწილ-ნაწილ (BOG)",
            Some("cash") => "ქეში",
            Some("transfer") => "ჩარიცხვა",
            Some("transfer_bog") => "ჩარიცხვა (BOG)",
            Some("transfer_tbc") => "ჩარიცხვა (TBC)",
            Some("transfer_extra") => "ჩარიცხვა (დამატებითი)",
            Some("card") => "ბარათი",
            Some("cash_on_delivery") => "გადახდა ადგილზე",
            Some("consignment") => "კონსიგნაცია",
            Some("gift") => "საჩუქარი",
            Some("no") => "no",
            _ => "",
        };

        let cells: [String; 19] = [
            order.id.to_string(),
            order.order_id.clone(),
            order.status.clone(),
            if order.is_fina_cleared {
                "კი"
            } else {
                "არა"
            }
            .to_string(),
            String::new(),
            order.currency.clone(),
            customer,
            order.email.clone(),
            order.phone_number.clone(),
            order.address.clone(),
            order.city.clone().unwrap_or_default(),
            order.delivery_type.clone(),
            order.delivery_time.clone(),
            order.comment.clone().unwrap_or_default(),
            items,
            payment_method.to_string(),
            order.source_comment.clone().unwrap_or_default(),
            o.created_by
                .as_ref()
                .map(|c| c.name.clone())
                .unwrap_or_default(),
            order.created_at.format("%Y-%m-%d %H:%M:%S").to_string(),
        ];

        for (col, value) in cells.iter().enumerate() {
            let result = if col == AMOUNT_COL {
                sheet.write_number(row, col as u16, order.amount as f64 / 100.0)
            } else {
                sheet.write_string(row, col as u16, value)
            };
            result.map_err(|e| {
                AppError::InternalError(format!("excel-ის გენერაცია ვერ მოხერხდა: {}", e))
            })?;
        }
    }

    let buffer = workbook
        .save_to_buffer()
        .map_err(|e| AppError::InternalError(format!("excel-ის შენახვა ვერ მოხერხდა: {}", e)))?;

    let headers = [
        (
            http::header::CONTENT_TYPE,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        (
            http::header::CONTENT_DISPOSITION,
            "attachment; filename=\"orders.xlsx\"",
        ),
    ];

    Ok((headers, buffer).into_response())
}

fn validate_admin_order(payload: &AdminOrderRequest) -> Result<()> {
    let is_blank = |value: &Option<String>| value.as_deref().is_none_or(|v| v.trim().is_empty());

    let error = if is_blank(&payload.phone_number) {
        Some("ტელეფონის ნომერი აუცილებელია")
    } else if is_blank(&payload.status) {
        Some("სტატუსი აუცილებელია")
    } else if payload.payment_method.is_none() && !payload.is_product_exchange {
        Some("გადახდის ფორმა აუცილებელია")
    } else if payload.fulfillment_method.is_none() {
        Some("ჩაბარების მეთოდი აუცილებელია")
    } else if is_blank(&payload.customer_type) {
        Some("პირის ტიპი აუცილებელია")
    } else if is_blank(&payload.delivery_type) {
        Some("მიწოდების ტიპი აუცილებელია")
    } else if payload.delivery_type.as_deref() == Some("delivery")
        && is_blank(&payload.delivery_time)
    {
        Some("მიწოდების დრო აუცილებელია")
    } else if payload.items.is_empty() {
        Some("დაამატეთ მინიმუმ ერთი პროდუქტი")
    } else {
        None
    };

    match error {
        Some(message) => Err(AppError::BadRequest(message.to_string())),
        None => Ok(()),
    }
}

async fn prepare_admin_order(
    state: &AppState,
    payload: &AdminOrderRequest,
) -> Result<(Vec<OrderItemData>, i32, Option<i32>)> {
    validate_admin_order(payload)?;

    let product_codes: Vec<String> = payload
        .items
        .iter()
        .filter_map(|i| i.product_id.as_deref().map(str::trim))
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();

    let products = if product_codes.is_empty() {
        std::collections::HashMap::new()
    } else {
        products_queries::find_by_ids_or_skus(&state.db, &product_codes).await?
    };

    if let Some(missing) = product_codes.iter().find(|c| !products.contains_key(c.as_str())) {
        return Err(AppError::BadRequest(format!(
            "პროდუქტი {} ვერ მოიძებნა",
            missing
        )));
    }

    let product_ids: Vec<String> = products.values().map(|p| p.id.clone()).collect();

    let images = if product_ids.is_empty() {
        std::collections::HashMap::new()
    } else {
        products_queries::find_images_by_product_ids(&state.db, &product_ids).await?
    };

    let mut order_items = Vec::with_capacity(payload.items.len());
    let mut subtotal = Decimal::ZERO;

    for item in &payload.items {
        let product = item
            .product_id
            .as_deref()
            .and_then(|id| products.get(id.trim()));

        let quantity = item.quantity.unwrap_or(1);

        let price = item
            .price
            .or_else(|| {
                product.map(|p| match p.discounted_price {
                    Some(dp) if dp < p.price => dp,
                    _ => p.price,
                })
            })
            .unwrap_or(Decimal::ZERO);

        let product_name = item
            .product_name
            .clone()
            .or_else(|| product.map(|p| p.name.clone()))
            .unwrap_or_default();

        let image = product
            .and_then(|p| images.get(p.id.as_str()))
            .and_then(|imgs| match &item.color {
                Some(color) => imgs
                    .iter()
                    .find(|img| img.color.as_deref() == Some(color.as_str())),
                None => imgs.iter().find(|img| img.is_primary).or(imgs.first()),
            })
            .map(serde_json::to_value)
            .transpose()?
            .unwrap_or(serde_json::Value::Null);

        subtotal += price * Decimal::from(quantity);

        order_items.push(OrderItemData {
            product_id: product.map(|p| p.id.clone()),
            color: item.color.clone(),
            quantity,
            price,
            product_name,
            image,
            cable_config: item
                .cable_config
                .as_ref()
                .map(|c| serde_json::json!({ "watts": c.watts, "length_cm": c.length_cm })),
            combo: None,
            partner_price: None,
        });
    }

    if payload.delivery_price.is_some_and(|d| d < Decimal::ZERO) {
        return Err(AppError::BadRequest(
            "მიწოდების ფასი არ შეიძლება იყოს უარყოფითი".to_string(),
        ));
    }

    let delivery_price = payload.delivery_price.unwrap_or(Decimal::ZERO);
    let amount_tetri = match payload.amount {
        Some(a) => a,
        None => subtotal + delivery_price,
    };
    let amount_tetri = (amount_tetri * Decimal::from(100))
        .trunc()
        .to_i32()
        .ok_or_else(|| AppError::InternalError("თანხის გამოთვლა ვერ მოხერხდა".to_string()))?;
    let delivery_price_tetri = payload
        .delivery_price
        .map(|d| (d * Decimal::from(100)).round().to_i32())
        .map(|d| d.ok_or_else(|| AppError::BadRequest("არასწორი მიწოდების ფასი".to_string())))
        .transpose()?;

    Ok((order_items, amount_tetri, delivery_price_tetri))
}

async fn build_order_response(state: &AppState, order: Order) -> Result<OrderResponse> {
    let items = order_queries::get_items_for_orders(&state.db, &[order.id]).await?;
    let comment_image_rows =
        order_queries::get_comment_images_for_orders(&state.db, &[order.id]).await?;
    let comment_images = super::orders::build_comment_images(state, comment_image_rows);

    let created_by = match order.created_by_user_id {
        Some(user_id) => admin_queries::get_order_creators(&state.db, &[user_id])
            .await?
            .remove(&user_id),
        None => None,
    };

    let partner = match order.partner_id {
        Some(partner_id) => partner_queries::get_order_partners(&state.db, &[partner_id])
            .await?
            .remove(&partner_id),
        None => None,
    };

    let referrer = referral_queries::attach_order_referrers(&state.db, &[&order])
        .await?
        .remove(&order.id);

    Ok(OrderResponse {
        order,
        items,
        comment_images,
        created_by,
        partner,
        referrer,
    })
}

pub async fn get_order(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> Result<Json<OrderResponse>> {
    let order = admin_queries::get_order(&state.db, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("შეკვეთა id-ით {} ვერ მოიძებნა", id)))?;

    Ok(Json(build_order_response(&state, order).await?))
}

pub async fn replace_order(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(payload): Json<AdminOrderRequest>,
) -> Result<Json<OrderResponse>> {
    let existing = admin_queries::get_order(&state.db, id)
        .await?
        .ok_or_else(|| AppError::NotFound(format!("შეკვეთა id-ით {} ვერ მოიძებნა", id)))?;

    if existing.source != OrderSource::Admin.as_str() {
        return Err(AppError::BadRequest(
            "მხოლოდ ხელით დამატებული შეკვეთის რედაქტირებაა შესაძლებელი".to_string(),
        ));
    }

    let (order_items, amount_tetri, delivery_price_tetri) =
        prepare_admin_order(&state, &payload).await?;
    let status = payload.status.as_deref().unwrap_or(&existing.status);

    let order = order_queries::replace_admin_order(
        &state.db,
        id,
        amount_tetri,
        delivery_price_tetri,
        status,
        &payload,
        &order_items,
    )
    .await?;

    if !payload.comment_image_uuids.is_empty() {
        order_queries::attach_comment_images(&state.db, order.id, &payload.comment_image_uuids)
            .await?;
    }

    notify_status_change(&state, Some(&existing.status), &order).await;

    Ok(Json(build_order_response(&state, order).await?))
}

pub async fn create_order(
    State(state): State<AppState>,
    Extension(claims): Extension<Claims>,
    Json(payload): Json<AdminOrderRequest>,
) -> Result<Json<OrderResponse>> {
    let (order_items, amount_tetri, delivery_price_tetri) =
        prepare_admin_order(&state, &payload).await?;

    let order_id = format!("tene_{}", Uuid::new_v4());
    let status = payload.status.as_deref().unwrap_or("created");

    let order = order_queries::create_admin_order(
        &state.db,
        &order_id,
        amount_tetri,
        delivery_price_tetri,
        status,
        claims.user_id,
        &payload,
        &order_items,
    )
    .await?;

    if !payload.comment_image_uuids.is_empty() {
        order_queries::attach_comment_images(&state.db, order.id, &payload.comment_image_uuids)
            .await?;
    }

    if order.status != crate::models::SOLD_ON_SITE_ORDER_STATUS {
        super::orders::send_order_sms(&state, &order).await;
    }
    notify_status_change(&state, None, &order).await;

    let items = order_queries::get_items_for_orders(&state.db, &[order.id]).await?;
    let comment_image_rows =
        order_queries::get_comment_images_for_orders(&state.db, &[order.id]).await?;
    let comment_images = super::orders::build_comment_images(&state, comment_image_rows);

    Ok(Json(OrderResponse {
        order,
        items,
        comment_images,
        created_by: Some(OrderCreator {
            id: claims.user_id,
            name: claims.name,
            email: claims.email,
        }),
        partner: None,
        referrer: None,
    }))
}

pub async fn create_payment_link(
    State(state): State<AppState>,
    Json(payload): Json<PaymentLinkRequest>,
) -> Result<Json<CheckoutResponse>> {
    let price = payload
        .price
        .as_ref()
        .and_then(|p| p.parse::<Decimal>().ok())
        .ok_or_else(|| AppError::BadRequest("არასწორი ფასი".to_string()))?;

    if price <= Decimal::ZERO {
        return Err(AppError::BadRequest("ფასი უნდა იყოს დადებითი".to_string()));
    }

    let amount_tetri = (price * Decimal::from(100))
        .trunc()
        .to_i32()
        .ok_or_else(|| AppError::InternalError("თანხის გამოთვლა ვერ მოხერხდა".to_string()))?;

    if amount_tetri <= 0 {
        return Err(AppError::BadRequest(
            "შეკვეთის თანხა უნდა იყოს დადებითი".to_string(),
        ));
    }

    let order_id = format!("tene_{}", Uuid::new_v4());

    let customer = CustomerInfo::Individual {
        name: String::new(),
        surname: String::new(),
    };

    let contact = order_queries::OrderContact {
        customer: &customer,
        email: payload.email.as_deref().unwrap_or(""),
        phone_number: payload.phone_number.as_deref().unwrap_or(""),
        address: payload.address.as_deref().unwrap_or(""),
        city: None,
        region: None,
        details: None,
        delivery_type: "",
        delivery_time: "",
        comment: payload.comment.as_deref(),
        payment_method: Some(PaymentMethod::Card.as_str()),
    };

    order_queries::create_order_with_items_raw(
        &state.db,
        None,
        &order_id,
        amount_tetri,
        "pending",
        &contact,
        &[],
        None,
    )
    .await?;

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

pub async fn get_analytics(
    State(state): State<AppState>,
    Query(params): Query<AnalyticsQuery>,
) -> Result<Json<AnalyticsResponse>> {
    let analytics = admin_queries::get_analytics(&state.db, params).await?;
    Ok(Json(analytics))
}

pub async fn get_checkout_sessions(
    State(state): State<AppState>,
    Query(params): Query<CheckoutSessionQuery>,
) -> Result<Json<CheckoutSessionsResponse>> {
    let sessions = admin_queries::get_checkout_sessions(&state.db, params).await?;
    Ok(Json(sessions))
}

// top products
pub async fn get_top_products_admin(
    State(state): State<AppState>,
    Query(params): Query<TopProductsQuery>,
) -> Result<Json<Vec<ProductResponse>>> {
    let ids = admin_queries::get_top_product_ids(&state.db, params.limit).await?;
    let response = products_queries::build_products_response_ordered(&state.db, &ids).await?;
    Ok(Json(response))
}

pub async fn replace_top_products(
    State(state): State<AppState>,
    Json(payload): Json<TopProductsRequest>,
) -> Result<StatusCode> {
    let mut seen = std::collections::HashSet::new();
    for id in &payload.product_ids {
        if !seen.insert(id) {
            return Err(AppError::BadRequest(format!(
                "დუბლირებული პროდუქტი id-ით {}",
                id
            )));
        }
    }

    if !payload.product_ids.is_empty() {
        let found = products_queries::find_by_ids(&state.db, &payload.product_ids).await?;
        for id in &payload.product_ids {
            if !found.contains_key(id) {
                return Err(AppError::NotFound(format!(
                    "პროდუქტი id-ით {} ვერ მოიძებნა",
                    id
                )));
            }
        }
    }

    admin_queries::replace_top_products(&state.db, &payload.product_ids).await?;
    Ok(StatusCode::NO_CONTENT)
}

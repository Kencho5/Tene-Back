mod admin;
mod alta;
mod blogs;
mod categories;
mod combo_offers;
mod companies;
mod company_pickups;
mod google_auth;
mod health;
mod login;
pub(crate) mod orders;
mod partner_api;
mod partners;
mod phone_numbers;
mod products;
mod referrals;
mod register;
mod send_code;
mod sliders;
mod store_locations;
mod tasks;
mod user_addresses;

use axum::{
    Router, middleware,
    routing::{delete, get, patch, post, put},
};

use crate::{
    AppState,
    middleware::{
        admin_middleware, auth_middleware, logistics_middleware, operator_middleware,
        partner_middleware,
    },
};

pub fn create_router() -> Router<AppState> {
    Router::new()
        .route("/health", get(health::health_check))
        .route("/health/ready", get(health::readiness_check))
        .nest("/auth", auth_routes())
        .merge(products_routes())
        .merge(categories_routes())
        .merge(blogs_routes())
        .merge(user_routes())
        .merge(checkout_routes())
        .route("/payments/callback", post(orders::flitt_callback))
        .route("/payments/redirect", get(orders::payment_redirect))
        .merge(admin_routes())
        .merge(company_routes())
        .merge(pickup_routes())
        .merge(operator_routes())
        .merge(partner_routes())
        .merge(partner_admin_routes())
        .merge(partner_api_routes())
        .merge(referral_routes())
        .merge(referral_admin_routes())
        .merge(alta_admin_routes())
}

fn alta_admin_routes() -> Router<AppState> {
    Router::new()
        .route("/admin/alta", get(alta::get_status))
        .route("/admin/alta/settings", put(alta::update_settings))
        .route("/admin/alta/sync", post(alta::start_sync))
        .route("/admin/alta/products", get(alta::list_products))
        .route("/admin/alta/products/{product_id}", put(alta::update_pricing))
        .layer(middleware::from_fn(admin_middleware))
}

fn referral_routes() -> Router<AppState> {
    let authed = Router::new()
        .route(
            "/referral",
            get(referrals::get_my_referral).post(referrals::create_my_referral),
        )
        .route(
            "/referral/bank-details",
            put(referrals::save_my_bank_details),
        )
        .route("/referral/orders", get(referrals::list_my_orders))
        .route("/referral/payouts", get(referrals::list_my_payouts))
        .layer(middleware::from_fn(auth_middleware));

    Router::new()
        .route("/referral/program", get(referrals::get_program))
        .route("/referral/quote", post(referrals::quote))
        .merge(authed)
}

fn referral_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/admin/referrals",
            get(referrals::search_referrals).post(referrals::create_referral),
        )
        .route(
            "/admin/referrals/settings",
            get(referrals::get_settings).put(referrals::update_settings),
        )
        .route("/admin/referrals/summary", get(referrals::get_summary))
        .route(
            "/admin/referrals/{id}",
            get(referrals::get_referral)
                .put(referrals::update_referral)
                .delete(referrals::delete_referral),
        )
        .route(
            "/admin/referrals/{id}/orders",
            get(referrals::list_orders),
        )
        .route(
            "/admin/referrals/{id}/payouts",
            get(referrals::list_payouts).post(referrals::create_payout),
        )
        .route(
            "/admin/referrals/{id}/payouts/{payout_id}",
            delete(referrals::delete_payout),
        )
        .layer(middleware::from_fn(admin_middleware))
}

fn partner_routes() -> Router<AppState> {
    Router::new()
        .route("/partner/me", get(partners::get_me))
        .route(
            "/partner/product-discounts",
            get(partners::list_my_product_discounts),
        )
        .route("/partner/quote", post(partners::quote))
        .route(
            "/partner/orders",
            get(partners::list_orders).post(partners::create_order),
        )
        .route("/partner/orders/{order_id}", get(partners::get_order))
        .route("/partner/payouts", get(partners::list_my_payouts))
        .route(
            "/partner/api-keys",
            get(partners::list_my_api_keys).post(partners::create_my_api_key),
        )
        .route(
            "/partner/api-keys/{key_id}",
            delete(partners::revoke_my_api_key),
        )
        .layer(middleware::from_fn(partner_middleware))
}

fn partner_api_routes() -> Router<AppState> {
    Router::new()
        .route("/partner-api/products", get(partner_api::list_products))
        .route("/partner-api/products/{id}", get(partner_api::get_product))
        .route("/partner-api/categories", get(partner_api::list_categories))
        .route("/partner-api/brands", get(partner_api::list_brands))
        .route("/partner-api/feed.json", get(partner_api::feed_json))
        .route("/partner-api/feed.xml", get(partner_api::feed_xml))
        .route("/partner-api/quote", post(partner_api::quote))
        .route(
            "/partner-api/orders",
            get(partner_api::list_orders).post(partner_api::create_order),
        )
        .route(
            "/partner-api/orders/{order_id}",
            get(partner_api::get_order),
        )
}

fn partner_admin_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/admin/partners",
            get(partners::search_partners).post(partners::create_partner),
        )
        .route(
            "/admin/partners/{id}",
            get(partners::get_partner).put(partners::update_partner),
        )
        .route(
            "/admin/partners/{id}/product-discounts",
            get(partners::list_product_discounts),
        )
        .route(
            "/admin/partners/{id}/product-discounts/{product_id}",
            put(partners::set_product_discount).delete(partners::delete_product_discount),
        )
        .route(
            "/admin/partners/{id}/payouts",
            get(partners::list_payouts).post(partners::create_payout),
        )
        .route(
            "/admin/partners/{id}/payouts/{payout_id}",
            delete(partners::delete_payout),
        )
        .route(
            "/admin/partners/{id}/api-keys",
            get(partners::list_api_keys).post(partners::create_api_key),
        )
        .route(
            "/admin/partners/{id}/api-keys/{key_id}",
            delete(partners::revoke_api_key),
        )
        .layer(middleware::from_fn(admin_middleware))
}

fn company_routes() -> Router<AppState> {
    Router::new()
        .route("/admin/companies", get(companies::search_companies))
        .route("/admin/companies", post(companies::create_company))
        .route("/admin/companies/report", get(companies::get_report))
        .route("/admin/companies/export", get(companies::export_companies))
        .route("/admin/companies/{id}", get(companies::get_company))
        .route("/admin/companies/{id}", put(companies::update_company))
        .route("/admin/companies/{id}", delete(companies::delete_company))
        .route(
            "/admin/companies/{id}/addresses",
            post(companies::create_address),
        )
        .route(
            "/admin/companies/{id}/addresses/{address_id}",
            put(companies::update_address).delete(companies::delete_address),
        )
        .route(
            "/admin/companies/{id}/contacts",
            post(companies::create_contact),
        )
        .route(
            "/admin/companies/{id}/contacts/{contact_id}",
            put(companies::update_contact).delete(companies::delete_contact),
        )
        .route(
            "/admin/companies/{id}/contracts",
            post(companies::create_contract),
        )
        .route(
            "/admin/companies/{id}/contracts/{contract_id}",
            put(companies::update_contract).delete(companies::delete_contract),
        )
        .route(
            "/admin/companies/{id}/contracts/{contract_id}/file",
            put(companies::generate_contract_file_url).delete(companies::delete_contract_file),
        )
        .route(
            "/admin/companies/{id}/tariffs",
            post(companies::create_tariff),
        )
        .route(
            "/admin/companies/{id}/tariffs/{tariff_id}",
            delete(companies::delete_tariff),
        )
        .route("/admin/contracts", get(companies::list_contracts))
        .route(
            "/admin/pickups/{id}/confirm",
            post(company_pickups::confirm_pickup),
        )
        .route("/admin/invoices", get(company_pickups::search_invoices))
        .route("/admin/invoices/{id}", get(company_pickups::get_invoice))
        .route(
            "/admin/invoices/{id}/send",
            post(company_pickups::send_invoice),
        )
        .route(
            "/admin/invoices/{id}/payment",
            patch(company_pickups::set_invoice_payment),
        )
        .layer(middleware::from_fn(admin_middleware))
}

fn pickup_routes() -> Router<AppState> {
    Router::new()
        .route(
            "/admin/pickups",
            get(company_pickups::search_pickups).post(company_pickups::create_pickup),
        )
        .route(
            "/admin/pickups/companies",
            get(company_pickups::list_company_options),
        )
        .route(
            "/admin/pickups/{id}",
            put(company_pickups::update_pickup).delete(company_pickups::delete_pickup),
        )
        .route(
            "/admin/pickups/{id}/photos",
            put(company_pickups::generate_photo_urls),
        )
        .route(
            "/admin/pickups/{id}/invoice/send",
            post(company_pickups::send_deferred_invoice),
        )
        .route(
            "/admin/pickups/{id}/photos/{photo_id}",
            delete(company_pickups::delete_photo),
        )
        .layer(middleware::from_fn(logistics_middleware))
}

fn auth_routes() -> Router<AppState> {
    Router::new()
        .route("/register", post(register::register_user))
        .route("/register/verify", post(register::verify_and_register))
        .route("/login", post(login::login_user))
        .route("/google-login", post(google_auth::google_auth))
        .route("/send-code", post(send_code::send_verification_code))
        .route("/verify-code", post(send_code::verify_code))
}

fn products_routes() -> Router<AppState> {
    Router::new()
        .route("/products", get(products::search_product))
        .route("/products/facets", get(products::get_product_facets))
        .route("/products/{id}", get(products::get_product))
        .route("/products/{id}/views", post(products::add_product_views))
        .route("/top-products", get(products::get_top_products))
        .route(
            "/products/{id}/related",
            get(products::get_related_products),
        )
        .route(
            "/products/{id}/combo-offers",
            get(combo_offers::get_product_combo_offers),
        )
        .route("/brands", get(products::get_brands))
        .route("/cable-types", get(products::get_cable_types))
        .route(
            "/cable-types/{id}",
            get(products::get_cable_type_with_variants),
        )
        .route(
            "/cable-types/{id}/variants",
            get(products::get_cable_variants),
        )
}

fn blogs_routes() -> Router<AppState> {
    Router::new()
        .route("/blogs", get(blogs::list_public_blogs))
        .route("/blogs/{slug}", get(blogs::get_public_blog))
        .route("/sliders", get(sliders::get_public_sliders))
        .route(
            "/store-locations",
            get(store_locations::search_store_locations),
        )
        .route(
            "/store-locations/nearby",
            get(store_locations::nearby_store_locations),
        )
}

fn categories_routes() -> Router<AppState> {
    Router::new()
        .route("/categories", get(categories::get_all_categories))
        .route("/categories/tree", get(categories::get_category_tree))
}

fn user_routes() -> Router<AppState> {
    Router::new()
        .route("/addresses", get(user_addresses::get_address))
        .route("/addresses", post(user_addresses::add_address))
        .route("/addresses/{address_id}", put(user_addresses::edit_address))
        .route(
            "/addresses/{address_id}",
            delete(user_addresses::delete_address),
        )
        .route("/phone-numbers", get(phone_numbers::get_phone_numbers))
        .route("/phone-numbers", post(phone_numbers::add_phone_number))
        .route("/phone-numbers/verify", post(phone_numbers::verify_phone))
        .route(
            "/phone-numbers/{id}",
            put(phone_numbers::update_phone_number),
        )
        .route(
            "/phone-numbers/{id}",
            delete(phone_numbers::delete_phone_number),
        )
        .layer(middleware::from_fn(auth_middleware))
}

fn checkout_routes() -> Router<AppState> {
    let authed = Router::new()
        .route("/orders", get(orders::get_orders))
        .layer(middleware::from_fn(auth_middleware));

    Router::new()
        .route("/checkout", post(orders::checkout))
        .route("/phone/send-code", post(phone_numbers::send_code))
        .route("/phone/verify-code", post(phone_numbers::verify_code))
        .route(
            "/checkout/comment-images",
            put(orders::generate_comment_image_urls),
        )
        .route(
            "/checkout/analytics",
            post(orders::track_checkout_analytics),
        )
        .route("/orders/{id}", get(orders::get_order))
        .merge(authed)
}

fn admin_routes() -> Router<AppState> {
    Router::new()
        // products
        .route("/admin/products", post(admin::create_product))
        .route("/admin/products/{id}", put(admin::update_product))
        .route("/admin/products/{id}", delete(admin::delete_product))
        .route(
            "/admin/products/{id}/images",
            put(admin::generate_product_urls),
        )
        .route(
            "/admin/products/{id}/images/{image_uuid}",
            delete(admin::delete_product_image),
        )
        .route(
            "/admin/products/{id}/images/{image_uuid}",
            patch(admin::update_product_image_metadata),
        )
        .route(
            "/admin/products/{id}/categories",
            put(admin::assign_categories_to_product),
        )
        // categories
        .route("/admin/categories", get(admin::get_all_categories_admin))
        .route(
            "/admin/categories/tree",
            get(admin::get_category_tree_admin),
        )
        .route("/admin/categories", post(admin::create_category))
        .route("/admin/categories/{id}", get(admin::get_category))
        .route("/admin/categories/{id}", put(admin::update_category))
        .route("/admin/categories/{id}", delete(admin::delete_category))
        .route("/admin/categories/{id}/move", post(admin::move_category))
        .route(
            "/admin/categories/{id}/image",
            put(admin::generate_category_image_url),
        )
        .route(
            "/admin/categories/{id}/image/{image_uuid}",
            delete(admin::delete_category_image),
        )
        // brands
        .route("/admin/brands", get(admin::get_brands))
        .route("/admin/brands", post(admin::create_brand))
        .route("/admin/brands/{id}", put(admin::update_brand))
        .route("/admin/brands/{id}", delete(admin::delete_brand))
        // cable types
        .route("/admin/cable-types", get(admin::get_cable_types))
        .route("/admin/cable-types", post(admin::create_cable_type))
        .route("/admin/cable-types/{id}", put(admin::update_cable_type))
        .route("/admin/cable-types/{id}", delete(admin::delete_cable_type))
        // cable variants
        .route(
            "/admin/cable-types/{type_id}/variants",
            get(admin::get_cable_variants),
        )
        .route(
            "/admin/cable-types/{type_id}/variants",
            post(admin::create_cable_variant),
        )
        .route(
            "/admin/cable-types/{type_id}/variants/{variant_id}",
            put(admin::update_cable_variant),
        )
        .route(
            "/admin/cable-types/{type_id}/variants/{variant_id}",
            delete(admin::delete_cable_variant),
        )
        // tasks
        .route("/admin/tasks", get(tasks::search_tasks))
        .route("/admin/tasks", post(tasks::create_task))
        .route("/admin/tasks/{id}", get(tasks::get_task))
        .route("/admin/tasks/{id}", put(tasks::update_task))
        .route("/admin/tasks/{id}", delete(tasks::delete_task))
        .route("/admin/tasks/{id}/state", patch(tasks::update_task_state))
        .route(
            "/admin/tasks/{id}/media",
            put(tasks::generate_task_media_urls),
        )
        .route(
            "/admin/tasks/{id}/media/{media_uuid}",
            delete(tasks::delete_task_media),
        )
        // blogs
        .route("/admin/blogs", get(blogs::search_blogs))
        .route("/admin/blogs", post(blogs::create_blog))
        .route("/admin/blogs/{id}", get(blogs::get_blog))
        .route("/admin/blogs/{id}", put(blogs::update_blog))
        .route("/admin/blogs/{id}", delete(blogs::delete_blog))
        .route(
            "/admin/blogs/{id}/media",
            put(blogs::generate_blog_media_urls),
        )
        .route(
            "/admin/blogs/{id}/media/{media_uuid}",
            delete(blogs::delete_blog_media),
        )
        .route(
            "/admin/blogs/{id}/media/{media_uuid}/thumbnail",
            patch(blogs::set_blog_media_thumbnail),
        )
        // sliders
        .route("/admin/sliders", get(sliders::get_sliders))
        .route("/admin/sliders", post(sliders::create_slider))
        .route("/admin/sliders/{id}", put(sliders::update_slider))
        .route("/admin/sliders/{id}", delete(sliders::delete_slider))
        .route("/admin/sliders/{id}/move", post(sliders::move_slider))
        .route(
            "/admin/sliders/{id}/image",
            put(sliders::generate_slider_image_url),
        )
        .route(
            "/admin/sliders/{id}/image/{variant}",
            delete(sliders::delete_slider_image),
        )
        // analytics
        .route("/admin/analytics", get(admin::get_analytics))
        .route(
            "/admin/checkout-sessions",
            get(admin::get_checkout_sessions),
        )
        // top products
        .route("/admin/top-products", get(admin::get_top_products_admin))
        .route("/admin/top-products", put(admin::replace_top_products))
        // combo offers
        .route("/admin/combo-offers", get(combo_offers::list_combo_offers))
        .route("/admin/combo-offers", post(combo_offers::create_combo_offer))
        .route("/admin/combo-offers/{id}", get(combo_offers::get_combo_offer))
        .route(
            "/admin/combo-offers/{id}",
            put(combo_offers::update_combo_offer),
        )
        .route(
            "/admin/combo-offers/{id}",
            delete(combo_offers::delete_combo_offer),
        )
        .route(
            "/admin/combo-offers/{id}/enabled",
            patch(combo_offers::set_combo_offer_enabled),
        )
        // users
        .route("/admin/users", get(admin::search_users))
        .route("/admin/users/{id}", put(admin::update_user))
        .route("/admin/users/{id}", delete(admin::delete_user))
        .route("/admin/orders/{id}", delete(admin::delete_order))
        .layer(middleware::from_fn(admin_middleware))
}

fn operator_routes() -> Router<AppState> {
    Router::new()
        .route("/admin/products", get(admin::search_products))
        .route("/admin/orders", get(admin::get_orders))
        .route("/admin/orders", post(admin::create_order))
        .route("/admin/orders/export", get(admin::export_orders))
        .route("/admin/orders/creators", get(admin::get_order_creators))
        .route("/admin/orders/{id}", patch(admin::update_order))
        .route("/admin/orders/{id}", get(admin::get_order))
        .route("/admin/orders/{id}", put(admin::replace_order))
        .route(
            "/admin/orders/{id}/status",
            patch(admin::update_order_status),
        )
        .route(
            "/admin/orders/payment-link",
            post(admin::create_payment_link),
        )
        .layer(middleware::from_fn(operator_middleware))
}

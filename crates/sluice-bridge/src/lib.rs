//! Sluice-backed Nexus OpenAPI Gateway adapter with reversible local privacy masking.

pub mod auth;
pub mod chat;
pub mod control_plane;
pub mod desktop;
pub mod privacy_mask;
pub mod proxy;
pub mod quota;
pub mod state;
mod statement;
pub mod store;

use axum::Router;
use axum::extract::State;
use axum::routing::{delete, get, post, put};
use serde_json::json;

pub use state::{AuthMode, BridgeConfig, BridgeState};

async fn healthz(State(state): State<BridgeState>) -> axum::Json<serde_json::Value> {
    let portal_configured = state.config.resolved_portal_url().is_some();
    axum::Json(json!({
        "ok": true,
        "authMode": if portal_configured { "portal" } else { "local" },
        "portalConfigured": portal_configured,
    }))
}

pub fn router(state: BridgeState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        // Browser device approval UI
        .route("/device", get(auth::device_page))
        .route("/device/approve", post(auth::approve_device_form))
        .route("/v1/auth/device/approve", post(auth::approve_device_json))
        // Auth & Tokens
        .route("/v1/auth/device", post(auth::start_device_login))
        .route("/v1/auth/token", post(auth::poll_device_token))
        .route("/v1/auth/whoami", get(auth::whoami))
        .route("/v1/auth/logout", post(auth::logout))
        .route("/v1/auth/tokens", get(auth::list_tokens).post(auth::create_token))
        .route("/v1/auth/tokens/{id}", delete(auth::delete_token))
        // Account, Orgs, Teams, Modules
        .route("/v1/tenants/me", get(control_plane::tenants_me))
        .route("/v1/orgs", get(control_plane::list_orgs))
        .route("/v1/orgs/switch", post(control_plane::switch_org))
        .route("/v1/orgs/settings", get(control_plane::get_org_settings))
        .route("/v1/orgs/members", get(control_plane::list_members))
        .route("/v1/teams", get(control_plane::list_teams))
        .route("/v1/modules", get(control_plane::list_modules))
        // Models & Providers
        .route("/v1/models", get(control_plane::list_models))
        .route("/v1/providers", get(control_plane::list_providers))
        .route("/v1/keys/providers", get(control_plane::list_provider_keys))
        // Agents & Sessions
        .route(
            "/v1/agents/access",
            get(control_plane::get_agent_access).put(control_plane::put_agent_access),
        )
        .route("/v1/agents/check", post(control_plane::check_agent_model))
        .route("/v1/agents/route", post(control_plane::route_agent))
        .route(
            "/v1/agents/sessions",
            get(control_plane::list_agent_sessions).post(control_plane::start_agent_session),
        )
        .route("/v1/agents/sessions/{id}", get(control_plane::get_agent_session))
        .route("/v1/agents/sessions/{id}/end", post(control_plane::end_agent_session))
        .route(
            "/v1/agents/sessions/{id}/heartbeat",
            post(control_plane::heartbeat_agent_session),
        )
        .route(
            "/v1/agents/sessions/{id}/usage",
            post(control_plane::record_agent_usage),
        )
        // Spend, Budgets, Sluice Usage, Notifications, Diagnostics
        .route("/v1/spend", get(control_plane::get_spend))
        .route("/v1/sluice/usage", get(control_plane::get_sluice_usage))
        .route("/v1/spend/calls", get(control_plane::get_spend_calls))
        .route("/v1/analytics/usage", get(control_plane::get_analytics_usage))
        .route("/v1/orgs/budget", post(control_plane::post_org_budget))
        .route("/v1/budgets", get(control_plane::get_budgets))
        .route(
            "/v1/budgets/person-default",
            put(control_plane::put_person_default_budget),
        )
        .route("/v1/people/me/budget", get(control_plane::get_own_budget))
        .route(
            "/v1/people/{userId}/budget",
            get(control_plane::get_person_budget).put(control_plane::put_person_budget),
        )
        .route("/v1/billing", get(control_plane::get_billing_summary))
        .route("/v1/billing/statement", post(statement::request))
        .route("/v1/billing/after-the-fact", put(control_plane::put_after_the_fact))
        .route("/v1/billing/plans", get(control_plane::get_billing_plans))
        .route("/v1/billing/receipts", get(control_plane::get_billing_receipts))
        .route("/v1/notifications", get(control_plane::list_notifications))
        .route(
            "/v1/notifications/settings",
            get(control_plane::get_notification_settings).put(control_plane::put_notification_settings),
        )
        .route(
            "/v1/notifications/settings/month-report",
            get(control_plane::get_month_report).put(control_plane::put_month_report),
        )
        .route("/v1/diagnostics/errors", post(control_plane::post_client_errors))
        // Multi-protocol inference & Sluice usage proxy (Anthropic + OpenAI)
        .route("/v1/anthropic/v1/messages", post(proxy::anthropic_messages))
        .route(
            "/v1/anthropic/v1/messages/count_tokens",
            post(proxy::anthropic_count_tokens),
        )
        .route("/v1/anthropic/v1/models", get(proxy::anthropic_models))
        .route("/v1/anthropic/api/oauth/usage", get(proxy::anthropic_oauth_usage))
        .route("/api/oauth/usage", get(proxy::anthropic_oauth_usage))
        .route("/v1/openai/v1/responses", post(proxy::openai_responses))
        .route("/v1/openai/v1/models", get(proxy::openai_models))
        .route("/v1/openai/v1/usage", get(proxy::openai_usage))
        .route("/v1/usage", get(proxy::openai_usage))
        .route("/v1/chat/completions", post(proxy::openai_chat_completions))
        // Chat sessions
        .route("/v1/chat/sessions", get(chat::list_sessions).post(chat::create_session))
        .route(
            "/v1/chat/sessions/{id}",
            get(chat::get_session)
                .patch(chat::patch_session)
                .delete(chat::delete_session),
        )
        .route("/v1/chat/sessions/{id}/messages", post(chat::send_message))
        .route("/v1/chat/sessions/{id}/rewind", post(chat::rewind_session))
        .route("/v1/chat/sessions/{id}/suggest", post(chat::suggest_next))
        .with_state(state)
}

pub async fn serve(config: BridgeConfig) -> std::io::Result<()> {
    let addr = config.listen_addr.clone();
    let state = BridgeState::new(config)?;
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(listener, router(state)).await
}

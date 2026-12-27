use std::sync::Arc;

use utoipa_axum::router::OpenApiRouter;

use crate::api::openapi::OperationDoc;
use crate::api::{effects, openapi};
use crate::app_state::AppState;
pub(super) fn router() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        .routes(openapi::documented_route(
            "/effects",
            axum::routing::get(effects::list_effects),
            [
                OperationDoc::get_list::<hypercolor_types::api::effects::EffectSummary>(
                    "list_effects",
                    "effects",
                    "List effects",
                )
                .query::<effects::EffectListQuery>(),
            ],
        ))
        .routes(openapi::documented_route(
            "/effects/rescan",
            axum::routing::post(effects::rescan_effects),
            [OperationDoc::post::<
                hypercolor_types::api::effects::RescanResponse,
            >("rescan_effects", "effects", "Rescan effects")],
        ))
        .routes(openapi::documented_route(
            "/effects/install",
            axum::routing::post(effects::install_effect),
            [
                OperationDoc::post::<hypercolor_types::api::effects::InstalledEffectResponse>(
                    "install_effect",
                    "effects",
                    "Install effect",
                )
                .multipart_body::<hypercolor_types::api::effects::EffectInstallForm>()
                .status("201"),
            ],
        ))
        .routes(openapi::documented_route(
            "/effects/console",
            axum::routing::get(effects::get_effect_console),
            [
                OperationDoc::get::<hypercolor_types::api::effects::EffectConsoleResponse>(
                    "get_effect_console",
                    "effects",
                    "Read effect console output",
                )
                .query::<effects::EffectConsoleQuery>()
                .component::<hypercolor_types::api::effects::EffectConsoleLevel>(),
            ],
        ))
        .routes(openapi::documented_route(
            "/effects/{id}",
            axum::routing::get(effects::get_effect),
            [OperationDoc::get::<
                hypercolor_types::api::effects::EffectDetailResponse,
            >("get_effect", "effects", "Get effect")],
        ))
        .routes(openapi::documented_route(
            "/effects/{id}/cover",
            axum::routing::get(effects::get_effect_cover),
            [OperationDoc::get::<serde_json::Value>(
                "get_effect_cover",
                "effects",
                "Get effect cover image",
            )
            .binary(&["image/webp", "image/png", "image/jpeg"])
            .not_modified()
            .query::<effects::EffectCoverQuery>()],
        ))
        .routes(openapi::documented_route(
            "/effects/{id}/network-access",
            axum::routing::put(effects::set_effect_network_access),
            [
                OperationDoc::put::<hypercolor_types::api::effects::EffectNetworkAccess>(
                    "set_effect_network_access",
                    "effects",
                    "Answer an effect's request for network access",
                )
                .body::<hypercolor_types::api::effects::SetEffectNetworkAccessRequest>(),
            ],
        ))
        .routes(openapi::documented_route(
            "/web-viewport/home-addresses",
            axum::routing::get(effects::get_web_viewport_home_addresses)
                .put(effects::set_web_viewport_home_address),
            [
                OperationDoc::get::<hypercolor_types::api::effects::WebViewportHomeAddresses>(
                    "get_web_viewport_home_addresses",
                    "effects",
                    "List the home addresses web viewports may show",
                )
                .query::<effects::WebViewportHomeAddressesQuery>(),
                OperationDoc::put::<hypercolor_types::api::effects::WebViewportHomeAddresses>(
                    "set_web_viewport_home_address",
                    "effects",
                    "Answer whether web viewports may show a home address",
                )
                .body::<hypercolor_types::api::effects::SetWebViewportHomeAddressRequest>(),
            ],
        ))
        .routes(openapi::documented_route(
            "/effects/{id}/apply",
            axum::routing::post(effects::apply_effect),
            [
                OperationDoc::post::<hypercolor_types::api::scene::ApplyEffectResponse>(
                    "apply_effect",
                    "effects",
                    "Apply effect",
                )
                .optional_body::<hypercolor_types::api::scene::ApplyEffectRequest>()
                .fenced(),
            ],
        ))
        .routes(openapi::documented_route(
            "/effects/{id}/presets",
            axum::routing::get(effects::list_effect_presets),
            [OperationDoc::get_list::<
                hypercolor_types::api::effects::EffectPresetSummary,
            >(
                "list_effect_presets", "effects", "List effect presets"
            )],
        ))
        .routes(openapi::documented_route(
            "/effects/{id}/presets/{preset}/apply",
            axum::routing::post(effects::apply_effect_preset),
            [
                OperationDoc::post::<hypercolor_types::api::scene::ApplyEffectResponse>(
                    "apply_effect_preset",
                    "effects",
                    "Apply effect preset",
                )
                .optional_body::<hypercolor_types::api::scene::ApplyEffectRequest>()
                .fenced(),
            ],
        ))
}

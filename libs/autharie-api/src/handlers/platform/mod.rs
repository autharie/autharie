use axum::{Router, extract::DefaultBodyLimit, middleware::from_fn_with_state};
use axum_extra::routing::RouterExt;
use utoipa::OpenApi;

use crate::{
    handlers::platform::{
        activity::{__path_platform_activity_handler, platform_activity_handler},
        announcements::{
            __path_create_announcement_handler, __path_delete_announcement_handler,
            __path_list_platform_announcements_handler, __path_publish_announcement_handler,
            __path_remove_announcement_image_handler, __path_set_announcement_image_handler,
            __path_unpublish_announcement_handler, __path_update_announcement_handler,
            IMAGE_BODY_LIMIT, create_announcement_handler, delete_announcement_handler,
            list_platform_announcements_handler, publish_announcement_handler,
            remove_announcement_image_handler, set_announcement_image_handler,
            unpublish_announcement_handler, update_announcement_handler,
        },
        billing_cadence::{
            __path_get_tenant_billing_cadence_handler, __path_set_tenant_billing_cadence_handler,
            get_tenant_billing_cadence_handler, set_tenant_billing_cadence_handler,
        },
        build_dataplane::{__path_build_dataplane_handler, build_dataplane_handler},
        dataplane_access::{
            __path_get_dataplane_access_handler, __path_set_dataplane_access_handler,
            get_dataplane_access_handler, set_dataplane_access_handler,
        },
        dataplane_upgrades::{
            __path_list_dataplane_upgrades_handler, __path_list_dataplane_versions_handler,
            __path_upgrade_dataplanes_handler, list_dataplane_upgrades_handler,
            list_dataplane_versions_handler, upgrade_dataplanes_handler,
        },
        deployment_downtime::{
            __path_get_deployment_downtime_handler, get_deployment_downtime_handler,
        },
        deployment_uptime::{__path_get_deployment_uptime_handler, get_deployment_uptime_handler},
        exit_surveys::{__path_exit_survey_summary_handler, exit_survey_summary_handler},
        features::{
            __path_list_platform_features_handler, __path_list_tenant_features_handler,
            __path_set_feature_default_handler, __path_set_tenant_feature_handler,
            list_platform_features_handler, list_tenant_features_handler,
            set_feature_default_handler, set_tenant_feature_handler,
        },
        fleet_audit_log::{__path_list_fleet_audit_log_handler, list_fleet_audit_log_handler},
        incidents::{
            __path_add_incident_note_handler, __path_attach_signal_handler,
            __path_change_incident_severity_handler, __path_get_incident_handler,
            __path_get_incident_postmortem_handler, __path_get_signal_handler,
            __path_link_incident_to_discord_handler, __path_list_incidents_handler,
            __path_open_incident_from_signal_handler, __path_open_incident_handler,
            __path_publish_incident_postmortem_handler, __path_resolve_incident_handler,
            __path_take_incident_handler, add_incident_note_handler, attach_signal_handler,
            change_incident_severity_handler, get_incident_handler,
            get_incident_postmortem_handler, get_signal_handler, link_incident_to_discord_handler,
            list_incidents_handler, open_incident_from_signal_handler, open_incident_handler,
            publish_incident_postmortem_handler, resolve_incident_handler, take_incident_handler,
        },
        list_estate_deployments::{
            __path_list_estate_deployments_handler, list_estate_deployments_handler,
        },
        list_tenants::{
            __path_get_tenant_handler, __path_list_tenants_handler, get_tenant_handler,
            list_tenants_handler,
        },
        locations::{
            __path_list_locations_handler, __path_remove_location_handler,
            __path_set_location_handler, list_locations_handler, remove_location_handler,
            set_location_handler,
        },
        move_tenant_plan::{__path_move_tenant_plan_handler, move_tenant_plan_handler},
        my_rights::{__path_my_rights_handler, my_rights_handler},
        offers::{
            __path_list_tenant_offers_handler, __path_set_tenant_offer_handler,
            list_tenant_offers_handler, set_tenant_offer_handler,
        },
        offers_catalogue::{
            __path_create_offer_handler, __path_delete_offer_handler,
            __path_list_platform_offers_handler, __path_update_offer_handler, create_offer_handler,
            delete_offer_handler, list_platform_offers_handler, update_offer_handler,
        },
        oncall_events::{
            __path_confirm_oncall_events_handler, __path_list_oncall_events_handler,
            __path_oncall_cursor_handler, confirm_oncall_events_handler,
            list_oncall_events_handler, oncall_cursor_handler,
        },
        oncall_links::{
            __path_confirm_oncall_link_handler, __path_start_oncall_link_handler,
            __path_unlink_oncall_discord_handler, confirm_oncall_link_handler,
            start_oncall_link_handler, unlink_oncall_discord_handler,
        },
        oncall_pages::{__path_ack_oncall_page_handler, ack_oncall_page_handler},
        oncall_schedule::{
            __path_accept_oncall_swap_handler, __path_create_oncall_override_handler,
            __path_delete_oncall_override_handler, __path_get_oncall_now_handler,
            __path_get_oncall_rotation_handler, __path_get_oncall_schedule_handler,
            __path_put_oncall_rotation_handler, __path_refuse_oncall_swap_handler,
            __path_request_oncall_swap_handler, accept_oncall_swap_handler,
            create_oncall_override_handler, delete_oncall_override_handler, get_oncall_now_handler,
            get_oncall_rotation_handler, get_oncall_schedule_handler, put_oncall_rotation_handler,
            refuse_oncall_swap_handler, request_oncall_swap_handler,
        },
        organisation_quotas::{
            __path_list_tenant_organisation_quotas_handler,
            __path_set_tenant_organisation_quota_handler, list_tenant_organisation_quotas_handler,
            set_tenant_organisation_quota_handler,
        },
        quotas::{
            __path_list_tenant_quotas_handler, __path_set_tenant_quota_handler,
            list_tenant_quotas_handler, set_tenant_quota_handler,
        },
        reshape_dataplane::{__path_reshape_dataplane_handler, reshape_dataplane_handler},
        revenue::{
            __path_platform_organisation_revenue_handler, __path_platform_revenue_handler,
            platform_organisation_revenue_handler, platform_revenue_handler,
        },
        shape_options::{__path_shape_options_handler, shape_options_handler},
        signals::{__path_list_signals_handler, list_signals_handler},
    },
    router::service_auth_middleware,
    state::AppState,
};

pub mod activity;
pub mod announcements;
pub mod billing_cadence;
pub mod build_dataplane;
pub mod dataplane_access;
pub mod dataplane_upgrades;
pub mod deployment_downtime;
pub mod deployment_uptime;
pub mod exit_surveys;
pub mod features;
pub mod fleet_audit_log;
pub mod incidents;
pub mod list_estate_deployments;
pub mod list_tenants;
pub mod locations;
pub mod move_tenant_plan;
pub mod my_rights;
pub mod offers;
pub mod offers_catalogue;
pub mod oncall_events;
pub mod oncall_links;
pub mod oncall_pages;
pub mod oncall_schedule;
pub mod organisation_quotas;
pub mod quotas;
pub mod reshape_dataplane;
pub mod revenue;
pub mod shape_options;
pub mod signals;

#[derive(OpenApi)]
#[openapi(
    paths(
        list_platform_announcements_handler,
        create_announcement_handler,
        update_announcement_handler,
        publish_announcement_handler,
        unpublish_announcement_handler,
        set_announcement_image_handler,
        remove_announcement_image_handler,
        delete_announcement_handler,
        build_dataplane_handler,
        reshape_dataplane_handler,
        get_dataplane_access_handler,
        set_dataplane_access_handler,
        shape_options_handler,
        upgrade_dataplanes_handler,
        list_dataplane_upgrades_handler,
        list_dataplane_versions_handler,
        get_deployment_downtime_handler,
        get_deployment_uptime_handler,
        exit_survey_summary_handler,
        platform_revenue_handler,
        platform_organisation_revenue_handler,
        platform_activity_handler,
        list_estate_deployments_handler,
        list_fleet_audit_log_handler,
        list_platform_features_handler,
        set_feature_default_handler,
        list_tenant_features_handler,
        set_tenant_feature_handler,
        list_tenant_quotas_handler,
        set_tenant_quota_handler,
        list_tenant_organisation_quotas_handler,
        set_tenant_organisation_quota_handler,
        list_tenant_offers_handler,
        set_tenant_offer_handler,
        list_platform_offers_handler,
        create_offer_handler,
        update_offer_handler,
        delete_offer_handler,
        list_signals_handler,
        open_incident_handler,
        list_incidents_handler,
        get_incident_handler,
        take_incident_handler,
        change_incident_severity_handler,
        add_incident_note_handler,
        resolve_incident_handler,
        link_incident_to_discord_handler,
        get_incident_postmortem_handler,
        publish_incident_postmortem_handler,
        get_signal_handler,
        open_incident_from_signal_handler,
        attach_signal_handler,
        list_oncall_events_handler,
        confirm_oncall_events_handler,
        oncall_cursor_handler,
        start_oncall_link_handler,
        confirm_oncall_link_handler,
        unlink_oncall_discord_handler,
        ack_oncall_page_handler,
        get_oncall_now_handler,
        get_oncall_schedule_handler,
        get_oncall_rotation_handler,
        put_oncall_rotation_handler,
        create_oncall_override_handler,
        delete_oncall_override_handler,
        request_oncall_swap_handler,
        accept_oncall_swap_handler,
        refuse_oncall_swap_handler,
        list_locations_handler,
        set_location_handler,
        remove_location_handler,
        list_tenants_handler,
        get_tenant_handler,
        move_tenant_plan_handler,
        get_tenant_billing_cadence_handler,
        set_tenant_billing_cadence_handler,
        my_rights_handler,
    ),
    tags(
        (name = "platform", description = "What the installation runs, for whoever runs it.")
    )
)]
pub struct PlatformApiDoc;

pub fn platform_routes(app_state: AppState) -> Router<AppState> {
    Router::new()
        .typed_put(set_announcement_image_handler)
        .layer(DefaultBodyLimit::max(IMAGE_BODY_LIMIT))
        .typed_get(list_platform_announcements_handler)
        .typed_post(create_announcement_handler)
        .typed_patch(update_announcement_handler)
        .typed_put(publish_announcement_handler)
        .typed_delete(unpublish_announcement_handler)
        .typed_delete(remove_announcement_image_handler)
        .typed_delete(delete_announcement_handler)
        .typed_post(build_dataplane_handler)
        .typed_put(reshape_dataplane_handler)
        .typed_get(get_dataplane_access_handler)
        .typed_put(set_dataplane_access_handler)
        .typed_get(shape_options_handler)
        .typed_post(upgrade_dataplanes_handler)
        .typed_get(list_dataplane_upgrades_handler)
        .typed_get(list_dataplane_versions_handler)
        .typed_get(get_deployment_downtime_handler)
        .typed_get(get_deployment_uptime_handler)
        .typed_get(exit_survey_summary_handler)
        .typed_get(platform_revenue_handler)
        .typed_get(platform_organisation_revenue_handler)
        .typed_get(platform_activity_handler)
        .typed_get(list_estate_deployments_handler)
        .typed_get(list_fleet_audit_log_handler)
        .typed_get(list_platform_features_handler)
        .typed_put(set_feature_default_handler)
        .typed_get(list_tenant_features_handler)
        .typed_put(set_tenant_feature_handler)
        .typed_get(list_tenant_quotas_handler)
        .typed_put(set_tenant_quota_handler)
        .typed_get(list_tenant_organisation_quotas_handler)
        .typed_put(set_tenant_organisation_quota_handler)
        .typed_get(list_tenant_offers_handler)
        .typed_put(set_tenant_offer_handler)
        .typed_get(list_platform_offers_handler)
        .typed_post(create_offer_handler)
        .typed_put(update_offer_handler)
        .typed_delete(delete_offer_handler)
        .typed_get(list_signals_handler)
        .typed_post(open_incident_handler)
        .typed_get(list_incidents_handler)
        .typed_get(get_incident_handler)
        .typed_post(take_incident_handler)
        .typed_post(change_incident_severity_handler)
        .typed_post(add_incident_note_handler)
        .typed_post(resolve_incident_handler)
        .typed_put(link_incident_to_discord_handler)
        .typed_get(get_incident_postmortem_handler)
        .typed_post(publish_incident_postmortem_handler)
        .typed_get(get_signal_handler)
        .typed_post(open_incident_from_signal_handler)
        .typed_post(attach_signal_handler)
        .typed_get(list_oncall_events_handler)
        .typed_post(confirm_oncall_events_handler)
        .typed_get(oncall_cursor_handler)
        .typed_post(start_oncall_link_handler)
        .typed_post(confirm_oncall_link_handler)
        .typed_delete(unlink_oncall_discord_handler)
        .typed_get(get_oncall_now_handler)
        .typed_get(get_oncall_schedule_handler)
        .typed_get(get_oncall_rotation_handler)
        .typed_put(put_oncall_rotation_handler)
        .typed_post(create_oncall_override_handler)
        .typed_delete(delete_oncall_override_handler)
        .typed_post(request_oncall_swap_handler)
        .typed_post(accept_oncall_swap_handler)
        .typed_post(refuse_oncall_swap_handler)
        .typed_post(ack_oncall_page_handler)
        .typed_get(list_locations_handler)
        .typed_put(set_location_handler)
        .typed_delete(remove_location_handler)
        .typed_get(list_tenants_handler)
        .typed_get(get_tenant_handler)
        .typed_put(move_tenant_plan_handler)
        .typed_get(get_tenant_billing_cadence_handler)
        .typed_put(set_tenant_billing_cadence_handler)
        .typed_get(my_rights_handler)
        .layer(from_fn_with_state(
            app_state.clone(),
            service_auth_middleware,
        ))
}

#[cfg(test)]
mod tests {
    use super::platform_routes;
    use crate::test_helpers::app_state;

    #[tokio::test]
    async fn platform_routes_builds() {
        let _router = platform_routes(app_state());
    }
}

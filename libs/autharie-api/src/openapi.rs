use autharie_core::oncall::{
    actions::{
        ActionForm, ActionMethod, ActionStyle, FieldKind, FieldOption, FormField, OfferedAction,
    },
    events::{OncallEvent, OncallEventId, OncallEventKind},
};
use utoipa::OpenApi;

use crate::handlers::{
    actions::ActionApiDoc,
    announcements::{AnnouncementApiDoc, AnnouncementImageApiDoc},
    audit::AuditApiDoc,
    billing::{BillingApiDoc, OrganisationBillingApiDoc, ProvidersApiDoc, SelectableOffersApiDoc},
    cloud_credentials::CloudCredentialApiDoc,
    cloud_providers::CloudProviderApiDoc,
    dataplanes::DataPlaneApiDoc,
    deployments::DeploymentApiDoc,
    deployments::webhooks::__path_list_webhook_events_handler,
    invitations::{InvitationApiDoc, accept::__path_accept_invitation_handler},
    logs::LogsApiDoc,
    members::MemberApiDoc,
    metrics::{MetricsApiDoc, MetricsIngestApiDoc},
    organisations::OrganisationApiDoc,
    permissions::PermissionsApiDoc,
    platform::PlatformApiDoc,
    portal_images::PortalImageApiDoc,
    regions::RegionApiDoc,
    releases::ReleaseApiDoc,
    roles::RoleApiDoc,
    support::SupportApiDoc,
    traces::TracesApiDoc,
    users::UserApiDoc,
};

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Autharie API",
        version = "0.1.0",
        description = "API documentation for Autharie services"
    ),
    // Declared here rather than nested: whoever is accepting an invitation is
    // not in an organisation yet, so the route cannot sit under one, and
    // nest() has no way to say "no prefix".
    paths(accept_invitation_handler, list_webhook_events_handler),
    nest(
        (path = "/organisations", api = OrganisationApiDoc),
        (path = "/organisations", api = RoleApiDoc),
        (path = "/organisations", api = MemberApiDoc),
        (path = "/organisations", api = InvitationApiDoc),
        (path = "/organisations", api = SupportApiDoc),
        (path = "/organisations", api = PermissionsApiDoc),
        (path = "/organisations", api = DeploymentApiDoc),
        (path = "/organisations", api = CloudCredentialApiDoc),
        (path = "/organisations", api = ActionApiDoc),
        (path = "/organisations", api = AuditApiDoc),
        (path = "/organisations", api = LogsApiDoc),
        (path = "/organisations", api = TracesApiDoc),
        (path = "/organisations", api = MetricsApiDoc),
        (path = "/organisations", api = OrganisationBillingApiDoc),
        (path = "/deployments", api = MetricsIngestApiDoc),
        (path = "/users", api = UserApiDoc),
        (path = "/announcements", api = AnnouncementApiDoc),
        (path = "/announcement-images", api = AnnouncementImageApiDoc),
        (path = "/portal-images", api = PortalImageApiDoc),
        (path = "/dataplanes", api = DataPlaneApiDoc),
        (path = "/cloud-providers", api = CloudProviderApiDoc),
        (path = "/regions", api = RegionApiDoc),
        (path = "/releases", api = ReleaseApiDoc),
        (path = "/platform", api = PlatformApiDoc),
        (path = "/billing", api = BillingApiDoc),
        (path = "/offers", api = SelectableOffersApiDoc),
        (path = "/providers", api = ProvidersApiDoc),
    ),
    // The chat client's contract, frozen before the routes that serve it
    // exist (docs/specs/discord-oncall-bot.md).
    components(schemas(
        OncallEvent,
        OncallEventId,
        OncallEventKind,
        OfferedAction,
        ActionForm,
        FormField,
        FieldKind,
        FieldOption,
        ActionStyle,
        ActionMethod,
    ))
)]
pub struct ApiDoc;

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::ApiDoc;
    use utoipa::OpenApi;

    #[test]
    fn the_region_of_the_provider_offers_is_a_query_parameter() {
        let document = serde_json::to_value(ApiDoc::openapi()).expect("a document");
        let parameters = document["paths"]
            ["/organisations/{organisation_id}/cloud-credentials/{credential_id}/offers"]["get"]
            ["parameters"]
            .as_array()
            .expect("parameters");

        let location_of = |name: &str| {
            parameters
                .iter()
                .find(|parameter| parameter["name"] == name)
                .map(|parameter| parameter["in"].as_str().unwrap_or_default().to_string())
        };

        assert_eq!(location_of("region").as_deref(), Some("query"));
        assert_eq!(location_of("organisation_id").as_deref(), Some("path"));
        assert_eq!(location_of("credential_id").as_deref(), Some("path"));
    }

    #[test]
    fn openapi_has_title() {
        let doc = ApiDoc::openapi();
        assert_eq!(doc.info.title, "Autharie API");
    }

    /// The committed document must match the handlers.
    ///
    /// `openapi.json` is what the console's API client is generated from, so a
    /// handler change that never reaches it is a change the console cannot
    /// see. That is not hypothetical: the client had drifted to the point of
    /// carrying five of `CreateDeploymentRequest`'s ten fields, and the create
    /// form silently dropped the region and the sizing a user had chosen.
    ///
    /// Failing here rather than in the console is deliberate -- this is the
    /// side that changed, and the fix belongs in the same commit as the change.
    #[test]
    fn the_committed_openapi_document_is_up_to_date() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("autharie-api lives two directories below the repository root");
        let path = repo_root.join("openapi.json");

        let committed = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let current = ApiDoc::openapi()
            .to_pretty_json()
            .expect("the document serializes");

        if committed.trim() == current.trim() {
            return;
        }

        // Not `assert_eq!`: the document is 70+ kB, and dumping both copies
        // into a CI log buries the one line that actually differs. Point at
        // that line instead, and leave reading the rest to the diff.
        let first_difference = committed
            .lines()
            .zip(current.lines())
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .map(|(line, (committed, current))| {
                format!(
                    "line {}:\n  committed: {}\n  current:   {}",
                    line + 1,
                    committed.trim(),
                    current.trim()
                )
            })
            .unwrap_or_else(|| {
                format!(
                    "one document is a prefix of the other: {} committed lines vs {} current",
                    committed.lines().count(),
                    current.lines().count()
                )
            });

        panic!(
            "openapi.json is stale -- run ./scripts/dump-openapi.sh and commit the result\n\n{first_difference}"
        );
    }
}

/// Every route the server actually serves, taken from the `TypedPath` that
/// defines it rather than from the documentation that describes it.
///
/// The two used to disagree: seven operator routes answered on
/// `/operator/releases/...` while the document said `/releases/operator/...`.
/// The console's client is generated from the document, so the release
/// catalogue called URLs that did not exist and came back empty, with nothing
/// failing anywhere a test could see it.
#[cfg(test)]
fn served_paths() -> Vec<&'static str> {
    use axum_extra::routing::TypedPath;

    use crate::handlers::{
        actions, announcements, audit, billing, cloud_credentials, dataplanes, deployments,
        invitations, logs, members, metrics, organisations, permissions, platform, portal_images,
        releases, roles, support, traces, users,
    };

    vec![
        <organisations::create_organisation::CreateOrganisationRoute as TypedPath>::PATH,
        <organisations::api_tokens::ApiTokensRoute as TypedPath>::PATH,
        <organisations::api_tokens::ApiTokenRoute as TypedPath>::PATH,
        <organisations::list_offers::OffersRoute as TypedPath>::PATH,
        <organisations::enabled_features::FeatureFlagsRoute as TypedPath>::PATH,
        <organisations::exit_surveys::ExitSurveysRoute as TypedPath>::PATH,
        <deployments::list_deployments::ListDeploymentsRoute as TypedPath>::PATH,
        <deployments::create_deployment::CreateDeploymentRoute as TypedPath>::PATH,
        <deployments::get_deployment::GetDeploymentRoute as TypedPath>::PATH,
        <deployments::update_deployment::UpdateDeploymentRoute as TypedPath>::PATH,
        <deployments::delete_deployment::DeleteDeploymentRoute as TypedPath>::PATH,
        <deployments::upgrade_deployment::UpgradeDeploymentRoute as TypedPath>::PATH,
        <deployments::upgrade_in_flight::UpgradeInFlightRoute as TypedPath>::PATH,
        <deployments::upgrade_settings::UpgradeSettingsRoute as TypedPath>::PATH,
        <deployments::network_access::NetworkAccessRoute as TypedPath>::PATH,
        <deployments::availability::AvailabilityRoute as TypedPath>::PATH,
        <deployments::iam_settings::IamSettingsRoute as TypedPath>::PATH,
        <deployments::backups::BackupsRoute as TypedPath>::PATH,
        <deployments::backups::BackupScheduleRoute as TypedPath>::PATH,
        <deployments::cutover::CutoverRoute as TypedPath>::PATH,
        <deployments::resize_cluster::ClusterProfileRoute as TypedPath>::PATH,
        <deployments::subscription::SubscriptionRoute as TypedPath>::PATH,
        <deployments::features::DeploymentFeaturesRoute as TypedPath>::PATH,
        <deployments::quotas::DeploymentQuotasRoute as TypedPath>::PATH,
        <deployments::webhooks::WebhooksRoute as TypedPath>::PATH,
        <deployments::webhooks::WebhookRoute as TypedPath>::PATH,
        <deployments::webhooks::RotateSecretRoute as TypedPath>::PATH,
        <deployments::webhooks::WebhookSecretRoute as TypedPath>::PATH,
        <deployments::webhooks::DeliveriesRoute as TypedPath>::PATH,
        <deployments::webhooks::RetryDeliveryRoute as TypedPath>::PATH,
        <deployments::webhooks::WebhookRealmsRoute as TypedPath>::PATH,
        <deployments::webhooks::WebhookEventsRoute as TypedPath>::PATH,
        <deployments::agents::AgentsRoute as TypedPath>::PATH,
        <deployments::agents::AgentPoliciesRoute as TypedPath>::PATH,
        <deployments::agents::AgentPolicyRoute as TypedPath>::PATH,
        <deployments::agents::AgentDecisionsRoute as TypedPath>::PATH,
        <deployments::agent_registry::AgentClientsRoute as TypedPath>::PATH,
        <deployments::agent_registry::AgentClientRoute as TypedPath>::PATH,
        <deployments::agent_registry::ApproveAgentRoute as TypedPath>::PATH,
        <deployments::agent_registry::BlockAgentRoute as TypedPath>::PATH,
        <deployments::agent_registry::UnblockAgentRoute as TypedPath>::PATH,
        <deployments::agent_registry::AgentAccessRoute as TypedPath>::PATH,
        <deployments::agent_registry::AutonomousAgentsRoute as TypedPath>::PATH,
        <deployments::agent_registry::RotateAutonomousRoute as TypedPath>::PATH,
        <deployments::agent_registry::AgentCredentialRoute as TypedPath>::PATH,
        <deployments::agent_servers::AgentServersRoute as TypedPath>::PATH,
        <deployments::agent_servers::AgentServerRoute as TypedPath>::PATH,
        <deployments::agent_servers::AgentServerDiscoverRoute as TypedPath>::PATH,
        <deployments::smtp::SmtpRoute as TypedPath>::PATH,
        <deployments::smtp::BrandingRealmsRoute as TypedPath>::PATH,
        <deployments::domains::DomainsRoute as TypedPath>::PATH,
        <deployments::domains::DomainRoute as TypedPath>::PATH,
        <deployments::domains::VerifyDomainRoute as TypedPath>::PATH,
        <deployments::iam::IamRequestsRoute as TypedPath>::PATH,
        <deployments::iam::IamRequestRoute as TypedPath>::PATH,
        <deployments::auth_pages::AuthPagesRoute as TypedPath>::PATH,
        <deployments::auth_pages::AuthPageRoute as TypedPath>::PATH,
        <deployments::portal_images::PortalImagesRoute as TypedPath>::PATH,
        <deployments::portal_images::PortalImageRoute as TypedPath>::PATH,
        <portal_images::PortalImageReadRoute as TypedPath>::PATH,
        <cloud_credentials::register_credential::CloudCredentialsRoute as TypedPath>::PATH,
        <cloud_credentials::delete_credential::CloudCredentialRoute as TypedPath>::PATH,
        <cloud_credentials::list_offers::ProviderOffersRoute as TypedPath>::PATH,
        <cloud_credentials::estimate_cluster_cost::EstimateClusterProfileRoute as TypedPath>::PATH,
        <members::list_members::ListMembersRoute as TypedPath>::PATH,
        <members::get_member::MemberRoute as TypedPath>::PATH,
        <members::set_member_roles::MemberRolesRoute as TypedPath>::PATH,
        <invitations::invitations::InvitationsRoute as TypedPath>::PATH,
        <invitations::invitations::InvitationRoute as TypedPath>::PATH,
        <invitations::accept::AcceptInvitationRoute as TypedPath>::PATH,
        <support::tickets::TicketsRoute as TypedPath>::PATH,
        <support::tickets::TicketRoute as TypedPath>::PATH,
        <support::tickets::TicketMessagesRoute as TypedPath>::PATH,
        <support::tickets::ResolveTicketRoute as TypedPath>::PATH,
        <support::tickets::ReopenTicketRoute as TypedPath>::PATH,
        <permissions::my_permissions::MyPermissionsRoute as TypedPath>::PATH,
        <deployments::read_logs::ReadLogsRoute as TypedPath>::PATH,
        <logs::search_logs::SearchLogsRoute as TypedPath>::PATH,
        <logs::group_logs::GroupLogsRoute as TypedPath>::PATH,
        <traces::search_traces::SearchTracesRoute as TypedPath>::PATH,
        <traces::get_trace::GetTraceRoute as TypedPath>::PATH,
        // Served since they were written and never listed here, the same
        // gap the `roles` routes above were already found in.
        <actions::list_actions::ListActionsRoute as TypedPath>::PATH,
        <audit::list_audit_log::ListAuditLogRoute as TypedPath>::PATH,
        <releases::list_releases::ListReleasesRoute as TypedPath>::PATH,
        <releases::list_releases::ListReleasesForOperatorRoute as TypedPath>::PATH,
        <releases::publish_release::PublishReleaseRoute as TypedPath>::PATH,
        <releases::publish_release::ReviseReleaseRoute as TypedPath>::PATH,
        <releases::publish_release::MoveReleaseRoute as TypedPath>::PATH,
        <releases::rollout::WidenRolloutRoute as TypedPath>::PATH,
        <releases::rollout::PreviewRolloutRoute as TypedPath>::PATH,
        <releases::rollout::ReleaseHoldBacksRoute as TypedPath>::PATH,
        <releases::rollout::ReleaseAvailabilityRoute as TypedPath>::PATH,
        <metrics::get_deployment_usage::GetDeploymentUsageRoute as TypedPath>::PATH,
        <metrics::get_active_users::GetActiveUsersRoute as TypedPath>::PATH,
        <metrics::report_usage_metrics::ReportUsageMetricsRoute as TypedPath>::PATH,
        <dataplanes::push_logs::PushLogsRoute as TypedPath>::PATH,
        <dataplanes::create_dataplane::HeraldCredentialRoute as TypedPath>::PATH,
        <dataplanes::claim_actions::ClaimActionRoute as TypedPath>::PATH,
        <roles::create_role::CreateRoleRoute as TypedPath>::PATH,
        // Served since they were written and never listed here, which left
        // the agreement below unable to notice if they stopped being
        // documented.
        <roles::list_roles::ListRolesRoute as TypedPath>::PATH,
        <roles::get_role::GetRoleRoute as TypedPath>::PATH,
        <roles::update_role::UpdateRoleRoute as TypedPath>::PATH,
        <roles::delete_role::DeleteRoleRoute as TypedPath>::PATH,
        <users::get_user_organisations::GetUserOrganisationsRoute as TypedPath>::PATH,
        <announcements::list_announcements::ListAnnouncementsRoute as TypedPath>::PATH,
        <announcements::unread::UnreadAnnouncementsRoute as TypedPath>::PATH,
        <announcements::mark_seen::AnnouncementsSeenRoute as TypedPath>::PATH,
        <announcements::mark_seen::AnnouncementSeenRoute as TypedPath>::PATH,
        <announcements::click::AnnouncementClickRoute as TypedPath>::PATH,
        <announcements::image::AnnouncementImageRoute as TypedPath>::PATH,
        <platform::announcements::PlatformAnnouncementsRoute as TypedPath>::PATH,
        <platform::announcements::PlatformAnnouncementRoute as TypedPath>::PATH,
        <platform::announcements::PlatformAnnouncementPublicationRoute as TypedPath>::PATH,
        <platform::announcements::PlatformAnnouncementImageRoute as TypedPath>::PATH,
        <platform::fleet_audit_log::FleetAuditLogRoute as TypedPath>::PATH,
        <platform::features::FeaturesRoute as TypedPath>::PATH,
        <platform::features::FeatureRoute as TypedPath>::PATH,
        <platform::features::TenantFeaturesRoute as TypedPath>::PATH,
        <platform::features::TenantFeatureRoute as TypedPath>::PATH,
        <platform::quotas::TenantQuotasRoute as TypedPath>::PATH,
        <platform::quotas::TenantQuotaRoute as TypedPath>::PATH,
        <platform::organisation_quotas::TenantOrganisationQuotasRoute as TypedPath>::PATH,
        <platform::organisation_quotas::TenantOrganisationQuotaRoute as TypedPath>::PATH,
        <platform::offers::TenantOffersRoute as TypedPath>::PATH,
        <platform::offers::TenantOfferRoute as TypedPath>::PATH,
        <platform::list_estate_deployments::EstateDeploymentsRoute as TypedPath>::PATH,
        <platform::list_tenants::TenantsRoute as TypedPath>::PATH,
        <platform::list_tenants::TenantRoute as TypedPath>::PATH,
        <platform::my_rights::MyRightsRoute as TypedPath>::PATH,
        // Served since they were written and never listed here, the same gap
        // above -- this one hid a documented path that did not match where
        // the route actually answers, not just an undocumented route.
        <platform::signals::SignalsRoute as TypedPath>::PATH,
        <platform::incidents::IncidentsRoute as TypedPath>::PATH,
        <platform::incidents::IncidentRoute as TypedPath>::PATH,
        <platform::incidents::IncidentTakeRoute as TypedPath>::PATH,
        <platform::incidents::IncidentSeverityRoute as TypedPath>::PATH,
        <platform::incidents::IncidentNotesRoute as TypedPath>::PATH,
        <platform::incidents::IncidentResolveRoute as TypedPath>::PATH,
        <platform::incidents::IncidentDiscordLinkRoute as TypedPath>::PATH,
        <platform::incidents::IncidentPostmortemRoute as TypedPath>::PATH,
        <platform::incidents::IncidentPostmortemPublishedRoute as TypedPath>::PATH,
        <platform::incidents::SignalRoute as TypedPath>::PATH,
        <platform::incidents::SignalIncidentRoute as TypedPath>::PATH,
        <platform::incidents::SignalAttachRoute as TypedPath>::PATH,
        <platform::oncall_events::OncallEventsRoute as TypedPath>::PATH,
        <platform::oncall_events::OncallEventsAckRoute as TypedPath>::PATH,
        <platform::oncall_events::OncallEventsCursorRoute as TypedPath>::PATH,
        <platform::oncall_links::OncallLinksRoute as TypedPath>::PATH,
        <platform::oncall_links::OncallLinkConfirmRoute as TypedPath>::PATH,
        <platform::oncall_links::OncallDiscordLinkRoute as TypedPath>::PATH,
        <platform::oncall_pages::OncallPageAckRoute as TypedPath>::PATH,
        <platform::oncall_schedule::OncallNowRoute as TypedPath>::PATH,
        <platform::oncall_schedule::OncallScheduleRoute as TypedPath>::PATH,
        <platform::oncall_schedule::OncallRotationRoute as TypedPath>::PATH,
        <platform::oncall_schedule::OncallOverridesRoute as TypedPath>::PATH,
        <platform::oncall_schedule::OncallOverrideRoute as TypedPath>::PATH,
        <platform::oncall_schedule::OncallSwapsRoute as TypedPath>::PATH,
        <platform::oncall_schedule::OncallSwapAcceptRoute as TypedPath>::PATH,
        <platform::oncall_schedule::OncallSwapRefuseRoute as TypedPath>::PATH,
        <platform::exit_surveys::ExitSurveysRoute as TypedPath>::PATH,
        <platform::revenue::RevenueRoute as TypedPath>::PATH,
        <platform::revenue::OrganisationRevenueRoute as TypedPath>::PATH,
        <platform::activity::ActivityRoute as TypedPath>::PATH,
        <platform::deployment_uptime::DeploymentUptimeRoute as TypedPath>::PATH,
        <platform::deployment_downtime::DeploymentDowntimeRoute as TypedPath>::PATH,
        <platform::dataplane_upgrades::DataplaneUpgradeRoute as TypedPath>::PATH,
        <platform::dataplane_upgrades::DataplaneUpgradesRoute as TypedPath>::PATH,
        <platform::dataplane_upgrades::DataplaneVersionsRoute as TypedPath>::PATH,
        <billing::provider_events::ProviderEventsRoute as TypedPath>::PATH,
        <billing::tiers::TiersRoute as TypedPath>::PATH,
        <billing::account::BillingAccountRoute as TypedPath>::PATH,
        <billing::payment_method_session::PaymentMethodSessionRoute as TypedPath>::PATH,
        <billing::statements::StatementsRoute as TypedPath>::PATH,
        <billing::statements::StatementRoute as TypedPath>::PATH,
    ]
}

#[cfg(test)]
mod route_agreement {
    use super::{ApiDoc, served_paths};
    use utoipa::OpenApi;

    /// A documented path nothing serves is a 404 waiting for whoever generated
    /// a client from it, and nothing in the server notices.
    #[test]
    fn every_route_is_documented_where_it_actually_answers() {
        let documented: Vec<String> = ApiDoc::openapi().paths.paths.keys().cloned().collect();

        let missing: Vec<&str> = served_paths()
            .into_iter()
            .filter(|path| !documented.iter().any(|doc| doc == path))
            .collect();

        assert!(
            missing.is_empty(),
            "these routes answer on a path the document does not describe: {missing:#?}\n\
             documented paths: {documented:#?}"
        );
    }
}

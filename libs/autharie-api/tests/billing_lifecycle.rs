use std::{sync::Arc, time::Duration};

use autharie_api::{
    args::Args,
    handlers::{
        billing::{
            organisation_offers::list_organisation_offers_handler, tiers::list_tiers_handler,
        },
        deployments::{
            create_deployment::create_deployment_handler,
            delete_deployment::delete_deployment_handler, get_deployment::get_deployment_handler,
            iam_settings::set_iam_settings_handler, subscription::put_subscription_handler,
        },
        platform::{
            build_dataplane::build_dataplane_handler,
            dataplane_access::{get_dataplane_access_handler, set_dataplane_access_handler},
            reshape_dataplane::reshape_dataplane_handler,
            shape_options::shape_options_handler,
        },
    },
    state::AppState,
};
use autharie_auth::{Identity, User};
use autharie_core::{
    ArchiveConfig, DataPlaneConfig, deployments::DeploymentId, offers::Offer,
    organisation::OrganisationId,
};
use autharie_core::{
    AutharieService, PlatformCatalog, PostgresClusterQueue,
    backups::{BucketName, StoreEncryption},
    billing::{
        BillingCadence, BillingPeriod, EndReason, Money, Subscription, SubscriptionId,
        SubscriptionParts, SubscriptionTerms, TierCode, rate,
    },
    clusters::ClusterQueue,
    dataplane::{
        cloud_provider::Money as NodeMoney,
        ports::DataPlaneService,
        provisioner::ProvisionTarget,
        shape::{ClusterShape, NodeTypeOffer, PlatformShapes, ShapeLimits},
        value_objects::{
            Capacity, CreateDataplaneCommand, DataPlaneAllocation, PlatformBuilds, Region,
        },
    },
};
use axum::{
    Extension, Router,
    body::Body,
    http::{Method, Request, StatusCode},
};
use axum_extra::routing::RouterExt;
use chrono::{DateTime, Utc};
use futures::FutureExt;
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, pool::PoolConnection, postgres::PgPoolOptions};
use tower::ServiceExt;
use uuid::Uuid;

fn a_shape(node_type: &str, min_nodes: u32, max_nodes: u32, volume_gib: u32) -> ClusterShape {
    ClusterShape::new(node_type, min_nodes, max_nodes, volume_gib).expect("a shape")
}

fn available() -> PlatformBuilds {
    PlatformBuilds::Available(
        PlatformShapes::new(
            ShapeLimits {
                node_types: vec!["DEV1-M".to_string(), "DEV1-L".to_string()],
                min_nodes: 1,
                max_nodes: 3,
                max_volume_gib: 100,
                fleet_max_nodes: 6,
            },
            a_shape("DEV1-M", 1, 3, 100),
            a_shape("DEV1-M", 2, 2, 40),
            a_shape("DEV1-M", 1, 1, 20),
        )
        .expect("defaults within the limits"),
    )
}

fn node_catalog() -> PlatformCatalog {
    let offer = |name: &str, price: u64| NodeTypeOffer {
        name: name.to_string(),
        cpu_millis: 3_000,
        memory_mib: 4_096,
        monthly_price: NodeMoney::new(price),
    };
    PlatformCatalog::Fixed(vec![
        offer("GP1-S", 9_000),
        offer("DEV1-L", 3_600),
        offer("DEV1-M", 1_800),
    ])
}

const GATEWAY: &str = "203.0.113.7";
const DOMAIN: &str = "tenants.autharie.test";
const LOCK: i64 = 232_232;

async fn pool() -> Option<PgPool> {
    let url = std::env::var("DATABASE_URL")
        .ok()
        .filter(|url| !url.is_empty());

    let Some(url) = url else {
        assert!(
            std::env::var("REQUIRE_DATABASE_URL").is_err(),
            "REQUIRE_DATABASE_URL is set but DATABASE_URL is not"
        );
        eprintln!("skipped: DATABASE_URL is not set");
        return None;
    };

    Some(
        PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(10))
            .connect(&url)
            .await
            .expect("DATABASE_URL is set but the database is unreachable"),
    )
}

async fn a_user(pool: &PgPool, id: Uuid) {
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'billing', $3)")
        .bind(id)
        .bind(format!("{id}@billing-lifecycle.test"))
        .bind(id.to_string())
        .execute(pool)
        .await
        .expect("a user");
}

async fn an_organisation(pool: &PgPool, id: Uuid, owner: Uuid, plan: &str, max_instances: i32) {
    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'billing', $2, $3, 'active', $4, $5, 2, 1, now(), now())",
    )
    .bind(id)
    .bind(format!("bl-{id}"))
    .bind(owner)
    .bind(plan)
    .bind(max_instances)
    .execute(pool)
    .await
    .expect("an organisation");
}

type SubscriptionRow = (
    Uuid,
    String,
    i64,
    String,
    Vec<String>,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
);

type PlaneRow = (String, Option<String>, String, Option<Uuid>, Option<Uuid>);

struct Installation {
    pool: PgPool,
    tag: String,
    operator: Uuid,
    owner: Uuid,
    free_organisation: Uuid,
    paid_organisation: Uuid,
    region: String,
    release: String,
}

impl Installation {
    async fn seed(pool: PgPool) -> Self {
        let installation = Self {
            pool,
            tag: Uuid::new_v4().simple().to_string()[..12].to_string(),
            operator: Uuid::new_v4(),
            owner: Uuid::new_v4(),
            free_organisation: Uuid::new_v4(),
            paid_organisation: Uuid::new_v4(),
            region: format!("billing-lc-{}", Uuid::new_v4()),
            release: format!("0.9.{}", Uuid::new_v4().as_u128() as u32 % 1_000_000),
        };
        let pool = &installation.pool;

        a_user(pool, installation.operator).await;
        a_user(pool, installation.owner).await;
        an_organisation(
            pool,
            installation.free_organisation,
            installation.owner,
            "free",
            1,
        )
        .await;
        an_organisation(
            pool,
            installation.paid_organisation,
            installation.owner,
            "starter",
            5,
        )
        .await;
        sqlx::query(
            "INSERT INTO releases (kind, version, status, risk) \
             VALUES ('ferriskey', $1, 'available', 'none')",
        )
        .bind(&installation.release)
        .execute(pool)
        .await
        .expect("a release");
        for region in [installation.region.clone(), installation.buildable_region()] {
            sqlx::query(
                "INSERT INTO platform_locations (provider, region) VALUES ('scaleway', $1)",
            )
            .bind(region)
            .execute(pool)
            .await
            .expect("a platform location");
        }

        installation
    }

    fn service(&self) -> AutharieService {
        AutharieService::new(self.pool.clone())
            .with_domain(Some(DOMAIN.to_string()))
            .with_platform_builds(available())
    }

    async fn cap_clusters(&self, region: &str, max_clusters: i32) {
        sqlx::query("UPDATE platform_locations SET max_clusters = $2 WHERE region = $1")
            .bind(region)
            .bind(max_clusters)
            .execute(&self.pool)
            .await
            .expect("a cap");
    }

    fn buildable_region(&self) -> String {
        format!("{}-pl-waw", self.region)
    }

    fn full_region(&self) -> String {
        format!("{}-full", self.region)
    }

    async fn full_plane(&self) {
        sqlx::query(
            "INSERT INTO data_planes \
             (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
              capacity_storage_gib, last_seen_at, created_at, updated_at) \
             VALUES ($1, 'shared', $2, 'active', 1, 1, 1, now(), now(), now())",
        )
        .bind(Uuid::new_v4())
        .bind(self.full_region())
        .execute(&self.pool)
        .await
        .expect("a plane with no room");
    }

    async fn ask_in(
        &self,
        organisation: Uuid,
        offer: &str,
        tier: Option<&str>,
        region: Option<&str>,
        provider: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut command = self.command("located", offer);
        if let Some(tier) = tier {
            command["tier"] = json!(tier);
        }
        if let Some(region) = region {
            command["region"] = json!(region);
        }
        if let Some(provider) = provider {
            command["provider"] = json!(provider);
        }

        call(
            &self.app(),
            Method::POST,
            &self.deployments(organisation),
            Some(command),
        )
        .await
    }

    async fn serve_region(&self) {
        self.serve_region_of(Capacity::new(64_000, 131_072, 2_000).expect("a capacity"))
            .await;
    }

    async fn serve_region_of(&self, capacity: Capacity) {
        let service = self.service();
        let registered = service
            .create_dataplane(
                operator(self.operator),
                CreateDataplaneCommand {
                    provider: None,
                    region: Region::new(self.region.clone()),
                    allocation: DataPlaneAllocation::Shared,
                    capacity,
                },
            )
            .await
            .expect("a shared data plane");
        sqlx::query(
            "UPDATE data_planes SET status = 'active', last_seen_at = now(), \
             herald_client_id = $2, herald_subject = $3, gateway_address = $4 WHERE id = $1",
        )
        .bind(registered.dataplane.id.0)
        .bind(format!("herald-{}", registered.dataplane.id.0))
        .bind(Uuid::new_v4().to_string())
        .bind(GATEWAY)
        .execute(&self.pool)
        .await
        .expect("a data plane that reports");
    }

    fn archiving_service(&self) -> AutharieService {
        AutharieService::with_config(
            self.pool.clone(),
            DataPlaneConfig {
                heartbeat_window: chrono::Duration::seconds(90),
                provisioning_timeout: chrono::Duration::minutes(10),
                deleted_retention: chrono::Duration::days(30),
            },
            ArchiveConfig {
                bucket: Some(BucketName::new("starter-archive-test").expect("a bucket")),
                encryption: StoreEncryption::Managed,
            },
        )
        .with_domain(Some(DOMAIN.to_string()))
        .with_platform_builds(available())
    }

    fn app(&self) -> Router {
        self.app_over(self.service())
    }

    fn app_over(&self, service: AutharieService) -> Router {
        let mut args = Args::default();
        args.dataplane.default_region = self.region.clone();

        Router::new()
            .typed_post(create_deployment_handler)
            .typed_delete(delete_deployment_handler)
            .typed_put(set_iam_settings_handler)
            .typed_put(put_subscription_handler)
            .typed_get(get_deployment_handler)
            .typed_get(list_tiers_handler)
            .typed_get(list_organisation_offers_handler)
            .layer(Extension(user(self.owner)))
            .with_state(AppState {
                args: Arc::new(args),
                service,
                certificate_source: None,
                quickwit_search: None,
                quickwit_traces: None,
                billing: None,
                support: None,
                dataplane_releases: None,
                dump_store: None,
            })
    }

    fn build_app(&self, who: Identity, builds: PlatformBuilds) -> Router {
        Router::new()
            .typed_post(build_dataplane_handler)
            .layer(Extension(who))
            .with_state(AppState {
                args: Arc::new(Args::default()),
                service: self.service().with_platform_builds(builds),
                certificate_source: None,
                quickwit_search: None,
                quickwit_traces: None,
                billing: None,
                support: None,
                dataplane_releases: None,
                dump_store: None,
            })
    }

    async fn ask_to_build(
        &self,
        who: Identity,
        builds: PlatformBuilds,
        blueprint: &str,
        max_deployments: u32,
    ) -> (StatusCode, Value) {
        self.ask_to_build_shaped(who, builds, blueprint, max_deployments, None)
            .await
    }

    async fn ask_to_build_shaped(
        &self,
        who: Identity,
        builds: PlatformBuilds,
        blueprint: &str,
        max_deployments: u32,
        shape: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut body = json!({
            "blueprint": blueprint,
            "region": self.region,
            "max_deployments": max_deployments,
        });
        if let Some(shape) = shape {
            body["shape"] = shape;
        }

        call(
            &self.build_app(who, builds),
            Method::POST,
            "/platform/dataplanes",
            Some(body),
        )
        .await
    }

    fn reshape_app(&self, who: Identity) -> Router {
        Router::new()
            .typed_put(reshape_dataplane_handler)
            .layer(Extension(who))
            .with_state(AppState {
                args: Arc::new(Args::default()),
                service: self
                    .service()
                    .with_platform_builds(available())
                    .with_platform_catalog(node_catalog()),
                certificate_source: None,
                quickwit_search: None,
                quickwit_traces: None,
                billing: None,
                support: None,
                dataplane_releases: None,
                dump_store: None,
            })
    }

    async fn ask_to_reshape(&self, plane: Uuid, shape: Value) -> (StatusCode, Value) {
        call(
            &self.reshape_app(operator(self.operator)),
            Method::PUT,
            &format!("/platform/dataplanes/{plane}/shape"),
            Some(shape),
        )
        .await
    }

    fn access_app(&self, who: Identity) -> Router {
        Router::new()
            .typed_get(get_dataplane_access_handler)
            .typed_put(set_dataplane_access_handler)
            .layer(Extension(who))
            .with_state(AppState {
                args: Arc::new(Args::default()),
                service: self.service(),
                certificate_source: None,
                quickwit_search: None,
                quickwit_traces: None,
                billing: None,
                support: None,
                dataplane_releases: None,
                dump_store: None,
            })
    }

    async fn limit_to(&self, who: Identity, plane: Uuid, ids: Vec<Uuid>) -> (StatusCode, Value) {
        call(
            &self.access_app(who),
            Method::PUT,
            &format!("/platform/dataplanes/{plane}/organisations"),
            Some(json!({ "organisation_ids": ids })),
        )
        .await
    }

    async fn allowed_on(&self, plane: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT organisation_id FROM data_plane_organisations \
             WHERE data_plane_id = $1 ORDER BY organisation_id",
        )
        .bind(plane)
        .fetch_all(&self.pool)
        .await
        .expect("the list")
    }

    async fn ask_to_build_for(
        &self,
        blueprint: &str,
        organisation_ids: Vec<Uuid>,
    ) -> (StatusCode, Value) {
        call(
            &self.build_app(operator(self.operator), available()),
            Method::POST,
            "/platform/dataplanes",
            Some(json!({
                "blueprint": blueprint,
                "region": self.region,
                "max_deployments": 50,
                "organisation_ids": organisation_ids,
            })),
        )
        .await
    }

    async fn holding_its_nodes(&self, plane: Uuid) {
        sqlx::query(
            "INSERT INTO cluster_inventory (data_plane_id, kind, provider_id) \
             VALUES ($1, 'node_pool', $2)",
        )
        .bind(plane)
        .bind(Uuid::new_v4().to_string())
        .execute(&self.pool)
        .await
        .expect("a pool the plane holds");
    }

    async fn reshape_requests_for(&self, plane: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM fleet_audit_log \
             WHERE target_dataplane_id = $1 AND action = 'dataplane.reshape_requested'",
        )
        .bind(plane)
        .fetch_one(&self.pool)
        .await
        .expect("the trail")
    }

    fn options_app(&self) -> Router {
        Router::new()
            .typed_get(shape_options_handler)
            .layer(Extension(operator(self.operator)))
            .with_state(AppState {
                args: Arc::new(Args::default()),
                service: self.service().with_platform_catalog(node_catalog()),
                certificate_source: None,
                quickwit_search: None,
                quickwit_traces: None,
                billing: None,
                support: None,
                dataplane_releases: None,
                dump_store: None,
            })
    }

    async fn nodes_in_use(&self) -> u32 {
        let (status, options) = call(
            &self.options_app(),
            Method::GET,
            &format!("/platform/dataplanes/shape-options?region={}", self.region),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{options}");

        options["data"]["nodes_in_use"].as_u64().expect("a count") as u32
    }

    async fn fill_fleet_to(&self, nodes: u32) {
        let held = self.nodes_in_use().await;
        assert!(held <= nodes, "{held} nodes are already in use elsewhere");
        if held == nodes {
            return;
        }

        sqlx::query(
            "INSERT INTO data_planes \
             (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
              capacity_storage_gib, created_at, updated_at, blueprint, node_type, \
              min_nodes, max_nodes, volume_gib) \
             VALUES ($1, 'shared', $2, 'provisioning', 1, 1, 1, now(), now(), 'launch', \
                     'DEV1-M', 1, $3, 10)",
        )
        .bind(Uuid::new_v4())
        .bind(&self.region)
        .bind((nodes - held) as i32)
        .execute(&self.pool)
        .await
        .expect("planes holding nodes");
    }

    async fn planes_in_region(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM data_planes WHERE region = $1")
            .bind(&self.region)
            .fetch_one(&self.pool)
            .await
            .expect("the planes")
    }

    async fn build_requests_for(&self, plane: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM fleet_audit_log \
             WHERE target_dataplane_id = $1 AND action = 'dataplane.build_requested'",
        )
        .bind(plane)
        .fetch_one(&self.pool)
        .await
        .expect("the trail")
    }

    async fn built_plane(&self, max_deployments: u32) -> Uuid {
        self.built_plane_shaped(max_deployments, None).await
    }

    async fn built_plane_shaped(&self, max_deployments: u32, shape: Option<Value>) -> Uuid {
        let (status, accepted) = self
            .ask_to_build_shaped(
                operator(self.operator),
                available(),
                "launch",
                max_deployments,
                shape,
            )
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        let plane: Uuid = accepted["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid");

        sqlx::query(
            "UPDATE data_planes SET status = 'active', last_seen_at = now(), \
             herald_client_id = $2, herald_subject = $3, gateway_address = $4, \
             capacity_cpu_millis = 64000, capacity_memory_mib = 131072, \
             capacity_storage_gib = 2000 WHERE id = $1",
        )
        .bind(plane)
        .bind(format!("herald-{plane}"))
        .bind(Uuid::new_v4().to_string())
        .bind(GATEWAY)
        .execute(&self.pool)
        .await
        .expect("a built plane that reports");

        plane
    }

    async fn plane_of(&self, deployment: Uuid) -> Uuid {
        sqlx::query_scalar("SELECT dataplane_id FROM deployments WHERE id = $1")
            .bind(deployment)
            .fetch_one(&self.pool)
            .await
            .expect("the deployment")
    }

    fn deployments(&self, organisation: Uuid) -> String {
        format!("/organisations/{organisation}/deployments")
    }

    fn deployment(&self, organisation: Uuid, deployment: Uuid) -> String {
        format!("{}/{deployment}", self.deployments(organisation))
    }

    fn command(&self, label: &str, offer: &str) -> Value {
        json!({
            "name": format!("{label}-{}", &Uuid::new_v4().simple().to_string()[..12]),
            "kind": "ferriskey",
            "version": self.release,
            "environment": "production",
            "offer": offer,
        })
    }

    async fn create(&self, organisation: Uuid, label: &str, offer: &str) -> Uuid {
        let (status, created) = call(
            &self.app(),
            Method::POST,
            &self.deployments(organisation),
            Some(self.command(label, offer)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");

        created["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid")
    }

    async fn created_at(&self, deployment: Uuid) -> DateTime<Utc> {
        sqlx::query_scalar("SELECT created_at FROM deployments WHERE id = $1")
            .bind(deployment)
            .fetch_one(&self.pool)
            .await
            .expect("the deployment")
    }

    async fn subscriptions_of(&self, deployment: Uuid) -> Vec<SubscriptionRow> {
        sqlx::query_as(
            "SELECT organisation_id, tier_code, monthly_price_minor, offer, features, \
             starts_at, ends_at FROM billing_subscriptions \
             WHERE deployment_id = $1 ORDER BY starts_at",
        )
        .bind(deployment)
        .fetch_all(&self.pool)
        .await
        .expect("the subscriptions")
    }

    async fn features_of_tier(&self, code: &str) -> Vec<String> {
        sqlx::query_scalar("SELECT features FROM billing_tiers WHERE code = $1")
            .bind(code)
            .fetch_one(&self.pool)
            .await
            .expect("the tier")
    }

    async fn iam_requests_of(&self, deployment: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM actions WHERE deployment_id = $1 AND action_type <> 'deployment.create'",
        )
        .bind(deployment)
        .fetch_one(&self.pool)
        .await
        .expect("the actions")
    }

    async fn account(&self, organisation: Uuid) {
        sqlx::query(
            "INSERT INTO billing_accounts \
             (organisation_id, name, email, address_line1, postal_code, city, country, \
              payment_method) \
             VALUES ($1, 'Billing', 'billing@acme.test', '1 rue de la Paix', '75002', \
                     'Paris', 'FR', 'valid')",
        )
        .bind(organisation)
        .execute(&self.pool)
        .await
        .expect("a billing account");
    }

    async fn tier(&self, offer: &str, price: i64) -> String {
        let code = format!("lc-{}-{offer}-{price}", self.tag);
        sqlx::query(
            "INSERT INTO billing_tiers \
             (code, name, monthly_price_minor, offer, features, engines, hostings, availability) \
             VALUES ($1, $1, $2, $3, '{mfa}', '{ferriskey}', '{shared}', 'available')",
        )
        .bind(&code)
        .bind(price)
        .bind(offer)
        .execute(&self.pool)
        .await
        .expect("a tier");

        code
    }

    async fn flag_tier(&self, offer: &str, price: i64) -> String {
        self.tier(offer, price).await
    }

    async fn flag(&self, organisation: Uuid, key: &str, enabled: bool) {
        sqlx::query(
            "INSERT INTO organisation_feature_flags \
             (organisation_id, key, enabled, updated_at, updated_by) \
             VALUES ($1, $2, $3, now(), 'the test') \
             ON CONFLICT (organisation_id, key) DO UPDATE SET enabled = EXCLUDED.enabled",
        )
        .bind(organisation)
        .bind(key)
        .bind(enabled)
        .execute(&self.pool)
        .await
        .expect("a flag override");
    }

    async fn ask_for(&self, organisation: Uuid, offer: &str, tier: &str) -> (StatusCode, Value) {
        let mut command = self.command("flagged", offer);
        command["tier"] = json!(tier);

        call(
            &self.app(),
            Method::POST,
            &self.deployments(organisation),
            Some(command),
        )
        .await
    }

    async fn rows_of(&self, organisation: Uuid) -> (i64, i64, i64) {
        sqlx::query_as(
            "SELECT \
             (SELECT count(*) FROM data_planes WHERE organisation_id = $1), \
             (SELECT count(*) FROM deployments WHERE organisation_id = $1), \
             (SELECT count(*) FROM billing_subscriptions WHERE organisation_id = $1)",
        )
        .bind(organisation)
        .fetch_one(&self.pool)
        .await
        .expect("the rows")
    }

    async fn listed_tiers(&self, organisation: Uuid) -> Vec<String> {
        let (status, body) = call(
            &self.app(),
            Method::GET,
            &format!("/organisations/{organisation}/billing/tiers"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");

        body["data"]
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|tier| tier["code"].as_str().map(str::to_string))
            .collect()
    }

    async fn listed_offers(&self, organisation: Uuid) -> Vec<Value> {
        let (status, body) = call(
            &self.app(),
            Method::GET,
            &format!("/organisations/{organisation}/billing/offers"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");

        body["data"].as_array().expect("a list").clone()
    }

    async fn change(
        &self,
        organisation: Uuid,
        deployment: Uuid,
        tier: &str,
    ) -> (StatusCode, Value) {
        call(
            &self.app(),
            Method::PUT,
            &format!("{}/subscription", self.deployment(organisation, deployment)),
            Some(json!({ "tier": tier })),
        )
        .await
    }

    async fn size_of(&self, deployment: Uuid) -> (i32, i32, i32, Option<String>) {
        sqlx::query_as(
            "SELECT cpu_millis, memory_mib, storage_gib, offer FROM deployments WHERE id = $1",
        )
        .bind(deployment)
        .fetch_one(&self.pool)
        .await
        .expect("the deployment")
    }

    async fn name_of(&self, deployment: Uuid) -> String {
        sqlx::query_scalar("SELECT name FROM deployments WHERE id = $1")
            .bind(deployment)
            .fetch_one(&self.pool)
            .await
            .expect("the deployment")
    }

    async fn updates_of(&self, deployment: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM actions \
             WHERE deployment_id = $1 AND action_type = 'deployment.update' \
             ORDER BY created_at",
        )
        .bind(deployment)
        .fetch_all(&self.pool)
        .await
        .expect("the actions")
    }

    async fn account_with(&self, organisation: Uuid, payment_method: &str) {
        sqlx::query(
            "INSERT INTO billing_accounts \
             (organisation_id, name, email, address_line1, postal_code, city, country, \
              payment_method) \
             VALUES ($1, 'Billing', 'billing@acme.test', '1 rue de la Paix', '75002', \
                     'Paris', 'FR', $2)",
        )
        .bind(organisation)
        .bind(payment_method)
        .execute(&self.pool)
        .await
        .expect("a billing account");
    }

    async fn starter_ready(&self, organisation: Uuid) -> String {
        self.account(organisation).await;
        self.flag(organisation, "offer_starter", true).await;
        let tier = self.flag_tier("starter", 4_900).await;
        sqlx::query("UPDATE billing_tiers SET limits = '{\"deployments\": 5}' WHERE code = $1")
            .bind(&tier)
            .execute(&self.pool)
            .await
            .expect("a tier that allows several deployments");

        tier
    }

    async fn ask_for_with(
        &self,
        app: &Router,
        organisation: Uuid,
        offer: &str,
        tier: &str,
    ) -> (StatusCode, Value) {
        let mut command = self.command("flagged", offer);
        command["tier"] = json!(tier);

        call(
            app,
            Method::POST,
            &self.deployments(organisation),
            Some(command),
        )
        .await
    }

    async fn starter_deployment(&self, organisation: Uuid, tier: &str) -> Uuid {
        let (status, created) = self.ask_for(organisation, "starter", tier).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");

        created["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid")
    }

    async fn exclusive_planes_of(&self, organisation: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM data_planes WHERE organisation_id = $1 AND mode = 'exclusive'",
        )
        .bind(organisation)
        .fetch_one(&self.pool)
        .await
        .expect("the planes")
    }

    async fn read(&self, organisation: Uuid, deployment: Uuid) -> Value {
        let (status, read) = call(
            &self.app(),
            Method::GET,
            &self.deployment(organisation, deployment),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{read}");

        read
    }

    fn queue(&self) -> PostgresClusterQueue {
        PostgresClusterQueue::new(self.pool.clone())
    }

    async fn creations_of(&self, deployment: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM actions \
             WHERE deployment_id = $1 AND action_type = 'deployment.create' \
             ORDER BY created_at",
        )
        .bind(deployment)
        .fetch_all(&self.pool)
        .await
        .expect("the actions")
    }

    async fn schedules_of(&self, deployment: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM backup_schedules WHERE deployment_id = $1")
            .bind(deployment)
            .fetch_one(&self.pool)
            .await
            .expect("the schedules")
    }

    async fn age_subscription(&self, deployment: Uuid, seconds: f64) {
        sqlx::query(
            "UPDATE billing_subscriptions \
             SET starts_at = now() - make_interval(secs => $2) WHERE deployment_id = $1",
        )
        .bind(deployment)
        .bind(seconds)
        .execute(&self.pool)
        .await
        .expect("an older subscription");
    }

    async fn go_silent(&self, plane: Uuid) {
        sqlx::query(
            "UPDATE data_planes SET herald_client_id = $2, herald_subject = $3, \
             provisioning_claimed_until = NULL, last_seen_at = NULL, \
             updated_at = now() - interval '2 hours' WHERE id = $1",
        )
        .bind(plane)
        .bind(format!("herald-{plane}"))
        .bind(Uuid::new_v4().to_string())
        .execute(&self.pool)
        .await
        .expect("a plane that never called in");
    }

    async fn make_customer_cloud(&self, plane: Uuid, organisation: Uuid) {
        let credential = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO cloud_credential_secrets \
             (id, organisation_id, provider, ciphertext, nonce, wrapped_dek, key_provider, \
              key_name, key_version) \
             VALUES ($1, $2, 'scaleway', '\\x01020304', '\\x000000000000000000000000', \
                     'vault:v1:opaque', 'platform', 'cloud-credentials', 1)",
        )
        .bind(credential)
        .bind(organisation)
        .execute(&self.pool)
        .await
        .expect("a sealed credential");
        sqlx::query(
            "INSERT INTO cloud_credentials \
             (id, organisation_id, provider, label, scope_checked_at) \
             VALUES ($1, $2, 'scaleway', 'test', now())",
        )
        .bind(credential)
        .bind(organisation)
        .execute(&self.pool)
        .await
        .expect("a credential");
        sqlx::query(
            "UPDATE data_planes SET mode = 'customer', blueprint = NULL, credential_id = $2, \
             node_type = NULL, min_nodes = NULL, max_nodes = NULL, volume_gib = NULL \
             WHERE id = $1",
        )
        .bind(plane)
        .bind(credential)
        .execute(&self.pool)
        .await
        .expect("a customer cloud plane");
    }

    async fn forget(&self) {
        sqlx::query("DELETE FROM data_planes WHERE region = $1 AND mode = 'customer'")
            .bind(&self.region)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        for organisation in [self.free_organisation, self.paid_organisation] {
            for statement in [
                "DELETE FROM cloud_credential_secrets WHERE organisation_id = $1",
                "DELETE FROM billing_subscriptions WHERE organisation_id = $1",
                "DELETE FROM actions WHERE deployment_id IN \
                 (SELECT id FROM deployments WHERE organisation_id = $1)",
                "DELETE FROM backup_schedules WHERE deployment_id IN \
                 (SELECT id FROM deployments WHERE organisation_id = $1)",
                "DELETE FROM deployments WHERE organisation_id = $1",
                "DELETE FROM billing_accounts WHERE organisation_id = $1",
                "DELETE FROM organisations WHERE id = $1",
            ] {
                sqlx::query(statement)
                    .bind(organisation)
                    .execute(&self.pool)
                    .await
                    .expect("cleanup");
            }
        }
        for statement in [
            "DELETE FROM fleet_audit_log WHERE target_dataplane_id IN \
             (SELECT id FROM data_planes WHERE region LIKE $1 || '%')",
            "DELETE FROM actions WHERE dataplane_id IN \
             (SELECT id FROM data_planes WHERE region LIKE $1 || '%')",
            "DELETE FROM cluster_inventory WHERE data_plane_id IN \
             (SELECT id FROM data_planes WHERE region LIKE $1 || '%')",
            "DELETE FROM data_planes WHERE region LIKE $1 || '%'",
        ] {
            sqlx::query(statement)
                .bind(&self.region)
                .execute(&self.pool)
                .await
                .expect("cleanup");
        }
        sqlx::query("DELETE FROM platform_locations WHERE region LIKE $1 || '%'")
            .bind(&self.region)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        sqlx::query("DELETE FROM billing_tiers WHERE code LIKE 'lc-' || $1 || '-%'")
            .bind(&self.tag)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        sqlx::query("DELETE FROM releases WHERE kind = 'ferriskey' AND version = $1")
            .bind(&self.release)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        for id in [self.operator, self.owner] {
            sqlx::query("DELETE FROM users WHERE id = $1")
                .bind(id)
                .execute(&self.pool)
                .await
                .expect("cleanup");
        }
    }
}

fn user(sub: Uuid) -> Identity {
    Identity::User(User {
        scopes: Vec::new(),
        act: None,
        id: sub.to_string(),
        username: "billing".to_string(),
        email: None,
        name: None,
        roles: vec![],
    })
}

fn operator(sub: Uuid) -> Identity {
    Identity::User(User {
        scopes: Vec::new(),
        act: None,
        id: sub.to_string(),
        username: "billing".to_string(),
        email: None,
        name: None,
        roles: vec!["autharie-operator".to_string()],
    })
}

async fn call(app: &Router, method: Method, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
        .expect("a request");

    let response = app.clone().oneshot(request).await.expect("a response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);

    (status, value)
}

async fn scenario<F>(body: F)
where
    F: AsyncFnOnce(&Installation),
{
    let Some(pool) = pool().await else {
        return;
    };
    let mut lock: PoolConnection<Postgres> = pool.acquire().await.expect("a connection");
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(LOCK)
        .execute(&mut *lock)
        .await
        .expect("the billing lock");
    let installation = Installation::seed(pool).await;

    let outcome = std::panic::AssertUnwindSafe(body(&installation))
        .catch_unwind()
        .await;
    installation.forget().await;
    sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(LOCK)
        .execute(&mut *lock)
        .await
        .expect("the billing lock is released");

    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

fn sorted(mut features: Vec<String>) -> Vec<String> {
    features.sort();
    features
}

fn branding() -> Value {
    json!({ "branding": { "colors": { "primary": "#112233" }, "radius": 6 } })
}

#[tokio::test]
async fn creating_a_deployment_opens_a_subscription_on_the_legacy_tier_of_its_offer() {
    scenario(async |installation| {
        installation.serve_region().await;

        for (organisation, offer) in [
            (installation.free_organisation, "free"),
            (installation.paid_organisation, "standard"),
        ] {
            let deployment = installation.create(organisation, "opened", offer).await;

            let subscriptions = installation.subscriptions_of(deployment).await;
            assert_eq!(subscriptions.len(), 1, "{offer}: {subscriptions:?}");
            let (owner, tier, price, taken, features, starts_at, ends_at) = &subscriptions[0];

            assert_eq!(*owner, organisation, "{offer}");
            assert_eq!(tier, &format!("legacy-{offer}"));
            assert_eq!(*price, 0, "{offer}");
            assert_eq!(taken, offer);
            assert_eq!(*ends_at, None, "{offer}: it is open");
            assert_eq!(
                *starts_at,
                installation.created_at(deployment).await,
                "{offer}: it starts when the deployment does"
            );
            assert_eq!(
                sorted(features.clone()),
                sorted(installation.features_of_tier(tier).await),
                "{offer}: the tier's features are copied"
            );
            assert!(features.iter().any(|feature| feature == "branding"));
        }
    })
    .await;
}

#[tokio::test]
async fn a_refused_creation_opens_no_subscription() {
    scenario(async |installation| {
        installation.serve_region().await;
        let before: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM billing_subscriptions WHERE organisation_id = $1",
        )
        .bind(installation.free_organisation)
        .fetch_one(&installation.pool)
        .await
        .expect("count");

        let (status, refused) = call(
            &installation.app(),
            Method::POST,
            &installation.deployments(installation.free_organisation),
            Some(installation.command("refused", "sandbox")),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");

        let after: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM billing_subscriptions WHERE organisation_id = $1",
        )
        .bind(installation.free_organisation)
        .fetch_one(&installation.pool)
        .await
        .expect("count");
        assert_eq!(before, after);
    })
    .await;
}

#[tokio::test]
async fn deleting_a_deployment_closes_its_subscription_at_the_deletion() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        let deployment = installation
            .create(organisation, "closed", "standard")
            .await;
        let opened = installation.subscriptions_of(deployment).await;
        assert_eq!(opened.len(), 1, "{opened:?}");

        let started = Utc::now();
        let (status, deleted) = call(
            &installation.app(),
            Method::DELETE,
            &installation.deployment(organisation, deployment),
            None,
        )
        .await;
        let finished = Utc::now();
        assert_eq!(status, StatusCode::OK, "{deleted}");

        let subscriptions = installation.subscriptions_of(deployment).await;
        assert_eq!(subscriptions.len(), 1, "{subscriptions:?}");
        let (_, tier, _, _, _, starts_at, ends_at) = &subscriptions[0];
        let ends_at = ends_at.expect("the subscription is closed");

        let deleted_at: DateTime<Utc> =
            sqlx::query_scalar("SELECT deleted_at FROM deployments WHERE id = $1")
                .bind(deployment)
                .fetch_one(&installation.pool)
                .await
                .expect("the deployment is deleted");

        assert_eq!(tier, "legacy-standard");
        assert_eq!(*starts_at, opened[0].5, "closing does not move the start");
        assert_eq!(
            ends_at, deleted_at,
            "the subscription ends at the very instant the deployment is deleted"
        );
        assert!(
            started <= ends_at && ends_at <= finished,
            "{started} <= {ends_at} <= {finished}"
        );

        let still_open: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM billing_subscriptions \
             WHERE deployment_id = $1 AND ends_at IS NULL",
        )
        .bind(deployment)
        .fetch_one(&installation.pool)
        .await
        .expect("count");
        assert_eq!(still_open, 0);
    })
    .await;
}

#[tokio::test]
async fn a_deployment_without_a_subscription_is_still_deleted() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        let deployment = installation.create(organisation, "bare", "standard").await;
        sqlx::query("DELETE FROM billing_subscriptions WHERE deployment_id = $1")
            .bind(deployment)
            .execute(&installation.pool)
            .await
            .expect("a deployment older than billing");

        let (status, deleted) = call(
            &installation.app(),
            Method::DELETE,
            &installation.deployment(organisation, deployment),
            None,
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{deleted}");
        assert!(installation.subscriptions_of(deployment).await.is_empty());
        let removed: bool =
            sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM deployments WHERE id = $1")
                .bind(deployment)
                .fetch_one(&installation.pool)
                .await
                .expect("the deployment");
        assert!(removed);
    })
    .await;
}

#[tokio::test]
async fn a_legacy_tier_opens_branding_on_the_deployment() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        let deployment = installation
            .create(organisation, "branded", "standard")
            .await;

        let (status, accepted) = call(
            &installation.app(),
            Method::PUT,
            &format!(
                "{}/iam-settings",
                installation.deployment(organisation, deployment)
            ),
            Some(branding()),
        )
        .await;

        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        assert!(accepted["data"]["branding"].is_object(), "{accepted}");
        assert_eq!(installation.iam_requests_of(deployment).await, 1);
    })
    .await;
}

#[tokio::test]
async fn a_subscription_that_does_not_open_branding_refuses_it() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        let deployment = installation.create(organisation, "plain", "standard").await;
        sqlx::query(
            "UPDATE billing_subscriptions SET features = ARRAY['mfa'] WHERE deployment_id = $1",
        )
        .bind(deployment)
        .execute(&installation.pool)
        .await
        .expect("a subscription without branding");

        let (status, refused) = call(
            &installation.app(),
            Method::PUT,
            &format!(
                "{}/iam-settings",
                installation.deployment(organisation, deployment)
            ),
            Some(branding()),
        )
        .await;

        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert!(refused.to_string().contains("legacy-standard"), "{refused}");
        assert!(refused.to_string().contains("branding"), "{refused}");
        assert_eq!(installation.iam_requests_of(deployment).await, 0);
    })
    .await;
}

#[tokio::test]
async fn a_deployment_without_a_subscription_cannot_be_branded() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        let deployment = installation
            .create(organisation, "orphan", "standard")
            .await;
        sqlx::query("DELETE FROM billing_subscriptions WHERE deployment_id = $1")
            .bind(deployment)
            .execute(&installation.pool)
            .await
            .expect("a deployment older than billing");

        let (status, refused) = call(
            &installation.app(),
            Method::PUT,
            &format!(
                "{}/iam-settings",
                installation.deployment(organisation, deployment)
            ),
            Some(branding()),
        )
        .await;

        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert!(refused.to_string().contains("no subscription"), "{refused}");
        assert_eq!(installation.iam_requests_of(deployment).await, 0);
    })
    .await;
}

fn standard_size() -> (i32, i32, i32, Option<String>) {
    (500, 1024, 1, Some("standard".to_string()))
}

async fn nothing_moved(installation: &Installation, deployment: Uuid, organisation: Uuid) {
    let subscriptions = installation.subscriptions_of(deployment).await;
    assert_eq!(subscriptions.len(), 1, "{subscriptions:?}");
    assert_eq!(subscriptions[0].0, organisation);
    assert!(
        subscriptions[0].1.starts_with("legacy-"),
        "{subscriptions:?}"
    );
    assert_eq!(subscriptions[0].6, None, "it is still open");
    assert!(installation.updates_of(deployment).await.is_empty());
}

#[tokio::test]
async fn a_bigger_tier_resizes_the_deployment_and_tells_its_data_plane() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation.create(organisation, "grow", "standard").await;
        let name = installation.name_of(deployment).await;
        let scale = installation.tier("scale", 9_900).await;

        let (status, moved) = installation.change(organisation, deployment, &scale).await;

        assert_eq!(status, StatusCode::OK, "{moved}");
        assert_eq!(moved["tier"], json!(scale));
        assert_eq!(
            installation.size_of(deployment).await,
            (2000, 4096, 20, Some("scale".to_string()))
        );
        let subscriptions = installation.subscriptions_of(deployment).await;
        assert_eq!(subscriptions.len(), 2, "{subscriptions:?}");
        assert_eq!(subscriptions[1].1, scale);
        assert_eq!(subscriptions[1].6, None);
        let updates = installation.updates_of(deployment).await;
        assert_eq!(updates.len(), 1, "{updates:?}");
        let payload = &updates[0];
        assert_eq!(payload["deployment_id"], json!(deployment));
        assert_eq!(payload["cpu_millis"], json!(2000));
        assert_eq!(payload["memory_mib"], json!(4096));
        assert_eq!(payload["storage_gib"], json!(20));
        assert_eq!(payload["hostname"], json!(format!("{name}.{DOMAIN}")));
        assert_eq!(payload["database"], json!("managed"));
        assert_eq!(payload["stopped"], json!(false));
    })
    .await;
}

#[tokio::test]
async fn a_smaller_tier_shrinks_cpu_and_memory_and_keeps_the_storage() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation
            .create(organisation, "shrink", "standard")
            .await;
        let scale = installation.tier("scale", 9_900).await;
        let standard = installation.tier("standard", 4_900).await;

        let (status, grown) = installation.change(organisation, deployment, &scale).await;
        assert_eq!(status, StatusCode::OK, "{grown}");
        let (status, shrunk) = installation
            .change(organisation, deployment, &standard)
            .await;
        assert_eq!(status, StatusCode::OK, "{shrunk}");

        assert_eq!(
            installation.size_of(deployment).await,
            (500, 1024, 20, Some("standard".to_string()))
        );
        let updates = installation.updates_of(deployment).await;
        assert_eq!(updates.len(), 2, "{updates:?}");
        assert_eq!(updates[1]["cpu_millis"], json!(500));
        assert_eq!(updates[1]["memory_mib"], json!(1024));
        assert_eq!(updates[1]["storage_gib"], json!(20));
    })
    .await;
}

#[tokio::test]
async fn a_tier_the_data_plane_has_no_room_for_is_refused_and_nothing_changes() {
    scenario(async |installation| {
        installation
            .serve_region_of(Capacity::new(1_000, 2_048, 25).expect("a capacity"))
            .await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation.create(organisation, "full", "standard").await;
        let scale = installation.tier("scale", 9_900).await;

        let (status, refused) = installation.change(organisation, deployment, &scale).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert!(refused.to_string().contains("no room"), "{refused}");
        assert_eq!(installation.size_of(deployment).await, standard_size());
        nothing_moved(installation, deployment, organisation).await;
    })
    .await;
}

#[tokio::test]
async fn a_deployment_growing_into_the_whole_plane_is_given_the_room_it_already_holds() {
    scenario(async |installation| {
        installation
            .serve_region_of(Capacity::new(2_000, 4_096, 25).expect("a capacity"))
            .await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation.create(organisation, "whole", "standard").await;
        let scale = installation.tier("scale", 9_900).await;

        let (status, moved) = installation.change(organisation, deployment, &scale).await;

        assert_eq!(status, StatusCode::OK, "{moved}");
        assert_eq!(
            installation.size_of(deployment).await,
            (2000, 4096, 20, Some("scale".to_string()))
        );
    })
    .await;
}

#[tokio::test]
async fn a_free_deployment_cannot_move_to_a_paid_tier_yet() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.free_organisation;
        installation.account(organisation).await;
        let deployment = installation.create(organisation, "free", "free").await;
        let standard = installation.tier("standard", 4_900).await;
        let before = installation.size_of(deployment).await;

        let (status, refused) = installation
            .change(organisation, deployment, &standard)
            .await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert!(
            refused.to_string().contains("not available yet"),
            "{refused}"
        );
        assert!(refused.to_string().contains("shared database"), "{refused}");
        assert_eq!(installation.size_of(deployment).await, before);
        assert_eq!(before.3.as_deref(), Some("free"));
        nothing_moved(installation, deployment, organisation).await;
    })
    .await;
}

#[tokio::test]
async fn a_paid_deployment_cannot_move_to_the_free_tier_yet() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        let deployment = installation.create(organisation, "paid", "standard").await;
        let free = installation.tier("free", 0).await;

        let (status, refused) = installation.change(organisation, deployment, &free).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert!(
            refused.to_string().contains("not available yet"),
            "{refused}"
        );
        assert_eq!(installation.size_of(deployment).await, standard_size());
        nothing_moved(installation, deployment, organisation).await;
    })
    .await;
}

#[tokio::test]
async fn the_private_offer_is_refused_to_a_shared_deployment() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation
            .create(organisation, "shared", "standard")
            .await;
        let private = installation.tier("private", 49_900).await;

        let (status, refused) = installation
            .change(organisation, deployment, &private)
            .await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert!(
            refused.to_string().contains("not available yet"),
            "{refused}"
        );
        assert!(refused.to_string().contains("dedicated"), "{refused}");
        assert_eq!(installation.size_of(deployment).await, standard_size());
        nothing_moved(installation, deployment, organisation).await;
    })
    .await;
}

#[tokio::test]
async fn a_deployment_being_upgraded_keeps_its_tier_and_its_size() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation.create(organisation, "busy", "standard").await;
        let scale = installation.tier("scale", 9_900).await;
        sqlx::query("UPDATE deployments SET status = 'upgrading' WHERE id = $1")
            .bind(deployment)
            .execute(&installation.pool)
            .await
            .expect("an upgrade in flight");

        let (status, refused) = installation.change(organisation, deployment, &scale).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert!(refused.to_string().contains("upgrading"), "{refused}");
        assert_eq!(installation.size_of(deployment).await, standard_size());
        nothing_moved(installation, deployment, organisation).await;
    })
    .await;
}

#[tokio::test]
async fn a_tier_of_the_size_the_deployment_has_only_records_the_offer() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation
            .create(organisation, "legacy", "standard")
            .await;
        let standard = installation.tier("standard", 4_900).await;
        sqlx::query("UPDATE deployments SET offer = NULL WHERE id = $1")
            .bind(deployment)
            .execute(&installation.pool)
            .await
            .expect("a deployment older than the catalogue");

        let (status, moved) = installation
            .change(organisation, deployment, &standard)
            .await;

        assert_eq!(status, StatusCode::OK, "{moved}");
        assert_eq!(installation.size_of(deployment).await, standard_size());
        assert_eq!(installation.subscriptions_of(deployment).await.len(), 2);
        assert!(installation.updates_of(deployment).await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn asking_for_the_tier_a_deployment_is_on_resizes_nothing() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation.create(organisation, "same", "standard").await;
        let scale = installation.tier("scale", 9_900).await;
        let (status, moved) = installation.change(organisation, deployment, &scale).await;
        assert_eq!(status, StatusCode::OK, "{moved}");
        sqlx::query("UPDATE deployments SET cpu_millis = 100 WHERE id = $1")
            .bind(deployment)
            .execute(&installation.pool)
            .await
            .expect("a size that differs from its tier");

        let (status, same) = installation.change(organisation, deployment, &scale).await;

        assert_eq!(status, StatusCode::OK, "{same}");
        assert_eq!(
            installation.size_of(deployment).await,
            (100, 4096, 20, Some("scale".to_string()))
        );
        assert_eq!(installation.subscriptions_of(deployment).await.len(), 2);
        assert_eq!(installation.updates_of(deployment).await.len(), 1);
    })
    .await;
}

impl Installation {
    async fn status_of(&self, deployment: Uuid) -> String {
        sqlx::query_scalar("SELECT status FROM deployments WHERE id = $1")
            .bind(deployment)
            .fetch_one(&self.pool)
            .await
            .expect("the deployment")
    }

    async fn before_the_catalogue_on_a_dedicated_plane(
        &self,
        organisation: Uuid,
        deployment: Uuid,
    ) {
        sqlx::query(
            "UPDATE data_planes SET mode = 'dedicated', organisation_id = $2 \
             WHERE id = (SELECT dataplane_id FROM deployments WHERE id = $1)",
        )
        .bind(deployment)
        .bind(organisation)
        .execute(&self.pool)
        .await
        .expect("a dedicated plane");
        sqlx::query("UPDATE deployments SET offer = NULL WHERE id = $1")
            .bind(deployment)
            .execute(&self.pool)
            .await
            .expect("a deployment older than the catalogue");
    }
}

#[tokio::test]
async fn a_deployment_older_than_the_catalogue_on_a_dedicated_plane_may_take_the_private_offer() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation.create(organisation, "owned", "standard").await;
        installation
            .before_the_catalogue_on_a_dedicated_plane(organisation, deployment)
            .await;
        let private = installation.tier("private", 49_900).await;

        let (status, moved) = installation
            .change(organisation, deployment, &private)
            .await;

        assert_eq!(status, StatusCode::OK, "{moved}");
        assert_eq!(
            installation.size_of(deployment).await,
            (2000, 4096, 20, Some("private".to_string()))
        );
        let updates = installation.updates_of(deployment).await;
        assert_eq!(updates.len(), 1, "{updates:?}");
        assert_eq!(updates[0]["cpu_millis"], json!(2000));
        assert_eq!(updates[0]["database"], json!("managed"));
    })
    .await;
}

#[tokio::test]
async fn a_deployment_older_than_the_catalogue_on_a_dedicated_plane_cannot_leave_it() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation.create(organisation, "owned", "standard").await;
        installation
            .before_the_catalogue_on_a_dedicated_plane(organisation, deployment)
            .await;
        let standard = installation.tier("standard", 4_900).await;

        let (status, refused) = installation
            .change(organisation, deployment, &standard)
            .await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert!(
            refused.to_string().contains("not available yet"),
            "{refused}"
        );
        assert!(refused.to_string().contains("dedicated"), "{refused}");
        assert_eq!(installation.size_of(deployment).await, (500, 1024, 1, None));
        nothing_moved(installation, deployment, organisation).await;
    })
    .await;
}

#[tokio::test]
async fn a_stopped_deployment_is_resized_and_stays_stopped() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation
            .create(organisation, "asleep", "standard")
            .await;
        sqlx::query("UPDATE deployments SET status = 'stopped' WHERE id = $1")
            .bind(deployment)
            .execute(&installation.pool)
            .await
            .expect("a stopped deployment");
        let scale = installation.tier("scale", 9_900).await;

        let (status, moved) = installation.change(organisation, deployment, &scale).await;

        assert_eq!(status, StatusCode::OK, "{moved}");
        assert_eq!(installation.status_of(deployment).await, "stopped");
        assert_eq!(
            installation.size_of(deployment).await,
            (2000, 4096, 20, Some("scale".to_string()))
        );
        let updates = installation.updates_of(deployment).await;
        assert_eq!(updates.len(), 1, "{updates:?}");
        assert_eq!(updates[0]["stopped"], json!(true));
        assert_eq!(updates[0]["cpu_millis"], json!(2000));
    })
    .await;
}

/// @spec-offers-1
#[tokio::test]
async fn a_deployment_on_a_flag_offer_is_refused_without_the_flag_and_writes_nothing() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        installation
            .flag(organisation, "offer_starter", false)
            .await;
        let starter = installation.flag_tier("starter", 4_900).await;
        let before = installation.rows_of(organisation).await;

        let (status, refused) = installation
            .ask_for(organisation, "starter", &starter)
            .await;

        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["code"], "E_FEATURE_NOT_ENABLED", "{refused}");
        assert!(refused.to_string().contains("offer_starter"), "{refused}");
        assert_eq!(installation.rows_of(organisation).await, before);
    })
    .await;
}

/// @spec-offers-2
#[tokio::test]
async fn a_flag_offer_is_accepted_once_its_flag_is_on_for_the_organisation() {
    scenario(async |installation| {
        installation.built_plane(50).await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let launch = installation.flag_tier("launch", 2_900).await;
        let starter = installation.flag_tier("starter", 4_900).await;
        installation.flag(organisation, "offer_launch", true).await;
        installation.flag(organisation, "offer_starter", true).await;

        let (status, accepted) = installation.ask_for(organisation, "launch", &launch).await;
        assert_eq!(status, StatusCode::CREATED, "{accepted}");
        assert_eq!(accepted["data"]["offer"], "launch", "{accepted}");

        let (_, answer) = installation
            .ask_for(organisation, "starter", &starter)
            .await;
        assert_ne!(answer["code"], "E_FEATURE_NOT_ENABLED", "{answer}");
    })
    .await;
}

/// @spec-offers-3
#[tokio::test]
async fn the_tier_list_of_an_organisation_hides_a_flag_offer_until_its_flag_is_on() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        let launch = installation.flag_tier("launch", 2_900).await;
        let standard = installation.tier("standard", 4_900).await;
        installation.flag(organisation, "offer_launch", false).await;

        let hidden = installation.listed_tiers(organisation).await;
        assert!(!hidden.contains(&launch), "{hidden:?}");
        assert!(hidden.contains(&standard), "{hidden:?}");

        installation.flag(organisation, "offer_launch", true).await;

        let shown = installation.listed_tiers(organisation).await;
        assert!(shown.contains(&launch), "{shown:?}");
        assert!(shown.contains(&standard), "{shown:?}");
    })
    .await;
}

/// @spec-oplace-13
/// @spec-oplace-14
/// @spec-oplace-15
#[tokio::test]
async fn a_deployment_is_placed_where_it_was_asked_for_or_the_offer_is_out_of_stock() {
    scenario(async |installation| {
        installation.serve_region().await;
        installation.full_plane().await;
        let organisation = installation.paid_organisation;
        let served = installation.region.clone();
        let full = installation.full_region();

        let (status, created) = installation
            .ask_in(
                organisation,
                "standard",
                None,
                Some(&served),
                Some("scaleway"),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let deployment: Uuid = created["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid");
        let region: String = sqlx::query_scalar(
            "SELECT p.region FROM deployments d JOIN data_planes p ON p.id = d.dataplane_id \
             WHERE d.id = $1",
        )
        .bind(deployment)
        .fetch_one(&installation.pool)
        .await
        .expect("the region");
        assert_eq!(region, served);

        let before = installation.rows_of(organisation).await;
        let (status, refused) = installation
            .ask_in(
                organisation,
                "standard",
                None,
                Some(&full),
                Some("scaleway"),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_OFFER_OUT_OF_STOCK", "{refused}");
        assert_eq!(installation.rows_of(organisation).await, before);

        let (status, refused) = installation
            .ask_in(organisation, "standard", None, Some(&served), None)
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        let (status, refused) = installation
            .ask_in(organisation, "standard", None, None, Some("scaleway"))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    })
    .await;
}

/// @spec-oplace-16
#[tokio::test]
async fn a_deployment_that_names_neither_provider_nor_region_is_placed_in_any_region() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;

        let (status, created) = installation
            .ask_in(organisation, "standard", None, None, None)
            .await;

        assert_eq!(status, StatusCode::CREATED, "{created}");
    })
    .await;
}

/// @spec-oplace-17
#[tokio::test]
async fn the_locations_of_an_offer_list_each_region_with_its_stock() {
    scenario(async |installation| {
        installation.serve_region().await;
        installation.full_plane().await;
        let organisation = installation.paid_organisation;
        let free = installation.tier("free", 0).await;

        let offers = installation.listed_offers(organisation).await;
        let offer = offers
            .iter()
            .find(|offer| offer["code"] == free.as_str())
            .expect("the free offer");
        let ours: Vec<(String, String, bool)> = offer["locations"]
            .as_array()
            .expect("locations")
            .iter()
            .filter(|location| {
                location["region"]
                    .as_str()
                    .is_some_and(|region| region.starts_with(&installation.region))
            })
            .map(|location| {
                (
                    location["provider"]
                        .as_str()
                        .expect("a provider")
                        .to_string(),
                    location["region"].as_str().expect("a region").to_string(),
                    location["in_stock"].as_bool().expect("a flag"),
                )
            })
            .collect();

        assert_eq!(
            ours,
            vec![
                ("scaleway".to_string(), installation.region.clone(), true),
                ("scaleway".to_string(), installation.full_region(), false),
            ]
        );
        assert_eq!(offer["in_stock"], json!(true));
    })
    .await;
}

/// @spec-oplace-19
#[tokio::test]
async fn a_starter_cluster_is_built_in_the_region_asked_for_when_the_platform_builds_there() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;
        let buildable = installation.buildable_region();

        let (status, created) = installation
            .ask_in(
                organisation,
                "starter",
                Some(&tier),
                Some(&buildable),
                Some("scaleway"),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let built: String = sqlx::query_scalar(
            "SELECT region FROM data_planes WHERE organisation_id = $1 AND mode = 'exclusive'",
        )
        .bind(organisation)
        .fetch_one(&installation.pool)
        .await
        .expect("the plane");
        assert_eq!(built, buildable);

        let before = installation.rows_of(organisation).await;
        let (status, refused) = installation
            .ask_in(
                organisation,
                "starter",
                Some(&tier),
                Some(&format!("{}-nowhere", installation.region)),
                Some("scaleway"),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(refused["code"], "E_REGION_NOT_BUILDABLE", "{refused}");
        assert_eq!(installation.rows_of(organisation).await, before);
    })
    .await;
}

/// @spec-oplace-8
/// @spec-oplace-9
#[tokio::test]
async fn the_catalogue_says_which_offers_are_in_stock() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        let launch = installation.flag_tier("launch", 2_900).await;
        let free = installation.tier("free", 0).await;
        let starter = installation.flag_tier("starter", 4_900).await;
        installation.flag(organisation, "offer_launch", true).await;
        installation.flag(organisation, "offer_starter", true).await;

        let offers = installation.listed_offers(organisation).await;
        let stock_of = |code: &str| {
            offers
                .iter()
                .find(|offer| offer["code"] == code)
                .map(|offer| offer["in_stock"].clone())
        };

        assert_eq!(stock_of(&launch), Some(json!(false)), "{offers:?}");
        assert_eq!(stock_of(&free), Some(json!(true)), "{offers:?}");
        assert_eq!(stock_of(&starter), Some(json!(true)), "{offers:?}");

        installation.built_plane(50).await;

        let offers = installation.listed_offers(organisation).await;
        let launch_stock = offers
            .iter()
            .find(|offer| offer["code"] == launch.as_str())
            .map(|offer| offer["in_stock"].clone());
        assert_eq!(launch_stock, Some(json!(true)), "{offers:?}");
    })
    .await;
}

/// @spec-capacity-1
#[tokio::test]
async fn a_full_location_shows_without_stock_and_refuses_a_starter_deployment() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;
        let full = installation.buildable_region();
        installation.cap_clusters(&full, 0).await;

        let offers = installation.listed_offers(organisation).await;
        let starter = offers
            .iter()
            .find(|offer| offer["code"] == tier.as_str())
            .expect("the starter offer");
        let stock_in = |region: &str| {
            starter["locations"]
                .as_array()
                .expect("locations")
                .iter()
                .find(|location| location["region"] == region)
                .map(|location| location["in_stock"].clone())
        };
        assert_eq!(stock_in(&full), Some(json!(false)), "{starter}");
        assert_eq!(
            stock_in(&installation.region),
            Some(json!(true)),
            "{starter}"
        );
        assert_eq!(starter["in_stock"], json!(true), "{starter}");

        let before = installation.rows_of(organisation).await;
        let (status, refused) = installation
            .ask_in(
                organisation,
                "starter",
                Some(&tier),
                Some(&full),
                Some("scaleway"),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_OFFER_OUT_OF_STOCK", "{refused}");
        assert_eq!(installation.rows_of(organisation).await, before);
    })
    .await;
}

/// @spec-capacity-2
#[tokio::test]
async fn a_closed_location_is_not_listed_and_refuses_a_starter_deployment() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;
        let closed = installation.buildable_region();
        sqlx::query("UPDATE platform_locations SET open = false WHERE region = $1")
            .bind(&closed)
            .execute(&installation.pool)
            .await
            .expect("a closed location");

        let offers = installation.listed_offers(organisation).await;
        let starter = offers
            .iter()
            .find(|offer| offer["code"] == tier.as_str())
            .expect("the starter offer");
        assert!(
            starter["locations"]
                .as_array()
                .expect("locations")
                .iter()
                .all(|location| location["region"] != closed.as_str()),
            "{starter}"
        );

        let (status, refused) = installation
            .ask_in(
                organisation,
                "starter",
                Some(&tier),
                Some(&closed),
                Some("scaleway"),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(refused["code"], "E_REGION_NOT_BUILDABLE", "{refused}");
    })
    .await;
}

/// @spec-capacity-8
#[tokio::test]
async fn a_built_tier_is_out_of_stock_when_every_location_is_closed_or_full() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;
        let others: Vec<(String, String, bool)> = sqlx::query_as(
            "SELECT provider, region, open FROM platform_locations WHERE region NOT LIKE $1 || '%'",
        )
        .bind(&installation.region)
        .fetch_all(&installation.pool)
        .await
        .expect("the other locations");
        sqlx::query("UPDATE platform_locations SET open = false WHERE region NOT LIKE $1 || '%'")
            .bind(&installation.region)
            .execute(&installation.pool)
            .await
            .expect("closed");
        installation.cap_clusters(&installation.region, 0).await;
        installation
            .cap_clusters(&installation.buildable_region(), 0)
            .await;

        let offers = installation.listed_offers(organisation).await;

        for (provider, region, open) in others {
            sqlx::query(
                "UPDATE platform_locations SET open = $3 WHERE provider = $1 AND region = $2",
            )
            .bind(provider)
            .bind(region)
            .bind(open)
            .execute(&installation.pool)
            .await
            .expect("restored");
        }
        let starter = offers
            .iter()
            .find(|offer| offer["code"] == tier.as_str())
            .expect("the starter offer");
        assert_eq!(starter["in_stock"], json!(false), "{starter}");
    })
    .await;
}

/// @spec-capacity-9
#[tokio::test]
async fn a_launch_build_in_a_full_location_is_refused() {
    scenario(async |installation| {
        installation.cap_clusters(&installation.region, 0).await;

        let (status, refused) = installation.ask_to_build_for("launch", Vec::new()).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_OFFER_OUT_OF_STOCK", "{refused}");
    })
    .await;
}

/// @spec-offers-28
#[tokio::test]
async fn the_catalogue_of_an_organisation_shows_a_flag_offer_once_its_flag_is_on() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        let starter = installation.flag_tier("starter", 4_900).await;
        installation
            .flag(organisation, "offer_starter", false)
            .await;

        let hidden = installation.listed_offers(organisation).await;
        assert!(
            hidden.iter().all(|offer| offer["code"] != starter.as_str()),
            "{hidden:?}"
        );

        installation.flag(organisation, "offer_starter", true).await;

        let shown = installation.listed_offers(organisation).await;
        let offer = shown
            .iter()
            .find(|offer| offer["code"] == starter.as_str())
            .expect("the starter offer is listed");
        assert_eq!(offer["profile"], "starter", "{offer}");
        assert_eq!(offer["price_minor"], 4_900, "{offer}");
        assert!(offer["limits"].is_object(), "{offer}");
        assert!(offer.get("subscriptions").is_none(), "{offer}");
    })
    .await;
}

/// @spec-offers-5
#[tokio::test]
async fn changing_to_a_flag_offer_without_its_flag_is_refused_and_the_subscription_stays() {
    scenario(async |installation| {
        installation.serve_region().await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let deployment = installation.create(organisation, "stay", "standard").await;
        let launch = installation.flag_tier("launch", 2_900).await;
        installation.flag(organisation, "offer_launch", false).await;
        let before = installation.subscriptions_of(deployment).await;
        let size = installation.size_of(deployment).await;

        let (status, refused) = installation.change(organisation, deployment, &launch).await;

        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["code"], "E_FEATURE_NOT_ENABLED", "{refused}");
        assert_eq!(installation.subscriptions_of(deployment).await, before);
        assert_eq!(installation.size_of(deployment).await, size);
        nothing_moved(installation, deployment, organisation).await;
    })
    .await;
}

/// @spec-offers-6
#[tokio::test]
async fn turning_a_flag_off_leaves_the_deployments_already_on_it_untouched() {
    scenario(async |installation| {
        installation.built_plane(50).await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let launch = installation.flag_tier("launch", 2_900).await;
        installation.flag(organisation, "offer_launch", true).await;
        let (status, created) = installation.ask_for(organisation, "launch", &launch).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let deployment: Uuid = created["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid");
        let status_before = installation.status_of(deployment).await;
        let subscriptions = installation.subscriptions_of(deployment).await;

        installation.flag(organisation, "offer_launch", false).await;

        let (status, read) = call(
            &installation.app(),
            Method::GET,
            &installation.deployment(organisation, deployment),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{read}");
        assert_eq!(installation.status_of(deployment).await, status_before);
        assert_eq!(
            installation.subscriptions_of(deployment).await,
            subscriptions
        );

        let (status, same) = installation.change(organisation, deployment, &launch).await;
        assert_eq!(status, StatusCode::OK, "{same}");
        assert_eq!(
            installation.subscriptions_of(deployment).await,
            subscriptions
        );
    })
    .await;
}

/// @spec-offers-10
#[tokio::test]
async fn an_operator_asking_for_a_launch_plane_gets_one_to_build_and_the_trail_says_so() {
    scenario(async |installation| {
        let (status, accepted) = installation
            .ask_to_build(operator(installation.operator), available(), "launch", 50)
            .await;

        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        assert_eq!(accepted["data"]["blueprint"], "launch", "{accepted}");
        assert_eq!(accepted["data"]["status"], "provisioning", "{accepted}");
        let plane: Uuid = accepted["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid");
        let (mode, herald): (String, Option<String>) =
            sqlx::query_as("SELECT mode, herald_client_id FROM data_planes WHERE id = $1")
                .bind(plane)
                .fetch_one(&installation.pool)
                .await
                .expect("the row");
        assert_eq!(mode, "shared");
        assert_eq!(
            herald, None,
            "the worker mints the identity, not the request"
        );
        assert_eq!(installation.build_requests_for(plane).await, 1);
    })
    .await;
}

/// @spec-offers-10
#[tokio::test]
async fn somebody_who_does_not_operate_the_fleet_cannot_ask_for_a_plane_to_build() {
    scenario(async |installation| {
        let (status, refused) = installation
            .ask_to_build(user(installation.owner), available(), "launch", 50)
            .await;

        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(installation.planes_in_region().await, 0);
    })
    .await;
}

/// @spec-offers-11
#[tokio::test]
async fn without_platform_clusters_a_build_is_refused_and_no_row_exists() {
    scenario(async |installation| {
        let (status, refused) = installation
            .ask_to_build(
                operator(installation.operator),
                PlatformBuilds::Unavailable,
                "launch",
                50,
            )
            .await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(installation.planes_in_region().await, 0);
    })
    .await;
}

#[tokio::test]
async fn a_blueprint_that_is_not_shared_or_not_known_builds_nothing() {
    scenario(async |installation| {
        let (status, refused) = installation
            .ask_to_build(operator(installation.operator), available(), "starter", 50)
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");

        let (status, refused) = installation
            .ask_to_build(operator(installation.operator), available(), "business", 50)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");

        assert_eq!(installation.planes_in_region().await, 0);
    })
    .await;
}

/// @spec-offers-15
#[tokio::test]
async fn a_launch_deployment_lands_on_the_built_plane() {
    scenario(async |installation| {
        let plane = installation.built_plane(50).await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let launch = installation.flag_tier("launch", 2_900).await;
        installation.flag(organisation, "offer_launch", true).await;

        let (status, created) = installation.ask_for(organisation, "launch", &launch).await;

        assert_eq!(status, StatusCode::CREATED, "{created}");
        let deployment: Uuid = created["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid");
        assert_eq!(installation.plane_of(deployment).await, plane);
        assert_eq!(installation.planes_in_region().await, 1);
    })
    .await;
}

/// @spec-offers-16
/// @spec-oplace-7
#[tokio::test]
async fn a_built_plane_at_its_deployment_bound_refuses_the_next_launch_deployment() {
    scenario(async |installation| {
        let plane = installation.built_plane(1).await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let launch = installation.flag_tier("launch", 2_900).await;
        installation.flag(organisation, "offer_launch", true).await;

        let (status, first) = installation.ask_for(organisation, "launch", &launch).await;
        assert_eq!(status, StatusCode::CREATED, "{first}");
        let before = installation.rows_of(organisation).await;

        let (status, refused) = installation.ask_for(organisation, "launch", &launch).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_OFFER_OUT_OF_STOCK", "{refused}");
        assert_eq!(installation.rows_of(organisation).await, before);
        let hosted: i64 =
            sqlx::query_scalar("SELECT count(*) FROM deployments WHERE dataplane_id = $1")
                .bind(plane)
                .fetch_one(&installation.pool)
                .await
                .expect("the count");
        assert_eq!(hosted, 1);
    })
    .await;
}

/// @spec-offers-17
#[tokio::test]
async fn a_starter_deployment_gets_an_exclusive_plane_to_build_and_shows_where_it_is() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;

        let (status, created) = installation.ask_for(organisation, "starter", &tier).await;

        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["data"]["status"], "pending", "{created}");
        let deployment: Uuid = created["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid");
        let planes: Vec<PlaneRow> = sqlx::query_as(
            "SELECT mode, blueprint, status, organisation_id, deployment_id \
                 FROM data_planes WHERE region = $1",
        )
        .bind(&installation.region)
        .fetch_all(&installation.pool)
        .await
        .expect("the planes");
        assert_eq!(
            planes,
            vec![(
                "exclusive".to_string(),
                Some("starter".to_string()),
                "provisioning".to_string(),
                Some(organisation),
                Some(deployment),
            )]
        );
        let plane: Uuid = sqlx::query_scalar("SELECT id FROM data_planes WHERE region = $1")
            .bind(&installation.region)
            .fetch_one(&installation.pool)
            .await
            .expect("the plane");
        assert_eq!(installation.plane_of(deployment).await, plane);

        let read = installation.read(organisation, deployment).await;
        assert_eq!(read["provisioning"]["status"], "provisioning", "{read}");
        assert_eq!(
            read["provisioning"]["step"], "creating_infrastructure",
            "{read}"
        );
        assert!(read.get("egress_address").is_none(), "{read}");
    })
    .await;
}

/// @spec-offers-18
#[tokio::test]
async fn a_second_starter_deployment_of_the_organisation_gets_a_second_plane() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;

        let first = installation.starter_deployment(organisation, &tier).await;
        let second = installation.starter_deployment(organisation, &tier).await;

        assert_eq!(installation.exclusive_planes_of(organisation).await, 2);
        assert_ne!(
            installation.plane_of(first).await,
            installation.plane_of(second).await
        );
    })
    .await;
}

/// @spec-offers-21
#[tokio::test]
async fn a_starter_deployment_is_announced_with_its_topology_backups_and_egress_address() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;

        let (status, created) = installation
            .ask_for_with(
                &installation.app_over(installation.archiving_service()),
                organisation,
                "starter",
                &tier,
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let deployment: Uuid = created["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid");

        let creations = installation.creations_of(deployment).await;
        assert_eq!(creations.len(), 1, "{creations:?}");
        let payload = &creations[0];
        assert_eq!(payload["replicas"], json!(2), "{payload}");
        assert_eq!(payload["database_instances"], json!(2), "{payload}");
        assert_eq!(payload["storage_gib"], json!(10), "{payload}");
        assert!(
            payload["archive"]["destination_path"].is_string(),
            "{payload}"
        );
        assert_eq!(installation.schedules_of(deployment).await, 1);

        sqlx::query("UPDATE data_planes SET egress_address = '51.159.10.20' WHERE region = $1")
            .bind(&installation.region)
            .execute(&installation.pool)
            .await
            .expect("an egress address");
        let read = installation.read(organisation, deployment).await;
        assert_eq!(read["egress_address"], "51.159.10.20", "{read}");
    })
    .await;
}

/// @spec-offers-22
#[tokio::test]
async fn a_failed_build_shows_failed_with_its_reason_on_the_deployment() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;
        let deployment = installation.starter_deployment(organisation, &tier).await;
        let plane = installation.plane_of(deployment).await;

        let failed = installation
            .queue()
            .fail(
                &autharie_core::dataplane::value_objects::DataPlaneId(plane),
                "the node pool was refused",
            )
            .await
            .expect("the plane was failed");
        assert!(failed);

        let read = installation.read(organisation, deployment).await;
        assert_eq!(read["provisioning"]["status"], "failed", "{read}");
        assert_eq!(
            read["provisioning"]["failure_reason"], "the node pool was refused",
            "{read}"
        );
    })
    .await;
}

/// @spec-offers-24
#[tokio::test]
async fn a_starter_request_without_a_valid_payment_method_builds_no_plane() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        installation.account_with(organisation, "missing").await;
        installation.flag(organisation, "offer_starter", true).await;
        let tier = installation.flag_tier("starter", 4_900).await;

        let (status, refused) = installation.ask_for(organisation, "starter", &tier).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert!(refused.to_string().contains("payment method"), "{refused}");
        assert_eq!(installation.exclusive_planes_of(organisation).await, 0);
        assert_eq!(installation.planes_in_region().await, 0);
    })
    .await;
}

/// @spec-offers-25
#[tokio::test]
async fn a_launch_deployment_cannot_move_to_the_starter_tier() {
    scenario(async |installation| {
        installation.built_plane(50).await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        installation.flag(organisation, "offer_launch", true).await;
        installation.flag(organisation, "offer_starter", true).await;
        let launch = installation.flag_tier("launch", 2_900).await;
        let starter = installation.flag_tier("starter", 4_900).await;
        let (status, created) = installation.ask_for(organisation, "launch", &launch).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        let deployment: Uuid = created["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid");
        let before = installation.subscriptions_of(deployment).await;

        let (status, refused) = installation
            .change(organisation, deployment, &starter)
            .await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert!(
            refused.to_string().contains("not available yet"),
            "{refused}"
        );
        assert_eq!(installation.subscriptions_of(deployment).await, before);
        assert_eq!(installation.exclusive_planes_of(organisation).await, 0);
    })
    .await;
}

#[tokio::test]
async fn a_starter_deployment_cannot_move_to_the_dev_tier() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let starter = installation.starter_ready(organisation).await;
        installation.flag(organisation, "offer_dev", true).await;
        let dev = installation.flag_tier("dev", 2_999).await;
        let deployment = installation
            .starter_deployment(organisation, &starter)
            .await;
        let before = installation.subscriptions_of(deployment).await;

        let (status, refused) = installation.change(organisation, deployment, &dev).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert!(
            refused
                .to_string()
                .contains("the cluster of the dev offer is not available yet"),
            "{refused}"
        );
        assert_eq!(installation.subscriptions_of(deployment).await, before);
        assert_eq!(
            installation.size_of(deployment).await.3.as_deref(),
            Some("starter")
        );
    })
    .await;
}

/// @spec-offers-26
#[tokio::test]
async fn a_failed_build_ends_the_subscription_at_the_failure_and_bills_the_time_before_it() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;
        let deployment = installation.starter_deployment(organisation, &tier).await;
        let plane = installation.plane_of(deployment).await;
        installation.age_subscription(deployment, 3_600.0).await;

        let failed = installation
            .queue()
            .fail(
                &autharie_core::dataplane::value_objects::DataPlaneId(plane),
                "the gateway quota is exhausted",
            )
            .await
            .expect("the plane was failed");
        assert!(failed);

        let subscriptions = installation.subscriptions_of(deployment).await;
        let [(_, tier_code, price, _, _, starts_at, Some(ends_at))] = subscriptions.as_slice()
        else {
            panic!("one closed subscription, got {subscriptions:?}");
        };
        let now = Utc::now();
        assert!(
            (now - *ends_at).num_seconds().abs() <= 10,
            "ends at the failure: {ends_at} against {now}"
        );
        assert!(
            ((*ends_at - *starts_at).num_seconds() - 3_600).abs() <= 10,
            "{starts_at} to {ends_at}"
        );

        let stored_reason: Option<String> = sqlx::query_scalar(
            "SELECT end_reason FROM billing_subscriptions WHERE deployment_id = $1",
        )
        .bind(deployment)
        .fetch_one(&installation.pool)
        .await
        .expect("the reason");
        assert_eq!(stored_reason.as_deref(), Some("build_failure"));

        let subscription = Subscription::try_from(SubscriptionParts {
            id: SubscriptionId(Uuid::new_v4()),
            organisation_id: OrganisationId(organisation),
            deployment_id: DeploymentId(deployment),
            terms: SubscriptionTerms {
                tier: TierCode::parse(tier_code).expect("a tier code"),
                monthly_price: Money::from_minor(*price),
                offer: Offer::Starter,
                features: Default::default(),
            },
            starts_at: *starts_at,
            ends_at: Some(*ends_at),
            end_reason: Some(EndReason::BuildFailure),
        })
        .expect("a subscription");
        let period = BillingPeriod::containing(*ends_at);
        let lines = rate(
            period,
            BillingPeriod::containing(*starts_at),
            BillingCadence::Monthly,
            &[subscription],
        );
        let [line] = lines.as_slice() else {
            panic!("one line, got {lines:?}");
        };
        assert_eq!(line.deployment_id, DeploymentId(deployment));
        assert_eq!(
            line.covered_seconds,
            (*ends_at - (*starts_at).max(period.starts_at())).num_seconds()
        );
        assert!(line.covered_seconds > 0);
    })
    .await;
}

/// @spec-offers-27
#[tokio::test]
async fn a_starter_plane_failed_as_silent_ends_the_subscription_of_its_deployment() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;
        let deployment = installation.starter_deployment(organisation, &tier).await;
        let plane = installation.plane_of(deployment).await;
        installation.go_silent(plane).await;

        let failed = installation
            .queue()
            .fail_silent(Duration::from_secs(1_800))
            .await
            .expect("the sweep ran");

        assert!(
            failed.iter().any(|id| id.0 == plane),
            "{failed:?} does not hold {plane}"
        );
        let subscriptions = installation.subscriptions_of(deployment).await;
        let [(.., Some(ends_at))] = subscriptions.as_slice() else {
            panic!("one closed subscription, got {subscriptions:?}");
        };
        assert!(
            (Utc::now() - *ends_at).num_seconds().abs() <= 10,
            "{ends_at}"
        );
    })
    .await;
}

#[tokio::test]
async fn a_customer_cloud_plane_failed_as_silent_keeps_its_subscription_open() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;
        let deployment = installation.starter_deployment(organisation, &tier).await;
        let plane = installation.plane_of(deployment).await;
        installation.make_customer_cloud(plane, organisation).await;
        installation.go_silent(plane).await;

        let failed = installation
            .queue()
            .fail_silent(Duration::from_secs(1_800))
            .await
            .expect("the sweep ran");

        assert!(failed.iter().any(|id| id.0 == plane), "{failed:?}");
        let subscriptions = installation.subscriptions_of(deployment).await;
        let [(.., None)] = subscriptions.as_slice() else {
            panic!("one open subscription, got {subscriptions:?}");
        };
    })
    .await;
}

async fn a_plane_row(installation: &Installation, plane: Uuid) -> (String, i32, i32, i32) {
    sqlx::query_as(
        "SELECT node_type, min_nodes, max_nodes, volume_gib FROM data_planes WHERE id = $1",
    )
    .bind(plane)
    .fetch_one(&installation.pool)
    .await
    .expect("the shape columns")
}

fn the_plane(accepted: &Value) -> Uuid {
    accepted["data"]["id"]
        .as_str()
        .expect("an id")
        .parse()
        .expect("a uuid")
}

/// @spec-shape-1
#[tokio::test]
async fn a_build_with_no_shape_gets_the_launch_default_and_the_worker_is_asked_for_it() {
    scenario(async |installation| {
        let (status, accepted) = installation
            .ask_to_build(operator(installation.operator), available(), "launch", 50)
            .await;

        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        assert_eq!(
            accepted["data"]["shape"],
            json!({ "node_type": "DEV1-M", "min_nodes": 1, "max_nodes": 3, "volume_gib": 100 }),
            "{accepted}"
        );
        let plane = the_plane(&accepted);
        assert_eq!(
            a_plane_row(installation, plane).await,
            ("DEV1-M".to_string(), 1, 3, 100)
        );

        let claimed = installation
            .queue()
            .claim(Duration::from_secs(60), 100)
            .await
            .expect("the claim ran");
        let claim = claimed
            .iter()
            .find(|claimed| claimed.data_plane.id.0 == plane)
            .expect("the plane was claimed");
        assert_eq!(
            claim.target,
            ProvisionTarget::Platform {
                provider: autharie_core::dataplane::cloud_provider::Provider::Scaleway,
                blueprint: autharie_core::dataplane::blueprint::ClusterBlueprint::Launch,
                shape: a_shape("DEV1-M", 1, 3, 100),
            }
        );
    })
    .await;
}

/// @spec-shape-2
#[tokio::test]
async fn a_build_with_a_shape_answers_accepted_and_the_plane_carries_it() {
    scenario(async |installation| {
        let (status, accepted) = installation
            .ask_to_build_shaped(
                operator(installation.operator),
                available(),
                "launch",
                50,
                Some(json!({
                    "node_type": "DEV1-L", "min_nodes": 1, "max_nodes": 2, "volume_gib": 50
                })),
            )
            .await;

        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        assert_eq!(
            accepted["data"]["shape"]["node_type"], "DEV1-L",
            "{accepted}"
        );
        assert_eq!(
            a_plane_row(installation, the_plane(&accepted)).await,
            ("DEV1-L".to_string(), 1, 2, 50)
        );
    })
    .await;
}

/// @spec-shape-3
#[tokio::test]
async fn a_shape_outside_the_limits_is_refused_naming_the_field_and_no_plane_exists() {
    scenario(async |installation| {
        for (shape, field) in [
            (
                json!({ "node_type": "GP1-S", "min_nodes": 1, "max_nodes": 2, "volume_gib": 50 }),
                "node_type",
            ),
            (
                json!({ "node_type": "DEV1-M", "min_nodes": 1, "max_nodes": 4, "volume_gib": 50 }),
                "max_nodes",
            ),
            (
                json!({ "node_type": "DEV1-M", "min_nodes": 0, "max_nodes": 2, "volume_gib": 50 }),
                "min_nodes",
            ),
            (
                json!({ "node_type": "DEV1-M", "min_nodes": 1, "max_nodes": 2, "volume_gib": 200 }),
                "volume_gib",
            ),
        ] {
            let (status, refused) = installation
                .ask_to_build_shaped(
                    operator(installation.operator),
                    available(),
                    "launch",
                    50,
                    Some(shape),
                )
                .await;

            assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {refused}");
            assert_eq!(refused["code"], "E_INVALID_SHAPE", "{refused}");
            assert!(
                refused["message"]
                    .as_str()
                    .is_some_and(|message| message.contains(field)),
                "{field}: {refused}"
            );
        }

        assert_eq!(installation.planes_in_region().await, 0);
    })
    .await;
}

/// @spec-shape-4
#[tokio::test]
async fn a_build_past_the_fleet_cap_is_refused_and_no_plane_exists() {
    scenario(async |installation| {
        installation.fill_fleet_to(5).await;
        let planes = installation.planes_in_region().await;

        let (status, refused) = installation
            .ask_to_build_shaped(
                operator(installation.operator),
                available(),
                "launch",
                50,
                Some(json!({
                    "node_type": "DEV1-M", "min_nodes": 1, "max_nodes": 2, "volume_gib": 50
                })),
            )
            .await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_FLEET_CAP_REACHED", "{refused}");
        let message = refused["message"].as_str().expect("a message");
        assert!(
            message.contains('6') && message.contains('5') && message.contains('2'),
            "{message}"
        );
        assert_eq!(installation.planes_in_region().await, planes);
    })
    .await;
}

/// @spec-shape-5
#[tokio::test]
async fn a_starter_deployment_past_the_fleet_cap_is_refused_and_no_row_exists() {
    scenario(async |installation| {
        let organisation = installation.paid_organisation;
        let tier = installation.starter_ready(organisation).await;
        installation.fill_fleet_to(5).await;
        let before = installation.rows_of(organisation).await;

        let (status, refused) = installation.ask_for(organisation, "starter", &tier).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_FLEET_CAP_REACHED", "{refused}");
        assert_eq!(installation.rows_of(organisation).await, before);
        assert_eq!(installation.exclusive_planes_of(organisation).await, 0);
    })
    .await;
}

/// @spec-shape-15
#[tokio::test]
async fn the_shape_options_list_what_may_be_built_and_need_the_right_to_view_the_estate() {
    scenario(async |installation| {
        let (status, options) = call(
            &installation.options_app(),
            Method::GET,
            &format!(
                "/platform/dataplanes/shape-options?region={}",
                installation.region
            ),
            None,
        )
        .await;

        assert_eq!(status, StatusCode::OK, "{options}");
        let data = &options["data"];
        let names: Vec<&str> = data["node_types"]
            .as_array()
            .expect("a list")
            .iter()
            .filter_map(|offer| offer["name"].as_str())
            .collect();
        assert_eq!(names, ["DEV1-M", "DEV1-L"], "{options}");
        assert_eq!(data["node_types"][0]["monthly_price"], 1_800, "{options}");
        assert_eq!(data["node_types"][0]["cpu_millis"], 3_000, "{options}");
        assert_eq!(data["limits"]["fleet_max_nodes"], 6, "{options}");
        assert_eq!(data["limits"]["max_volume_gib"], 100, "{options}");
        assert_eq!(data["launch"]["max_nodes"], 3, "{options}");
        assert_eq!(data["starter"]["min_nodes"], 2, "{options}");
        assert!(data["nodes_in_use"].is_u64(), "{options}");

        let forbidden = Router::new()
            .typed_get(shape_options_handler)
            .layer(Extension(user(installation.owner)))
            .with_state(AppState {
                args: Arc::new(Args::default()),
                service: installation.service().with_platform_catalog(node_catalog()),
                certificate_source: None,
                quickwit_search: None,
                quickwit_traces: None,
                billing: None,
                support: None,
                dataplane_releases: None,
                dump_store: None,
            });
        let (status, refused) = call(
            &forbidden,
            Method::GET,
            &format!(
                "/platform/dataplanes/shape-options?region={}",
                installation.region
            ),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    })
    .await;
}

fn shape_json(node_type: &str, min_nodes: u32, max_nodes: u32, volume_gib: u32) -> Value {
    json!({
        "node_type": node_type,
        "min_nodes": min_nodes,
        "max_nodes": max_nodes,
        "volume_gib": volume_gib,
    })
}

/// @spec-shape-7
#[tokio::test]
async fn an_operator_reshapes_an_active_plane_and_the_trail_says_so() {
    scenario(async |installation| {
        let plane = installation
            .built_plane_shaped(50, Some(shape_json("DEV1-M", 1, 2, 50)))
            .await;
        installation.holding_its_nodes(plane).await;

        let (status, accepted) = installation
            .ask_to_reshape(plane, shape_json("DEV1-M", 1, 3, 50))
            .await;

        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        assert_eq!(
            accepted["data"]["pending_shape"],
            shape_json("DEV1-M", 1, 3, 50),
            "{accepted}"
        );
        assert_eq!(
            accepted["data"]["shape"],
            shape_json("DEV1-M", 1, 2, 50),
            "{accepted}"
        );
        assert_eq!(accepted["data"]["status"], "active", "{accepted}");
        assert_eq!(installation.reshape_requests_for(plane).await, 1);
        assert_eq!(
            a_plane_row(installation, plane).await,
            ("DEV1-M".to_string(), 1, 2, 50),
            "the applied shape waits for the worker"
        );
        let pending: Option<Value> =
            sqlx::query_scalar("SELECT pending_shape FROM data_planes WHERE id = $1")
                .bind(plane)
                .fetch_one(&installation.pool)
                .await
                .expect("the pending shape");
        assert_eq!(pending, Some(shape_json("DEV1-M", 1, 3, 50)));
    })
    .await;
}

/// @spec-shape-11
#[tokio::test]
async fn a_shape_below_what_is_already_placed_is_refused_and_nothing_changes() {
    scenario(async |installation| {
        let plane = installation.built_plane(50).await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let launch = installation.flag_tier("launch", 2_900).await;
        installation.flag(organisation, "offer_launch", true).await;
        let (status, created) = installation.ask_for(organisation, "launch", &launch).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        sqlx::query("UPDATE deployments SET storage_gib = 80 WHERE dataplane_id = $1")
            .bind(plane)
            .execute(&installation.pool)
            .await
            .expect("a deployment holding 80 GiB");

        let (status, refused) = installation
            .ask_to_reshape(plane, shape_json("DEV1-M", 1, 3, 50))
            .await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_SHAPE_TOO_SMALL", "{refused}");
        assert_eq!(installation.reshape_requests_for(plane).await, 0);
        let pending: Option<Value> =
            sqlx::query_scalar("SELECT pending_shape FROM data_planes WHERE id = $1")
                .bind(plane)
                .fetch_one(&installation.pool)
                .await
                .expect("the pending shape");
        assert_eq!(pending, None);

        let (status, accepted) = installation
            .ask_to_reshape(plane, shape_json("DEV1-M", 1, 3, 80))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
    })
    .await;
}

/// @spec-shape-12
#[tokio::test]
async fn a_plane_that_cannot_be_reshaped_now_is_refused_with_its_reason() {
    scenario(async |installation| {
        let pending = installation.built_plane(50).await;
        let (status, first) = installation
            .ask_to_reshape(pending, shape_json("DEV1-M", 1, 2, 50))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{first}");

        let (status, again) = installation
            .ask_to_reshape(pending, shape_json("DEV1-M", 1, 3, 50))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{again}");
        assert_eq!(again["code"], "E_RESHAPE_REFUSED", "{again}");

        let (status, accepted) = installation
            .ask_to_build(operator(installation.operator), available(), "launch", 50)
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        let provisioning = the_plane(&accepted);
        let (status, refused) = installation
            .ask_to_reshape(provisioning, shape_json("DEV1-M", 1, 2, 50))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_RESHAPE_REFUSED", "{refused}");

        let registered = installation
            .service()
            .create_dataplane(
                operator(installation.operator),
                CreateDataplaneCommand {
                    provider: None,
                    region: Region::new(installation.region.clone()),
                    allocation: DataPlaneAllocation::Shared,
                    capacity: Capacity::new(8_000, 16_384, 100).expect("a capacity"),
                },
            )
            .await
            .expect("a registered plane")
            .dataplane
            .id
            .0;
        let (status, refused) = installation
            .ask_to_reshape(registered, shape_json("DEV1-M", 1, 2, 50))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_RESHAPE_REFUSED", "{refused}");

        for plane in [provisioning, registered] {
            assert_eq!(installation.reshape_requests_for(plane).await, 0);
        }
        assert_eq!(installation.reshape_requests_for(pending).await, 1);
    })
    .await;
}

/// @spec-shape-14
#[tokio::test]
async fn a_reshape_past_the_fleet_cap_is_refused_and_one_that_does_not_grow_never_is() {
    scenario(async |installation| {
        let growing = installation
            .built_plane_shaped(50, Some(shape_json("DEV1-M", 1, 2, 50)))
            .await;
        installation.holding_its_nodes(growing).await;
        let shrinking = installation.built_plane(50).await;
        installation.holding_its_nodes(shrinking).await;
        installation.fill_fleet_to(6).await;

        let (status, refused) = installation
            .ask_to_reshape(growing, shape_json("DEV1-M", 1, 3, 50))
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_FLEET_CAP_REACHED", "{refused}");
        let message = refused["message"].as_str().expect("a message");
        assert!(
            message.contains('6') && message.contains('1'),
            "the cap, the nodes in use and the growth: {message}"
        );
        assert_eq!(installation.reshape_requests_for(growing).await, 0);

        let (status, kept) = installation
            .ask_to_reshape(growing, shape_json("DEV1-L", 1, 2, 50))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{kept}");

        let (status, lowered) = installation
            .ask_to_reshape(shrinking, shape_json("DEV1-M", 1, 1, 50))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{lowered}");
        assert_eq!(installation.nodes_in_use().await, 6);
    })
    .await;
}

/// @spec-oplace-6
#[tokio::test]
async fn an_organisation_the_only_plane_does_not_list_is_refused_and_nothing_is_written() {
    scenario(async |installation| {
        let plane = installation.built_plane(50).await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let launch = installation.flag_tier("launch", 2_900).await;
        installation.flag(organisation, "offer_launch", true).await;
        let (status, limited) = installation
            .limit_to(
                operator(installation.operator),
                plane,
                vec![installation.free_organisation],
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{limited}");
        let before = installation.rows_of(organisation).await;

        let (status, refused) = installation.ask_for(organisation, "launch", &launch).await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_OFFER_OUT_OF_STOCK", "{refused}");
        assert_eq!(refused["message"], "the launch offer is out of stock");
        assert_eq!(installation.rows_of(organisation).await, before);
    })
    .await;
}

/// @spec-access-5
#[tokio::test]
async fn a_plane_that_is_not_shared_refuses_a_list_and_nothing_is_written() {
    scenario(async |installation| {
        let plane = installation.built_plane(50).await;
        sqlx::query(
            "UPDATE data_planes SET mode = 'dedicated', organisation_id = $2, blueprint = NULL, \
             node_type = NULL, min_nodes = NULL, max_nodes = NULL, volume_gib = NULL \
             WHERE id = $1",
        )
        .bind(plane)
        .bind(installation.paid_organisation)
        .execute(&installation.pool)
        .await
        .expect("a dedicated plane");

        let (status, refused) = installation
            .limit_to(
                operator(installation.operator),
                plane,
                vec![installation.paid_organisation],
            )
            .await;

        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_ACCESS_NOT_SHARED", "{refused}");
        assert!(installation.allowed_on(plane).await.is_empty());
    })
    .await;
}

/// @spec-access-6
#[tokio::test]
async fn an_unknown_organisation_is_not_found_and_the_stored_list_is_unchanged() {
    scenario(async |installation| {
        let plane = installation.built_plane(50).await;
        let (status, stored) = installation
            .limit_to(
                operator(installation.operator),
                plane,
                vec![installation.paid_organisation],
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{stored}");

        let (status, refused) = installation
            .limit_to(
                operator(installation.operator),
                plane,
                vec![installation.paid_organisation, Uuid::new_v4()],
            )
            .await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
        assert_eq!(refused["code"], "E_NOT_FOUND", "{refused}");
        assert_eq!(
            installation.allowed_on(plane).await,
            vec![installation.paid_organisation]
        );
    })
    .await;
}

/// @spec-access-7
#[tokio::test]
async fn a_hundred_and_one_ids_are_refused_and_an_id_named_twice_is_stored_once() {
    scenario(async |installation| {
        let plane = installation.built_plane(50).await;

        let (status, refused) = installation
            .limit_to(
                operator(installation.operator),
                plane,
                (0..101).map(|_| Uuid::new_v4()).collect(),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
        assert_eq!(refused["code"], "E_INVALID_ACCESS", "{refused}");

        let (status, stored) = installation
            .limit_to(
                operator(installation.operator),
                plane,
                vec![
                    installation.paid_organisation,
                    installation.paid_organisation,
                ],
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{stored}");
        assert_eq!(
            installation.allowed_on(plane).await,
            vec![installation.paid_organisation]
        );
    })
    .await;
}

/// @spec-access-8
#[tokio::test]
async fn removing_an_organisation_keeps_its_deployment_and_names_it_as_hosted_outside() {
    scenario(async |installation| {
        let plane = installation.built_plane(50).await;
        let organisation = installation.paid_organisation;
        installation.account(organisation).await;
        let launch = installation.flag_tier("launch", 2_900).await;
        installation.flag(organisation, "offer_launch", true).await;
        let (status, created) = installation.ask_for(organisation, "launch", &launch).await;
        assert_eq!(status, StatusCode::CREATED, "{created}");

        let (status, limited) = installation
            .limit_to(
                operator(installation.operator),
                plane,
                vec![installation.free_organisation],
            )
            .await;

        assert_eq!(status, StatusCode::OK, "{limited}");
        assert_eq!(
            limited["hosted_outside"][0]["id"],
            json!(organisation),
            "{limited}"
        );
        assert_eq!(limited["hosted_outside"][0]["deployments"], 1, "{limited}");
        assert_eq!(
            limited["allowed"][0]["id"],
            json!(installation.free_organisation)
        );
        let hosted: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM deployments WHERE dataplane_id = $1 AND deleted_at IS NULL",
        )
        .bind(plane)
        .fetch_one(&installation.pool)
        .await
        .expect("the count");
        assert_eq!(hosted, 1);
    })
    .await;
}

/// @spec-access-11
#[tokio::test]
async fn somebody_who_does_not_operate_the_fleet_cannot_limit_a_plane() {
    scenario(async |installation| {
        let plane = installation.built_plane(50).await;

        let (status, refused) = installation
            .limit_to(
                user(installation.owner),
                plane,
                vec![installation.paid_organisation],
            )
            .await;

        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert!(installation.allowed_on(plane).await.is_empty());
    })
    .await;
}

/// @spec-access-12
#[tokio::test]
async fn a_launch_build_carries_its_list_and_a_starter_build_with_one_builds_nothing() {
    scenario(async |installation| {
        let (status, refused) = installation
            .ask_to_build_for("starter", vec![installation.paid_organisation])
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["code"], "E_ACCESS_NOT_SHARED", "{refused}");
        assert_eq!(installation.planes_in_region().await, 0);

        let (status, accepted) = installation
            .ask_to_build_for("launch", vec![installation.paid_organisation])
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{accepted}");
        let plane: Uuid = accepted["data"]["id"]
            .as_str()
            .expect("an id")
            .parse()
            .expect("a uuid");
        assert_eq!(
            installation.allowed_on(plane).await,
            vec![installation.paid_organisation]
        );

        let (status, refused) = installation
            .ask_to_build_for("launch", vec![Uuid::new_v4()])
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{refused}");
        assert_eq!(installation.planes_in_region().await, 1);
    })
    .await;
}

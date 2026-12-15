use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use autharie_auth::Identity;
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use super::*;
use crate::{
    CoreError,
    dataplane::value_objects::{DataPlaneId, DeploymentResources},
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        ports::MockDeploymentRepository,
    },
    images::MAX_IMAGE_BYTES,
    organisation::OrganisationId,
    portal_images::{
        ports::{PortalImagePolicy, PortalImageRepository, PortalImageStore},
        service::{PortalImageServiceImpl, discard_portal_image, read_portal_image},
    },
    user::UserId,
    version::Version,
};

const ORGANISATION: Uuid = Uuid::from_u128(1);
const DEPLOYMENT: Uuid = Uuid::from_u128(2);
const OTHER_DEPLOYMENT: Uuid = Uuid::from_u128(5);

#[derive(Clone, Default)]
struct Rows {
    held: Arc<Mutex<Vec<PortalImage>>>,
    refuse_insert: Arc<Mutex<bool>>,
}

impl Rows {
    fn all(&self) -> Vec<PortalImage> {
        self.held.lock().unwrap().clone()
    }
}

impl PortalImageRepository for Rows {
    async fn list(&self, deployment_id: DeploymentId) -> Result<Vec<PortalImage>, CoreError> {
        let mut found: Vec<PortalImage> = self
            .all()
            .into_iter()
            .filter(|image| image.deployment_id == deployment_id)
            .collect();
        found.sort_by_key(|image| std::cmp::Reverse(image.created_at));

        Ok(found)
    }

    async fn count_for_insert(&self, deployment_id: DeploymentId) -> Result<usize, CoreError> {
        Ok(self.list(deployment_id).await?.len())
    }

    async fn insert(&self, image: &PortalImage) -> Result<(), CoreError> {
        if *self.refuse_insert.lock().unwrap() {
            return Err(CoreError::DatabaseError {
                message: "refused".to_string(),
            });
        }
        self.held.lock().unwrap().push(image.clone());
        Ok(())
    }

    async fn delete(
        &self,
        deployment_id: DeploymentId,
        id: PortalImageId,
    ) -> Result<Option<PortalImageKey>, CoreError> {
        let mut held = self.held.lock().unwrap();
        let at = held
            .iter()
            .position(|image| image.id == id && image.deployment_id == deployment_id);

        Ok(at.map(|at| held.remove(at).key))
    }
}

#[derive(Clone, Default)]
struct Objects(Arc<Mutex<HashMap<PortalImageKey, Vec<u8>>>>);

impl Objects {
    fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

impl PortalImageStore for Objects {
    async fn put(&self, key: &PortalImageKey, image: &PortalImageBytes) -> Result<(), CoreError> {
        self.0
            .lock()
            .unwrap()
            .insert(key.clone(), image.as_slice().to_vec());
        Ok(())
    }

    async fn get(&self, key: &PortalImageKey) -> Result<Option<Vec<u8>>, CoreError> {
        Ok(self.0.lock().unwrap().get(key).cloned())
    }

    async fn delete(&self, key: &PortalImageKey) -> Result<(), CoreError> {
        self.0.lock().unwrap().remove(key);
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Policy {
    view: bool,
    manage: bool,
}

fn denied() -> CoreError {
    CoreError::PermissionDenied {
        reason: "insufficient permissions".to_string(),
    }
}

impl PortalImagePolicy for Policy {
    async fn can_view_images(&self, _: Identity, _: OrganisationId) -> Result<(), CoreError> {
        if self.view { Ok(()) } else { Err(denied()) }
    }

    async fn can_manage_images(&self, _: Identity, _: OrganisationId) -> Result<(), CoreError> {
        if self.manage { Ok(()) } else { Err(denied()) }
    }
}

const ALLOWED: Policy = Policy {
    view: true,
    manage: true,
};

type Service = PortalImageServiceImpl<MockDeploymentRepository, Rows, Objects, Policy>;

fn caller() -> Identity {
    Identity::User(autharie_auth::User {
        id: "user".to_string(),
        username: "user".to_string(),
        email: None,
        name: None,
        roles: vec![],
        scopes: vec![],
        act: None,
    })
}

fn deployment(organisation: Uuid) -> Deployment {
    let at = Utc::now();
    Deployment {
        topology: Default::default(),
        id: DeploymentId(DEPLOYMENT),
        organisation_id: OrganisationId(organisation),
        dataplane_id: DataPlaneId(Uuid::from_u128(3)),
        name: DeploymentName("auth".to_string()),
        kind: DeploymentKind::Ferriskey,
        version: Version::new(26, 0, 1),
        status: DeploymentStatus::Successful,
        namespace: "production-auth".to_string(),
        environment: crate::deployments::environment::Environment::Development,
        offer: None,
        restored_from: None,
        resources: DeploymentResources::DEFAULT,
        created_by: UserId(Uuid::from_u128(4)),
        created_at: at,
        updated_at: at,
        deleted_at: None,
        deployed_at: None,
        auto_upgrade: Default::default(),
        maintenance_window: None,
        network_access: crate::deployments::network::NetworkAccess::Open,
        last_verified_restore_at: None,
        last_restore_drill_seconds: None,
        log_shipping_enabled: false,
        failure_reason: None,
        iam_settings: Default::default(),
        distribution: Default::default(),
    }
}

fn deployments_of(organisation: Uuid) -> MockDeploymentRepository {
    let mut deployments = MockDeploymentRepository::new();
    deployments.expect_get_by_id().returning(move |_| {
        let found = deployment(organisation);
        Box::pin(async move { Ok(Some(found)) })
    });
    deployments
}

fn png(length: usize) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.resize(length.max(bytes.len()), 0);
    bytes
}

struct Fixture {
    rows: Rows,
    objects: Objects,
}

impl Fixture {
    fn new() -> Self {
        Self {
            rows: Rows::default(),
            objects: Objects::default(),
        }
    }

    fn service(&self, policy: Policy) -> Service {
        PortalImageServiceImpl::new(
            deployments_of(ORGANISATION),
            self.rows.clone(),
            self.objects.clone(),
            policy,
        )
    }

    async fn upload_to(
        &self,
        deployment: Uuid,
        bytes: Vec<u8>,
        at: DateTime<Utc>,
    ) -> Result<PortalImage, CoreError> {
        self.service(ALLOWED)
            .upload(
                caller(),
                OrganisationId(ORGANISATION),
                DeploymentId(deployment),
                bytes,
                at,
            )
            .await
    }

    async fn upload(&self, bytes: Vec<u8>) -> Result<PortalImage, CoreError> {
        self.upload_to(DEPLOYMENT, bytes, Utc::now()).await
    }

    async fn list(&self, deployment: Uuid) -> Vec<PortalImage> {
        self.service(ALLOWED)
            .list(
                caller(),
                OrganisationId(ORGANISATION),
                DeploymentId(deployment),
            )
            .await
            .unwrap()
    }
}

fn error_of<T: std::fmt::Debug>(result: Result<T, CoreError>) -> PortalImageError {
    match result.unwrap_err() {
        CoreError::PortalImage(error) => error,
        other => panic!("not a portal image error: {other:?}"),
    }
}

#[tokio::test]
async fn an_uploaded_svg_is_stored_and_read_back_while_one_with_a_script_stores_nothing() {
    let fixture = Fixture::new();
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".to_vec();

    let image = fixture.upload(svg.clone()).await.unwrap();
    let refused = fixture
        .upload(b"<svg><script>alert(1)</script></svg>".to_vec())
        .await;

    assert_eq!(image.format, PortalImageFormat::Svg);
    assert_eq!(
        read_portal_image(&fixture.objects, image.key.as_str())
            .await
            .unwrap()
            .format(),
        PortalImageFormat::Svg
    );
    assert_eq!(error_of(refused), PortalImageError::ActiveContent);
    assert_eq!(fixture.objects.count(), 1);
}

#[tokio::test]
async fn an_uploaded_png_is_stored_under_its_key_and_listed() {
    let fixture = Fixture::new();

    let image = fixture.upload(png(64)).await.unwrap();

    assert_eq!(image.format, PortalImageFormat::Raster(ImageFormat::Png));
    assert_eq!(image.size_bytes, 64);
    assert_eq!(image.deployment_id, DeploymentId(DEPLOYMENT));
    assert_eq!(fixture.objects.count(), 1);
    assert_eq!(
        read_portal_image(&fixture.objects, image.key.as_str())
            .await
            .unwrap()
            .into_vec(),
        png(64)
    );
    assert_eq!(fixture.list(DEPLOYMENT).await, vec![image]);
}

#[tokio::test]
async fn a_body_over_two_megabytes_a_text_file_and_a_foreign_document_are_refused_and_nothing_is_stored()
 {
    let fixture = Fixture::new();

    assert_eq!(
        error_of(fixture.upload(png(MAX_IMAGE_BYTES + 1)).await),
        PortalImageError::TooLarge {
            max: MAX_IMAGE_BYTES
        }
    );
    for refused in [
        b"<html><svg></svg></html>".to_vec(),
        b"just some text".to_vec(),
    ] {
        assert_eq!(
            error_of(fixture.upload(refused).await),
            PortalImageError::Unsupported
        );
    }

    assert_eq!(fixture.objects.count(), 0);
    assert!(fixture.rows.all().is_empty());
}

#[tokio::test]
async fn the_list_is_newest_first_and_holds_nothing_of_another_deployment() {
    let fixture = Fixture::new();
    let start = Utc::now();
    let first = fixture.upload_to(DEPLOYMENT, png(10), start).await.unwrap();
    let third = fixture
        .upload_to(DEPLOYMENT, png(12), start + Duration::seconds(2))
        .await
        .unwrap();
    let second = fixture
        .upload_to(DEPLOYMENT, png(11), start + Duration::seconds(1))
        .await
        .unwrap();
    let other = fixture
        .upload_to(OTHER_DEPLOYMENT, png(13), start)
        .await
        .unwrap();

    assert_eq!(fixture.list(DEPLOYMENT).await, vec![third, second, first]);
    assert_eq!(fixture.list(OTHER_DEPLOYMENT).await, vec![other]);
}

#[tokio::test]
async fn a_deleted_image_leaves_the_list_and_its_object_is_discarded() {
    let fixture = Fixture::new();
    let kept = fixture.upload(png(10)).await.unwrap();
    let removed = fixture.upload(png(11)).await.unwrap();

    let key = fixture
        .service(ALLOWED)
        .delete(
            caller(),
            OrganisationId(ORGANISATION),
            DeploymentId(DEPLOYMENT),
            removed.id,
        )
        .await
        .unwrap();
    discard_portal_image(&fixture.objects, &key).await;

    assert_eq!(key, removed.key);
    assert_eq!(fixture.list(DEPLOYMENT).await, vec![kept]);
    assert_eq!(
        error_of(read_portal_image(&fixture.objects, removed.key.as_str()).await),
        PortalImageError::NotFound
    );
}

#[tokio::test]
async fn an_image_of_another_deployment_cannot_be_deleted_from_this_one() {
    let fixture = Fixture::new();
    let image = fixture
        .upload_to(OTHER_DEPLOYMENT, png(10), Utc::now())
        .await
        .unwrap();

    let refused = fixture
        .service(ALLOWED)
        .delete(
            caller(),
            OrganisationId(ORGANISATION),
            DeploymentId(DEPLOYMENT),
            image.id,
        )
        .await;

    assert_eq!(error_of(refused), PortalImageError::NotFound);
    assert_eq!(fixture.list(OTHER_DEPLOYMENT).await.len(), 1);
}

#[tokio::test]
async fn the_fifty_first_upload_is_refused_before_its_bytes_are_stored() {
    let fixture = Fixture::new();
    for _ in 0..MAX_PORTAL_IMAGES_PER_DEPLOYMENT {
        fixture.upload(png(10)).await.unwrap();
    }

    let refused = error_of(fixture.upload(png(10)).await);

    assert_eq!(
        refused,
        PortalImageError::LimitReached {
            max: MAX_PORTAL_IMAGES_PER_DEPLOYMENT
        }
    );
    assert!(refused.to_string().contains("50"));
    assert_eq!(fixture.objects.count(), MAX_PORTAL_IMAGES_PER_DEPLOYMENT);
    assert_eq!(fixture.rows.all().len(), MAX_PORTAL_IMAGES_PER_DEPLOYMENT);
    assert!(
        fixture
            .upload_to(OTHER_DEPLOYMENT, png(10), Utc::now())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_caller_without_the_right_is_refused_before_anything_is_read_or_stored() {
    let fixture = Fixture::new();
    let image = fixture.upload(png(10)).await.unwrap();
    let reader = fixture.service(Policy {
        view: true,
        manage: false,
    });
    let nobody = fixture.service(Policy {
        view: false,
        manage: false,
    });
    let organisation = OrganisationId(ORGANISATION);
    let deployment = DeploymentId(DEPLOYMENT);

    assert!(
        reader
            .list(caller(), organisation, deployment)
            .await
            .is_ok()
    );
    assert!(matches!(
        reader
            .upload(caller(), organisation, deployment, png(10), Utc::now())
            .await,
        Err(CoreError::PermissionDenied { .. })
    ));
    assert!(matches!(
        reader
            .delete(caller(), organisation, deployment, image.id)
            .await,
        Err(CoreError::PermissionDenied { .. })
    ));
    assert!(matches!(
        nobody.list(caller(), organisation, deployment).await,
        Err(CoreError::PermissionDenied { .. })
    ));
    assert_eq!(fixture.objects.count(), 1);
    assert_eq!(fixture.rows.all().len(), 1);
}

#[tokio::test]
async fn a_deployment_of_another_organisation_is_not_found() {
    let fixture = Fixture::new();
    let stranger = PortalImageServiceImpl::new(
        deployments_of(Uuid::from_u128(99)),
        fixture.rows.clone(),
        fixture.objects.clone(),
        ALLOWED,
    );

    let listed = stranger
        .list(
            caller(),
            OrganisationId(ORGANISATION),
            DeploymentId(DEPLOYMENT),
        )
        .await;

    assert!(matches!(listed, Err(CoreError::DeploymentNotFound { .. })));
}

#[tokio::test]
async fn an_object_whose_row_could_not_be_written_is_not_left_behind() {
    let fixture = Fixture::new();
    *fixture.rows.refuse_insert.lock().unwrap() = true;

    let refused = fixture.upload(png(10)).await;

    assert!(matches!(refused, Err(CoreError::DatabaseError { .. })));
    assert_eq!(fixture.objects.count(), 0);
}

#[tokio::test]
async fn a_key_that_names_nothing_is_not_found() {
    let objects = Objects::default();

    for key in ["nope", "0123456789abcdef0123456789abcdef"] {
        assert_eq!(
            error_of(read_portal_image(&objects, key).await),
            PortalImageError::NotFound,
            "{key}"
        );
    }
}

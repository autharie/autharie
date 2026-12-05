use autharie_domain::CoreError;
use autharie_domain::deployments::DeploymentId;
use autharie_domain::iam::ports::IamService;
use autharie_domain::iam::service::IamServiceImpl;
use autharie_domain::organisation::OrganisationId;
use autharie_e2e::support::iam::{DEPLOYMENT, InMemoryDeployments, ORGANISATION, deployment_of};
use autharie_e2e::support::platform::caller;
use autharie_e2e::support::realms::{
    IamRights, OneUser, OpenedRequests, RealmsOf, Trail, realms_create_input,
};
use autharie_e2e::support::requests::InMemoryActions;
use cucumber::{World, given, then, when};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, World)]
#[world(init = Self::new)]
pub struct RealmsCreateWorld {
    realms: Vec<String>,
    rights: IamRights,
    requests: OpenedRequests,
    actions: InMemoryActions,
    trail: Trail,
    outcome: Option<Result<Uuid, CoreError>>,
}

impl RealmsCreateWorld {
    fn new() -> Self {
        Self {
            realms: Vec::new(),
            rights: IamRights::to_manage(),
            requests: OpenedRequests::default(),
            actions: InMemoryActions::default(),
            trail: Trail::default(),
            outcome: None,
        }
    }

    async fn ask(&mut self, realm: &str, name: &str, display_name: Option<&str>) {
        let input = match realms_create_input(realm, name, display_name) {
            Ok(input) => input,
            Err(error) => {
                self.outcome = Some(Err(error));
                return;
            }
        };
        let service = IamServiceImpl::new(
            InMemoryDeployments::holding(deployment_of(ORGANISATION)),
            self.requests.clone(),
            RealmsOf(self.realms.clone()),
            self.actions.clone(),
            self.trail.clone(),
            OneUser,
            self.rights,
        );

        self.outcome = Some(
            service
                .ask_iam(
                    caller(),
                    OrganisationId(ORGANISATION),
                    DeploymentId(DEPLOYMENT),
                    input,
                )
                .await,
        );
    }
}

#[given(expr = "a deployment whose realms are {string} and {string}")]
fn a_deployment_with_realms(world: &mut RealmsCreateWorld, first: String, second: String) {
    world.realms = vec![first, second];
}

#[given("a caller who may view instances but not manage them")]
fn a_caller_who_may_only_view(world: &mut RealmsCreateWorld) {
    world.rights = IamRights::to_view_only();
}

#[when(expr = "the caller asks to create the realm {string} named {string} from {string}")]
async fn the_caller_asks_named(
    world: &mut RealmsCreateWorld,
    name: String,
    display: String,
    realm: String,
) {
    world.ask(&realm, &name, Some(&display)).await;
}

#[when(expr = "the caller asks to create the realm {string} from {string}")]
async fn the_caller_asks(world: &mut RealmsCreateWorld, name: String, realm: String) {
    world.ask(&realm, &name, None).await;
}

#[then("the request is accepted")]
fn the_request_is_accepted(world: &mut RealmsCreateWorld) {
    assert!(matches!(world.outcome, Some(Ok(_))), "{:?}", world.outcome);
}

#[then("the request is refused")]
fn the_request_is_refused(world: &mut RealmsCreateWorld) {
    assert!(matches!(world.outcome, Some(Err(_))), "{:?}", world.outcome);
}

#[then("the request is refused for lack of permission")]
fn the_request_is_refused_for_permission(world: &mut RealmsCreateWorld) {
    assert!(
        matches!(world.outcome, Some(Err(CoreError::PermissionDenied { .. }))),
        "{:?}",
        world.outcome
    );
}

#[then(expr = "one request of kind {string} is stored")]
fn one_request_is_stored(world: &mut RealmsCreateWorld, kind: String) {
    let stored = world.requests.all();
    assert_eq!(stored.len(), 1, "{stored:?}");
    assert_eq!(stored[0].operation.as_str(), kind);
}

#[then(expr = "exactly one {string} action is created")]
fn exactly_one_action(world: &mut RealmsCreateWorld, kind: String) {
    let actions = world.actions.all();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0].action_type.0, kind);
}

#[then(expr = "the action operation is {string}")]
fn the_action_operation_is(world: &mut RealmsCreateWorld, wire: String) {
    let expected: Value = serde_json::from_str(&wire).expect("json in the scenario");
    let actions = world.actions.all();
    assert_eq!(actions[0].payload.data["operation"], expected);
}

#[then("nothing is stored and no action is created")]
fn nothing_is_stored(world: &mut RealmsCreateWorld) {
    assert!(world.requests.all().is_empty());
    assert!(world.actions.all().is_empty());
    assert!(world.trail.all().is_empty());
}

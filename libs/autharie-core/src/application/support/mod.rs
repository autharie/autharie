use autharie_auth::Identity;
use autharie_domain::{
    CoreError,
    organisation::OrganisationId,
    support::{
        MessageBody, Ticket, TicketId, TicketMessage, TicketPage, TicketThread,
        commands::{CreateTicketCommand, ListTicketsCommand},
        ports::SupportService,
        service::SupportServiceImpl,
    },
};
use autharie_macros::transactional;

use crate::{AutharieService, infrastructure::role::permissions_in, policy::AuthariePolicy};

impl SupportService for AutharieService {
    #[transactional(support, user)]
    async fn create_ticket(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: CreateTicketCommand,
    ) -> Result<TicketThread, CoreError> {
        SupportServiceImpl::new(
            support_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            user_repository,
        )
        .create_ticket(identity, organisation_id, command)
        .await
    }

    #[transactional(support, user)]
    async fn list_tickets(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        command: ListTicketsCommand,
    ) -> Result<TicketPage, CoreError> {
        SupportServiceImpl::new(
            support_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            user_repository,
        )
        .list_tickets(identity, organisation_id, command)
        .await
    }

    #[transactional(support, user)]
    async fn get_ticket(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> Result<TicketThread, CoreError> {
        SupportServiceImpl::new(
            support_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            user_repository,
        )
        .get_ticket(identity, organisation_id, id)
        .await
    }

    #[transactional(support, user)]
    async fn reply(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
        body: MessageBody,
    ) -> Result<TicketMessage, CoreError> {
        SupportServiceImpl::new(
            support_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            user_repository,
        )
        .reply(identity, organisation_id, id, body)
        .await
    }

    #[transactional(support, user)]
    async fn resolve(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> Result<Ticket, CoreError> {
        SupportServiceImpl::new(
            support_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            user_repository,
        )
        .resolve(identity, organisation_id, id)
        .await
    }

    #[transactional(support, user)]
    async fn reopen(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        id: TicketId,
    ) -> Result<Ticket, CoreError> {
        SupportServiceImpl::new(
            support_repository,
            AuthariePolicy::new(permissions_in(&tx)),
            user_repository,
        )
        .reopen(identity, organisation_id, id)
        .await
    }
}

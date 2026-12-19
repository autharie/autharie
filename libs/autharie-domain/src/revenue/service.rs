use autharie_auth::Identity;
use chrono::Utc;

use crate::{
    CoreError,
    organisation::OrganisationId,
    platform::{PlatformRight, ports::PlatformPolicy},
    revenue::{
        OrganisationRevenue, RECENT_EVENTS, Revenue, RevenueInputs, RevenueWindow, SeriesPoint,
        ports::RevenueRepository, series_instants,
    },
};

pub struct RevenueServiceImpl<R, P>
where
    R: RevenueRepository,
    P: PlatformPolicy,
{
    revenue: R,
    platform: P,
}

impl<R, P> RevenueServiceImpl<R, P>
where
    R: RevenueRepository,
    P: PlatformPolicy,
{
    pub fn new(revenue: R, platform: P) -> Self {
        Self { revenue, platform }
    }

    pub async fn report(
        &self,
        identity: Identity,
        window: RevenueWindow,
    ) -> Result<Revenue, CoreError> {
        self.platform
            .require(identity, PlatformRight::ViewEstate)
            .await?;
        self.revenue.snapshot().await?;

        let as_of = Utc::now();
        let from = window.start(as_of);

        let current = self.revenue.figures_at(as_of).await?;
        let previous = self.revenue.figures_at(from).await?;
        let offers = self.revenue.offers_at(as_of).await?;

        let days = series_instants(as_of, window);
        let instants: Vec<_> = days.iter().map(|(_, instant)| *instant).collect();
        let figures = self.revenue.figures_over(&instants).await?;
        let series = days
            .iter()
            .zip(figures)
            .map(|((date, _), figures)| SeriesPoint {
                date: *date,
                mrr_minor: figures.mrr_minor,
                customers: figures.customers,
            })
            .collect();

        let subscriptions = self.revenue.subscriptions_around(from, as_of).await?;
        let failed = self
            .revenue
            .failed_payments(from, as_of, RECENT_EVENTS)
            .await?;

        Ok(Revenue::assemble(RevenueInputs {
            as_of,
            window,
            current,
            previous,
            offers,
            series,
            subscriptions,
            failed,
        }))
    }

    pub async fn organisation_report(
        &self,
        identity: Identity,
        organisation: OrganisationId,
    ) -> Result<OrganisationRevenue, CoreError> {
        self.platform
            .require(identity, PlatformRight::ViewEstate)
            .await?;
        self.revenue.snapshot().await?;

        if !self.revenue.organisation_exists(organisation).await? {
            return Err(CoreError::OrganisationNotFound { id: organisation.0 });
        }

        let as_of = Utc::now();
        let statements = self.revenue.organisation_statements(organisation).await?;
        let subscriptions = self
            .revenue
            .organisation_subscriptions(organisation)
            .await?;

        Ok(OrganisationRevenue::assemble(
            organisation,
            as_of,
            statements,
            subscriptions,
        ))
    }
}

#[cfg(test)]
mod tests {
    use autharie_auth::User;

    use super::*;
    use crate::{
        platform::PlatformRights,
        revenue::{Figures, ports::MockRevenueRepository},
    };

    struct Rights {
        staff: bool,
    }

    impl PlatformPolicy for Rights {
        async fn require(&self, _: Identity, right: PlatformRight) -> Result<(), CoreError> {
            if self.staff && right == PlatformRight::ViewEstate {
                Ok(())
            } else {
                Err(CoreError::MissingPlatformRight {
                    right: right.to_string(),
                })
            }
        }

        async fn rights_of(&self, _: Identity) -> Result<PlatformRights, CoreError> {
            Ok(PlatformRights::default())
        }
    }

    fn identity() -> Identity {
        Identity::User(User {
            scopes: Vec::new(),
            act: None,
            id: "user".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    fn repository() -> MockRevenueRepository {
        let mut repository = MockRevenueRepository::new();
        repository
            .expect_snapshot()
            .times(1)
            .returning(|| Box::pin(async { Ok(()) }));
        repository.expect_figures_at().returning(|_| {
            Box::pin(async {
                Ok(Figures {
                    mrr_minor: 1000,
                    customers: 2,
                })
            })
        });
        repository
            .expect_offers_at()
            .returning(|_| Box::pin(async { Ok(vec![]) }));
        repository.expect_figures_over().returning(|instants| {
            let figures = instants
                .iter()
                .map(|_| Figures {
                    mrr_minor: 1000,
                    customers: 2,
                })
                .collect();
            Box::pin(async move { Ok(figures) })
        });
        repository
            .expect_subscriptions_around()
            .returning(|_, _| Box::pin(async { Ok(vec![]) }));
        repository
            .expect_failed_payments()
            .withf(|_, _, limit| *limit == RECENT_EVENTS)
            .returning(|_, _, _| Box::pin(async { Ok(vec![]) }));
        repository
    }

    #[tokio::test]
    async fn spec_platform_revenue_1_a_caller_without_view_estate_is_refused_and_reads_nothing() {
        let mut repository = MockRevenueRepository::new();
        repository.expect_figures_at().never();

        let result = RevenueServiceImpl::new(repository, Rights { staff: false })
            .report(identity(), RevenueWindow::Days30)
            .await;

        assert!(matches!(
            result,
            Err(CoreError::MissingPlatformRight { .. })
        ));
    }

    #[tokio::test]
    async fn spec_platform_revenue_6_the_series_ends_on_the_current_figures() {
        let revenue = RevenueServiceImpl::new(repository(), Rights { staff: true })
            .report(identity(), RevenueWindow::Days90)
            .await
            .unwrap();

        assert_eq!(revenue.series.len(), 91);
        let last = revenue.series.last().unwrap();
        assert_eq!(last.mrr_minor, revenue.mrr_minor);
        assert_eq!(last.customers, revenue.customers);
        assert_eq!(last.date, revenue.as_of.date_naive());
    }

    fn organisation_repository(exists: bool) -> MockRevenueRepository {
        let mut repository = MockRevenueRepository::new();
        repository
            .expect_snapshot()
            .times(1)
            .returning(|| Box::pin(async { Ok(()) }));
        repository
            .expect_organisation_exists()
            .returning(move |_| Box::pin(async move { Ok(exists) }));
        repository
            .expect_organisation_statements()
            .returning(|_| Box::pin(async { Ok(vec![]) }));
        repository
            .expect_organisation_subscriptions()
            .returning(|_| Box::pin(async { Ok(vec![]) }));
        repository
    }

    #[tokio::test]
    async fn spec_organisation_revenue_8_a_caller_without_view_estate_is_refused_and_reads_nothing()
    {
        let mut repository = MockRevenueRepository::new();
        repository.expect_organisation_exists().never();
        repository.expect_organisation_statements().never();
        repository.expect_organisation_subscriptions().never();

        let result = RevenueServiceImpl::new(repository, Rights { staff: false })
            .organisation_report(identity(), OrganisationId::new())
            .await;

        assert!(matches!(
            result,
            Err(CoreError::MissingPlatformRight { .. })
        ));
    }

    #[tokio::test]
    async fn spec_organisation_revenue_9_an_unknown_organisation_is_not_found() {
        let organisation = OrganisationId::new();

        let result =
            RevenueServiceImpl::new(organisation_repository(false), Rights { staff: true })
                .organisation_report(identity(), organisation)
                .await;

        assert!(matches!(
            result,
            Err(CoreError::OrganisationNotFound { id }) if id == organisation.0
        ));
    }

    #[tokio::test]
    async fn spec_organisation_revenue_10_a_known_organisation_gets_its_report() {
        let organisation = OrganisationId::new();

        let report = RevenueServiceImpl::new(organisation_repository(true), Rights { staff: true })
            .organisation_report(identity(), organisation)
            .await
            .unwrap();

        assert_eq!(report.organisation_id, organisation);
        assert_eq!(report.mrr_minor, 0);
    }
}

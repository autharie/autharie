use std::fmt;

use crate::deployments::DeploymentId;

#[derive(Clone, PartialEq, Eq)]
pub struct CreateExitSurveyCommand {
    pub deployment_id: Option<DeploymentId>,
    pub reason: String,
    pub score: Option<i64>,
    pub comment: Option<String>,
}

impl fmt::Debug for CreateExitSurveyCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateExitSurveyCommand")
            .field("deployment_id", &self.deployment_id)
            .field("reason", &self.reason)
            .field("score", &self.score)
            .field("comment", &self.comment.as_ref().map(|_| ".."))
            .finish()
    }
}

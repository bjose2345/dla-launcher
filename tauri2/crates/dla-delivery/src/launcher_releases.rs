use std::sync::Arc;

use dla_application::{
    delivery::DeliveryError,
    launcher_update::{LauncherReleaseFeed, MANIFEST, MANIFEST_LIMIT},
};
use dla_domain::delivery::DeliveryProblem;

use crate::DeliveryClient;

/// The launcher's own releases folder, read with the member's sign-in
/// (ADR 0100). Which accounts may read it is the folder mapping's decision:
/// a refusal, like a missing release list, means nothing for this account.
pub struct LauncherReleases {
    client: Arc<DeliveryClient>,
}

impl LauncherReleases {
    pub fn new(client: Arc<DeliveryClient>) -> Self {
        Self { client }
    }
}

impl LauncherReleaseFeed for LauncherReleases {
    fn ready(&self) -> bool {
        self.client.signed_in_as().is_some()
    }

    fn latest(&self) -> Result<Option<Vec<u8>>, DeliveryError> {
        match self.client.read_small(MANIFEST, MANIFEST_LIMIT) {
            Ok(list) => Ok(Some(list)),
            Err(DeliveryError::Problem {
                problem:
                    DeliveryProblem::SignInRequired
                    | DeliveryProblem::Credentials
                    | DeliveryProblem::SignInEnded
                    | DeliveryProblem::Forbidden
                    | DeliveryProblem::NotInArchive
                    | DeliveryProblem::Allowance,
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

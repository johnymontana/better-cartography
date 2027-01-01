//! The paid path is separate from public scene discovery. A host can grant
//! at most one Add on the AWS profile it saw. No plan carries this grant.
use std::cell::Cell;

use crate::{Secret, SessionError};
use carto_catalog::{
    AcquisitionPlan, ConnectionCost, CredentialRef, LANDSAT_HOST, LANDSAT_PROFILE,
};

pub(super) fn check_consent(
    plan: &AcquisitionPlan,
    secret: Option<&Secret>,
    payer: Option<&str>,
) -> Result<(), SessionError> {
    let aerial = carto_catalog::naip::IDS.contains(&plan.dataset_id.as_str());
    let (host, profile) = if aerial {
        (carto_catalog::naip::HOST, carto_catalog::naip::PROFILE)
    } else {
        (LANDSAT_HOST, LANDSAT_PROFILE)
    };
    let reviewed = plan.connection_scope.as_ref().is_some_and(|scope|
        plan.destination.destination_host==host && scope.destination_host==host
        && scope.provider_profile==profile
        && scope.cost==ConnectionCost::AwsRequesterPays
        && payer==Some(scope.profile_id.as_str())
        && matches!(&plan.credential,CredentialRef::Profile {profile_id} if profile_id==&scope.profile_id));
    if !reviewed {
        return Err(SessionError::Other("AWS Requester Pays bills S3 requests and transfer to the selected AWS account. Approve the named payer for this imagery Add first.".into()));
    }
    if !secret.is_some_and(|s| carto_data::http::valid_aws_key(s.expose())) {
        return Err(SessionError::Other("Connect a valid AWS access key ID and secret key for the selected imagery provider. Temporary credentials also require a session token.".into()));
    }
    if aerial {
        return Ok(());
    }
    if !plan
        .service_options
        .as_ref()
        .and_then(|s| s.imagery.as_ref())
        .is_some_and(|r| {
            !r.scenes.is_empty() && r.scenes.iter().all(|id| crate::stac::landsat::valid_id(id))
        })
    {
        return Err(SessionError::Other(
            "Choose Landsat 8 or 9 Collection 2 Level-2 scenes from Earth Search before Add."
                .into(),
        ));
    }
    Ok(())
}

/// A new attempt requires fresh approval even for the same plan. Count
/// reservations, including failed operations, before dispatch. AWS sets
/// the applicable prices; these limits are not a currency estimate.
#[derive(Default)]
pub(super) struct Allowance(Cell<(u32, u64)>);

impl Allowance {
    pub(super) fn reserve(&self, bytes: usize) -> Result<(), SessionError> {
        let (requests, used) = self.0.get();
        let reserved = used.saturating_add(bytes as u64);
        // A change to the general transfer budget cannot increase the
        // ceiling disclosed when the user approved the payer.
        let cap = carto_catalog::DEFAULT_TRANSFER_CAP.min(256 * 1024 * 1024);
        if requests >= 4096 || reserved > cap {
            return Err(SessionError::Other("Imagery reached the approved limit of 4,096 S3 requests or 256 MiB. Review a smaller area.".into()));
        }
        self.0.set((requests + 1, reserved));
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static FIXTURE:std::cell::RefCell<Option<String>>=const {std::cell::RefCell::new(None)};
}

#[cfg(test)]
pub(super) fn fixture(url: &str) -> Option<String> {
    FIXTURE.with_borrow(|base| {
        base.as_ref().map(|base| {
            assert!(base.starts_with("http://127.0.0.1:"));
            let path = url
                .strip_prefix(carto_catalog::EARTH_SEARCH_API)
                .or_else(|| url.strip_prefix(&format!("https://{LANDSAT_HOST}")))
                .or_else(|| url.strip_prefix(&format!("https://{}", carto_catalog::naip::HOST)))
                .expect("only Earth Search and reviewed buckets");
            format!("{base}{path}")
        })
    })
}

#[test]
fn requester_pays_counts_zero_payload_probes_before_dispatch() {
    let allowance = Allowance::default();
    for _ in 0..4096 {
        allowance.reserve(0).unwrap();
    }
    assert!(allowance.reserve(0).is_err());
    assert!(allowance.reserve(1).is_err());
}

#[test]
fn requester_pays_reservations_cannot_exceed_disclosed_payload() {
    let allowance = Allowance::default();
    allowance.reserve(1).unwrap();
    assert!(allowance.reserve(usize::MAX).is_err());
    // An over-budget request is never dispatched. The remainder is
    // still available for a smaller window in this same attempt.
    allowance.reserve(256 * 1024 * 1024 - 1).unwrap();
    assert!(allowance.reserve(1).is_err());
    Allowance::default().reserve(1).unwrap();
}

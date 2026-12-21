//! Microsoft Entra v2 has tenant-specific token issuers even when the
//! browser uses the common authorization endpoint for personal and work IDs.
//! <https://learn.microsoft.com/en-us/entra/identity-platform/access-tokens#validate-the-issuer>
use super::{Endpoints, Error, Kind, Provider, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use openidconnect::{IssuerUrl, core::CoreIdToken};
use serde::Deserialize;
use uuid::Uuid;

const ROOT: &str = "https://login.microsoftonline.com/";
const TEMPLATE: &str = "https://login.microsoftonline.com/{tenantid}/v2.0";
const KEYS: &str = "https://login.microsoftonline.com/common/discovery/v2.0/keys";

pub(in crate::auth::social) fn canonical(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|value| !value.is_nil() && value.to_string() == id)
}

pub(super) fn endpoints(tenant: Option<&str>) -> Result<Endpoints> {
    // Only the application's configuration can affect an outgoing URL.
    let tenant = match tenant {
        None => "common",
        Some(id) if canonical(id) => id,
        Some(_) => return Err(Error::Invalid("Microsoft tenant UUID")),
    };
    Ok(Endpoints {
        issuer: format!("{ROOT}{tenant}/v2.0"),
        authorize: format!("{ROOT}{tenant}/oauth2/v2.0/authorize"),
        token: format!("{ROOT}{tenant}/oauth2/v2.0/token"),
        keys: KEYS.into(),
    })
}

pub(super) fn accepts_issuer(tenant: Option<&str>, issuer: &str) -> bool {
    issuer
        .strip_prefix(ROOT)
        .and_then(|value| value.strip_suffix("/v2.0"))
        .is_some_and(|id| canonical(id) && tenant.is_none_or(|allowed| allowed == id))
}

// The common key set includes keys valid only for a specific tenant.
// A key with no issuer or a different template cannot sign this profile.
pub(super) fn allows_key(scope: Option<&str>, expected: &IssuerUrl) -> bool {
    scope.is_some_and(|issuer| issuer == TEMPLATE || issuer == expected.as_str())
}

#[derive(Deserialize)]
pub(super) struct Candidate {
    tid: String,
    ver: Option<String>,
    nbf: Option<i64>,
}

impl Candidate {
    /// The SDK retains the original signing input. Read its tenant hint to
    /// narrow the verifier, never to select a network host or grant access.
    pub(super) fn select(provider: &Provider, token: &CoreIdToken) -> Result<Option<Self>> {
        if !matches!(provider.kind, Kind::Microsoft) {
            return Ok(None);
        }
        let denied = || Kind::Microsoft.denied();
        let compact = token.to_string();
        let encoded = compact.split('.').nth(1).ok_or_else(denied)?;
        let payload = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| denied())?;
        let candidate: Self = serde_json::from_slice(&payload).map_err(|_| denied())?;
        if !accepts_issuer(provider.tenant.as_deref(), &candidate.issuer()) {
            return Err(denied());
        }
        Ok(Some(candidate))
    }

    pub(super) fn issuer(&self) -> String {
        format!("{ROOT}{}/v2.0", self.tid)
    }

    /// Called only after IdTokenVerifier has authenticated this same token.
    pub(super) fn validate(&self, verified: &IssuerUrl, now: i64) -> Result<()> {
        if self.issuer() != verified.as_str()
            || self.ver.as_deref().is_some_and(|v| v != "2.0")
            || self.nbf.is_some_and(|start| start > now)
        {
            return Err(Kind::Microsoft.denied());
        }
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn personal_accounts_and_tenant_specific_keys_keep_their_issuer_boundaries() {
    let personal = "9188040d-6c67-4c5b-b112-36a304b66dad";
    let work = "aaaabbbb-0000-cccc-1111-dddd2222eeee";
    let user = IssuerUrl::new(endpoints(Some(personal)).unwrap().issuer).unwrap();
    let office = IssuerUrl::new(endpoints(Some(work)).unwrap().issuer).unwrap();
    assert!(accepts_issuer(None, user.as_str()) && accepts_issuer(None, office.as_str()));
    assert!(accepts_issuer(Some(work), office.as_str()));
    assert!(!accepts_issuer(Some(work), user.as_str()));
    assert!(!accepts_issuer(None, TEMPLATE));
    assert!(allows_key(Some(TEMPLATE), &office));
    assert!(allows_key(Some(user.as_str()), &user));
    assert!(!allows_key(Some(user.as_str()), &office));
    assert!(!allows_key(None, &office));
    for id in [
        "common",
        "../other",
        "tenant.example",
        "00000000000000000000000000000000",
    ] {
        assert!(endpoints(Some(id)).is_err());
    }
}

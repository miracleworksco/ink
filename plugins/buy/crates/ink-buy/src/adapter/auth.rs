//! What the client can say about a supplier without handling its credentials.
use crate::schema::{MeasuredFact, ProcurementHandoff};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct VendorAuth {
    /// Live requests require an Ink account. Manual file preparation is always local.
    pub required: bool,
    pub note: &'static str,
}

impl VendorAuth {
    pub const fn keyless(note: &'static str) -> Self {
        Self { required: false, note }
    }
    pub const INK: Self = Self { required: true, note: "Sign in to Ink for live supplier requests." };
}

/// Credential state reported with every quote/preflight response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AuthStatus {
    NotRequired,
    Configured {
        source: String,
    },
    AuthRequired {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        signup_url: String,
        message: String,
    },
}

impl AuthStatus {
    pub fn is_auth_required(&self) -> bool {
        matches!(self, Self::AuthRequired { .. })
    }

    /// Record a missing-credentials state on a handoff: an `auth_status` fact, a warning, and at least `warn` status. No-op unless `AuthRequired`.
    pub fn annotate(&self, handoff: &mut ProcurementHandoff, source: &str) {
        let Self::AuthRequired { message, .. } = self else {
            return;
        };
        handoff.preflight.credentials_required = true;
        handoff.preflight.measured_facts.insert(0, MeasuredFact::new("auth_status", "auth_required", None, source));
        handoff.preflight.prepend_warning(message.clone());
    }
}

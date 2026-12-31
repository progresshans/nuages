use nuages::prelude::*;

/// Register staff-managed models here. Notes keep their per-owner policy
/// in routes.rs, so this starter grants no staff access to personal notes.
pub(super) fn register(_admin: &mut AdminSite) {
    // Example for an independent model: _admin.register::<crate::models::Tag>();
}

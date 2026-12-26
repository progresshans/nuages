use super::{Actor, Model};

/// Built-in operations for Policy::STAFF_PERMISSIONS. Grant View together
/// with the individual mutations an operator needs. App actions stay separate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Permission {
    View,
    Add,
    Change,
    Delete,
}

impl Permission {
    pub const ALL: [Self; 4] = [Self::View, Self::Add, Self::Change, Self::Delete];

    pub const fn name(self) -> &'static str {
        match self {
            Self::View => "view",
            Self::Add => "add",
            Self::Change => "change",
            Self::Delete => "delete",
        }
    }

    /// The permission is tied to the stable model name, independent of its
    /// HTML path, JSON mount and localized label.
    pub fn for_model<M: Model>(self) -> String {
        self.key(M::NAME)
    }

    pub(crate) fn key(self, model: &str) -> String {
        format!("{model}.{}", self.name())
    }
}

impl Actor {
    /// Model access is meaningful only for staff. Existing custom actions
    /// can combine this decision with their own application conditions.
    pub fn can_model<M: Model>(&self, permission: Permission) -> bool {
        self.is_staff()
            && self.can(&Permission::View.for_model::<M>())
            && (permission == Permission::View || self.can(&permission.for_model::<M>()))
    }
}

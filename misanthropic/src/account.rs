//! Whom a request is for: the [`WorkspaceId`] it runs in and the
//! [`UserProfileId`] of the end customer behind it. Both are headers, set on
//! a [`Client`](crate::Client) and sent with every request it makes, though
//! only messages, token counts and batches use a profile. Who pays is in the
//! body, as a [`BillingPolicy`](crate::prompt::BillingPolicy).

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

/// An id that is a string on the wire, and a type of its own here.
macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Clone,
            Debug,
            Serialize,
            Deserialize,
            Hash,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            derive_more::Display,
        )]
        #[serde(transparent)]
        #[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
        pub struct $name(Cow<'static, str>);

        impl $name {
            /// The id as it is on the wire.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl<T> From<T> for $name
        where
            T: Into<Cow<'static, str>>,
        {
            fn from(id: T) -> Self {
                Self(id.into())
            }
        }

        impl From<&$name> for $name {
            fn from(id: &$name) -> Self {
                id.clone()
            }
        }
    };
}
#[cfg(feature = "client")]
pub(crate) use string_id;

string_id! {
    /// The id (`wrkspc_…`) of a [workspace]. Select one with
    /// [`Client::workspace_id`](crate::Client); a response says which it ran
    /// in with [`Meta::workspace_id`](crate::response::Meta::workspace_id).
    ///
    /// [workspace]: <https://platform.claude.com/docs/en/manage-claude/workspaces>
    WorkspaceId
}

string_id! {
    /// The id (`uprof_…`) of a [user profile]: one end customer of yours.
    /// Attribute requests to it with
    /// [`Client::user_profile_id`](crate::Client).
    ///
    /// [user profile]: <https://platform.claude.com/docs/en/manage-claude/user-profiles/attribute-requests>
    UserProfileId
}

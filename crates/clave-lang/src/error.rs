use crate::PublicKey;

// r[impl error.abort]
/// Failures of reading, evaluating, or observing a Clave form.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("{reason} at byte {offset}")]
    Syntax { offset: usize, reason: &'static str },
    #[error("unbound symbol {0}")]
    UnboundSymbol(String),
    #[error("duplicate binding {0}")]
    DuplicateBinding(String),
    #[error("{0}")]
    InvalidArguments(&'static str),
    #[error("{0}")]
    TypeMismatch(&'static str),
    #[error("{0}")]
    ReadOnly(&'static str),
    #[error("key locked by {0}")]
    Locked(PublicKey),
    #[error("replacement removes locked entry")]
    RemovesLockedEntry,
    #[error("only a current clave/admin-keys member can change the registry")]
    AdminMembershipRequired,
    #[error("clave/admin-keys must stay locked")]
    AdminRegistryLocked,
    #[error("missing caller identity")]
    MissingIdentity,
    #[error("{name} expects {expected}, got {count}")]
    PrimitiveOperands {
        name: &'static str,
        expected: crate::Arity,
        count: usize,
    },
    #[error("missing key")]
    MissingKey,
    #[error("empty list")]
    EmptyList,
    #[error("evaluation nesting limit exceeded")]
    NestingLimit,
    #[error("function id overflow")]
    IdentityOverflow,
    #[error("no external host")]
    NoHost,
    #[error("root changed during evaluation")]
    ConcurrentModification,
    #[error("invalid external public key: {0}")]
    InvalidPublicKey(String),
    #[error("{0}")]
    Host(String),
}

// r[impl error.abort]
impl From<Error> for String {
    // r[impl error.abort]
    fn from(error: Error) -> Self {
        error.to_string()
    }
}

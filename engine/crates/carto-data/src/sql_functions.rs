//! Select SQL function bindings while constructing shared geometry SQL. Never
//! rewrite generated SQL: quoted geometry identifiers and CRS literals are data.
use std::borrow::Cow;

#[derive(Clone, Copy)]
pub(crate) enum SqlFunctions {
    Default,
    System,
}

impl SqlFunctions {
    pub(crate) fn name(self, name: &'static str) -> Cow<'static, str> {
        match self {
            Self::Default => Cow::Borrowed(name),
            Self::System => Cow::Owned(format!("system.main.{name}")),
        }
    }
}

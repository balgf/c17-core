use std::fmt;

/// An error that occurs during dive plan validation or calculation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanError(String);

impl PlanError {
    /// Creates a new `PlanError` with the given message.
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    /// Returns a borrowed reference to the error message.
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for PlanError {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PlanError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for PlanError {}

impl PartialEq<&str> for PlanError {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<PlanError> for &str {
    fn eq(&self, other: &PlanError) -> bool {
        *self == other.0
    }
}

impl PartialEq<String> for PlanError {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

impl PartialEq<PlanError> for String {
    fn eq(&self, other: &PlanError) -> bool {
        *self == other.0
    }
}

impl From<String> for PlanError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

impl From<&str> for PlanError {
    fn from(message: &str) -> Self {
        Self(message.to_string())
    }
}

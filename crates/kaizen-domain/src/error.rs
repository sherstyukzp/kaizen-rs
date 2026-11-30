use thiserror::Error;

/// A rule an entity broke. `field` names the JSON field, so clients can show
/// the error next to the right input.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{field}: {message}")]
pub struct ValidationError {
    pub field: &'static str,
    pub message: String,
}

impl ValidationError {
    pub fn new(field: &'static str, message: impl Into<String>) -> Self {
        Self {
            field,
            message: message.into(),
        }
    }
}

/// Checks shared by many entities.
pub(crate) mod check {
    use super::ValidationError;

    pub fn required(
        field: &'static str,
        value: &str,
        max_chars: usize,
    ) -> Result<(), ValidationError> {
        if value.trim().is_empty() {
            return Err(ValidationError::new(field, "must not be empty"));
        }
        max_len(field, value, max_chars)
    }

    pub fn max_len(
        field: &'static str,
        value: &str,
        max_chars: usize,
    ) -> Result<(), ValidationError> {
        if value.chars().count() > max_chars {
            return Err(ValidationError::new(
                field,
                format!("must be at most {max_chars} characters"),
            ));
        }
        Ok(())
    }

    pub fn finite(field: &'static str, value: f64) -> Result<(), ValidationError> {
        if !value.is_finite() {
            return Err(ValidationError::new(field, "must be a finite number"));
        }
        Ok(())
    }
}

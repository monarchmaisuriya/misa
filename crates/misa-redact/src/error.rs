use thiserror::Error;

#[derive(Error, Debug)]
pub enum RedactError {
    /// Database error while reading or writing redaction rows.
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),

    /// Anything we didn't categorize. Always a bug — never the
    /// caller's input.
    #[error("unexpected error: {0}")]
    Unexpected(String),
}

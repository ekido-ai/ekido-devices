//! Errors in the shape every Ekido API uses: `{"error": "CODE", "detail": "A sentence."}`.

use actix_web::{http::StatusCode, HttpResponse, ResponseError};

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub &'static str, pub String);

impl ApiError {
    pub fn new(status: u16, code: &'static str, detail: impl Into<String>) -> Self {
        Self(
            StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            code,
            detail.into(),
        )
    }

    pub fn not_found() -> Self {
        Self::new(404, "NOT_FOUND", "There is nothing here.")
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.1, self.2)
    }
}

impl ResponseError for ApiError {
    fn status_code(&self) -> StatusCode {
        self.0
    }

    fn error_response(&self) -> HttpResponse {
        HttpResponse::build(self.0).json(serde_json::json!({"error": self.1, "detail": self.2}))
    }
}

/// The database's own words go to the log, never to a phone.
fn unavailable(why: &dyn std::fmt::Display) -> ApiError {
    tracing::error!(%why, "database");
    ApiError::new(503, "UNAVAILABLE", "Try again in a minute.")
}

impl From<tokio_postgres::Error> for ApiError {
    fn from(e: tokio_postgres::Error) -> Self {
        // `Display` leaves out the cause, and the cause never holds a row's values: only names and the kind of error.
        match e.as_db_error() {
            Some(db) => unavailable(&format!("{} {}", db.code().code(), db.message())),
            None => unavailable(&e),
        }
    }
}

impl From<deadpool_postgres::PoolError> for ApiError {
    fn from(e: deadpool_postgres::PoolError) -> Self {
        unavailable(&e)
    }
}

impl std::error::Error for ApiError {}

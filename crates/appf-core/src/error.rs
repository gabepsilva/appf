use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{message}")]
    Api {
        message: String,
        status: Option<u16>,
        code: Option<i64>,
    },
    #[error("HTTP {status}: {body_snippet}")]
    NonJsonBody { status: u16, body_snippet: String },
    #[error(transparent)]
    Transport(#[from] reqwest::Error),
    #[error("invalid parameters: {0}")]
    Validation(String),
    #[error("{0}")]
    NotAuthenticated(String),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

impl Error {
    pub fn api(message: impl Into<String>, status: Option<u16>, code: Option<i64>) -> Self {
        let message = message.into();
        let mut parts: Vec<String> = Vec::new();
        if let Some(code) = code {
            parts.push(format!("code {code}"));
        }
        if let Some(status) = status {
            parts.push(format!("HTTP {status}"));
        }
        let message = if parts.is_empty() {
            message
        } else {
            format!("{message} ({})", parts.join(", "))
        };
        Self::Api {
            message,
            status,
            code,
        }
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Api { status, .. } => *status,
            Self::NonJsonBody { status, .. } => Some(*status),
            _ => None,
        }
    }
}

const RECORD_NOT_FOUND: i64 = -2;
const NOT_ENOUGH_PERMISSIONS: i64 = 1012;
const RETRY_LATER: i64 = -5;
const TOO_MANY_REQUESTS: u16 = 429;

pub fn asks_to_retry_later(message: &str) -> bool {
    message.contains("retry later")
}

impl Error {
    pub fn asks_to_retry_later(&self) -> bool {
        matches!(
            self,
            Self::Api {
                code: Some(RETRY_LATER),
                message,
                ..
            } if asks_to_retry_later(message)
        )
    }

    pub fn is_refused(&self) -> bool {
        matches!(
            self,
            Self::Api {
                code: Some(NOT_ENOUGH_PERMISSIONS),
                ..
            }
        )
    }

    pub fn is_server_failure(&self) -> bool {
        let Some(status) = self.status() else {
            return true;
        };
        let is_an_answer = self.is_refused() || self.is_not_found();
        status >= 500 || status == TOO_MANY_REQUESTS || (status < 300 && !is_an_answer)
    }

    pub fn is_not_found(&self) -> bool {
        self.status() == Some(404)
            || matches!(
                self,
                Self::Api {
                    code: Some(RECORD_NOT_FOUND),
                    ..
                }
            )
    }
}

pub type Result<T> = std::result::Result<T, Error>;

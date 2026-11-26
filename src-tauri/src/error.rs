use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    UnsupportedUrl(String),

    #[error("{message}")]
    PageFetch {
        message: String,
        status_code: Option<u16>,
    },

    #[error("HTTP 403 : token expiré ({0})")]
    MediaForbidden(String),

    #[error("{0}")]
    Download(String),

    #[error("doublon de contenu déjà présent dans {0}")]
    DuplicateContent(String),

    #[error("annulé par l'utilisateur")]
    Cancelled,

    #[error("{0}")]
    Validation(String),

    #[error("{0}")]
    Conflict(String),

    #[error("erreur d'entrée/sortie : {0}")]
    Io(#[from] std::io::Error),

    #[error("erreur SQLite : {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("erreur HTTP : {0}")]
    Http(#[from] reqwest::Error),

    #[error("erreur JSON : {0}")]
    Json(#[from] serde_json::Error),
}

impl AppError {
    pub fn page_fetch(message: impl Into<String>, status_code: Option<u16>) -> Self {
        Self::PageFetch {
            message: message.into(),
            status_code,
        }
    }

    pub fn status_code(&self) -> Option<u16> {
        match self {
            Self::PageFetch { status_code, .. } => *status_code,
            Self::MediaForbidden(_) => Some(403),
            Self::Http(err) => err.status().map(|s| s.as_u16()),
            _ => None,
        }
    }
}

impl serde::Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::ser::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

pub type AppResult<T> = Result<T, AppError>;

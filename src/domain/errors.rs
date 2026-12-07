use thiserror::Error;

/// Stable operator codes. Error messages never contain external response text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ErrorCode {
    #[error("CONFIG_INVALID")]
    ConfigInvalid,
    #[error("SECRET_MISSING")]
    SecretMissing,
    #[error("SECRET_INVALID")]
    SecretInvalid,
    #[error("IO_FAILED")]
    IoFailed,
    #[error("STORAGE_FAILED")]
    StorageFailed,
    #[error("SCHEMA_UNSUPPORTED")]
    SchemaUnsupported,
    #[error("ALREADY_RUNNING")]
    AlreadyRunning,
    #[error("QUEUE_FULL")]
    QueueFull,
    #[error("VERSION_CONFLICT")]
    VersionConflict,
    #[error("NOT_IMPLEMENTED")]
    NotImplemented,
    #[error("NOT_READY")]
    NotReady,
    #[error("OBSERVABILITY_FAILED")]
    ObservabilityFailed,
    #[error("SHUTDOWN_FAILED")]
    ShutdownFailed,
}

#[derive(Debug, Error)]
#[error("{code}: {message}")]
pub struct AppError {
    pub code: ErrorCode,
    // Only static, reviewed messages can be exposed to operators.
    pub message: &'static str,
}

impl AppError {
    pub const fn new(code: ErrorCode, message: &'static str) -> Self {
        Self { code, message }
    }

    pub const fn exit_code(&self) -> u8 {
        match self.code {
            ErrorCode::ConfigInvalid | ErrorCode::SecretMissing | ErrorCode::SecretInvalid => 2,
            ErrorCode::VersionConflict => 4,
            _ => 3,
        }
    }
}

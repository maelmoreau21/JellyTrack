//! Error types for the `jellytrack-backup` crate.

/// Convenience result alias for backup operations.
pub type BackupResult<T> = Result<T, BackupError>;

/// Structured errors returned by backup encryption, export, restore, and
/// archive management operations.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    /// Exported backup content exceeded the maximum restorable size.
    #[error("backup content exceeds the restorable size")]
    TooLarge,

    /// Incoming compressed/raw backup buffer exceeded the allowed size limit.
    #[error("backup payload too large")]
    PayloadTooLarge,

    /// Decompressed ZIP contents exceeded the allowed size limit.
    #[error("uncompressed zip contents exceed size limit")]
    UncompressedTooLarge,

    /// `BACKUP_ENCRYPTION_KEY` is missing or not a valid base64-encoded 32-byte key.
    #[error("BACKUP_ENCRYPTION_KEY must be a base64 encoded 32 byte key")]
    MissingEncryptionKey,

    /// One of the keys in `BACKUP_ENCRYPTION_PREVIOUS_KEYS` is malformed.
    #[error("BACKUP_ENCRYPTION_PREVIOUS_KEYS: {0}")]
    InvalidPreviousKey(String),

    /// Input data does not have a JellyTrack encrypted backup header.
    #[error("not an encrypted JellyTrack backup")]
    NotEncrypted,

    /// Encrypted backup is shorter than its required header, nonce, and GCM tag.
    #[error("truncated encrypted backup")]
    TruncatedEncrypted,

    /// Encrypted v2 backup references a key ID not present in the configured key ring.
    #[error("encrypted backup uses an unknown key: add it to BACKUP_ENCRYPTION_PREVIOUS_KEYS")]
    UnknownKey,

    /// AES-256-GCM authentication failed (wrong key or tampered ciphertext/AAD).
    #[error("encrypted backup authentication failed")]
    AuthenticationFailed,

    /// Underlying AES-GCM cipher failure during encryption.
    #[error("backup cipher error: {0}")]
    Cipher(String),

    /// ZIP entry or filename attempted directory traversal.
    #[error("path traversal rejected: {0}")]
    PathTraversal(String),

    /// Auto-backup filename failed strict naming validation.
    #[error("invalid backup file name format: {0}")]
    InvalidFileName(String),

    /// Backup archive or JSON payload failed structural validation.
    #[error("{0}")]
    InvalidFormat(String),

    /// No candidate backup directory could be created or written to.
    #[error("no writable backup directory found")]
    NoWritableDirectory,

    /// Filesystem I/O error.
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    /// Database layer error from `jellytrack-db`.
    #[error(transparent)]
    Db(#[from] jellytrack_db::DbError),

    /// Underlying `sqlx` query or transaction error.
    #[error("{context}: {source}")]
    Sqlx {
        context: String,
        #[source]
        source: sqlx::Error,
    },

    /// JSON serialization or deserialization failure.
    #[error(transparent)]
    Json(#[from] serde_json::Error),

    /// ZIP archive read/write error.
    #[error("zip archive error: {0}")]
    Zip(String),
}

impl BackupError {
    /// Wraps a filesystem I/O error with operation context.
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    /// Wraps a `sqlx::Error` with operation context.
    pub fn sqlx(context: impl Into<String>, source: sqlx::Error) -> Self {
        Self::Sqlx {
            context: context.into(),
            source,
        }
    }
}

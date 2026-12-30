//! Encrypted v2 backups (AES-256-GCM), key rotation, ZIP/JSON snapshots,
//! atomic restore, and rolling auto-backup management.

pub mod backup;
pub mod encryption;
pub mod error;
pub mod history_import;
pub mod legacy;
pub mod settings;
pub mod snapshot;

pub use backup::{
    BACKUP_DIR_ENV, BackupItem, DEFAULT_MAX_BACKUP_IMPORT_BYTES, ExportData,
    MAX_BACKUP_UPLOAD_BYTES, MAX_RETAINED_BACKUPS, Manifest, RestoreMode, create_encrypted_backup,
    create_encrypted_backup_with_key, create_zip_backup, create_zip_backup_with_limit,
    get_backup_directory, get_backup_directory_with, is_valid_auto_backup_filename,
    list_auto_backups, resolve_auto_backup_file, restore_backup_buffer,
    restore_backup_buffer_with_keys, trigger_auto_backup, trigger_auto_backup_with_key,
};
pub use encryption::{
    BACKUP_ENCRYPTION_KEY_ENV, BACKUP_ENCRYPTION_PREVIOUS_KEYS_ENV, BACKUP_KEY_LEN, BackupKey,
    BackupKeyRing, ENCRYPTED_MAGIC_V2, KEY_ID_SIZE, LEGACY_MAGIC_V1, NONCE_SIZE,
    current_backup_key_from_env, decrypt_backup_bytes, encrypt_backup_bytes, encryption_available,
    is_encrypted_backup, reencrypt_backup_bytes,
};
pub use error::{BackupError, BackupResult};
pub use history_import::{
    HistoryImportOptions, HistoryImportReport, HistorySource, count_imported_history,
    import_history, undo_history_import,
};
pub use settings::export_global_settings;
pub use snapshot::SNAPSHOT_TABLES;

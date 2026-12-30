//! Safe log-file retention cleanup for `LOG_DIR`.

use std::io;
use std::path::Path;
use std::time::SystemTime;

/// Removes expired regular `.log` files directly inside `dir` older than `cutoff`.
///
/// Ignores subdirectories, symlinks, and non-`.log` files, and guards against path escape.
pub fn remove_expired_logs(dir: &Path, cutoff: SystemTime) -> io::Result<usize> {
    let root = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir()?.join(dir)
    };
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };

    let mut deleted = 0_usize;
    for entry in entries {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() || file_type.is_dir() || !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        let is_log = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("log"));
        if !is_log {
            continue;
        }
        let metadata = entry.metadata()?;
        let modified = metadata.modified()?;
        if modified >= cutoff {
            continue;
        }
        if path.parent() != Some(root.as_path()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "log path outside directory",
            ));
        }
        std::fs::remove_file(&path)?;
        deleted += 1;
    }

    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::remove_expired_logs;

    #[test]
    fn log_retention_removes_only_expired_log_files() {
        let dir = tempfile::tempdir().unwrap();
        let old_log = dir.path().join("old.log");
        let recent_log = dir.path().join("recent.log");
        let data_db = dir.path().join("data.db");

        std::fs::write(&old_log, b"old").unwrap();
        std::fs::write(&recent_log, b"recent").unwrap();
        std::fs::write(&data_db, b"db").unwrap();

        let month = Duration::from_hours(30 * 24);
        let cutoff = SystemTime::now() - month;
        for expired in [&old_log, &data_db] {
            let file = std::fs::File::options().write(true).open(expired).unwrap();
            file.set_modified(cutoff - Duration::from_secs(3600))
                .unwrap();
        }
        let removed = remove_expired_logs(dir.path(), cutoff).unwrap();
        assert_eq!(removed, 1);
        assert!(!old_log.exists());
        assert!(recent_log.exists());
        assert!(data_db.exists());
    }
}

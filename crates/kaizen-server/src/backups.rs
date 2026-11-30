//! Automatic daily backups in `<data-dir>/backups/auto-YYYYMMDD.db`.
//!
//! Manual `kaizen-server backup` files are named `kaizen-*` and never pruned.

use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use kaizen_store::Store;

const PREFIX: &str = "auto-";

pub fn auto_path(dir: &Path, day: NaiveDate) -> PathBuf {
    dir.join(format!("{PREFIX}{}.db", day.format("%Y%m%d")))
}

/// Writes today's backup if it is missing, then keeps the newest `keep`.
/// Returns the new backup's path, if one was written.
pub async fn run(
    store: &Store,
    dir: &Path,
    today: NaiveDate,
    keep: usize,
) -> Result<Option<PathBuf>, String> {
    if keep == 0 {
        return Ok(None);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = auto_path(dir, today);
    let written = if path.exists() {
        None
    } else {
        // VACUUM INTO refuses to overwrite, and a crash mid-write leaves a
        // partial file: write to a temporary name and rename.
        let tmp = dir.join(format!(".{PREFIX}tmp.db"));
        let _ = std::fs::remove_file(&tmp);
        store.backup_to(&tmp).await.map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
        Some(path)
    };
    for old in prune_list(dir, keep)? {
        std::fs::remove_file(&old).map_err(|e| format!("{}: {e}", old.display()))?;
    }
    Ok(written)
}

/// Automatic backups beyond the newest `keep`.
fn prune_list(dir: &Path, keep: usize) -> Result<Vec<PathBuf>, String> {
    let mut autos: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(PREFIX) && n.ends_with(".db"))
        })
        .collect();
    autos.sort();
    let excess = autos.len().saturating_sub(keep);
    Ok(autos.into_iter().take(excess).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn writes_once_per_day_and_prunes() {
        let dir = std::env::temp_dir().join(format!("kaizen-backups-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("kaizen.db")).await.unwrap();
        let backups = dir.join("backups");
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("kaizen-manual.db"), b"x").unwrap();

        let d = |day| NaiveDate::from_ymd_opt(2026, 11, day).unwrap();
        for day in 1..=5 {
            assert!(run(&store, &backups, d(day), 3).await.unwrap().is_some());
        }
        assert!(run(&store, &backups, d(5), 3).await.unwrap().is_none());

        let mut names: Vec<String> = std::fs::read_dir(&backups)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "auto-20261103.db",
                "auto-20261104.db",
                "auto-20261105.db",
                "kaizen-manual.db"
            ]
        );
        assert!(run(&store, &backups, d(6), 0).await.unwrap().is_none());
        store.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}

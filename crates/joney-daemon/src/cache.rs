//! Keeping the media cache inside its cap.
//!
//! A downloaded medium is a file plus a row in the store that says where it is. The cache therefore
//! cannot be trimmed by size alone: deleting a file a row still points at leaves a message that says
//! it is downloaded and opens nothing, which reads as a bug in the app rather than a cache eviction.
//! So the sweep only takes files no row mentions, oldest first, and stops as soon as the cache is
//! back under the cap.
//!
//! The store file itself is never trimmed. That is the user's data - every message they have - and a
//! retention policy for it is their decision, not this side's.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::state::Daemon;

/// One file in the cache, with the two things the sweep needs to know.
pub struct Entry {
    pub path: PathBuf,
    pub size: u64,
    pub modified: std::time::SystemTime,
}

/// Which files to delete to get back under `cap`, oldest first.
///
/// Pure on purpose: the ordering rule and the referenced rule are what a test can get wrong, and both
/// are decided here without touching a disk. A referenced file is skipped rather than counted, so a
/// cache made entirely of referenced files stays over its cap instead of deleting something the store
/// still needs - the cap is a target, not a promise to break the app to hit.
pub fn sweep_plan(entries: Vec<Entry>, referenced: &HashSet<String>, cap: u64) -> Vec<PathBuf> {
    let mut total: u64 = entries.iter().map(|e| e.size).sum();
    if total <= cap {
        return Vec::new();
    }
    let mut ordered = entries;
    ordered.sort_by(|a, b| a.modified.cmp(&b.modified).then_with(|| a.path.cmp(&b.path)));
    let mut doomed = Vec::new();
    for entry in ordered {
        if total <= cap {
            break;
        }
        if referenced.contains(&entry.path.to_string_lossy().to_string()) {
            continue;
        }
        total = total.saturating_sub(entry.size);
        doomed.push(entry.path);
    }
    doomed
}

/// How much of the cache to keep, in bytes.
///
/// `media_cache_mb` of zero means the default rather than "no cache": a setting that silently deletes
/// every download would be a worse surprise than a cache the user has to empty by hand.
pub fn cap_bytes(daemon: &Daemon) -> u64 {
    let mb = daemon
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .daemon
        .media_cache_mb;
    let mb = if mb == 0 { crate::config::DEFAULT_MEDIA_CACHE_MB } else { mb };
    mb.saturating_mul(1024 * 1024)
}

/// Walk the media directory, then delete what the plan says.
///
/// Off the runtime on purpose. This reads sqlite and walks a directory, and both block: a few
/// thousand files is nothing to a background thread and is a stall to whatever else the runtime is
/// doing - and the caller is a download path, where a stall shows up as a slow download and nobody
/// would think to look in the cache sweep for it.
pub async fn prune(daemon: &Arc<Daemon>) -> (u64, usize) {
    let daemon = daemon.clone();
    tokio::task::spawn_blocking(move || sweep(&daemon))
        .await
        .unwrap_or((0, 0))
}

/// The blocking half, called from `spawn_blocking`.
fn sweep(daemon: &Daemon) -> (u64, usize) {
    let dir = daemon
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .media_dir();
    let referenced = daemon.store.referenced_files().unwrap_or_default();
    let mut entries = Vec::new();
    collect(&dir, &mut entries);
    let doomed = sweep_plan(entries, &referenced, cap_bytes(daemon));
    let mut freed = 0;
    let mut count = 0;
    for path in doomed {
        // Only a file that actually went frees anything: the log line says how much came back, and
        // a delete that failed while the bytes stayed on disk would make it a lie.
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if std::fs::remove_file(&path).is_ok() {
            freed += size;
            count += 1;
        }
    }
    if count > 0 {
        tracing::info!(files = count, bytes = freed, "trimmed the media cache");
    }
    (freed, count)
}

fn collect(dir: &Path, out: &mut Vec<Entry>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            collect(&path, out);
            continue;
        }
        let Ok(modified) = meta.modified() else { continue };
        out.push(Entry { path, size: meta.len(), modified });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn entry(name: &str, size: u64, secs: u64) -> Entry {
        Entry { path: PathBuf::from(name), size, modified: at(secs) }
    }

    #[test]
    fn under_the_cap_nothing_is_deleted() {
        let plan = sweep_plan(vec![entry("a", 10, 1), entry("b", 10, 2)], &HashSet::new(), 100);
        assert!(plan.is_empty(), "a cache inside its cap is left alone");
    }

    #[test]
    fn the_oldest_go_first_and_only_until_the_cap_is_met() {
        let entries = vec![entry("old", 40, 1), entry("mid", 40, 2), entry("new", 40, 3)];
        let plan = sweep_plan(entries, &HashSet::new(), 80);
        assert_eq!(plan, vec![PathBuf::from("old")], "one file, and it is the oldest");
    }

    #[test]
    fn a_file_the_store_still_points_at_is_never_taken() {
        // The referenced file is the oldest, so a sweep that only sorted by age would take it first.
        let mut referenced = HashSet::new();
        referenced.insert(String::from("old"));
        let entries = vec![entry("old", 40, 1), entry("mid", 40, 2), entry("new", 40, 3)];
        let plan = sweep_plan(entries, &referenced, 80);
        assert_eq!(plan, vec![PathBuf::from("mid")], "the referenced file stays and the next one goes");
    }

    #[test]
    fn a_cache_of_referenced_files_stays_over_its_cap() {
        let mut referenced = HashSet::new();
        referenced.insert(String::from("a"));
        let plan = sweep_plan(vec![entry("a", 500, 1)], &referenced, 100);
        assert!(plan.is_empty(), "the cap is a target, not a reason to break the app");
    }
}

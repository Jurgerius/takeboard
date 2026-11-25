//! Watching the session's `Audio Files` folder for new recordings.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use tokio::sync::mpsc;

use crate::name::{self, TakeName};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileEvent {
    /// A file appeared (reported once per path).
    Created {
        path: PathBuf,
        at: SystemTime,
    },
    /// Content or metadata of a file changed (recording in progress, header update).
    Modified {
        path: PathBuf,
        at: SystemTime,
    },
    Removed {
        path: PathBuf,
        at: SystemTime,
    },
}

impl FileEvent {
    pub fn path(&self) -> &Path {
        match self {
            Self::Created { path, .. }
            | Self::Modified { path, .. }
            | Self::Removed { path, .. } => path,
        }
    }
}

/// Watches one folder (non-recursive). Files that exist when watching starts are not
/// reported as created.
pub struct FolderWatcher {
    _watcher: RecommendedWatcher,
    dir: PathBuf,
    rx: mpsc::UnboundedReceiver<notify::Result<notify::Event>>,
    seen: HashSet<PathBuf>,
    pending: Vec<FileEvent>,
}

impl FolderWatcher {
    pub fn new(dir: &Path) -> notify::Result<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut watcher = notify::recommended_watcher(move |ev| {
            let _ = tx.send(ev);
        })?;
        watcher.watch(dir, RecursiveMode::NonRecursive)?;
        let seen = std::fs::read_dir(dir)
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        Ok(Self {
            _watcher: watcher,
            dir: dir.to_path_buf(),
            rx,
            seen,
            pending: Vec::new(),
        })
    }

    /// Next file event. `None` when the watcher stopped. Errors from the OS backend are
    /// returned so the caller can report "folder watching lost".
    pub async fn next(&mut self) -> Option<notify::Result<FileEvent>> {
        loop {
            if !self.pending.is_empty() {
                return Some(Ok(self.pending.remove(0)));
            }
            let ev = match self.rx.recv().await? {
                Ok(ev) => ev,
                Err(e) => return Some(Err(e)),
            };
            let at = SystemTime::now();
            for path in ev.paths {
                // FSEvents also reports the watched folder itself and subfolders.
                if path == self.dir || path.is_dir() {
                    continue;
                }
                let exists = path.exists();
                let out = match ev.kind {
                    EventKind::Remove(_) => {
                        // Report each removal once (FSEvents may repeat it).
                        if !self.seen.remove(&path) {
                            continue;
                        }
                        FileEvent::Removed { path, at }
                    }
                    // macOS FSEvents may report a new file as Create, Modify or a rename;
                    // the first sighting of an existing path counts as creation.
                    EventKind::Create(_)
                    | EventKind::Modify(_)
                    | EventKind::Any
                    | EventKind::Other => {
                        if !exists {
                            if self.seen.remove(&path) {
                                FileEvent::Removed { path, at }
                            } else {
                                continue;
                            }
                        } else if self.seen.insert(path.clone()) {
                            FileEvent::Created { path, at }
                        } else {
                            FileEvent::Modified { path, at }
                        }
                    }
                    EventKind::Access(_) => continue,
                };
                self.pending.push(out);
            }
        }
    }
}

/// A take file found on disk.
#[derive(Clone, Debug)]
pub struct TakeFile {
    pub path: PathBuf,
    pub name: TakeName,
    /// Birth time when the file system has it, otherwise modification time.
    pub created: Option<SystemTime>,
}

/// All take files in `dir` (edit clips and other files are skipped).
pub fn scan_takes(dir: &Path) -> std::io::Result<Vec<TakeFile>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        if let name::ParsedName::Take(name) = name::parse(file_name) {
            let meta = entry.metadata().ok();
            let created = meta
                .as_ref()
                .and_then(|m| m.created().or_else(|_| m.modified()).ok());
            out.push(TakeFile {
                path: entry.path(),
                name,
                created,
            });
        }
    }
    Ok(out)
}

/// Take of the newest file recorded on `track` (rule 4 in CLAUDE.md: take number = suffix
/// of the newest file on the reference track). Ties are broken by the higher take number.
pub fn latest_take(takes: &[TakeFile], track: &str) -> Option<TakeFile> {
    takes
        .iter()
        .filter(|t| t.name.track == track)
        .max_by_key(|t| (t.created, t.name.take))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tf(track: &str, take: u32, secs: u64) -> TakeFile {
        TakeFile {
            path: PathBuf::from(format!("{track}_{take:02}.wav")),
            name: TakeName {
                track: track.into(),
                take,
                channel: None,
            },
            created: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)),
        }
    }

    #[test]
    fn latest_take_is_newest_file_not_highest_number() {
        let takes = vec![
            tf("Vn1", 1, 10),
            tf("Vn1", 7, 20),
            tf("Vn1", 3, 30),
            tf("Decca", 9, 40),
        ];
        assert_eq!(latest_take(&takes, "Vn1").unwrap().name.take, 3);
        assert_eq!(latest_take(&takes, "Decca").unwrap().name.take, 9);
        assert!(latest_take(&takes, "Va").is_none());
    }

    #[tokio::test]
    async fn reports_new_files_once() {
        let dir = std::env::temp_dir().join(format!("tb-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Old_01.wav"), b"x").unwrap();
        // Canonicalize: on macOS the temp dir is behind a /private symlink.
        let dir = dir.canonicalize().unwrap();

        let mut w = FolderWatcher::new(&dir).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        let path = dir.join("Vn1_01.wav");
        std::fs::write(&path, b"RIFF").unwrap();

        let ev = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match w.next().await {
                    Some(Ok(FileEvent::Created { path, .. })) => break path,
                    Some(_) => {}
                    None => panic!("watcher stopped"),
                }
            }
        })
        .await
        .expect("file event within 5 s");
        assert_eq!(ev, path);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

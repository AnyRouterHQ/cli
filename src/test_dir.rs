//! A temp directory for unit tests that deletes itself on drop, so a test run
//! leaves nothing behind in the system temp dir, even when a test panics.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug)]
pub(crate) struct TestDir(PathBuf);

impl TestDir {
    /// A fresh empty directory named `<prefix>-<pid>-<n>`.
    pub(crate) fn new(prefix: &str) -> TestDir {
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TestDir(dir)
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_directory_is_gone_once_the_guard_drops() {
        // WHY: tests leaked hundreds of anyr-* dirs into /tmp per run.
        let dir = TestDir::new("anyr-testdir-selfcheck");
        let path = dir.to_path_buf();
        std::fs::write(path.join("f"), "x").unwrap();
        assert!(path.exists());
        drop(dir);
        assert!(!path.exists());
    }
}

//! A carboy source for the tests that run programs from an image: carboy's test tree gives every
//! file mode 0644, and a program needs an execute bit to run.

use belljar_image::build::{Source, SourceEntry, SourceError, SourceFile};
use belljar_testkit::image::FakeTree;

/// A fake tree whose files named in `exec` have mode 0755: carboy's test tree gives every file
/// 0644, and a program needs an execute bit to run.
pub struct WithModes {
    tree: FakeTree,
    exec: Vec<Vec<u8>>,
}

impl WithModes {
    /// `tree`, with mode 0755 for each of `exec`.
    pub fn new(tree: FakeTree, exec: &[&str]) -> WithModes {
        WithModes {
            tree,
            exec: exec.iter().map(|p| p.as_bytes().to_vec()).collect(),
        }
    }
}

impl Source for WithModes {
    fn list(&self, path: &[u8]) -> Result<Vec<SourceEntry>, SourceError> {
        let mut entries = self.tree.list(path)?;
        for e in &mut entries {
            let full = if path.is_empty() {
                e.name.clone()
            } else {
                [path, b"/", &e.name].concat()
            };
            if self.exec.contains(&full) {
                e.mode = 0o755;
            }
        }
        Ok(entries)
    }
    fn open(&self, path: &[u8]) -> Result<Box<dyn SourceFile + '_>, SourceError> {
        self.tree.open(path)
    }
    fn read_link(&self, path: &[u8]) -> Result<Vec<u8>, SourceError> {
        self.tree.read_link(path)
    }
}

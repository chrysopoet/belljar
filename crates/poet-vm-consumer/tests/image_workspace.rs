//! A host caches reads against immutable snapshots.

use std::{fs, path::PathBuf};

use poet_vm_image::workspace::Delta;
use poet_vm_layer::{MappedImage, snapshot};

#[test]
fn affected_calls_include_newly_satisfied_misses_and_exclude_unchanged_files() {
    use poet_vm_image::{Access, ReadSet};
    use std::sync::atomic::AtomicU64;

    let project = Project::new("drift");
    let src = project.0.join("src");
    for path in ["moved", "deleted", "kept"] {
        fs::write(src.join(path), path).unwrap();
    }
    let old = project.image("old");
    fs::rename(src.join("moved"), src.join("new")).unwrap();
    fs::remove_file(src.join("deleted")).unwrap();
    fs::write(src.join("created"), "now").unwrap();
    fs::write(src.join("kept"), "kept").unwrap();
    let new = project.image("new");
    let (a, b) = (old.image(), new.image());
    let delta = Delta::between(&a, &b, true).unwrap().unwrap();
    let bits = [const { [AtomicU64::new(0)] }; 3];
    let sets = bits.each_ref().map(|words| ReadSet::new(words, &[]));
    for (set, path) in sets.iter().zip(["moved", "deleted", "kept"]) {
        let entry = a.find(path.as_bytes()).unwrap().unwrap();
        set.record(Access::Read, entry.number());
    }
    let room = [AtomicU64::new(0)];
    let miss = ReadSet::new(&[], &room);
    miss.record_miss(&[b"created"]);
    let calls = [(1, &sets[0]), (2, &sets[1]), (3, &sets[2]), (4, &miss)];
    assert_eq!(delta.stale_calls(&a, &calls).unwrap(), Some(vec![1, 2, 4]));
    assert_eq!(delta.stale_calls(&b, &calls).unwrap(), None);
    miss.record_miss(&[b"overflow"]);
    assert_eq!(delta.stale_calls(&a, &calls).unwrap(), None);
}

struct Project(PathBuf);

#[test]
fn search_observations_match_a_full_rescan() {
    let project = Project::new("search");
    let src = project.0.join("src");
    fs::create_dir(src.join("lib")).unwrap();
    fs::write(src.join("lib/a"), "one").unwrap();
    fs::write(src.join("changed"), "before").unwrap();
    fs::write(src.join("stable"), "same").unwrap();
    let old = project.image("old");
    fs::rename(src.join("lib/a"), src.join("lib/b")).unwrap();
    fs::write(src.join("changed"), "after").unwrap();
    fs::create_dir(src.join("lib/sub")).unwrap();
    let new = project.image("new");
    let (a, b) = (old.image(), new.image());
    let delta = Delta::between(&a, &b, true).unwrap().unwrap();
    assert!(delta.observations(&b, &a).unwrap().is_none());
    let changes = delta.observations(&a, &b).unwrap().unwrap();
    assert_eq!(changes.objects.len(), 4);
    for path in ["lib/a", "lib/b", "lib/sub", "changed", "stable"] {
        let path = path.as_bytes();
        let left = a.find(path).unwrap().map(|e| e.digest());
        let right = b.find(path).unwrap().map(|e| e.digest());
        let object = changes.objects.iter().find(|o| o.path == path);
        assert_eq!(object.is_some(), left != right);
        if let Some(o) = object {
            assert_eq!(o.before.map(|e| e.digest()), left);
            assert_eq!(o.after.map(|e| e.digest()), right);
        }
        assert_eq!(
            changes.satisfied.contains(path),
            left.is_none() && right.is_some()
        );
    }
    for path in ["", "lib", "lib/sub"] {
        let path = path.as_bytes();
        let scan = |image: &poet_vm_image::Image<'_>| {
            image.find(path).unwrap().map(|folder| {
                image
                    .list(&folder)
                    .unwrap()
                    .map(|child| {
                        let entry = child.unwrap();
                        (entry.name().to_vec(), entry.kind())
                    })
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(changes.listings.contains(path), scan(&a) != scan(&b));
    }
}

impl Project {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("carboy-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("src")).unwrap();
        Self(path)
    }

    fn image(&self, name: &str) -> MappedImage {
        let path = self.0.join(name);
        snapshot(
            &poet_vm_layer::walk::DirSource::new(self.0.join("src")),
            &path,
        )
        .unwrap();
        MappedImage::open(&path).unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn compounder_rechecks_search_scope_and_configuration() {
    let project = Project::new("reuse");
    let src = project.0.join("src");
    fs::create_dir(src.join("lib")).unwrap();
    fs::write(src.join("lib/a"), "f").unwrap();
    fs::write(src.join("config"), "one").unwrap();
    fs::write(src.join("library"), "independent").unwrap();
    let old = project.image("old");
    fs::rename(src.join("lib/a"), src.join("lib/b")).unwrap();
    fs::write(src.join("lib/caller"), "f()").unwrap();
    fs::write(src.join("config"), "two").unwrap();
    let new = project.image("new");
    let (a, b) = (old.image(), new.image());
    assert!(Delta::between(&a, &b, false).unwrap().is_none());
    let delta = Delta::between(&a, &b, true).unwrap().unwrap();
    assert_eq!(delta.revision(), b.digest());
    assert!(!delta.reusable(a.digest(), None));
    assert!(!delta.reusable(b.digest(), Some(&[b"library"])));
    for path in ["lib/a", "lib/b", "lib/caller", "config", "library"] {
        let read = |image: &poet_vm_image::Image<'_>| {
            image
                .find(path.as_bytes())
                .unwrap()
                .map(|entry| entry.digest())
        };
        assert_eq!(
            delta.reusable(a.digest(), Some(&[path.as_bytes()])),
            read(&a) == read(&b)
        );
    }
    assert!(!delta.reusable(a.digest(), Some(&[b"lib"])));
    assert!(!delta.reusable(a.digest(), Some(&[b"../outside"])));
}

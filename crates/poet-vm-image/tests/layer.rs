//! Layers (ADR k7qa): a model file system and a layer get the same generated operations; the
//! layer must accept exactly what the model accepts, show the same tree with the same times, and
//! give a changeset that turns the image into the model. With a small budget it spills, and the
//! spilled file gives the same changeset. Each operation happens at its own time, so every time a
//! layer gives is checked against the operation that last changed the path (ADR k7qa).

use std::cell::Cell;
use std::collections::BTreeMap;

thread_local! {
    /// Folder renames the model accepted on this thread. Each test runs on its own thread, so a
    /// test counts only its own renames, whatever else runs.
    static FOLDER_RENAMES: Cell<usize> = const { Cell::new(0) };
}

use poet_vm_image::layer::{Capacity, Change, Layer, LayerError, LayerView, time_of};
use poet_vm_image::{Image, Kind, PAGE};
use poet_vm_testkit::image::{Cases, FakeTree, Node, image_of};

#[derive(Debug, Clone, PartialEq, Eq)]
enum M {
    File(Vec<u8>, u32),
    Folder(u32),
    Symlink(Vec<u8>),
    Node(Kind, u32),
}

/// An entry of the model: what it is, its modification time, and whether it is an entry of the
/// image, which keeps the image's number wherever it is renamed. Only the first two are compared.
#[derive(Debug, Clone)]
struct E(M, i64, bool);

impl PartialEq for E {
    fn eq(&self, o: &E) -> bool {
        self.0 == o.0 && self.1 == o.1
    }
}

type Model = BTreeMap<Vec<u8>, E>;

fn model_of(tree: &FakeTree, image: &Image<'_>) -> Model {
    tree.nodes()
        .iter()
        .filter_map(|(p, n)| {
            let node = match n {
                Node::File(b, m) => M::File(b.clone(), *m),
                Node::Folder(m) => M::Folder(*m),
                Node::Symlink(t) => M::Symlink(t.clone()),
                Node::Fifo(m) => M::Node(Kind::Fifo, *m),
                Node::Socket(m) => M::Node(Kind::Socket, *m),
                Node::Other => return None,
            };
            let time = time_of(&image.find(p).unwrap().unwrap());
            Some((p.clone(), E(node, time, true)))
        })
        .collect()
}

fn under(p: &[u8], folder: &[u8]) -> bool {
    p.len() > folder.len() && p.starts_with(folder) && p[folder.len()] == b'/'
}

fn parent(p: &[u8]) -> Vec<u8> {
    match p.iter().rposition(|&b| b == b'/') {
        Some(i) => p[..i].to_vec(),
        None => Vec::new(),
    }
}

fn is_folder(m: &Model, p: &[u8]) -> bool {
    p.is_empty() || matches!(m.get(p), Some(E(M::Folder(_), ..)))
}

fn children(m: &Model, p: &[u8]) -> usize {
    m.keys().filter(|k| !k.is_empty() && parent(k) == p).count()
}

#[derive(Debug, Clone)]
enum Op {
    Create(Vec<u8>),
    Mkdir(Vec<u8>),
    Symlink(Vec<u8>, Vec<u8>),
    MakeNode(Vec<u8>, Kind),
    Write(Vec<u8>, u64, Vec<u8>),
    Truncate(Vec<u8>, u64),
    Remove(Vec<u8>),
    Rename(Vec<u8>, Vec<u8>),
    Chmod(Vec<u8>, u32),
    SetTime(Vec<u8>),
}

/// Applies `op`, made at time `t`, to the model, if the model accepts it; says whether it did.
/// `image` is the image's own tree.
fn model_apply(m: &mut Model, image: &Model, op: &Op, t: i64) -> bool {
    match op {
        Op::Create(p) | Op::Mkdir(p) | Op::Symlink(p, _) | Op::MakeNode(p, _) => {
            if !is_folder(m, &parent(p)) || m.contains_key(p) {
                return false;
            }
            let node = match op {
                Op::Create(_) => M::File(Vec::new(), 0o644),
                Op::Mkdir(_) => M::Folder(0o755),
                Op::Symlink(_, t) => M::Symlink(t.clone()),
                Op::MakeNode(_, kind) => M::Node(*kind, 0o644),
                _ => unreachable!(),
            };
            m.insert(p.clone(), E(node, t, false));
            true
        }
        Op::Write(p, off, data) => match m.get_mut(p) {
            Some(E(M::File(b, _), time, _)) => {
                let end = *off as usize + data.len();
                if b.len() < end {
                    b.resize(end, 0);
                }
                b[*off as usize..end].copy_from_slice(data);
                *time = t;
                true
            }
            _ => false,
        },
        Op::Truncate(p, len) => match m.get_mut(p) {
            Some(E(M::File(b, _), time, _)) => {
                b.resize(*len as usize, 0);
                *time = t;
                true
            }
            _ => false,
        },
        Op::SetTime(p) => match m.get_mut(p) {
            Some(e) => {
                e.1 = t;
                true
            }
            None => false,
        },
        Op::Remove(p) => match m.get(p) {
            Some(E(M::Folder(_), ..)) if children(m, p) > 0 => false,
            Some(_) => {
                m.remove(p);
                true
            }
            None => false,
        },
        Op::Rename(from, to) => {
            // As POSIX: renaming an entry to itself succeeds and does nothing.
            if from == to {
                return m.contains_key(from);
            }
            match m.get(from) {
                Some(E(M::File(..) | M::Symlink(_) | M::Node(..), ..)) => {}
                Some(E(M::Folder(_), ..)) => {
                    let done = model_rename_folder(m, image, from, to);
                    FOLDER_RENAMES.with(|n| n.set(n.get() + usize::from(done)));
                    return done;
                }
                None => return false,
            }
            if !is_folder(m, &parent(to)) || matches!(m.get(to), Some(E(M::Folder(_), ..))) {
                return false;
            }
            // The entry keeps its time, as `rename` does.
            let n = m.remove(from).unwrap();
            m.insert(to.clone(), n);
            true
        }
        Op::Chmod(p, mode) => match m.get_mut(p) {
            Some(E(M::File(_, md), time, _))
            | Some(E(M::Folder(md), time, _))
            | Some(E(M::Node(_, md), time, _)) => {
                *md = *mode;
                *time = t;
                true
            }
            Some(E(M::Symlink(_), time, _)) => {
                *time = t;
                true
            }
            None => false,
        },
    }
}

/// A folder is renamed when the layer made it: the image has no entry at its path, and no entry
/// under it is the image's; `to` is free or an empty folder (ADR k7qa).
fn model_rename_folder(m: &mut Model, image: &Model, from: &[u8], to: &[u8]) -> bool {
    if under(to, from) || !is_folder(m, &parent(to)) || image.contains_key(from) {
        return false;
    }
    match m.get(to) {
        None => {}
        Some(E(M::Folder(_), ..)) if children(m, to) == 0 => {}
        Some(_) => return false,
    }
    let moved: Vec<Vec<u8>> = m
        .keys()
        .filter(|k| k.as_slice() == from || under(k, from))
        .cloned()
        .collect();
    if moved.iter().any(|k| m[k].2) {
        return false;
    }
    m.remove(to);
    for k in moved {
        let e = m.remove(&k).unwrap();
        m.insert([to, &k[from.len()..]].concat(), e);
    }
    true
}

fn layer_apply(l: &mut Layer<'_, '_, '_>, op: &Op, t: i64) -> Result<(), LayerError> {
    match op {
        Op::Create(p) => l.create_file(p, 0o644, t),
        Op::Mkdir(p) => l.mkdir(p, 0o755, t),
        Op::Symlink(p, target) => l.symlink(p, target, t),
        Op::MakeNode(p, Kind::Fifo) => l.make_fifo(p, 0o644, t),
        Op::MakeNode(p, _) => l.make_socket(p, 0o644, t),
        Op::Write(p, off, d) => l.write(p, *off, d, t),
        Op::Truncate(p, len) => l.truncate(p, *len, t),
        Op::Remove(p) => l.remove(p),
        Op::Rename(a, b) => l.rename(a, b),
        Op::Chmod(p, mode) => l.chmod(p, *mode, t),
        Op::SetTime(p) => l.set_time(p, t),
    }
}

/// The layer's file: what a host writes when it spills, and the tables and header at a flush.
struct FileMirror(Vec<u8>);

impl FileMirror {
    fn spill(&mut self, l: &mut Layer<'_, '_, '_>, first: u32, count: u32) {
        let lay = l.layout();
        let from = (lay.data_off + u64::from(first) * PAGE) as usize;
        let to = from + count as usize * PAGE as usize;
        self.0[from..to].copy_from_slice(&l.bytes_of()[from..to]);
        l.spilled(first, count).unwrap();
    }

    /// Writes what a flush writes: the resident data pages, the tables in the second slot, then
    /// the header naming that slot.
    fn flush(&mut self, l: &Layer<'_, '_, '_>) {
        let lay = l.layout();
        let b = l.bytes_of();
        let (used, spilled) = l.data_pages();
        let from = (lay.data_off + u64::from(spilled) * PAGE) as usize;
        let to = (lay.data_off + u64::from(used) * PAGE) as usize;
        self.0[from..to].copy_from_slice(&b[from..to]);
        let slot = lay.total as usize;
        self.0[slot..slot + lay.tables_len as usize]
            .copy_from_slice(&b[PAGE as usize..lay.data_off as usize]);
        self.0[..PAGE as usize].copy_from_slice(&b[..PAGE as usize]);
        self.0[104..112].copy_from_slice(&lay.total.to_le_bytes());
    }
}

fn run_op(
    l: &mut Layer<'_, '_, '_>,
    file: &mut FileMirror,
    op: &Op,
    t: i64,
) -> Result<(), LayerError> {
    loop {
        match layer_apply(l, op, t) {
            Err(LayerError::NeedsSpill { first, count }) => file.spill(l, first, count),
            other => return other,
        }
    }
}

/// The tree a layer shows, as a model.
fn visible(view: &LayerView<'_, '_, '_>) -> Model {
    let mut out = Model::new();
    let mut todo = vec![Vec::<u8>::new()];
    while let Some(folder) = todo.pop() {
        let mut found = Vec::new();
        view.list(&folder, &mut |name, s| found.push((name.to_vec(), s)))
            .unwrap();
        for (name, s) in found {
            let p = if folder.is_empty() {
                name
            } else {
                [&folder[..], b"/", &name[..]].concat()
            };
            let node = match s.kind {
                Kind::Folder => {
                    todo.push(p.clone());
                    M::Folder(s.mode)
                }
                Kind::File => {
                    let mut b = vec![0u8; s.size as usize];
                    assert_eq!(view.read_at(&p, 0, &mut b).unwrap(), s.size as usize);
                    M::File(b, s.mode)
                }
                Kind::Symlink => M::Symlink(view.read_link(&p).unwrap().to_vec()),
                kind @ (Kind::Fifo | Kind::Socket) => {
                    assert_eq!(s.size, 0, "a node holds no data");
                    assert_eq!(
                        view.read_at(&p, 0, &mut [0u8; 4]),
                        Err(LayerError::NotAFile)
                    );
                    M::Node(kind, s.mode)
                }
            };
            assert_eq!(view.stat(&p).unwrap(), s, "stat and list agree");
            assert!(
                out.insert(p, E(node, s.modified, false)).is_none(),
                "a name listed twice"
            );
        }
    }
    out
}

/// The image's tree with the changeset applied.
fn applied(image_model: &Model, view: &LayerView<'_, '_, '_>) -> Model {
    let mut m = image_model.clone();
    let mut changes: Vec<(Vec<u8>, Option<E>)> = Vec::new();
    view.changes(&mut |path, c| {
        let node = match c {
            Change::Removed => None,
            Change::Folder { mode, modified } => Some(E(M::Folder(mode), modified, false)),
            Change::Symlink { target, modified } => {
                Some(E(M::Symlink(target.to_vec()), modified, false))
            }
            Change::File {
                mode,
                size,
                modified,
            } => {
                let mut b = vec![0u8; size as usize];
                view.read_at(path, 0, &mut b).unwrap();
                Some(E(M::File(b, mode), modified, false))
            }
            Change::Node {
                kind,
                mode,
                modified,
            } => Some(E(M::Node(kind, mode), modified, false)),
        };
        changes.push((path.to_vec(), node));
    })
    .unwrap();
    // Removals deepest first, then the rest shallowest first.
    let mut removed: Vec<_> = changes.iter().filter(|c| c.1.is_none()).collect();
    removed.sort_by(|a, b| b.0.cmp(&a.0));
    for (p, _) in removed {
        m.remove(p);
    }
    let mut made: Vec<_> = changes.iter().filter(|c| c.1.is_some()).collect();
    made.sort_by(|a, b| a.0.cmp(&b.0));
    for (p, n) in made {
        m.insert(p.clone(), n.clone().unwrap());
    }
    m
}

fn gen_op(cases: &mut Cases, m: &Model) -> Op {
    let paths: Vec<Vec<u8>> = m.keys().cloned().collect();
    let folders: Vec<Vec<u8>> = std::iter::once(Vec::new())
        .chain(paths.iter().filter(|p| is_folder(m, p)).cloned())
        .collect();
    let any = |c: &mut Cases| -> Vec<u8> {
        if paths.is_empty() || c.below(5) == 0 {
            let f = &folders[c.below(folders.len() as u64) as usize];
            let n = c.name();
            if f.is_empty() {
                n
            } else {
                [&f[..], b"/", &n[..]].concat()
            }
        } else {
            paths[cases_index(c, paths.len())].clone()
        }
    };
    let size = |c: &mut Cases| -> u64 {
        match c.below(4) {
            0 => c.below(100),
            1 => c.below(PAGE),
            2 => PAGE * c.below(3) + c.below(PAGE),
            _ => c.below(4 * PAGE),
        }
    };
    match cases.below(12) {
        11 => Op::MakeNode(
            any(cases),
            if cases.below(2) == 0 {
                Kind::Fifo
            } else {
                Kind::Socket
            },
        ),
        9 => Op::SetTime(any(cases)),
        // A folder of the model renamed, the layer's own or the image's.
        10 => {
            let f = &folders[cases.below(folders.len() as u64) as usize];
            Op::Rename(f.clone(), any(cases))
        }
        0 => Op::Create(any(cases)),
        1 => Op::Mkdir(any(cases)),
        2 => Op::Symlink(any(cases), b"some/target".to_vec()),
        3 | 4 => {
            let p = any(cases);
            let off = size(cases);
            let len = size(cases).min(3 * PAGE) as usize;
            let byte = cases.below(256) as u8;
            Op::Write(p, off, vec![byte; len])
        }
        5 => Op::Truncate(any(cases), size(cases)),
        6 => Op::Remove(any(cases)),
        7 => Op::Rename(any(cases), any(cases)),
        _ => Op::Chmod(any(cases), 0o600 + cases.below(0o177) as u32),
    }
}

fn cases_index(c: &mut Cases, n: usize) -> usize {
    c.below(n as u64) as usize
}

/// The time of the `i`th operation: after every time in the image, and distinct.
fn time(i: usize) -> i64 {
    2_000_000_000_000_000_000 + i as i64 * 1_000
}

/// Runs `ops` generated operations; returns the layer file and how many spills it took.
fn check(seed: u64, ops: usize, budget: u32) -> (Vec<u8>, Vec<u8>, usize) {
    let mut cases = Cases::new(seed);
    let mut tree = cases.tree(40);
    // A file of several pages, so copy-up by page is exercised.
    tree.file(
        b"big.bin",
        &(0..5 * PAGE as usize)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>(),
    );
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    let image_model = model_of(&tree, &image);
    let mut model = image_model.clone();
    let cap = Capacity {
        entries: 4096,
        path_bytes: 1 << 20,
        extents: 4096,
        data_pages: 1024,
    };
    let lay = poet_vm_image::layer::LayerLayout::new(cap).unwrap();
    let mut mem = vec![0u8; lay.total as usize];
    let mut file = FileMirror(vec![0u8; (lay.total + lay.tables_len) as usize]);
    let mut layer = Layer::new(&mut mem, &image, cap, budget).unwrap();
    let mut spills = 0;
    for i in 0..ops {
        let op = gen_op(&mut cases, &model);
        let t = time(i);
        let accepted = model_apply(&mut model, &image_model, &op, t);
        let before = layer.data_pages().1;
        let got = run_op(&mut layer, &mut file, &op, t);
        spills += usize::from(layer.data_pages().1 != before);
        assert_eq!(
            got.is_ok(),
            accepted,
            "seed {seed} op {i} {op:?}: the layer said {got:?}"
        );
    }
    let view = layer.view();
    view.verify().unwrap();
    assert_eq!(
        visible(&view),
        model,
        "seed {seed}: the tree through the layer"
    );
    assert_eq!(
        applied(&image_model, &view),
        model,
        "seed {seed}: the changeset"
    );
    image_bytes_are_what_a_read_gives(&view, &model, seed);
    file.flush(&layer);
    let from_file = LayerView::open(&file.0, &image).unwrap();
    from_file.verify().unwrap();
    assert_eq!(
        applied(&image_model, &from_file),
        model,
        "seed {seed}: the changeset from the file"
    );
    (bytes.clone(), file.0, spills)
}

/// ADR w5ne: wherever the layer gives the image's bytes for a file, they are the file's bytes
/// through the layer, whatever the generated operations did to it; a path that is not a file is
/// refused with its own error.
fn image_bytes_are_what_a_read_gives(view: &LayerView<'_, '_, '_>, model: &Model, seed: u64) {
    for (p, E(m, _, _)) in model {
        let M::File(want, _) = m else {
            assert_eq!(
                view.find_image_bytes(p),
                Err(LayerError::NotAFile),
                "seed {seed} {p:?}"
            );
            continue;
        };
        if let Some(bytes) = view.find_image_bytes(p).unwrap() {
            assert_eq!(bytes, &want[..], "seed {seed} {p:?}: the image's bytes");
        }
    }
    assert_eq!(
        view.find_image_bytes(b"no/such/path"),
        Err(LayerError::NotFound)
    );
}

/// ADR w5ne: a file the layer has not written is the image's bytes; a new mode or time keeps
/// them; any write, a shorter size, or a new file does not.
#[test]
fn a_file_the_layer_has_not_written_is_the_images_bytes() {
    let mut tree = FakeTree::new();
    let big: Vec<u8> = (0..3 * PAGE as usize).map(|i| (i % 253) as u8).collect();
    tree.file(b"lib.so", &big);
    tree.file(b"moded.so", &big);
    tree.file(b"written.so", &big);
    tree.file(b"cut.so", &big);
    tree.file(b"same.so", &big);
    tree.file(b"small.txt", b"hello");
    tree.folder(b"dir");
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    let content = |p: &[u8]| image.content(&image.find(p).unwrap().unwrap()).unwrap();
    let (cap, mut mem) = small_layer(&image);
    let mut layer = Layer::new(&mut mem, &image, cap, 1 << 20).unwrap();
    layer.chmod(b"moded.so", 0o700, 5).unwrap();
    layer.write(b"written.so", PAGE, b"x", 6).unwrap();
    layer.truncate(b"cut.so", PAGE, 7).unwrap();
    layer.truncate(b"same.so", 3 * PAGE, 8).unwrap();
    layer.create_file(b"new.so", 0o644, 9).unwrap();
    layer.rename(b"lib.so", b"moved.so").unwrap();
    let view = layer.view();
    let at = |p: &[u8]| view.find_image_bytes(p).unwrap().map(|b| b.as_ptr());
    assert_eq!(at(b"small.txt"), Some(content(b"small.txt").as_ptr()));
    assert_eq!(at(b"moded.so"), Some(content(b"moded.so").as_ptr()));
    assert_eq!(at(b"same.so"), Some(content(b"same.so").as_ptr()));
    assert_eq!(at(b"moved.so"), Some(content(b"lib.so").as_ptr()));
    assert_eq!(at(b"written.so"), None);
    assert_eq!(at(b"cut.so"), None);
    assert_eq!(at(b"new.so"), None);
    assert_eq!(view.find_image_bytes(b"lib.so"), Err(LayerError::NotFound));
    assert_eq!(view.find_image_bytes(b"dir"), Err(LayerError::NotAFile));
}

#[test]
fn a_layer_does_what_a_file_system_does() {
    for seed in 0..60 {
        check(seed, 120, 1 << 20);
    }
    assert!(
        FOLDER_RENAMES.with(Cell::get) >= 10,
        "the generated operations renamed folders: {}",
        FOLDER_RENAMES.with(Cell::get)
    );
}

/// A change with its target owned, so changes of two sources compare and sort.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Owned {
    Removed,
    Folder(u32, i64),
    File(u32, u64, i64),
    Symlink(Vec<u8>, i64),
    Node(bool, u32, i64),
}

fn owned(c: Change<'_>) -> Owned {
    match c {
        Change::Removed => Owned::Removed,
        Change::Folder { mode, modified } => Owned::Folder(mode, modified),
        Change::File {
            mode,
            size,
            modified,
        } => Owned::File(mode, size, modified),
        Change::Symlink { target, modified } => Owned::Symlink(target.to_vec(), modified),
        Change::Node {
            kind,
            mode,
            modified,
        } => Owned::Node(kind == Kind::Fifo, mode, modified),
    }
}

/// The tree a model holds, as a folder in memory with the model's modes and times: the folder a
/// program that does not write through a layer leaves behind.
fn tree_of(model: &Model) -> FakeTree {
    let mut tree = FakeTree::new();
    for (p, E(m, t, _)) in model {
        match m {
            M::File(b, mode) => {
                tree.file(p, b).set_mode(p, *mode);
            }
            M::Folder(mode) => {
                tree.folder(p).set_mode(p, *mode);
            }
            M::Symlink(target) => {
                tree.symlink(p, target);
            }
            M::Node(Kind::Fifo, mode) => {
                tree.fifo(p).set_mode(p, *mode);
            }
            M::Node(_, mode) => {
                tree.socket(p).set_mode(p, *mode);
            }
        }
        let time = (
            t.div_euclid(1_000_000_000),
            t.rem_euclid(1_000_000_000) as u32,
        );
        tree.set_modified(p, time);
    }
    tree
}

/// Whether the layer's change of `p` leaves it as the image had it: the same kind, mode and
/// content, or the same symlink target. Only its times may differ.
fn left_as_it_was(
    image: &Image<'_>,
    view: &LayerView<'_, '_, '_>,
    p: &[u8],
    c: Change<'_>,
) -> bool {
    let Some(e) = image.find(p).unwrap() else {
        return false;
    };
    match c {
        Change::Removed => false,
        Change::Folder { mode, .. } => e.kind() == Kind::Folder && e.mode() == mode,
        Change::File { mode, size, .. } => {
            let mut b = vec![0u8; size as usize];
            view.read_at(p, 0, &mut b).unwrap();
            e.kind() == Kind::File && e.mode() == mode && image.content(&e).unwrap() == &b[..]
        }
        Change::Symlink { target, .. } => {
            e.kind() == Kind::Symlink && image.link_target(&e).unwrap() == target
        }
        Change::Node { kind, mode, .. } => e.kind() == kind && e.mode() == mode,
    }
}

/// How often the generated writes made each kind of change the diff must find.
#[derive(Debug, Default)]
struct Seen {
    renames: usize,
    folders_removed: usize,
    kinds_changed: usize,
    modes_only: usize,
    targets_changed: usize,
}

/// Several operations that make one change a single operation rarely makes: a folder of the image
/// removed with everything under it, a path that becomes another kind, a symlink given a new
/// target, a file given a new mode alone.
fn compound(cases: &mut Cases, m: &Model) -> Vec<Op> {
    let pick = |c: &mut Cases, of: &dyn Fn(&M) -> bool| -> Option<Vec<u8>> {
        let found: Vec<&Vec<u8>> = m.iter().filter(|(_, e)| of(&e.0)).map(|(p, _)| p).collect();
        (!found.is_empty()).then(|| found[c.below(found.len() as u64) as usize].clone())
    };
    match cases.below(5) {
        0 => {
            let Some(folder) = pick(cases, &|e| matches!(e, M::Folder(_))) else {
                return Vec::new();
            };
            let mut ops: Vec<Op> = m
                .keys()
                .filter(|k| under(k, &folder))
                .map(|k| Op::Remove(k.clone()))
                .collect();
            // Deepest first: a path sorts after the folders above it.
            ops.reverse();
            ops.push(Op::Remove(folder));
            ops
        }
        1 => match pick(cases, &|e| !matches!(e, M::Folder(_))) {
            Some(p) => vec![Op::Remove(p.clone()), Op::Mkdir(p)],
            None => Vec::new(),
        },
        2 => match pick(cases, &|e| matches!(e, M::File(..))) {
            Some(p) => vec![
                Op::Remove(p.clone()),
                Op::Symlink(p, b"another/target".to_vec()),
            ],
            None => Vec::new(),
        },
        3 => match pick(cases, &|e| matches!(e, M::Symlink(_))) {
            Some(p) => {
                let target = cases.name();
                vec![Op::Remove(p.clone()), Op::Symlink(p, target)]
            }
            None => Vec::new(),
        },
        _ => match pick(cases, &|e| matches!(e, M::File(..))) {
            Some(p) => vec![Op::Chmod(p, 0o600 + cases.below(0o177) as u32)],
            None => Vec::new(),
        },
    }
}

/// Writes generated operations through a layer, then makes the folder they leave a refreshed image
/// of the same line, and diffs the two images: the diff is the layer's changeset less the paths the
/// layer left as the image had them. A snapshot of the same folder, which is not of the line, gives
/// the same diff (ADR 3tun).
fn diff_check(seed: u64, ops: usize, seen: &mut Seen) {
    use poet_vm_image::build::{Previous, Refresh, refresh_with};
    let mut cases = Cases::new(seed);
    let mut tree = cases.tree(40);
    tree.file(b"deep/er/still/file.txt", b"under folders");
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    let image_model = model_of(&tree, &image);
    let mut model = image_model.clone();
    let cap = Capacity {
        entries: 4096,
        path_bytes: 1 << 20,
        extents: 4096,
        data_pages: 1024,
    };
    let lay = poet_vm_image::layer::LayerLayout::new(cap).unwrap();
    let mut mem = vec![0u8; lay.total as usize];
    let mut file = FileMirror(vec![0u8; (lay.total + lay.tables_len) as usize]);
    let mut layer = Layer::new(&mut mem, &image, cap, 1 << 20).unwrap();
    let mut t = 0;
    for _ in 0..ops {
        let batch = if cases.below(3) == 0 {
            compound(&mut cases, &model)
        } else {
            vec![gen_op(&mut cases, &model)]
        };
        for op in batch {
            t += 1;
            let accepted = model_apply(&mut model, &image_model, &op, time(t));
            let got = run_op(&mut layer, &mut file, &op, time(t));
            assert_eq!(got.is_ok(), accepted, "seed {seed} {op:?}: {got:?}");
            if accepted && matches!(&op, Op::Rename(a, b) if a != b) {
                seen.renames += 1;
            }
        }
    }
    let view = layer.view();
    let mut want = Vec::new();
    view.changes(&mut |p, c| {
        if !left_as_it_was(&image, &view, p, c) {
            want.push((p.to_vec(), owned(c)));
        }
    })
    .unwrap();
    want.sort();

    let folder = tree_of(&model);
    let sink = poet_vm_testkit::image::MemSink::new();
    let previous = Previous {
        image: &image,
        written: (0, 0),
    };
    let after_bytes = match refresh_with(previous, &folder, &sink, 1).unwrap() {
        Refresh::Made(_) => sink.into_bytes(),
        Refresh::Unchanged => bytes.clone(),
    };
    let after = Image::open_on(&after_bytes, &image).unwrap();
    let mut got = Vec::new();
    poet_vm_image::diff(&image, &after, &mut |p, c| got.push((p.to_vec(), owned(c)))).unwrap();
    got.sort();
    assert_eq!(
        got, want,
        "seed {seed}: the diff against the layer's changeset"
    );

    let fresh_bytes = image_of(&folder, 1);
    let fresh = Image::open(&fresh_bytes).unwrap();
    let mut of_snapshot = Vec::new();
    poet_vm_image::diff(&image, &fresh, &mut |p, c| {
        of_snapshot.push((p.to_vec(), owned(c)))
    })
    .unwrap();
    of_snapshot.sort();
    assert_eq!(
        of_snapshot, want,
        "seed {seed}: the diff of a snapshot not of the line"
    );

    for (p, c) in &got {
        let was = image.find(p).unwrap();
        let is = after.find(p).unwrap();
        match (was, is) {
            (Some(w), None) if w.kind() == Kind::Folder => seen.folders_removed += 1,
            (Some(w), Some(i)) if w.kind() != i.kind() => seen.kinds_changed += 1,
            (Some(w), Some(i)) if i.kind() == Kind::File && w.digest() == i.digest() => {
                seen.modes_only += 1
            }
            (Some(_), Some(i)) if i.kind() == Kind::Symlink => seen.targets_changed += 1,
            _ => {}
        }
        let _ = c;
    }
}

#[test]
fn the_diff_of_two_images_is_the_layers_changeset() {
    let mut seen = Seen::default();
    for seed in 0..60 {
        diff_check(seed, 60, &mut seen);
    }
    assert!(
        seen.renames >= 10
            && seen.folders_removed >= 10
            && seen.kinds_changed >= 10
            && seen.modes_only >= 10
            && seen.targets_changed >= 10,
        "the generated writes made each kind of change: {seen:?}"
    );
}

fn small_layer(image: &Image<'_>) -> (Capacity, Vec<u8>) {
    let cap = Capacity {
        entries: 256,
        path_bytes: 1 << 16,
        extents: 256,
        data_pages: 64,
    };
    let lay = poet_vm_image::layer::LayerLayout::new(cap).unwrap();
    let _ = image;
    (cap, vec![0u8; lay.total as usize])
}

/// ADR k7qa: a folder the layer made is renamed with everything under it, as a build
/// renames its session folder; the changeset holds only the new paths.
#[test]
fn a_layer_renames_a_folder_it_made() {
    let mut tree = FakeTree::new();
    tree.folder(b"target");
    tree.file(b"src.rs", b"fn main() {}");
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    let (cap, mut mem) = small_layer(&image);
    let mut l = Layer::new(&mut mem, &image, cap, 64).unwrap();
    l.mkdir(b"target/s-1-working", 0o755, 10).unwrap();
    l.mkdir(b"target/s-1-working/deps", 0o755, 11).unwrap();
    l.create_file(b"target/s-1-working/deps/a.bin", 0o644, 12)
        .unwrap();
    l.write(b"target/s-1-working/deps/a.bin", 0, b"state", 13)
        .unwrap();
    l.symlink(b"target/s-1-working/link", b"deps", 14).unwrap();
    l.create_file(b"target/s-1-working/gone", 0o644, 15)
        .unwrap();
    l.remove(b"target/s-1-working/gone").unwrap();
    l.rename(b"target/s-1-working", b"target/s-1-done").unwrap();
    assert_eq!(l.stat(b"target/s-1-working"), Err(LayerError::NotFound));
    let s = l.stat(b"target/s-1-done/deps/a.bin").unwrap();
    assert_eq!((s.size, s.modified), (5, 13), "data and time move");
    let mut buf = [0u8; 5];
    l.read_at(b"target/s-1-done/deps/a.bin", 0, &mut buf)
        .unwrap();
    assert_eq!(&buf, b"state");
    let mut names = Vec::new();
    l.list(b"target/s-1-done", &mut |n, _| names.push(n.to_vec()))
        .unwrap();
    names.sort();
    assert_eq!(names, vec![b"deps".to_vec(), b"link".to_vec()]);
    let mut changes = Vec::new();
    l.view()
        .changes(&mut |p, _| changes.push(p.to_vec()))
        .unwrap();
    changes.sort();
    assert_eq!(
        changes,
        vec![
            b"target/s-1-done".to_vec(),
            b"target/s-1-done/deps".to_vec(),
            b"target/s-1-done/deps/a.bin".to_vec(),
            b"target/s-1-done/link".to_vec(),
        ],
        "the old paths were never the image's, so the changeset leaves them out"
    );
    l.view().verify().unwrap();
    // Onto an empty folder, which it replaces; then back.
    l.mkdir(b"empty", 0o755, 20).unwrap();
    l.rename(b"target/s-1-done", b"empty").unwrap();
    assert!(l.stat(b"empty/deps/a.bin").is_ok());
    l.view().verify().unwrap();
}

#[test]
fn a_layer_refuses_to_rename_the_image_folders() {
    let mut tree = FakeTree::new();
    tree.folder(b"src");
    tree.file(b"src/lib.rs", b"x");
    tree.file(b"old.rs", b"y");
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    let (cap, mut mem) = small_layer(&image);
    let mut l = Layer::new(&mut mem, &image, cap, 64).unwrap();
    assert_eq!(l.rename(b"src", b"src2"), Err(LayerError::CrossDevice));
    // A folder of the layer holding an entry of the image.
    l.mkdir(b"new", 0o755, 1).unwrap();
    l.rename(b"old.rs", b"new/old.rs").unwrap();
    assert_eq!(l.rename(b"new", b"newer"), Err(LayerError::CrossDevice));
    // A folder made where the image had a path.
    l.mkdir(b"made", 0o755, 1).unwrap();
    l.rename(b"made", b"src/made").unwrap();
    assert!(l.stat(b"src/made").is_ok());
    l.remove(b"src/lib.rs").unwrap();
    l.mkdir(b"src/lib.rs", 0o755, 2).unwrap();
    assert_eq!(
        l.rename(b"src/lib.rs", b"lib"),
        Err(LayerError::CrossDevice)
    );
    // Under itself, and onto what is not an empty folder.
    l.mkdir(b"a", 0o755, 3).unwrap();
    l.mkdir(b"a/b", 0o755, 3).unwrap();
    assert_eq!(l.rename(b"a", b"a/b/c"), Err(LayerError::IntoItself));
    assert_eq!(l.rename(b"a", b"src"), Err(LayerError::NotEmpty));
    l.create_file(b"f", 0o644, 3).unwrap();
    assert_eq!(l.rename(b"a", b"f"), Err(LayerError::NotAFolder));
    l.view().verify().unwrap();
}

/// ADR k7qa: each path keeps the time of the operation that last changed
/// it; a copied-up path keeps the image's time until then; a rename keeps it; `set_time` sets it.
#[test]
fn a_layer_keeps_times() {
    let mut tree = FakeTree::new();
    tree.file(b"a.rs", b"old");
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    let image_time = time_of(&image.find(b"a.rs").unwrap().unwrap());
    let (cap, mut mem) = small_layer(&image);
    let mut l = Layer::new(&mut mem, &image, cap, 64).unwrap();
    assert_eq!(l.stat(b"a.rs").unwrap().modified, image_time);
    l.set_time(b"a.rs", 5).unwrap();
    assert_eq!(l.stat(b"a.rs").unwrap().modified, 5);
    l.write(b"a.rs", 0, b"new", 7).unwrap();
    l.rename(b"a.rs", b"b.rs").unwrap();
    assert_eq!(l.stat(b"b.rs").unwrap().modified, 7);
    l.truncate(b"b.rs", 1, 9).unwrap();
    l.chmod(b"b.rs", 0o600, 11).unwrap();
    assert_eq!(l.stat(b"b.rs").unwrap().modified, 11);
    assert_eq!(l.set_time(b"", 1), Err(LayerError::BadName));
    assert_eq!(l.set_time(b"nope", 1), Err(LayerError::NotFound));
}

#[test]
fn a_layer_that_spills_gives_the_same_changeset() {
    let mut spills = 0;
    for seed in 100..140 {
        spills += check(seed, 120, 3).2;
    }
    assert!(spills > 40, "the budget made the layers spill: {spills}");
}

/// Reads everything a reader can reach in a layer's bytes; it must answer, never panic.
fn read_everything(image: &Image<'_>, bytes: &[u8]) {
    let Ok(view) = LayerView::open(bytes, image) else {
        return;
    };
    let _ = view.verify();
    let mut paths = Vec::new();
    let _ = view.changes(&mut |p, _| paths.push(p.to_vec()));
    let mut buf = vec![0u8; 3 * PAGE as usize];
    for p in paths.iter().take(500) {
        let _ = view.stat(p);
        let _ = view.read_at(p, 7, &mut buf);
        let _ = view.find_image_bytes(p);
        let _ = view.read_link(p);
        let _ = view.list(p, &mut |_, _| {});
    }
    let _ = view.list(b"", &mut |_, _| {});
    resume_everything(image, bytes);
}

/// Takes up a layer's file to go on writing it, as a host that opens it again lays it out (the
/// header page, the slot's tables at page 1, the data pages), then writes through it. Damage is
/// refused or answered, never a panic.
fn resume_everything(image: &Image<'_>, bytes: &[u8]) {
    let Ok(header) = poet_vm_image::layer::FileHeader::read(bytes, image) else {
        return;
    };
    let lay = header.layout;
    let (page, tables, data) = (
        PAGE as usize,
        lay.tables_len as usize,
        lay.data_off as usize,
    );
    let at = header.tables_at as usize;
    let used = header.data_pages as usize * page;
    if bytes.len() < at + tables || bytes.len() < data + used {
        return;
    }
    let mut mem = vec![0u8; lay.total as usize];
    mem[..page].copy_from_slice(&bytes[..page]);
    mem[data..data + used].copy_from_slice(&bytes[data..data + used]);
    // A mapped reader copies only the used parts of the tables (ADR 37g4), over whatever page 1
    // held (here zeros): the parts the header counts fit the tables, and the rest is never read,
    // so it takes up the same layer as a reader of the whole slot, or refuses it as that one does.
    let mapped_changes = header.used_tables(&bytes[..page]).map(|parts| {
        let mut mapped = mem.clone();
        for (off, n) in parts {
            let off = off as usize;
            assert!(off + n <= tables, "a used part lies within the tables");
            mapped[page + off..page + off + n].copy_from_slice(&bytes[at + off..at + off + n]);
        }
        Layer::resume_file(&mut mapped, image, 2).map(|l| owned_changes(&l.view()))
    });
    mem[page..page + tables].copy_from_slice(&bytes[at..at + tables]);
    let whole = Layer::resume_file(&mut mem, image, 2);
    if let Ok(mapped) = mapped_changes {
        assert_eq!(
            mapped.ok(),
            whole.as_ref().ok().map(|l| owned_changes(&l.view())),
            "a reader of the used tables takes up what a reader of the whole slot does"
        );
    }
    let Ok(mut layer) = whole else {
        return;
    };
    let mut paths = Vec::new();
    let _ = layer.view().changes(&mut |p, _| paths.push(p.to_vec()));
    for p in paths.iter().take(50) {
        let _ = layer.write(p, 3, &[7u8; 20_000], 9);
        let _ = layer.truncate(p, 5, 9);
        let _ = layer.chmod(p, 0o600, 9);
    }
    let _ = layer.create_file(b"resumed-new", 0o644, 9);
}

/// The changeset of a layer, as owned values, or `None` when it cannot be read.
fn owned_changes(view: &LayerView<'_, '_, '_>) -> Option<Vec<(Vec<u8>, Owned)>> {
    let mut out = Vec::new();
    view.changes(&mut |p, c| out.push((p.to_vec(), owned(c))))
        .ok()?;
    Some(out)
}

fn fuzz(seeds: std::ops::Range<u64>, damages: usize) {
    for seed in seeds {
        let (image_bytes, file, _) = check(seed, 60, 4);
        let image = Image::open(&image_bytes).unwrap();
        read_everything(&image, &file);
        let mut cases = Cases::new(seed ^ 0x5eed);
        // Aim at the header and the tables (in the file's second slot), where the references
        // are; the data pages are bytes a reader only copies.
        let lay = LayerView::open(&file, &image).unwrap().layout();
        let tables = lay.total as usize..(lay.total + lay.tables_len) as usize;
        let mut damaged = file.clone();
        for _ in 0..damages {
            let saved = damaged.clone();
            for _ in 0..1 + cases.below(6) {
                let at = match cases.below(3) {
                    0 => cases.below(112) as usize,
                    _ => tables.start + cases.below((tables.len() as u64).min(64 * 1024)) as usize,
                };
                damaged[at] = cases.number() as u8;
            }
            read_everything(&image, &damaged);
            if cases.below(4) == 0 {
                read_everything(
                    &image,
                    &damaged[..cases.below(damaged.len() as u64) as usize],
                );
            }
            damaged = saved;
        }
    }
}

/// The layer reader on damaged layers (ADR k7qa: a layer is untrusted input).
#[test]
fn damaged_layers_never_make_the_reader_panic() {
    fuzz(300..306, 60);
}

/// The local 30-minute group: `cargo test -p carboy --release --test layer -- --ignored`.
#[test]
#[ignore = "long runs, in the local 30-minute group"]
fn layers_long() {
    for seed in 1000..1400 {
        check(seed, 400, if seed % 2 == 0 { 1 << 20 } else { 2 });
    }
    fuzz(2000..2100, 300);
    for seed in 3000..3200 {
        checkpoints(seed, 400, if seed % 2 == 0 { 1 << 20 } else { 2 });
    }
}

/// ADR k7qa: files under a page share pages, so a commit of small files holds about
/// its bytes, not a page each.
#[test]
fn small_files_share_pages() {
    let mut tree = FakeTree::new();
    tree.folder(b"src");
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    let cap = Capacity {
        entries: 64,
        path_bytes: 4096,
        extents: 64,
        data_pages: 64,
    };
    let lay = poet_vm_image::layer::LayerLayout::new(cap).unwrap();
    let mut mem = vec![0u8; lay.total as usize];
    let mut layer = Layer::new(&mut mem, &image, cap, 64).unwrap();
    for i in 0..6 {
        let p = format!("src/f{i}.rs").into_bytes();
        layer.create_file(&p, 0o644, 1).unwrap();
        layer.write(&p, 0, &[b'x'; 2000], 1).unwrap();
    }
    assert_eq!(
        layer.data_pages().0,
        1,
        "six files of 2,000 bytes in one page"
    );
}

/// ADR k7qa: checkpoints taken at generated moments; rewinding to any of them, earlier
/// or later than the last rewind, gives exactly the tree and the changeset of that moment.
fn checkpoints(seed: u64, ops: usize, budget: u32) {
    let mut cases = Cases::new(seed);
    let mut tree = cases.tree(30);
    tree.file(b"big.bin", &vec![7u8; 3 * PAGE as usize]);
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    let image_model = model_of(&tree, &image);
    let mut model = image_model.clone();
    let cap = Capacity {
        entries: 4096,
        path_bytes: 1 << 20,
        extents: 4096,
        data_pages: 2048,
    };
    let lay = poet_vm_image::layer::LayerLayout::new(cap).unwrap();
    let mut mem = vec![0u8; lay.total as usize];
    let mut file = FileMirror(vec![0u8; (lay.total + lay.tables_len) as usize]);
    let mut layer = Layer::new(&mut mem, &image, cap, budget).unwrap();
    let mut saved: Vec<(Vec<u8>, Model)> = Vec::new();
    for i in 0..ops {
        match cases.below(10) {
            0 => {
                let mut cp = vec![0u8; layer.checkpoint_len()];
                let n = layer.checkpoint(&mut cp).unwrap();
                assert_eq!(n, cp.len());
                saved.push((cp, model.clone()));
            }
            1 if !saved.is_empty() => {
                let (cp, m) = &saved[cases.below(saved.len() as u64) as usize];
                layer.rewind(cp).unwrap();
                model = m.clone();
                let view = layer.view();
                view.verify().unwrap();
                assert_eq!(
                    visible(&view),
                    model,
                    "seed {seed} op {i}: the tree after a rewind"
                );
                assert_eq!(
                    applied(&image_model, &view),
                    model,
                    "seed {seed} op {i}: the changeset"
                );
            }
            _ => {
                let op = gen_op(&mut cases, &model);
                let t = time(i);
                let accepted = model_apply(&mut model, &image_model, &op, t);
                let got = run_op(&mut layer, &mut file, &op, t);
                assert_eq!(got.is_ok(), accepted, "seed {seed} op {i} {op:?}: {got:?}");
            }
        }
    }
    // A damaged checkpoint is refused, and changes nothing.
    if let Some((cp, _)) = saved.last() {
        let before = applied(&image_model, &layer.view());
        let mut bad = cp.clone();
        let at = bad.len() - 1;
        bad[at] ^= 1;
        assert_eq!(layer.rewind(&bad), Err(LayerError::Damaged));
        assert_eq!(applied(&image_model, &layer.view()), before);
    }
}

#[test]
fn rewinding_gives_the_layer_of_the_checkpoint_exactly() {
    for seed in 500..540 {
        checkpoints(seed, 150, if seed % 2 == 0 { 1 << 20 } else { 3 });
    }
}

/// ADR k7qa: a layer holds a FIFO and a socket's node, made as a package manager makes them in a
/// new root: each has a mode and no data, is listed and moved and removed as a file is, takes no
/// read or write, and is a `Node` in the changeset.
#[test]
fn a_layer_holds_a_fifo_and_a_socket_as_nodes() {
    let mut tree = FakeTree::new();
    tree.folder(b"run").fifo(b"image-pipe");
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    let cap = Capacity {
        entries: 64,
        path_bytes: 4096,
        extents: 64,
        data_pages: 16,
    };
    let lay = poet_vm_image::layer::LayerLayout::new(cap).unwrap();
    let mut mem = vec![0u8; lay.total as usize];
    let mut layer = Layer::new(&mut mem, &image, cap, 16).unwrap();
    layer.make_fifo(b"run/pipe", 0o600, 10).unwrap();
    layer.make_socket(b"run/sock", 0o755, 11).unwrap();
    assert_eq!(
        layer.make_fifo(b"run/pipe", 0o600, 12),
        Err(LayerError::Exists)
    );
    assert_eq!(
        layer.make_socket(b"none/sock", 0o600, 12),
        Err(LayerError::NotFound)
    );
    let st = layer.stat(b"run/pipe").unwrap();
    assert_eq!((st.kind, st.mode, st.size), (Kind::Fifo, 0o600, 0));
    assert_eq!(layer.stat(b"run/sock").unwrap().kind, Kind::Socket);
    assert_eq!(
        layer.write(b"run/pipe", 0, b"x", 13),
        Err(LayerError::NotAFile)
    );
    assert_eq!(
        layer.truncate(b"run/sock", 1, 13),
        Err(LayerError::NotAFile)
    );
    assert_eq!(
        layer.read_at(b"run/pipe", 0, &mut [0u8; 4]),
        Err(LayerError::NotAFile)
    );
    let mut listed = Vec::new();
    layer
        .list(b"run", &mut |name, s| listed.push((name.to_vec(), s.kind)))
        .unwrap();
    listed.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        listed,
        vec![
            (b"pipe".to_vec(), Kind::Fifo),
            (b"sock".to_vec(), Kind::Socket)
        ]
    );
    layer.chmod(b"run/sock", 0o700, 14).unwrap();
    layer.rename(b"run/pipe", b"pipe").unwrap();
    layer.chmod(b"image-pipe", 0o640, 15).unwrap();
    let mut changes = Vec::new();
    layer
        .view()
        .changes(&mut |p, c| changes.push((p.to_vec(), owned(c))))
        .unwrap();
    changes.sort();
    assert_eq!(
        changes,
        vec![
            (b"image-pipe".to_vec(), Owned::Node(true, 0o640, 15)),
            (b"pipe".to_vec(), Owned::Node(true, 0o600, 10)),
            (b"run/sock".to_vec(), Owned::Node(false, 0o700, 14)),
        ]
    );
    layer.remove(b"run/sock").unwrap();
    assert_eq!(layer.stat(b"run/sock"), Err(LayerError::NotFound));
}

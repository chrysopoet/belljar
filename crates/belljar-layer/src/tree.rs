//! A tree of layers on the machine (ADR e86t): a folder of layers over one image, each a file
//! `<name>.layer` and a record `<name>.node`, and a file `tree` that names the trunk and the next
//! number. The records and the bookkeeping are `carboy::tree`'s; this keeps them in files and
//! reads each layer's header for the pages of its last flush. Each record is written beside its
//! place, synced in order and renamed into place, so a crash leaves the record before or after.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use belljar_image::layer::{Capacity, FileHeader};
use belljar_image::tree::{self, Collection, Head, Live, Node, TreeError, Usage, check_name};
use belljar_image::{Image, PAGE};

use crate::layer_file::{LayerFile, LayerFileError, MappedLayer, Sharing};
use crate::{io_error, os, sync_ordered};

const HEAD: &str = "tree";

/// Why an operation on a tree of layers failed.
#[derive(Debug)]
pub enum LayerTreeError {
    /// The tree refused: a name that is not one, taken or not found, a discard that holds the
    /// trunk, or a damaged record. Nothing changed.
    Tree(TreeError),
    /// A layer or its file failed.
    File(LayerFileError),
}

impl std::fmt::Display for LayerTreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LayerTreeError::Tree(e) => e.fmt(f),
            LayerTreeError::File(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LayerTreeError {}

impl From<TreeError> for LayerTreeError {
    fn from(e: TreeError) -> LayerTreeError {
        LayerTreeError::Tree(e)
    }
}

impl From<LayerFileError> for LayerTreeError {
    fn from(e: LayerFileError) -> LayerTreeError {
        LayerTreeError::File(e)
    }
}

fn fs_error(path: &Path, e: io::Error) -> LayerTreeError {
    LayerTreeError::File(LayerFileError::Fs(io_error(path, e)))
}

/// A tree of layers over one image, kept in a folder: layers made as roots or forked from
/// another, one of them the trunk, adopted and discarded by name. One `LayerTree` at a time
/// changes a folder.
pub struct LayerTree<'i, 'a> {
    dir: PathBuf,
    image: &'i Image<'a>,
}

impl<'i, 'a> LayerTree<'i, 'a> {
    /// The tree of layers over `image` in the folder `dir`, which is made if it is missing.
    pub fn open(dir: &Path, image: &'i Image<'a>) -> Result<LayerTree<'i, 'a>, LayerTreeError> {
        fs::create_dir_all(dir).map_err(|e| fs_error(dir, e))?;
        Ok(LayerTree {
            dir: dir.to_path_buf(),
            image,
        })
    }

    /// The file of the layer `name`.
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.layer"))
    }

    fn node_path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.node"))
    }

    fn write_text(&self, path: &Path, text: &str) -> Result<(), LayerTreeError> {
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        // Synced through the handle that wrote it: Windows refuses to flush a read-only one.
        let done = fs::File::create(&tmp)
            .and_then(|mut file| {
                io::Write::write_all(&mut file, text.as_bytes())?;
                sync_ordered(&file)
            })
            .and_then(|()| fs::rename(&tmp, path));
        if let Err(e) = done {
            let _ = fs::remove_file(&tmp);
            return Err(fs_error(path, e));
        }
        Ok(())
    }

    fn head(&self) -> Result<Head, LayerTreeError> {
        let path = self.dir.join(HEAD);
        match fs::read_to_string(&path) {
            Ok(text) => Ok(Head::parse(&text)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Head::default()),
            Err(e) => Err(fs_error(&path, e)),
        }
    }

    fn write_head(&self, head: &Head) -> Result<(), LayerTreeError> {
        self.write_text(&self.dir.join(HEAD), &head.render())
    }

    fn node(&self, name: &str) -> Result<Node, LayerTreeError> {
        check_name(name)?;
        let path = self.node_path(name);
        match fs::read_to_string(&path) {
            Ok(text) => Ok(Node::parse(name, &text)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(TreeError::NotFound.into()),
            Err(e) => Err(fs_error(&path, e)),
        }
    }

    fn write_node(&self, node: &Node) -> Result<(), LayerTreeError> {
        self.write_text(&self.node_path(&node.name), &node.render())
    }

    fn nodes(&self) -> Result<Vec<Node>, LayerTreeError> {
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.dir).map_err(|e| fs_error(&self.dir, e))? {
            let entry = entry.map_err(|e| fs_error(&self.dir, e))?;
            let file = entry.file_name();
            let Some(name) = file.to_str().and_then(|f| f.strip_suffix(".node")) else {
                continue;
            };
            if check_name(name).is_ok() {
                out.push(self.node(name)?);
            }
        }
        out.sort_by_key(|n| n.number);
        Ok(out)
    }

    /// Refuses a name that is not one, or that a layer, its record or a file in their place has.
    fn free(&self, name: &str) -> Result<(), LayerTreeError> {
        check_name(name)?;
        if self.node_path(name).exists() || self.path(name).exists() {
            return Err(TreeError::Taken.into());
        }
        Ok(())
    }

    /// Takes the number of a new layer, and records that it is taken before the layer is made.
    fn take_number(&self) -> Result<(Head, u64), LayerTreeError> {
        let mut head = self.head()?;
        let number = head.take_number();
        self.write_head(&head)?;
        Ok((head, number))
    }

    /// Makes an empty root layer `name` with `capacity` ([`LayerFile::create`]). The first root
    /// of a tree is its trunk.
    pub fn create(
        &self,
        name: &str,
        capacity: Capacity,
        budget: u32,
    ) -> Result<LayerFile<'i, 'a>, LayerTreeError> {
        self.free(name)?;
        let (mut head, number) = self.take_number()?;
        let node = Node::root(name, number)?;
        let path = self.path(name);
        let layer = LayerFile::create(&path, self.image, capacity, budget)?;
        let recorded = self.write_node(&node).and_then(|()| {
            if head.trunk.is_none() {
                head.trunk = Some(name.to_string());
                self.write_head(&head)?;
            }
            Ok(())
        });
        if let Err(e) = recorded {
            drop(layer);
            let _ = fs::remove_file(self.node_path(name));
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        Ok(layer)
    }

    /// Makes the layer `name` go on from the layer `from`, as of `from`'s last whole flush
    /// ([`LayerFile::fork`], ADR 37g4), and records the pages it shares with it. Nothing may
    /// flush `from` while it is forked.
    pub fn fork(
        &self,
        from: &str,
        name: &str,
        budget: u32,
    ) -> Result<(LayerFile<'i, 'a, MappedLayer>, Sharing), LayerTreeError> {
        let parent = self.node(from)?;
        self.free(name)?;
        let (_, number) = self.take_number()?;
        let path = self.path(name);
        let (layer, sharing) = LayerFile::fork(&self.path(from), &path, self.image, budget)?;
        // The fork's header is its parent's as of the clone, so it gives the pages shared.
        let recorded = self.held(&path).and_then(|(pages, _)| {
            let shared = (sharing == Sharing::Shared).then_some(pages);
            let node = parent.fork(name, number, shared)?;
            self.write_node(&node)
        });
        if let Err(e) = recorded {
            drop(layer);
            let _ = fs::remove_file(self.node_path(name));
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        Ok((layer, sharing))
    }

    /// Opens the layer `name` again to go on writing it, as of its last whole flush
    /// ([`LayerFile::open_mapped`]).
    pub fn open_layer(
        &self,
        name: &str,
        budget: u32,
    ) -> Result<LayerFile<'i, 'a, MappedLayer>, LayerTreeError> {
        self.node(name)?;
        Ok(LayerFile::open_mapped(
            &self.path(name),
            self.image,
            budget,
        )?)
    }

    /// The trunk, if the tree has a layer.
    pub fn trunk(&self) -> Result<Option<String>, LayerTreeError> {
        Ok(self.head()?.trunk)
    }

    /// Makes the layer `name` the trunk, with no copy of its file and one record written: the
    /// trunk is under no layer, so discarding the old trunk drops every other layer under it.
    pub fn adopt(&self, name: &str) -> Result<(), LayerTreeError> {
        self.node(name)?;
        let mut head = self.head()?;
        if head.trunk.as_deref() != Some(name) {
            head.trunk = Some(name.to_string());
            self.write_head(&head)?;
        }
        Ok(())
    }

    /// Discards the layer `name` and every layer under it, leaves first, and gives their names
    /// in that order. Refused, with nothing removed, when they hold the trunk. A layer still open
    /// keeps its disk until it is dropped; on Windows its file cannot be removed while it is open.
    pub fn discard(&self, name: &str) -> Result<Vec<String>, LayerTreeError> {
        let nodes = self.nodes()?;
        let head = self.head()?;
        let order = tree::discard_order(&nodes, head.trunk.as_deref(), name)?;
        for n in &order {
            for path in [self.node_path(n), self.path(n)] {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(fs_error(&path, e)),
                }
            }
        }
        Ok(order)
    }

    /// The pages of the last flush of the layer file at `path`, and its overhead: its header
    /// page and the used parts of its tables in both slots.
    fn held(&self, path: &Path) -> Result<(u64, u64), LayerTreeError> {
        let file = fs::File::open(path).map_err(|e| fs_error(path, e))?;
        let mut page = vec![0u8; PAGE as usize];
        os::read_exact_at(&file, &mut page, 0).map_err(|e| fs_error(path, e))?;
        let header = FileHeader::read(&page, self.image).map_err(LayerFileError::Layer)?;
        let tables: u64 = header
            .used_tables(&page)
            .map_err(LayerFileError::Layer)?
            .iter()
            .map(|(_, n)| *n as u64)
            .sum();
        Ok((u64::from(header.data_pages), PAGE + 2 * tables))
    }

    fn live(&self) -> Result<(Vec<Live>, Head), LayerTreeError> {
        let head = self.head()?;
        let live = self
            .nodes()?
            .into_iter()
            .map(|node| {
                // A root that was never flushed has no header: it holds no page yet.
                let (pages, overhead) = self
                    .held(&self.path(&node.name))
                    .unwrap_or((node.from, PAGE));
                Live {
                    node,
                    pages,
                    overhead,
                }
            })
            .collect();
        Ok((live, head))
    }

    /// The disk each layer uses and the whole tree's, as of each layer's last flush: a page that
    /// several layers share counts once.
    pub fn usage(&self) -> Result<Usage, LayerTreeError> {
        Ok(tree::usage(&self.live()?.0))
    }

    /// The layers to discard, one at a time and in this order, for the tree to use at most
    /// `budget` bytes ([`tree::collect`]). It removes nothing: the caller discards them when it
    /// chooses.
    pub fn collectable(&self, budget: u64) -> Result<Collection, LayerTreeError> {
        let (live, head) = self.live()?;
        Ok(tree::collect(&live, head.trunk.as_deref(), budget))
    }

    /// The files of the folder that are not the tree's: a layer file with no record, which a
    /// crash during a fork or a discard leaves, and a file written beside its place and never
    /// renamed. The caller removes them.
    pub fn strays(&self) -> Result<Vec<PathBuf>, LayerTreeError> {
        let names: Vec<String> = self.nodes()?.into_iter().map(|n| n.name).collect();
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.dir).map_err(|e| fs_error(&self.dir, e))? {
            let entry = entry.map_err(|e| fs_error(&self.dir, e))?;
            let file = entry.file_name();
            let file = file.to_string_lossy();
            let kept = file == HEAD
                || file
                    .strip_suffix(".node")
                    .or_else(|| file.strip_suffix(".layer"))
                    .is_some_and(|n| names.iter().any(|m| m == n));
            if !kept {
                out.push(entry.path());
            }
        }
        out.sort();
        Ok(out)
    }
}

//! A tree of layers, as bookkeeping with no file (ADR e86t): which layer goes on from which, the
//! trunk, the data pages each layer took with its clone, the order of a discard, the disk each
//! layer uses, and what to discard to fit a budget. `carboy-fs` keeps it in files.
//!
//! A layer is named by its caller and numbered by the tree, in the order the layers were made;
//! a number is never reused, so a record names the layer it went on from by number, and a later
//! layer that takes a discarded layer's name is not taken for it. A [`Segment`] is a range of
//! data pages that the layer of one number wrote, so the forks of one layer, which share its
//! pages on disk, name the same segments.
//!
//! The trunk is under no layer: the layer it went on from is not above it, so adopting a layer
//! as the trunk changes only the tree's own record ([`Head`]), and discarding the old trunk
//! leaves the new one and the layers under it.

use std::fmt;
use std::string::{String, ToString};
use std::vec::Vec;

use crate::format::PAGE;

/// The longest name of a layer, in bytes.
pub const MAX_NAME: usize = 64;

/// Why the tree refused, or a record could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeError {
    /// A name is empty, longer than [`MAX_NAME`], or holds a byte other than `A-Z`, `a-z`, `0-9`,
    /// `_` and `-`.
    BadName,
    /// A layer of that name is in the tree.
    Taken,
    /// No layer of that name is in the tree.
    NotFound,
    /// The layers a discard would remove hold the trunk.
    HoldsTrunk,
    /// A record is not one the tree wrote.
    Damaged,
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TreeError::BadName => "not a name of a layer: 1 to 64 of A-Z, a-z, 0-9, _ and -",
            TreeError::Taken => "a layer of that name is in the tree",
            TreeError::NotFound => "no layer of that name is in the tree",
            TreeError::HoldsTrunk => "the layers to discard hold the trunk",
            TreeError::Damaged => "a record of the tree is damaged",
        })
    }
}

impl std::error::Error for TreeError {}

/// Checks the name of a layer.
pub fn check_name(name: &str) -> Result<(), TreeError> {
    let ok = !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok { Ok(()) } else { Err(TreeError::BadName) }
}

/// The data pages `start..end` that the layer numbered `writer` wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    /// The number of the layer that wrote them.
    pub writer: u64,
    /// The first page.
    pub start: u64,
    /// The page past the last.
    pub end: u64,
}

/// The record of one layer of a tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// Its name.
    pub name: String,
    /// The number of the layer it went on from: none for a root. That layer is above it unless
    /// it is the trunk ([`Node::is_under`]).
    pub parent: Option<u64>,
    /// Its number, unique in the tree's life, in the order the layers were made.
    pub number: u64,
    /// The first data page it wrote itself.
    pub from: u64,
    /// The pages below `from` it took with its clone, by the layer that wrote them.
    pub inherits: Vec<Segment>,
}

impl Node {
    /// The record of a new root numbered `number`.
    pub fn root(name: &str, number: u64) -> Result<Node, TreeError> {
        check_name(name)?;
        Ok(Node {
            name: name.to_string(),
            parent: None,
            number,
            from: 0,
            inherits: Vec::new(),
        })
    }

    /// The record of a layer numbered `number` that goes on from `self`: `shared` is the pages
    /// of `self`'s last flush when the fork's file shares them, and `None` when it is a copy.
    pub fn fork(&self, name: &str, number: u64, shared: Option<u64>) -> Result<Node, TreeError> {
        check_name(name)?;
        let (from, inherits) = match shared {
            Some(pages) => {
                let inherits = self
                    .segments(pages)
                    .into_iter()
                    .filter_map(|s| {
                        let end = s.end.min(pages);
                        (s.start < end).then_some(Segment { end, ..s })
                    })
                    .collect();
                (pages, inherits)
            }
            None => (0, Vec::new()),
        };
        Ok(Node {
            name: name.to_string(),
            parent: Some(self.number),
            number,
            from,
            inherits,
        })
    }

    /// Whether it is directly under `above` in a tree whose trunk is `trunk`: it went on from
    /// `above`, and it is not the trunk, which is under no layer.
    pub fn is_under(&self, above: &Node, trunk: Option<&str>) -> bool {
        self.parent == Some(above.number) && trunk != Some(self.name.as_str())
    }

    /// Its data pages, when its last flush counts `pages`: those it took, then its own.
    pub fn segments(&self, pages: u64) -> Vec<Segment> {
        let mut out = self.inherits.clone();
        if pages > self.from {
            out.push(Segment {
                writer: self.number,
                start: self.from,
                end: pages,
            });
        }
        out
    }

    /// The record as text: `key value` lines.
    pub fn render(&self) -> String {
        let mut out = match self.parent {
            Some(p) => std::format!("parent {p}\n"),
            None => String::from("parent -\n"),
        };
        out.push_str(&std::format!(
            "number {}\nfrom {}\n",
            self.number,
            self.from
        ));
        for s in &self.inherits {
            out.push_str(&std::format!(
                "inherit {} {} {}\n",
                s.writer,
                s.start,
                s.end
            ));
        }
        out
    }

    /// Reads the record of the layer `name` from its text, as [`Node::render`] wrote it.
    pub fn parse(name: &str, text: &str) -> Result<Node, TreeError> {
        check_name(name)?;
        let mut parent = None;
        let mut number = None;
        let mut from = None;
        let mut inherits = Vec::new();
        for line in text.lines() {
            let mut words = line.split(' ');
            match (words.next(), words.next(), words.next(), words.next()) {
                (Some("parent"), Some(p), None, None) if parent.is_none() => {
                    parent = Some(if p == "-" {
                        None
                    } else {
                        Some(p.parse::<u64>().map_err(|_| TreeError::Damaged)?)
                    });
                }
                (Some("number"), Some(n), None, None) if number.is_none() => {
                    number = Some(n.parse().map_err(|_| TreeError::Damaged)?);
                }
                (Some("from"), Some(n), None, None) if from.is_none() => {
                    from = Some(n.parse().map_err(|_| TreeError::Damaged)?);
                }
                (Some("inherit"), Some(w), Some(s), Some(e)) if words.next().is_none() => {
                    let num = |t: &str| t.parse::<u64>().map_err(|_| TreeError::Damaged);
                    inherits.push(Segment {
                        writer: num(w)?,
                        start: num(s)?,
                        end: num(e)?,
                    });
                }
                _ => return Err(TreeError::Damaged),
            }
        }
        let (Some(parent), Some(number), Some(from)) = (parent, number, from) else {
            return Err(TreeError::Damaged);
        };
        // A layer goes on from a layer made before it, and takes pages below its own, each range
        // once, from layers made before it.
        if inherits
            .iter()
            .any(|s| s.start >= s.end || s.end > from || s.writer >= number)
            || parent.is_some_and(|p| p >= number)
        {
            return Err(TreeError::Damaged);
        }
        Ok(Node {
            name: name.to_string(),
            parent,
            number,
            from,
            inherits,
        })
    }
}

/// The tree's own record: the trunk, and the number the next layer gets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Head {
    /// The trunk: the first root made, until a layer is adopted.
    pub trunk: Option<String>,
    /// The number of the next layer.
    pub next: u64,
}

impl Head {
    /// The record as text: `key value` lines.
    pub fn render(&self) -> String {
        std::format!(
            "trunk {}\nnext {}\n",
            self.trunk.as_deref().unwrap_or("-"),
            self.next
        )
    }

    /// Reads the record from its text, as [`Head::render`] wrote it.
    pub fn parse(text: &str) -> Result<Head, TreeError> {
        let mut lines = text.lines();
        let trunk = match lines.next().and_then(|l| l.strip_prefix("trunk ")) {
            Some("-") => None,
            Some(t) => {
                check_name(t).map_err(|_| TreeError::Damaged)?;
                Some(t.to_string())
            }
            None => return Err(TreeError::Damaged),
        };
        let next = lines
            .next()
            .and_then(|l| l.strip_prefix("next "))
            .and_then(|n| n.parse().ok())
            .ok_or(TreeError::Damaged)?;
        if lines.next().is_some() {
            return Err(TreeError::Damaged);
        }
        Ok(Head { trunk, next })
    }

    /// Takes the number of a new layer.
    pub fn take_number(&mut self) -> u64 {
        let n = self.next;
        self.next += 1;
        n
    }
}

/// The names of `name` and every layer under it, leaves first, so that removing them in this
/// order leaves a whole tree at every step. Refused when `name` is the trunk, which is under no
/// layer, so no other discard holds it.
pub fn discard_order(
    nodes: &[Node],
    trunk: Option<&str>,
    name: &str,
) -> Result<Vec<String>, TreeError> {
    let Some(first) = nodes.iter().position(|n| n.name == name) else {
        return Err(TreeError::NotFound);
    };
    if trunk == Some(name) {
        return Err(TreeError::HoldsTrunk);
    }
    // Breadth first from `name`, then reversed: every layer comes after the layers under it.
    let mut order = std::vec![first];
    let mut at = 0;
    while at < order.len() {
        let above = &nodes[order[at]];
        for (i, n) in nodes.iter().enumerate() {
            if n.is_under(above, trunk) && !order.contains(&i) {
                order.push(i);
            }
        }
        at += 1;
    }
    Ok(order
        .into_iter()
        .rev()
        .map(|i| nodes[i].name.clone())
        .collect())
}

/// A live layer, with what its file holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Live {
    /// Its record.
    pub node: Node,
    /// The data pages its last flush counts.
    pub pages: u64,
    /// The bytes of its file that are its alone whatever it shares: its header page and the
    /// tables it uses, in both slots.
    pub overhead: u64,
}

/// The disk one layer uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerUse {
    /// Its name.
    pub name: String,
    /// The layer it went on from, while that layer is live.
    pub parent: Option<String>,
    /// Its number.
    pub number: u64,
    /// The bytes that discarding it alone would free: its pages no other live layer holds, and
    /// its overhead.
    pub own_bytes: u64,
    /// The bytes of its pages that another live layer holds too.
    pub shared_bytes: u64,
}

/// The disk a tree uses: every page held once, and each layer's overhead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    /// The bytes of the whole tree.
    pub total_bytes: u64,
    /// Each layer, in the order given.
    pub layers: Vec<LayerUse>,
}

/// The disk the layers `live` use, as of each one's last flush.
pub fn usage(live: &[Live]) -> Usage {
    let segments: Vec<Vec<Segment>> = live.iter().map(|l| l.node.segments(l.pages)).collect();
    let mut own = std::vec![0u64; live.len()];
    let mut shared = std::vec![0u64; live.len()];
    let mut distinct = 0u64;
    let mut writers: Vec<u64> = segments.iter().flatten().map(|s| s.writer).collect();
    writers.sort_unstable();
    writers.dedup();
    for w in writers {
        // Every range of the pages `w` wrote, with the layer that holds it.
        let held: Vec<(usize, Segment)> = segments
            .iter()
            .enumerate()
            .flat_map(|(i, ss)| ss.iter().filter(|s| s.writer == w).map(move |s| (i, *s)))
            .collect();
        let mut cuts: Vec<u64> = held.iter().flat_map(|(_, s)| [s.start, s.end]).collect();
        cuts.sort_unstable();
        cuts.dedup();
        for pair in cuts.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let holders: Vec<usize> = held
                .iter()
                .filter(|(_, s)| s.start <= a && b <= s.end)
                .map(|(i, _)| *i)
                .collect();
            let bytes = (b - a) * PAGE;
            match holders.as_slice() {
                [] => continue,
                [one] => own[*one] += bytes,
                many => {
                    for i in many {
                        shared[*i] += bytes;
                    }
                }
            }
            distinct += bytes;
        }
    }
    let overhead: u64 = live.iter().map(|l| l.overhead).sum();
    Usage {
        total_bytes: distinct + overhead,
        layers: live
            .iter()
            .enumerate()
            .map(|(i, l)| LayerUse {
                name: l.node.name.clone(),
                parent: live
                    .iter()
                    .find(|p| Some(p.node.number) == l.node.parent)
                    .map(|p| p.node.name.clone()),
                number: l.node.number,
                own_bytes: own[i] + l.overhead,
                shared_bytes: shared[i],
            })
            .collect(),
    }
}

/// What to discard to fit a budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    /// The layers to discard, each one at a time, in this order.
    pub layers: Vec<String>,
    /// The bytes of the tree now.
    pub before_bytes: u64,
    /// The bytes of the tree once they are discarded.
    pub after_bytes: u64,
    /// Whether that fits the budget; when it does not, every layer that may go is listed.
    pub fits: bool,
}

/// The layers to discard, one at a time, until the tree uses at most `budget` bytes. Never the
/// trunk, and a layer only once every layer under it is listed. Among the layers that may go,
/// first those whose pages no other layer holds, then the oldest.
pub fn collect(live: &[Live], trunk: Option<&str>, budget: u64) -> Collection {
    let mut left: Vec<Live> = live.to_vec();
    let before = usage(&left).total_bytes;
    let mut total = before;
    let mut layers = Vec::new();
    while total > budget {
        let now = usage(&left);
        let pick = now
            .layers
            .iter()
            .enumerate()
            .filter(|(_, u)| trunk != Some(u.name.as_str()))
            .filter(|(i, _)| !left.iter().any(|l| l.node.is_under(&left[*i].node, trunk)))
            .min_by_key(|(_, u)| (u.shared_bytes > 0, u.number))
            .map(|(i, _)| i);
        let Some(i) = pick else { break };
        layers.push(left.remove(i).node.name);
        total = usage(&left).total_bytes;
    }
    Collection {
        layers,
        before_bytes: before,
        after_bytes: total,
        fits: total <= budget,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(node: Node, pages: u64) -> Live {
        Live {
            node,
            pages,
            overhead: PAGE,
        }
    }

    #[test]
    fn a_record_reads_back_as_written_and_damage_is_refused() {
        let root = Node::root("t", 0).unwrap();
        let a = root.fork("a", 1, Some(10)).unwrap();
        let b = a.fork("b", 2, Some(14)).unwrap();
        for n in [&root, &a, &b] {
            assert_eq!(Node::parse(&n.name, &n.render()).as_ref(), Ok(n));
        }
        assert_eq!(
            b.inherits,
            [
                Segment {
                    writer: 0,
                    start: 0,
                    end: 10
                },
                Segment {
                    writer: 1,
                    start: 10,
                    end: 14
                }
            ]
        );
        let head = Head {
            trunk: Some("t".into()),
            next: 3,
        };
        assert_eq!(Head::parse(&head.render()), Ok(head));
        for bad in [
            "",
            "parent -\nnumber 1\n",
            "parent -\nnumber x\nfrom 0\n",
            "parent -\nnumber 1\nfrom 2\ninherit 0 0 3\n",
            "parent -\nnumber 1\nfrom 2\ninherit 1 0 1\n",
            "parent -\nnumber 1\nfrom 2\ninherit 0 1 1\n",
            "parent 1\nnumber 1\nfrom 0\n",
            "parent 2\nnumber 1\nfrom 0\n",
            "parent -\nparent -\nnumber 1\nfrom 0\n",
            "parent a\nnumber 1\nfrom 0\n",
            "parent -\nnumber 1\nfrom 0\nextra\n",
        ] {
            assert_eq!(Node::parse("b", bad), Err(TreeError::Damaged), "{bad:?}");
        }
        assert_eq!(Head::parse("trunk -\n"), Err(TreeError::Damaged));
        assert_eq!(Head::parse("trunk ..\nnext 1\n"), Err(TreeError::Damaged));
        assert_eq!(Node::root("", 0), Err(TreeError::BadName));
        assert_eq!(Node::root(&"x".repeat(65), 0), Err(TreeError::BadName));
        assert_eq!(Node::root("a.layer", 0), Err(TreeError::BadName));
        assert!(Node::root(&"x".repeat(64), 0).is_ok());
    }

    #[test]
    fn a_copied_fork_takes_no_pages() {
        let root = Node::root("t", 0).unwrap();
        let c = root.fork("c", 1, None).unwrap();
        assert_eq!((c.from, c.inherits.len()), (0, 0));
        let u = usage(&[live(root, 10), live(c, 10)]);
        assert_eq!(u.total_bytes, 20 * PAGE + 2 * PAGE);
        assert_eq!(u.layers[1].shared_bytes, 0);
    }

    #[test]
    fn siblings_hold_their_trunks_pages_once() {
        let t = Node::root("t", 0).unwrap();
        let a = t.fork("a", 1, Some(100)).unwrap();
        let b = t.fork("b", 2, Some(100)).unwrap();
        let tree = [live(t, 100), live(a, 104), live(b, 101)];
        let u = usage(&tree);
        assert_eq!(u.total_bytes, (100 + 4 + 1) * PAGE + 3 * PAGE);
        assert_eq!(u.layers[0].own_bytes, PAGE);
        assert_eq!(u.layers[0].shared_bytes, 100 * PAGE);
        assert_eq!(u.layers[1].own_bytes, 4 * PAGE + PAGE);
        assert_eq!(u.layers[2].own_bytes, PAGE + PAGE);
        // Without the trunk, the two siblings still share its pages.
        let u = usage(&tree[1..]);
        assert_eq!(u.total_bytes, (100 + 4 + 1) * PAGE + 2 * PAGE);
        assert_eq!(u.layers[0].shared_bytes, 100 * PAGE);
        // With one sibling alone, the trunk's pages are its own.
        let u = usage(&tree[1..2]);
        assert_eq!(u.layers[0].own_bytes, 104 * PAGE + PAGE);
    }

    #[test]
    fn a_discard_goes_leaves_first_and_never_takes_the_trunk() {
        let t = Node::root("t", 0).unwrap();
        let a = t.fork("a", 1, Some(1)).unwrap();
        let b = a.fork("b", 2, Some(1)).unwrap();
        let c = t.fork("c", 3, Some(1)).unwrap();
        let nodes = [t, a, b, c];
        assert_eq!(
            discard_order(&nodes, Some("t"), "a"),
            Ok(std::vec!["b".to_string(), "a".to_string()])
        );
        assert_eq!(
            discard_order(&nodes, Some("t"), "t"),
            Err(TreeError::HoldsTrunk)
        );
        // A trunk is under no layer: the layer it went on from goes without it.
        assert_eq!(
            discard_order(&nodes, Some("b"), "a"),
            Ok(std::vec!["a".to_string()])
        );
        assert_eq!(
            discard_order(&nodes, Some("b"), "t"),
            Ok(std::vec!["c".to_string(), "a".to_string(), "t".to_string()])
        );
        assert_eq!(
            discard_order(&nodes, Some("t"), "x"),
            Err(TreeError::NotFound)
        );
        let all = discard_order(&nodes, None, "t").unwrap();
        assert_eq!(all.len(), 4);
        assert_eq!(all.last().map(String::as_str), Some("t"));
    }

    #[test]
    fn collection_takes_unshared_then_oldest_leaves_until_the_tree_fits() {
        let t = Node::root("t", 0).unwrap();
        let a = t.fork("a", 1, Some(10)).unwrap();
        let b = t.fork("b", 2, Some(10)).unwrap();
        let a1 = a.fork("a1", 3, Some(20)).unwrap();
        let tree = [live(t, 10), live(a.clone(), 20), live(b, 15), live(a1, 22)];
        let total = usage(&tree).total_bytes;
        assert_eq!(total, (10 + 10 + 5 + 2) * PAGE + 4 * PAGE);
        // b and a1 are the leaves; b shares the trunk's pages with a and a1, and a1 shares a's.
        // Both share, so the oldest goes first.
        let c = collect(&tree, Some("t"), total - PAGE);
        assert_eq!(c.layers, ["b"]);
        assert!(c.fits);
        assert_eq!(c.after_bytes, total - 6 * PAGE);
        // Nothing to free fits a budget the tree already meets.
        assert_eq!(collect(&tree, Some("t"), total).layers.len(), 0);
        // A budget below the trunk lists every other layer, children before their parent.
        let c = collect(&tree, Some("t"), 0);
        assert_eq!(c.layers, ["b", "a1", "a"]);
        assert!(!c.fits);
        assert_eq!(c.after_bytes, 10 * PAGE + PAGE);
        // A layer that shares nothing goes before an older one that does.
        let lone = Node::root("lone", 4).unwrap();
        let mut more = tree.to_vec();
        more.push(live(lone, 3));
        let c = collect(&more, Some("t"), usage(&more).total_bytes - PAGE);
        assert_eq!(c.layers, ["lone"]);
    }
}

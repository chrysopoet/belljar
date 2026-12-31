//! The bookkeeping of a tree of layers on generated trees (ADR e86t): the disk it counts is the
//! disk a model of every page counts, collection lists what the rules allow and fits when it
//! says so, and a record reads back as written while damaged text is refused without a panic.

use std::collections::{BTreeMap, BTreeSet};

use poet_vm_image::PAGE;
use poet_vm_image::tree::{self, Head, Live, Node, TreeError};

/// A small generator with a fixed seed, so every run sees the same cases.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// A generated tree: roots and forks, some copied, each with the pages its last flush counts,
/// and a model of the pages each file holds, as (number of the writer, page).
fn generated(rng: &mut Rng) -> (Vec<Live>, Vec<BTreeSet<(u64, u64)>>) {
    let mut live: Vec<Live> = Vec::new();
    let mut held: Vec<BTreeSet<(u64, u64)>> = Vec::new();
    let count = 1 + rng.below(12);
    for number in 0..count {
        let name = format!("l{number}");
        let parent =
            (number > 0 && rng.below(5) > 0).then(|| rng.below(live.len() as u64) as usize);
        let (node, mut pages_held, from) = match parent {
            None => (Node::root(&name, number).unwrap(), BTreeSet::new(), 0),
            Some(p) => {
                let pages = live[p].pages;
                if rng.below(6) == 0 {
                    (
                        live[p].node.fork(&name, number, None).unwrap(),
                        BTreeSet::new(),
                        0,
                    )
                } else {
                    let taken = held[p]
                        .iter()
                        .copied()
                        .filter(|(_, pg)| *pg < pages)
                        .collect();
                    (
                        live[p].node.fork(&name, number, Some(pages)).unwrap(),
                        taken,
                        pages,
                    )
                }
            }
        };
        let pages = from + rng.below(20);
        // A copied fork starts at page 0: it holds copies of its parent's pages as its own.
        for pg in from..pages {
            pages_held.insert((number, pg));
        }
        live.push(Live {
            node,
            pages,
            overhead: PAGE + rng.below(3) * PAGE,
        });
        held.push(pages_held);
    }
    (live, held)
}

fn model_total(live: &[Live], held: &[BTreeSet<(u64, u64)>]) -> u64 {
    let all: BTreeSet<_> = held.iter().flatten().collect();
    all.len() as u64 * PAGE + live.iter().map(|l| l.overhead).sum::<u64>()
}

#[test]
fn the_disk_of_generated_trees_is_the_disk_of_their_pages() {
    let mut rng = Rng(0x7e3e_5eed);
    for _ in 0..2000 {
        let (live, held) = generated(&mut rng);
        let u = tree::usage(&live);
        assert_eq!(u.total_bytes, model_total(&live, &held));
        let mut holders: BTreeMap<(u64, u64), usize> = BTreeMap::new();
        for h in &held {
            for p in h {
                *holders.entry(*p).or_default() += 1;
            }
        }
        for (i, l) in u.layers.iter().enumerate() {
            let own = held[i].iter().filter(|p| holders[p] == 1).count() as u64;
            let shared = held[i].len() as u64 - own;
            assert_eq!(l.own_bytes, own * PAGE + live[i].overhead);
            assert_eq!(l.shared_bytes, shared * PAGE);
        }
    }
}

#[test]
fn collection_of_generated_trees_keeps_to_its_rules() {
    let mut rng = Rng(0x0c01_1ec7);
    for _ in 0..2000 {
        let (live, held) = generated(&mut rng);
        let trunk = live[rng.below(live.len() as u64) as usize]
            .node
            .name
            .clone();
        let total = tree::usage(&live).total_bytes;
        let budget = rng.below(total + 1);
        let c = tree::collect(&live, Some(&trunk), budget);
        assert_eq!(c.before_bytes, total);
        assert!(!c.layers.contains(&trunk));
        let mut left: Vec<usize> = (0..live.len()).collect();
        for name in &c.layers {
            let i = left
                .iter()
                .position(|&j| &live[j].node.name == name)
                .expect("a live layer, listed once");
            let gone = left.remove(i);
            // Every layer under it went before it.
            assert!(
                !left
                    .iter()
                    .any(|&j| live[j].node.is_under(&live[gone].node, Some(&trunk)))
            );
        }
        let rest: Vec<Live> = left.iter().map(|&j| live[j].clone()).collect();
        let rest_held: Vec<_> = left.iter().map(|&j| held[j].clone()).collect();
        assert_eq!(c.after_bytes, model_total(&rest, &rest_held));
        assert_eq!(c.fits, c.after_bytes <= budget);
        if !c.fits {
            // Every other layer went: the trunk is under no layer, so each became a leaf.
            assert_eq!(rest.len(), 1);
            assert_eq!(rest[0].node.name, trunk);
        }
        // It stops as soon as the tree fits: before the last layer it lists, it did not.
        if let Some(last) = c.layers.last() {
            let j = live.iter().position(|l| &l.node.name == last).unwrap();
            let mut before: Vec<Live> = rest.clone();
            before.push(live[j].clone());
            assert!(tree::usage(&before).total_bytes > budget);
        }
    }
}

#[test]
fn records_read_back_and_damaged_text_is_refused_without_a_panic() {
    let mut rng = Rng(0x02ec_02d5);
    for _ in 0..500 {
        let (live, _) = generated(&mut rng);
        for l in &live {
            let text = l.node.render();
            assert_eq!(Node::parse(&l.node.name, &text).as_ref(), Ok(&l.node));
            let mut bytes = text.into_bytes();
            for _ in 0..1 + rng.below(4) {
                if bytes.is_empty() {
                    break;
                }
                let at = rng.below(bytes.len() as u64) as usize;
                match rng.below(3) {
                    0 => bytes[at] = rng.below(256) as u8,
                    1 => {
                        bytes.remove(at);
                    }
                    _ => bytes.insert(at, b"0 -\nx"[rng.below(5) as usize]),
                }
            }
            if let Ok(text) = std::str::from_utf8(&bytes) {
                match Node::parse(&l.node.name, text) {
                    Ok(n) => assert_eq!(Node::parse(&n.name, &n.render()), Ok(n.clone())),
                    Err(e) => assert_eq!(e, TreeError::Damaged),
                }
                let _ = Head::parse(text);
            }
        }
    }
}

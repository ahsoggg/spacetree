use spacetree_core::{NodeId, Tree};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{
    Arc,
    mpsc::{Receiver, TryRecvError, channel},
};

type Key = Reverse<(u64, Reverse<NodeId>)>;
type Matches = (Vec<NodeId>, bool);

fn retain(best: &mut BinaryHeap<Key>, key: Key, limit: usize) {
    if best.len() < limit {
        best.push(key);
    } else if best.peek().is_some_and(|worst| key < *worst) {
        *best.peek_mut().unwrap() = key;
    }
}

pub fn find(tree: &Tree, query: &str, limit: usize, cancel: &AtomicBool) -> Option<Matches> {
    use rayon::prelude::*;
    if cancel.load(Relaxed) {
        return None;
    }
    if query.is_empty() {
        return Some((Vec::new(), false));
    }
    let workers = (tree.len() / 16_384).clamp(1, 8);
    let parts: Vec<_> = (0..workers)
        .into_par_iter()
        .map(|part| {
            let start = 1 + (tree.len() - 1) * part / workers;
            let end = 1 + (tree.len() - 1) * (part + 1) / workers;
            let mut best = BinaryHeap::with_capacity(limit.min(end - start));
            let mut matches = 0;
            for id in start as NodeId..end as NodeId {
                if id % 256 == 1 && cancel.load(Relaxed) {
                    return None;
                }
                if tree.is_removed(id) || !super::contains_ci(tree.name(id), query) {
                    continue;
                }
                matches += 1;
                retain(&mut best, Reverse((tree.node(id).size, Reverse(id))), limit);
            }
            Some((best, matches))
        })
        .collect();
    if cancel.load(Relaxed) {
        return None;
    }
    let mut best = BinaryHeap::with_capacity(limit);
    let mut matches = 0;
    for part in parts {
        let (heap, count) = part?;
        matches += count;
        for key in heap {
            retain(&mut best, key, limit);
        }
    }
    let hits = best
        .into_sorted_vec()
        .into_iter()
        .map(|Reverse((_, Reverse(id)))| id)
        .collect();
    Some((hits, matches > limit))
}

pub struct Job {
    pub query: String,
    pub generation: u64,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Option<Matches>>,
}

impl Job {
    pub fn start(data: Arc<crate::Loaded>, query: String, generation: u64, ctx: eframe::egui::Context) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (flag, q) = (cancel.clone(), query.clone());
        std::thread::spawn(move || {
            let result = find(&data.out.tree, &q, crate::SEARCH_LIMIT, &flag);
            drop(data);
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        Self {
            query,
            generation,
            cancel,
            rx,
        }
    }

    pub fn matches(&self, query: &str, generation: u64) -> bool {
        self.query == query && self.generation == generation
    }

    pub fn poll(&self, query: &str, generation: u64) -> Result<Option<Matches>, TryRecvError> {
        if !self.matches(query, generation) {
            return Ok(None);
        }
        self.rx.try_recv()
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spacetree_core::tree::{Builder, Kind, NO_PARENT};

    fn tree() -> Tree {
        let mut b = Builder::default();
        b.add(NO_PARENT, "root", Kind::Dir, 0, 0);
        b.add(0, "FILE.zip", Kind::File, 10, 10);
        b.add(0, "file.zip", Kind::File, 30, 30);
        b.add(0, "file.zip", Kind::File, 20, 20);
        b.add(0, "АРХИВ.zip", Kind::File, 40, 40);
        b.finish()
    }

    #[test]
    fn returns_largest_matches_and_reports_truncation() {
        let t = tree();
        assert_eq!(find(&t, "file", 2, &AtomicBool::new(false)), Some((vec![2, 3], true)));
        assert_eq!(find(&t, "архив", 2, &AtomicBool::new(false)), Some((vec![4], false)));
    }

    #[test]
    fn cancelled_search_returns_no_result() {
        assert!(find(&tree(), "file", 2, &AtomicBool::new(true)).is_none());
    }

    #[test]
    fn excludes_removed_nodes_and_handles_empty_query() {
        let mut t = tree();
        t.remove(2);
        assert_eq!(find(&t, "file", 2, &AtomicBool::new(false)), Some((vec![3, 1], false)));
        assert_eq!(find(&t, "", 2, &AtomicBool::new(false)), Some((vec![], false)));
    }

    #[test]
    fn job_rejects_other_queries_and_generations_and_cancels_on_drop() {
        let flag = Arc::new(AtomicBool::new(false));
        let (_, rx) = channel();
        let job = Job {
            query: "zip".into(),
            generation: 3,
            cancel: flag.clone(),
            rx,
        };
        assert!(job.matches("zip", 3));
        assert!(!job.matches("other", 3));
        assert!(!job.matches("zip", 4));
        drop(job);
        assert!(flag.load(Relaxed));
    }

    #[test]
    fn buffered_reply_is_not_delivered_to_a_new_query_or_tree() {
        let (tx, rx) = channel();
        tx.send(Some((vec![99], false))).unwrap();
        let job = Job {
            query: "zip".into(),
            generation: 3,
            cancel: Arc::new(AtomicBool::new(false)),
            rx,
        };
        assert_eq!(job.poll("new query", 3).unwrap(), None);
        assert_eq!(job.poll("zip", 4).unwrap(), None);
        assert_eq!(job.poll("zip", 3).unwrap(), Some((vec![99], false)));
        drop(job);
        assert!(tx.send(Some((vec![100], false))).is_err());
    }

    #[test]
    #[ignore = "manual release benchmark on synthetic trees"]
    fn benchmark_filename_search() {
        use rayon::prelude::*;
        use std::time::Instant;
        for count in [100_000, 1_000_000] {
            let mut b = Builder::default();
            b.add(NO_PARENT, "root", Kind::Dir, 0, 0);
            for i in 0..count {
                b.add(
                    0,
                    &format!("file-{i:08}.zip"),
                    Kind::File,
                    ((i * 7919) % count) as u64,
                    0,
                );
            }
            let t = b.finish();
            for query in ["file", "999", "missing"] {
                let start = Instant::now();
                let mut baseline: Vec<_> = (1..t.len() as NodeId)
                    .into_par_iter()
                    .filter(|&id| super::super::contains_ci(t.name(id), query))
                    .collect();
                baseline.par_sort_unstable_by_key(|&id| Reverse(t.node(id).size));
                let baseline_ms = start.elapsed().as_secs_f64() * 1000.0;
                let baseline_capacity = baseline.capacity();
                baseline.truncate(crate::SEARCH_LIMIT);
                let start = Instant::now();
                let (hits, _) = find(&t, query, crate::SEARCH_LIMIT, &AtomicBool::new(false)).unwrap();
                let current_ms = start.elapsed().as_secs_f64() * 1000.0;
                assert_eq!(hits, baseline);
                println!(
                    "nodes={count} query={query} baseline_ms={baseline_ms:.2} current_ms={current_ms:.2} baseline_ids_capacity={baseline_capacity} bounded_ids={}",
                    hits.len()
                );
            }
        }
    }
}

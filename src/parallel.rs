//! Shared slice dispatch. Keep each worker's data contiguous and let
//! the caller process one batch while the other batches run.

pub(crate) fn try_for_each<T: Send, E: Send>(
    items: &mut [T],
    workers: usize,
    f: impl Fn(usize, &mut T) -> Result<(), E> + Sync,
) -> Result<(), E> {
    let run = |start: usize, batch: &mut [T]| {
        batch
            .iter_mut()
            .enumerate()
            .try_for_each(|(i, item)| f(start + i, item))
    };
    let count = items.len().min(workers);
    if count <= 1 {
        return run(0, items);
    }

    // Spread the remainder across the first batches. In particular,
    // asking for seven workers on eight slices leaves no empty threads.
    let base = items.len() / count;
    let extra = items.len() % count;
    std::thread::scope(|scope| {
        let mut jobs = Vec::with_capacity(count - 1);
        let mut start = 0;
        let mut tail = items;
        for index in 0..count - 1 {
            let size = base + usize::from(index < extra);
            let (batch, rest) = tail.split_at_mut(size);
            tail = rest;
            jobs.push(scope.spawn(move || run(start, batch)));
            start += size;
        }
        let last = run(start, tail);
        // Check batches in slice order, independent of completion order.
        for job in jobs {
            job.join().expect("slice worker panicked")?;
        }
        last
    })
}

#[cfg(test)]
mod tests {
    use super::try_for_each;

    #[test]
    fn balanced_batches_include_the_caller() {
        use std::thread;
        let caller = thread::current().id();
        for workers in [0, 1, 2, 3, 7, 8, usize::MAX] {
            let mut values = [None; 8];
            try_for_each(&mut values, workers, |index, slot| {
                assert!(slot.replace((index, thread::current().id())).is_none());
                Ok::<_, ()>(())
            })
            .unwrap();
            let mut counts = std::collections::HashMap::new();
            for (i, value) in values.into_iter().enumerate() {
                let (saved, id) = value.unwrap();
                assert_eq!(i, saved);
                *counts.entry(id).or_insert(0usize) += 1;
            }
            assert_eq!(counts.len(), workers.clamp(1, 8));
            assert!(counts.contains_key(&caller));
            assert!(counts.values().max().unwrap() - counts.values().min().unwrap() <= 1);
        }
    }

    #[test]
    fn first_slice_error_wins_across_batches() {
        for workers in [1, 2, 3, 4, 8] {
            let result = try_for_each(&mut [(); 8], workers, |i, _| {
                if matches!(i, 1 | 3 | 7) {
                    Err(i)
                } else {
                    Ok(())
                }
            });
            assert_eq!(result, Err(1));
        }
        try_for_each::<(), ()>(&mut [], 8, |_, _| panic!("empty slice")).unwrap();
    }
}

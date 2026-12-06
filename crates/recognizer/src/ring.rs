//! A fixed-capacity history ring: the last N samples, oldest first. Used for
//! the sparklines (CPU, memory, temperature).

#[derive(Clone, Debug, PartialEq)]
pub struct Ring<T> {
    buf: Vec<T>,
    cap: usize,
    /// Index of the oldest sample once the ring is full.
    head: usize,
}

impl<T: Clone> Ring<T> {
    /// A ring holding at most `cap` samples. A zero capacity is raised to 1.
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(1);
        Ring {
            buf: Vec::with_capacity(cap),
            cap,
            head: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.cap
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Add a sample, dropping the oldest when full.
    pub fn push(&mut self, v: T) {
        if self.buf.len() < self.cap {
            self.buf.push(v);
        } else {
            self.buf[self.head] = v;
            self.head = (self.head + 1) % self.cap;
        }
    }

    /// The newest sample.
    pub fn last(&self) -> Option<&T> {
        if self.buf.is_empty() {
            None
        } else if self.buf.len() < self.cap {
            self.buf.last()
        } else {
            Some(&self.buf[(self.head + self.cap - 1) % self.cap])
        }
    }

    /// Oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        let (a, b) = self.buf.split_at(self.head);
        b.iter().chain(a.iter())
    }

    pub fn to_vec(&self) -> Vec<T> {
        self.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_then_wraps_oldest_first() {
        let mut r = Ring::new(3);
        assert!(r.is_empty());
        assert_eq!(r.last(), None);
        r.push(1);
        r.push(2);
        assert_eq!(r.to_vec(), [1, 2]);
        assert_eq!(r.last(), Some(&2));
        r.push(3);
        r.push(4);
        assert_eq!(r.to_vec(), [2, 3, 4]);
        assert_eq!(r.last(), Some(&4));
        for i in 5..=10 {
            r.push(i);
        }
        assert_eq!(r.to_vec(), [8, 9, 10]);
        assert_eq!(r.len(), 3);
        assert_eq!(r.last(), Some(&10));
    }

    #[test]
    fn zero_capacity_holds_one() {
        let mut r = Ring::new(0);
        r.push('a');
        r.push('b');
        assert_eq!(r.capacity(), 1);
        assert_eq!(r.to_vec(), ['b']);
    }

    #[test]
    fn matches_a_naive_model() {
        for cap in 1..6 {
            let mut r = Ring::new(cap);
            let mut all = Vec::new();
            for i in 0..20 {
                r.push(i);
                all.push(i);
                let want: Vec<_> = all[all.len().saturating_sub(cap)..].to_vec();
                assert_eq!(r.to_vec(), want, "cap {cap} after {i}");
            }
        }
    }
}

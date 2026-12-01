//! A maximum flow by shortest augmenting paths over float capacities:
//! the room's shadow prices and the v5 model both serve demand with it.

pub(super) struct Flow {
    head: Vec<Vec<usize>>,
    to: Vec<usize>,
    cap: Vec<f64>,
}

impl Flow {
    pub(super) fn new(n: usize) -> Flow {
        Flow { head: vec![Vec::new(); n], to: Vec::new(), cap: Vec::new() }
    }

    pub(super) fn edge(&mut self, a: usize, b: usize, c: f64) {
        if c <= 0.0 {
            return;
        }
        self.head[a].push(self.to.len());
        self.to.push(b);
        self.cap.push(c);
        self.head[b].push(self.to.len());
        self.to.push(a);
        self.cap.push(0.0);
    }

    pub(super) fn max(&mut self, s: usize, t: usize) -> f64 {
        let n = self.head.len();
        let mut total = 0.0;
        let mut prev = vec![usize::MAX; n];
        let mut queue = Vec::with_capacity(n);
        loop {
            prev.iter_mut().for_each(|p| *p = usize::MAX);
            queue.clear();
            queue.push(s);
            let mut i = 0;
            while i < queue.len() && prev[t] == usize::MAX {
                let u = queue[i];
                i += 1;
                for &e in &self.head[u] {
                    let v = self.to[e];
                    if v != s && prev[v] == usize::MAX && self.cap[e] > 1e-15 {
                        prev[v] = e;
                        queue.push(v);
                    }
                }
            }
            if prev[t] == usize::MAX {
                return total;
            }
            let mut push = f64::INFINITY;
            let mut v = t;
            while v != s {
                let e = prev[v];
                push = push.min(self.cap[e]);
                v = self.to[e ^ 1];
            }
            let mut v = t;
            while v != s {
                let e = prev[v];
                self.cap[e] -= push;
                self.cap[e ^ 1] += push;
                v = self.to[e ^ 1];
            }
            total += push;
        }
    }
}

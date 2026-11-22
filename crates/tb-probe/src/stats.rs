use std::time::Duration;

use crate::ms;

#[derive(Default)]
pub struct LatencyStats {
    samples: Vec<Duration>,
    errors: u32,
}

impl LatencyStats {
    pub fn record(&mut self, d: Duration) {
        self.samples.push(d);
    }

    pub fn error(&mut self) {
        self.errors += 1;
    }

    fn sorted(&self) -> Vec<Duration> {
        let mut s = self.samples.clone();
        s.sort_unstable();
        s
    }

    fn percentile(sorted: &[Duration], p: f64) -> Option<Duration> {
        if sorted.is_empty() {
            return None;
        }
        let idx = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len()) - 1;
        Some(sorted[idx])
    }

    pub fn p95(&self) -> Option<Duration> {
        Self::percentile(&self.sorted(), 0.95)
    }

    pub fn print(&self, title: &str) {
        let s = self.sorted();
        println!("{title}: {} calls, {} errors", s.len(), self.errors);
        if s.is_empty() {
            return;
        }
        let avg = s.iter().sum::<Duration>() / s.len() as u32;
        let p = |q| Self::percentile(&s, q).map_or(0.0, ms);
        println!(
            "  min {:.2} ms | avg {:.2} ms | p50 {:.2} ms | p95 {:.2} ms | p99 {:.2} ms | max {:.2} ms",
            ms(s[0]),
            ms(avg),
            p(0.50),
            p(0.95),
            p(0.99),
            ms(s[s.len() - 1])
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles() {
        let mut s = LatencyStats::default();
        for i in 1..=100 {
            s.record(Duration::from_millis(i));
        }
        assert_eq!(s.p95(), Some(Duration::from_millis(95)));
        assert_eq!(
            LatencyStats::percentile(&[Duration::from_millis(7)], 0.95),
            Some(Duration::from_millis(7))
        );
        assert_eq!(LatencyStats::default().p95(), None);
    }
}

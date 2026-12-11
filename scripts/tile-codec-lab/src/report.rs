// SPDX-License-Identifier: AGPL-3.0-only
//! One flat JSON object a screenshot or pair, and the timing helper.

use std::time::Instant;

#[derive(Default)]
pub struct Report {
    fields: Vec<String>,
}

impl Report {
    pub fn text(&mut self, key: &str, value: &str) {
        self.fields.push(format!("\"{key}\":\"{value}\""));
    }

    pub fn int(&mut self, key: &str, value: usize) {
        self.fields.push(format!("\"{key}\":{value}"));
    }

    pub fn json(&self) -> String {
        format!("{{{}}}", self.fields.join(","))
    }
}

/// Median wall time of seven runs after one warm-up, one thread.
pub fn median_ns(mut work: impl FnMut()) -> u128 {
    work();
    let mut samples: Vec<u128> = (0..7)
        .map(|_| {
            let started = Instant::now();
            work();
            started.elapsed().as_nanos()
        })
        .collect();
    samples.sort_unstable();
    samples[3]
}

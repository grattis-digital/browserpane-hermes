// SPDX-License-Identifier: AGPL-3.0-only
//! V3D per-client engine statistics from `/proc/self/fdinfo`.

use crate::require;

const ENGINES: [&str; 6] = ["bin", "render", "tfu", "csd", "cache_clean", "cpu"];
const CLIENTS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct AuditClient {
    id: u64,
    ns: [u64; 6],
    jobs: [u64; 6],
}

/// One snapshot of every distinct V3D DRM client of this process.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AuditCounters {
    clients: Vec<AuditClient>,
}

/// The unsigned number at the start of `text`, after optional whitespace.
fn leading_number(text: &str) -> Option<u64> {
    let text = text.trim_start();
    let digits = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    text[..digits].parse().ok()
}

/// Splits `<prefix><name>: <number>` into the engine index and the number.
fn engine_field(line: &str, prefix: &str) -> Option<(usize, u64)> {
    let (name, value) = line.strip_prefix(prefix)?.split_once(':')?;
    let value = leading_number(value)?;
    ENGINES
        .iter()
        .position(|engine| *engine == name)
        .map(|index| (index, value))
}

/// Parses one fdinfo file; `None` unless it describes a V3D client.
fn parse_client(text: &str) -> Option<AuditClient> {
    let mut client = AuditClient::default();
    let (mut v3d, mut id, mut ns, mut jobs) = (false, false, 0u32, 0u32);
    for line in text.lines() {
        if let Some(driver) = line.strip_prefix("drm-driver:") {
            if let Some(driver) = driver.split_whitespace().next() {
                v3d = driver == "v3d";
            }
        }
        if let Some(value) = line.strip_prefix("drm-client-id:").and_then(leading_number) {
            client.id = value;
            id = true;
        }
        if let Some((index, value)) = engine_field(line, "drm-engine-") {
            client.ns[index] = value;
            ns |= 1 << index;
        }
        if let Some((index, value)) = engine_field(line, "v3d-jobs-") {
            client.jobs[index] = value;
            jobs |= 1 << index;
        }
    }
    if !v3d {
        return None;
    }
    require!(id && ns == (1 << ENGINES.len()) - 1 && jobs == ns);
    Some(client)
}

impl AuditCounters {
    /// Reads the current counters; requires at least one V3D client.
    pub(super) fn read() -> Self {
        let mut counters = Self::default();
        let directory = std::fs::read_dir("/proc/self/fdinfo");
        require!(directory.is_ok());
        for entry in directory.into_iter().flatten().flatten() {
            // A failed read is the transient directory descriptor.
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            let Some(client) = parse_client(&text) else {
                continue;
            };
            if !counters.clients.iter().any(|known| known.id == client.id) {
                require!(counters.clients.len() < CLIENTS);
                counters.clients.push(client);
            }
        }
        // Unsupported stats must never appear as zero GPU work.
        require!(!counters.clients.is_empty());
        counters
    }
}

/// Prints the summed per-engine deltas between two snapshots.
pub(super) fn print_delta(before: &AuditCounters, after: &AuditCounters) {
    require!(before.clients.len() == after.clients.len());
    let (mut ns, mut jobs) = ([0u64; 6], [0u64; 6]);
    for a in &before.clients {
        let b = after.clients.iter().rfind(|client| client.id == a.id);
        require!(b.is_some());
        let Some(b) = b else { continue };
        for engine in 0..ENGINES.len() {
            require!(b.ns[engine] >= a.ns[engine] && b.jobs[engine] >= a.jobs[engine]);
            ns[engine] += b.ns[engine] - a.ns[engine];
            jobs[engine] += b.jobs[engine] - a.jobs[engine];
        }
    }
    print!(",\"engines\":{{");
    for (engine, name) in ENGINES.iter().enumerate() {
        print!(
            "{}\"{name}\":{{\"activeMs\":{:.6},\"jobs\":{}}}",
            if engine == 0 { "" } else { "," },
            ns[engine] as f64 / 1_000_000.0,
            jobs[engine]
        );
    }
    print!("}}");
}

#[cfg(test)]
#[path = "counters_tests.rs"]
mod tests;

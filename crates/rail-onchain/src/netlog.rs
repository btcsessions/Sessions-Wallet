//! A short, in-memory record of how connecting to the chain server went:
//! what a name resolved to and how long each step took. It's what
//! "Copy connection log" hands over, on every platform. It holds server
//! addresses and timings only: never keys, wallet addresses or amounts.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Lines kept (oldest dropped first).
const KEEP: usize = 150;

static LINES: Mutex<VecDeque<(u64, String)>> = Mutex::new(VecDeque::new());

/// Add a line (also sent to the ordinary log).
pub fn note(line: impl Into<String>) {
    let line = line.into();
    tracing::info!("node: {line}");
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut lines = LINES.lock().unwrap_or_else(|e| e.into_inner());
    if lines.len() >= KEEP {
        lines.pop_front();
    }
    lines.push_back((at, line));
}

/// The lines so far, oldest first, each with its time of day (UTC).
pub fn dump() -> String {
    let lines = LINES.lock().unwrap_or_else(|e| e.into_inner());
    lines
        .iter()
        .map(|(at, l)| {
            let s = at % 86_400;
            format!("{:02}:{:02}:{:02} {l}", s / 3600, s % 3600 / 60, s % 60)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_the_latest_lines_in_order() {
        for i in 0..(super::KEEP + 5) {
            super::note(format!("netlog-test {i}"));
        }
        let all = super::dump();
        let mine: Vec<&str> = all.lines().filter(|l| l.contains("netlog-test")).collect();
        assert!(mine.len() <= super::KEEP);
        assert!(mine.last().unwrap().ends_with(&format!("netlog-test {}", super::KEEP + 4)));
        assert!(all.lines().count() <= super::KEEP);
    }
}

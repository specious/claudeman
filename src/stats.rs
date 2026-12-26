//! Totals over every session.

use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::civil::Date;

use crate::scan::{Session, Usage};
use crate::util;

#[derive(Default)]
pub struct Stats {
    pub sessions: usize,
    pub read: usize,
    pub size: u64,
    pub disk: u64,
    pub prompts: u64,
    pub replies: u64,
    pub tool_calls: u64,
    pub subagents: u64,
    pub active_ms: u64,
    pub cost: f64,
    pub costed: usize,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub first: i64,
    pub usage: Usage,
    pub models: BTreeMap<String, (u64, Usage)>,
    pub tools: HashMap<String, u64>,
    /// Replies and tokens by local day.
    pub days: BTreeMap<Date, (u64, u64)>,
    pub hours: [u64; 24],
    pub projects: HashMap<String, (usize, u64)>,
}

pub fn gather(sessions: &[Session]) -> Stats {
    let mut stats = Stats { sessions: sessions.len(), ..Stats::default() };
    let mut seen = HashSet::new();
    for session in sessions {
        stats.size += session.size;
        stats.disk += session.disk;
        let project = stats.projects.entry(session.project.clone()).or_default();
        project.0 += 1;
        project.1 += session.disk;
        let Some(s) = &session.summary else { continue };
        stats.read += 1;
        stats.prompts += s.n_prompts as u64;
        stats.subagents += s.subagents as u64;
        stats.active_ms += s.active_ms;
        stats.lines_added += s.lines_added;
        stats.lines_removed += s.lines_removed;
        if let Some(cost) = s.cost {
            stats.cost += cost;
            stats.costed += 1;
        }
        if s.started > 0 && (stats.first == 0 || s.started < stats.first) {
            stats.first = s.started;
        }
        for (tool, n) in &s.tools {
            *stats.tools.entry(tool.clone()).or_default() += *n as u64;
            stats.tool_calls += *n as u64;
        }
        for reply in &s.replies {
            // A forked session repeats its parent's replies.
            if !seen.insert(reply.key) {
                continue;
            }
            stats.replies += 1;
            stats.usage.add(reply.usage);
            let model = s.models.get(reply.model as usize).cloned().unwrap_or_default();
            let entry = stats.models.entry(model).or_default();
            entry.0 += 1;
            entry.1.add(reply.usage);
            if let Some(time) = util::local(reply.ts) {
                let day = stats.days.entry(time.date()).or_default();
                day.0 += 1;
                day.1 += reply.usage.total();
                stats.hours[time.hour() as usize] += 1;
            }
        }
    }
    stats
}

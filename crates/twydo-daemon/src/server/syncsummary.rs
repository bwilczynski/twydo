//! The sync summary of `views.get`: the TUI status line's wording, minus its `:command` hints,
//! for a client that can only inform (the phone). The first thing that needs a person wins.

use std::collections::BTreeMap;

use chrono::{DateTime, FixedOffset};
use twydo_core::sync::report::force_name;

use crate::protocol::methods::{SyncView, WireCollState};
use crate::protocol::views::SyncSummary;
use crate::server::settings::server_host;

/// Longest detail, in characters, so an error text cannot flood a phone.
const DETAIL_MAX: usize = 300;

fn ago(secs: i64) -> String {
    match secs {
        ..60 => "just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}

fn cap(text: String) -> String {
    if text.chars().count() <= DETAIL_MAX {
        return text;
    }
    let mut out: String = text.chars().take(DETAIL_MAX - 1).collect();
    out.push('…');
    out
}

/// Every http(s) URL in `text` cut to its host, so a raw sync error never shows a phone the
/// CalDAV username, password or path.
fn redact_urls(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let at = ["http://", "https://"]
            .iter()
            .filter_map(|p| lower[i..].find(p).map(|j| i + j))
            .min();
        let Some(start) = at else {
            out.push_str(&text[i..]);
            break;
        };
        out.push_str(&text[i..start]);
        // A URL runs to whitespace or a character never legal in one: `(` and `'` are legal
        // in userinfo and paths, so they never end it.
        let end = text[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '<' | '>' | '`'))
            .map_or(text.len(), |j| start + j);
        // Sentence punctuation after a URL stays; only the host of what precedes it is shown.
        let url = text[start..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '\'']);
        out.push_str(&server_host(url).unwrap_or_else(|| "the server".into()));
        out.push_str(&text[start + url.len()..end]);
        i = end;
    }
    out
}

pub fn summary(
    sync: &SyncView,
    conflicts: usize,
    now: DateTime<FixedOffset>,
    lists: &BTreeMap<String, String>,
) -> SyncSummary {
    let list_name = |id: &String| lists.get(id).unwrap_or(id).clone();
    let attention = |headline: String, detail: String| SyncSummary {
        attention: true,
        headline,
        detail: Some(cap(redact_urls(&detail))),
        last_success: sync.last_success,
    };
    let discovery_in_error = sync
        .last_error
        .as_deref()
        .filter(|e| e.starts_with("list discovery failed;"));
    if let Some(err) = sync
        .last_error
        .as_deref()
        .filter(|_| discovery_in_error.is_none())
    {
        let next = sync
            .next_attempt
            .map(|t| {
                format!(
                    " Next try {}.",
                    t.with_timezone(now.offset()).format("%H:%M")
                )
            })
            .unwrap_or_default();
        return attention(
            "Sync failing".into(),
            format!("{}.{next}", err.trim_end_matches('.')),
        );
    }
    if let Some(err) = discovery_in_error.or(sync.discovery_error.as_deref()) {
        return attention("List discovery failed".into(), err.to_string());
    }
    let emptied: Vec<(&String, String, bool)> = sync
        .collections
        .iter()
        .filter_map(|(id, st)| match st {
            WireCollState::EmptiedRemote => Some((id, list_name(id), true)),
            WireCollState::EmptiedLocal => Some((id, list_name(id), false)),
            _ => None,
        })
        .collect();
    if !emptied.is_empty() {
        let headline = match emptied.as_slice() {
            [(_, name, true)] => format!("\"{name}\" was emptied on the server"),
            [(_, name, false)] => format!("\"{name}\" was emptied here"),
            many => format!("{} lists were emptied", many.len()),
        };
        let runs: Vec<String> = emptied
            .iter()
            .map(|(id, name, _)| {
                let all = lists.iter().map(|(id, n)| (id.as_str(), n.clone()));
                let arg = force_name(all, id, name);
                format!("Run: tdo sync --force-delete \"{arg}\"")
            })
            .collect();
        let detail = if emptied.len() == 1 {
            format!("Not applied automatically. {}", runs[0])
        } else {
            runs.join("; ")
        };
        return attention(headline, detail);
    }
    if conflicts > 0 {
        let headline = match conflicts {
            1 => "1 conflict".to_string(),
            n => format!("{n} conflicts"),
        };
        return attention(headline, "Resolve them in tdo.".into());
    }
    if !sync.auto {
        return attention("Sync is off".into(), "Turn it on in tdo.".into());
    }
    let headline = match sync.last_success {
        Some(t) => format!("Synced {}", ago((now.to_utc() - t).num_seconds())),
        None => "Not synced yet".into(),
    };
    SyncSummary {
        attention: false,
        headline,
        detail: None,
        last_success: sync.last_success,
    }
}

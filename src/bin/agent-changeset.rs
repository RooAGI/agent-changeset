//! Shows which project files changed, by whom and when. Reads only.

use agent_changeset::{Action, ChangeKind, History, HistoryQuery, Record, StoreOptions};
use std::io::Write;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

const HELP: &str = "\
Shows which project files changed, by which agent and when.

Usage:
  agent-changeset history <where> [filters] [--json]
  agent-changeset diff <where> <record> <file>

Where:
  --config <file>     the store's options, as JSON; or both of:
  --project <folder>  the project
  --data <folder>     the application's data folder

Filters:
  --agent <name>            changes by this agent
  --label <name>=<value>    changes with this label; may be repeated
  --changeset <id>          changes from this task
  --path <file or folder>   changes to this file, or in this folder
  --action <action>         landed, undone, edited, outside or taken_back
  --since <time>            e.g. 2026-12-01, 2026-12-01T09:30:00Z, 90m, 24h, 7d
  --until <time>            the same
  --limit <number>          at most this many, the newest

Times are UTC. --json prints one record per line.
";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("agent-changeset: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Vec<String>) -> Result<(), String> {
    let mut args = args.into_iter();
    let command = args.next().unwrap_or_default();
    match command.as_str() {
        "history" | "diff" => {}
        "" | "help" | "--help" | "-h" => return print(HELP),
        "--version" => return print(concat!("agent-changeset ", env!("CARGO_PKG_VERSION"), "\n")),
        _ => return Err(format!("unknown command {command:?}; see --help")),
    }
    let (mut config, mut project, mut data) = (None, None, None);
    let mut query = HistoryQuery::default();
    let (mut json, mut filtered) = (false, false);
    let mut names = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--config" => config = Some(value()?),
            "--project" => project = Some(value()?),
            "--data" => data = Some(value()?),
            "--help" | "-h" => return print(HELP),
            _ if !arg.starts_with("--") => names.push(arg),
            _ => {
                filtered = true;
                match arg.as_str() {
                    "--json" => json = true,
                    "--agent" => query.agent = Some(value()?),
                    "--changeset" => query.changeset = Some(value()?),
                    "--path" => query.path = Some(value()?),
                    "--since" => query.since_ms = Some(time(&value()?)?),
                    "--until" => query.until_ms = Some(time(&value()?)?),
                    "--limit" => query.limit = Some(value()?.parse().map_err(|_| "--limit needs a number")?),
                    "--label" => {
                        let label = value()?;
                        let (name, value) = label.split_once('=').ok_or("--label needs <name>=<value>")?;
                        query.labels.insert(name.into(), value.into());
                    }
                    "--action" => {
                        let action = value()?;
                        query.action = Some(
                            serde_json::from_value(action.as_str().into())
                                .map_err(|_| format!("unknown action {action:?}"))?,
                        );
                    }
                    _ => return Err(format!("unknown option {arg}; see --help")),
                }
            }
        }
    }
    let options: StoreOptions = match (config, project, data) {
        (Some(file), None, None) => {
            let text = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
            serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?
        }
        (None, Some(project), Some(data)) => StoreOptions::new(project, data),
        _ => return Err("give either --config, or --project and --data".into()),
    };
    let history = History::open(&options).map_err(|e| e.to_string())?;
    if command == "diff" {
        let [record, file] = &names[..] else { return Err("diff needs a record and a file".into()) };
        if filtered {
            return Err("diff takes no filters".into());
        }
        return print(&history.diff(record, file).map_err(|e| e.to_string())?);
    }
    if let Some(name) = names.first() {
        return Err(format!("unexpected {name:?}; see --help"));
    }
    let records = history.query(&query).map_err(|e| e.to_string())?;
    let mut text = String::new();
    for record in &records {
        if json {
            text += &serde_json::to_string(record).expect("a record is plain data");
            text.push('\n');
        } else {
            text += &describe(record);
        }
    }
    if records.is_empty() && !json {
        text = "No matching changes.\n".into();
    }
    print(&text)
}

fn print(text: &str) -> Result<(), String> {
    match std::io::stdout().write_all(text.as_bytes()) {
        // The reader, such as `head`, has seen enough.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        other => other.map_err(|e| e.to_string()),
    }
}

/// Names come from agents; they must not control the terminal.
fn plain(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { '\u{fffd}' } else { c }).collect()
}

fn describe(record: &Record) -> String {
    let who = match (&record.actor, record.action) {
        (Some(actor), _) => actor.agent.as_str(),
        (None, Action::Outside) => "outside",
        (None, _) => "(no agent given)",
    };
    let what = match record.action {
        Action::Landed => "landed",
        Action::Undone => "undone",
        Action::Edited => "edited",
        Action::Outside => "changed",
        Action::TakenBack => "interrupted, nothing changed",
        _ => "other",
    };
    let mut text = format!("{}  {}  {what}", date(record.time_ms), plain(who));
    if let Some(id) = &record.changeset {
        text += &format!("  task {}", plain(id));
    }
    for (name, value) in record.actor.iter().flat_map(|actor| &actor.labels) {
        text += &format!("  {}={}", plain(name), plain(value));
    }
    if let Some(since) = record.since_ms {
        text += &format!("  (some time after {})", date(since));
    }
    text += &format!("\n  record {}\n", record.id);
    for change in &record.changes {
        let kind = match change.kind {
            ChangeKind::Added => 'A',
            ChangeKind::Modified => 'M',
            ChangeKind::Deleted => 'D',
        };
        text += &format!("  {kind} {}\n", plain(&change.path));
    }
    text.push('\n');
    text
}

fn date(ms: u64) -> String {
    let seconds = ms / 1000;
    // Howard Hinnant's algorithm for days since 1970-01-01.
    let days = (seconds / 86_400) as i64 + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    let (hour, minute, second) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn time(text: &str) -> Result<u64, String> {
    let bad = || format!("{text:?} is not a time; use 2026-12-01, 2026-12-01T09:30:00Z, 90m, 24h or 7d");
    let unit = match text.chars().last() {
        Some('m') => 60_000,
        Some('h') => 3_600_000,
        Some('d') => 86_400_000,
        _ => 0,
    };
    if unit > 0 {
        let count: u64 = text[..text.len() - 1].parse().map_err(|_| bad())?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64);
        return Ok(now.saturating_sub(count.saturating_mul(unit)));
    }
    let full = if text.len() == 10 { format!("{text}T00:00:00Z") } else { text.to_string() };
    let number = |range: std::ops::Range<usize>| full.get(range).and_then(|part| part.parse::<i64>().ok());
    let parts = (number(0..4), number(5..7), number(8..10), number(11..13), number(14..16), number(17..19));
    let (Some(year), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = parts else {
        return Err(bad());
    };
    if year < 1970 || !(1..=12).contains(&month) {
        return Err(bad());
    }
    let shifted = if month > 2 { year } else { year - 1 };
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let days = shifted * 365 + shifted / 4 - shifted / 100 + shifted / 400 + of_year - 719_468;
    let ms = ((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000;
    // Anything that does not come back the same was not a date.
    let ms = u64::try_from(ms).map_err(|_| bad())?;
    if date(ms) == full { Ok(ms) } else { Err(bad()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_dates() {
        for (text, ms) in [("1970-01-01", 0), ("2000-02-29T12:00:01Z", 951_825_601_000), ("2026-12-01", 1_796_083_200_000)] {
            assert_eq!(time(text), Ok(ms));
            assert!(date(ms).starts_with(text));
        }
        for text in ["", "x", "2026-02-29", "2026-13-01", "2026-12-01 10:00:00", "2026-12-01T25:00:00Z", "-5d", "é", "1é"] {
            assert!(time(text).is_err(), "{text}");
        }
        assert!(time("1d").unwrap() < time("1h").unwrap());
    }
}

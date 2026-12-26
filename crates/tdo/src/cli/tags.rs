//! `tdo tags`: the tags that exist and how many tasks have each (tag hints design, section 6),
//! counted from the answer to a query.

use serde::Serialize;
use twydo_core::model::nameindex::NameIndex;
use twydo_core::model::tags::shown;

use super::query::{ask, print};
use crate::client::Target;

/// The tasks that have a tag.
const TAGGED: &str = "not tag:none";

/// The version of the printed JSON.
const SCHEMA: u32 = 1;

#[derive(Serialize)]
struct Printed<'a> {
    schema: u32,
    healthy: bool,
    problems: &'a [String],
    tags: Vec<Tag<'a>>,
}

#[derive(Serialize)]
struct Tag<'a> {
    name: &'a str,
    tasks: usize,
}

/// `tdo tags`. Exit codes as `tdo query`.
pub fn run(target: &Target, json: bool) -> i32 {
    let answer = match ask(target, TAGGED.to_string()) {
        Ok(a) => a,
        Err(code) => return code,
    };
    let index = NameIndex::tags(answer.tasks.iter().map(|t| t.tags.as_slice()));
    if json {
        let tags = index.entries().iter().map(|e| Tag {
            name: &e.name,
            tasks: e.tasks,
        });
        let printed = Printed {
            schema: SCHEMA,
            healthy: answer.healthy,
            problems: &answer.problems,
            tags: tags.collect(),
        };
        return print(&serde_json::to_string_pretty(&printed).expect("json"));
    }
    for problem in &answer.problems {
        eprintln!("tdo: {problem}");
    }
    let Some(most) = index.entries().first() else {
        eprintln!("no tags");
        return 0;
    };
    // Aligned with the highest count, which comes first.
    let width = most.tasks.to_string().len();
    let lines: Vec<String> = index
        .entries()
        .iter()
        .map(|e| format!("{:>width$}  {}", e.tasks, shown(&e.name)))
        .collect();
    print(&lines.join("\n"))
}

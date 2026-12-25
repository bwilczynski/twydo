//! `tdo query`: a search for scripts, printed as JSON (search design §6). The daemon answers
//! (`tasks.query`); stdout holds that answer or nothing.

use std::io::{ErrorKind, Write};
use std::time::Duration;

use serde::Serialize;
use twydo_daemon::client::ClientError;
use twydo_daemon::protocol::query::{TasksQueryParams, TasksQueryResult};
use twydo_daemon::protocol::rpc::METHOD_NOT_FOUND;

use super::EXIT_ERROR;
use super::sync::{client_error, connect};
use crate::client::{self, CLI_TIMEOUT, Target};

/// How long the call waits for a daemon that is still starting.
const STARTUP_WAIT: Duration = Duration::from_secs(30);

/// The version of the printed JSON.
const SCHEMA: u32 = 1;

#[derive(Serialize)]
struct Printed {
    schema: u32,
    #[serde(flatten)]
    answer: TasksQueryResult,
}

/// `tdo query`. Exit 0 when the query was answered, healthy or not; 2 when it is wrong or the
/// daemon cannot answer.
pub fn run(target: &Target, query: String) -> i32 {
    let client = match connect(target) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let answer: TasksQueryResult = match client::call_ready(
        &client.caller(),
        "tasks.query",
        &TasksQueryParams { query },
        CLI_TIMEOUT,
        STARTUP_WAIT,
    ) {
        Ok(r) => r,
        Err(ClientError::Rpc(e)) if e.code == METHOD_NOT_FOUND => {
            eprintln!(
                "tdo: the daemon does not know this command; restart it with tdo daemon stop"
            );
            return EXIT_ERROR;
        }
        Err(e) => return client_error(&e),
    };
    let printed = Printed {
        schema: SCHEMA,
        answer,
    };
    print(&serde_json::to_string_pretty(&printed).expect("json"))
}

/// Writes `text` and a newline. A reader that left early (`| head`) is not an error.
fn print(text: &str) -> i32 {
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{text}").and_then(|()| out.flush()) {
        Ok(()) => 0,
        Err(e) if e.kind() == ErrorKind::BrokenPipe => 0,
        Err(e) => {
            eprintln!("tdo: cannot write the answer: {e}");
            EXIT_ERROR
        }
    }
}

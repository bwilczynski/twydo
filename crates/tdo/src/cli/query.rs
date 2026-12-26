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
    let answer = match ask(target, query) {
        Ok(a) => a,
        Err(code) => return code,
    };
    let printed = Printed {
        schema: SCHEMA,
        answer,
    };
    print(&serde_json::to_string_pretty(&printed).expect("json"))
}

/// The daemon's answer to `query`, or the exit code after saying why there is none.
pub(super) fn ask(target: &Target, query: String) -> Result<TasksQueryResult, i32> {
    let client = connect(target)?;
    match client::call_ready(
        &client.caller(),
        "tasks.query",
        &TasksQueryParams { query },
        CLI_TIMEOUT,
        STARTUP_WAIT,
    ) {
        Ok(r) => Ok(r),
        Err(ClientError::Rpc(e)) if e.code == METHOD_NOT_FOUND => {
            eprintln!(
                "tdo: the daemon does not know this command; restart it with tdo daemon stop"
            );
            Err(EXIT_ERROR)
        }
        Err(e) => Err(client_error(&e)),
    }
}

/// Writes `text` and a newline. A reader that left early (`| head`) is not an error.
pub(super) fn print(text: &str) -> i32 {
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

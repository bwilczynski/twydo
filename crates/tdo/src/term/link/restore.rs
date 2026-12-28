//! What the `:backups` panel asks of the daemon. Reads run beside the link, because a comparison
//! waits for a running sync and a backup folder may be slow. The one restore, or undo of one,
//! is kept until its end is known and sent again under the same request id after a reconnect.

use std::time::{Duration, Instant};

use twydo_daemon::client::{Caller, ClientError};
use twydo_daemon::protocol::admin::JournalRevertParams;
use twydo_daemon::protocol::backup::{BackupDiffParams, RestoreParams, RestorePreviewParams};
use twydo_daemon::protocol::jobs::{JobResult, JobStarted, JobState};
use twydo_daemon::protocol::methods::{OpGetParams, OpState, WriteOutcome, WriteResult};
use twydo_daemon::protocol::rpc::{ErrorKind as RpcKind, METHOD_NOT_FOUND};

use super::{Held, Job, Lost, Thread, Update, call};
use crate::app::{BackupAnswer, BackupAsk, RestoreCall, RestoreEnd};

/// How long the daemon has to answer a read: as long as `tdo backup` gives it.
const READ: Duration = Duration::from_secs(600);
/// How long until a call the daemon was too busy for goes out again, and a queued undo is asked
/// about again.
const AGAIN: Duration = Duration::from_millis(500);
/// How long the daemon may fail to say how a restore goes before its end counts as unknown.
const LOOKUPS_FAIL: Duration = Duration::from_secs(60);

/// Since when the lookups of the running restore have failed, across reconnects.
#[derive(Default)]
pub(super) struct Lookups(Option<Instant>);

impl Lookups {
    /// Notes that one failed; whether to stop asking.
    pub(super) fn given_up(&mut self, now: Instant) -> bool {
        now - *self.0.get_or_insert(now) >= LOOKUPS_FAIL
    }
}

/// The restore, or undo of one, whose start or end is not known yet.
pub(super) struct Pending {
    request_id: String,
    call: RestoreCall,
    /// The daemon queued the undo; `op.get` says what becomes of it.
    queued: bool,
    /// When to send, or ask, next.
    at: Instant,
}

/// Asks the daemon on a thread of its own.
pub(super) fn read(t: &Thread, caller: Caller, n: u64, ask: BackupAsk) {
    let ups = t.ups.clone();
    let run = move || {
        let answer = answer(&caller, ask).map_err(|e| match e {
            ClientError::Rpc(e) if e.code == METHOD_NOT_FOUND => {
                "the daemon is older than this tdo; run tdo daemon stop".into()
            }
            ClientError::Rpc(e) => e.message,
            ClientError::Decode(m) => m,
            ClientError::TimedOut(_) => "the daemon did not answer; try again".into(),
            _ => "daemon connection lost; try again".into(),
        });
        let _ = ups.send(Update::Backups(n, answer));
    };
    let started = std::thread::Builder::new()
        .name("tdo-backups".into())
        .spawn(run);
    if let Err(e) = started {
        t.send(Update::Backups(n, Err(e.to_string())));
    }
}

fn answer(caller: &Caller, ask: BackupAsk) -> Result<BackupAnswer, ClientError> {
    Ok(match ask {
        BackupAsk::List => {
            BackupAnswer::List(caller.call_timeout("backup.list", serde_json::json!({}), READ)?)
        }
        BackupAsk::Diff { id } => {
            let params = BackupDiffParams {
                id,
                against: None,
                list: None,
                task: None,
            };
            BackupAnswer::Diff(caller.call_timeout("backup.diff", params, READ)?)
        }
        BackupAsk::Preview { id, selection } => {
            let params = RestorePreviewParams {
                id,
                selection,
                from: None,
            };
            BackupAnswer::Preview(Box::new(caller.call_timeout(
                "backup.preview",
                params,
                READ,
            )?))
        }
    })
}

impl Thread {
    pub(super) fn restore(
        &mut self,
        caller: &Caller,
        held: &mut Held,
        call: RestoreCall,
    ) -> Result<(), Lost> {
        self.restore = Some(Pending {
            request_id: format!("restore-{}", caller.next_request_id()),
            call,
            queued: false,
            at: Instant::now(),
        });
        self.restore_due(caller, held)
    }

    /// Sends what is due of the restore in hand. Called on every turn and after a reconnect.
    pub(super) fn restore_due(&mut self, caller: &Caller, held: &mut Held) -> Result<(), Lost> {
        if self.restore.as_ref().is_none_or(|p| p.at > Instant::now()) {
            return Ok(());
        }
        let Some(p) = self.restore.take() else {
            return Ok(());
        };
        match &p.call {
            _ if p.queued => self.queued_undo(caller, p),
            RestoreCall::Restore {
                id,
                selection,
                digest,
            } => {
                let params = RestoreParams {
                    request_id: p.request_id.clone(),
                    id: id.clone(),
                    selection: selection.clone(),
                    digest: digest.clone(),
                    from: None,
                };
                match call::<_, JobStarted>(caller, "backup.restore", &params) {
                    Ok(s) => {
                        self.jobs.insert(s.job_id.clone(), Job::Restore);
                        self.lookups = Lookups::default();
                        self.check_job(caller, held, &s.job_id)
                            .map_err(Lost::Failed)
                    }
                    Err(e) => self.restore_unanswered(p, e),
                }
            }
            RestoreCall::Undo { op_id } => {
                let params = JournalRevertParams {
                    session: caller.session().unwrap_or_default(),
                    request_id: p.request_id.clone(),
                    op_id: op_id.clone(),
                };
                match call::<_, WriteResult>(caller, "journal.revert", &params) {
                    Ok(r) if r.outcome == WriteOutcome::Queued => {
                        self.send(Update::Restore(RestoreEnd::UndoQueued));
                        self.restore = Some(Pending {
                            queued: true,
                            at: Instant::now() + AGAIN,
                            ..p
                        });
                        Ok(())
                    }
                    Ok(_) => {
                        self.send(Update::Restore(RestoreEnd::Undone));
                        Ok(())
                    }
                    Err(e) => self.restore_unanswered(p, e),
                }
            }
        }
    }

    fn queued_undo(&mut self, caller: &Caller, p: Pending) -> Result<(), Lost> {
        let params = OpGetParams {
            op_id: None,
            request_id: Some(p.request_id.clone()),
        };
        let end = match call::<_, OpState>(caller, "op.get", &params) {
            Ok(OpState::Pending) => {
                self.restore = Some(Pending {
                    at: Instant::now() + AGAIN,
                    ..p
                });
                return Ok(());
            }
            Ok(OpState::Applied { .. } | OpState::Satisfied { .. }) => RestoreEnd::Undone,
            Ok(OpState::Refused { message, .. }) => RestoreEnd::Failed(message),
            Ok(OpState::Cancelled) => RestoreEnd::Failed("it was cancelled".into()),
            Ok(OpState::Unknown) => RestoreEnd::Unknown,
            Err(e) => return self.restore_unanswered(p, e),
        };
        self.send(Update::Restore(end));
        Ok(())
    }

    /// A call without a result: refused, to be sent again shortly, or after a reconnect.
    fn restore_unanswered(&mut self, p: Pending, e: ClientError) -> Result<(), Lost> {
        match e {
            ClientError::Rpc(e)
                if e.data.as_ref().map(|d| d.kind) == Some(RpcKind::Unavailable) =>
            {
                self.restore = Some(Pending {
                    at: Instant::now() + AGAIN,
                    ..p
                });
                Ok(())
            }
            // The answer about a queued undo got lost, not the undo.
            ClientError::Rpc(_) if p.queued => {
                self.send(Update::Restore(RestoreEnd::Unknown));
                Ok(())
            }
            ClientError::Rpc(e) => {
                let kind = e.data.as_ref().map(|d| d.kind);
                // An undo that stopped in the middle is finished by the journal's recovery.
                let begun = matches!(kind, Some(RpcKind::Internal | RpcKind::Stuck));
                let undo = matches!(p.call, RestoreCall::Undo { .. });
                self.send(Update::Restore(match begun && undo {
                    true => RestoreEnd::Unclear(e.message),
                    false => RestoreEnd::Failed(e.message),
                }));
                Ok(())
            }
            ClientError::Decode(_) => {
                self.send(Update::Restore(RestoreEnd::Unknown));
                Ok(())
            }
            e => {
                self.restore = Some(p);
                Err(Lost::Failed(e.to_string()))
            }
        }
    }

    /// The link will not connect again: nobody will say how it ended.
    pub(super) fn restore_given_up(&mut self) {
        let job = self.jobs.values().any(|j| matches!(j, Job::Restore));
        if self.restore.take().is_some() || job {
            self.jobs.retain(|_, j| !matches!(j, Job::Restore));
            self.send(Update::Restore(RestoreEnd::Unknown));
        }
    }
}

/// What the end of the job says.
pub(super) fn ended(state: JobState) -> RestoreEnd {
    match state {
        JobState::Finished {
            result: JobResult::Restored { op_id, tasks, .. },
        } => RestoreEnd::Restored { op_id, tasks },
        // The daemon no longer knows the job.
        JobState::Failed {
            kind: RpcKind::NotFound,
            ..
        } => RestoreEnd::Unknown,
        JobState::Failed { message, .. } => RestoreEnd::Failed(message),
        JobState::Interrupted => {
            RestoreEnd::Failed("the daemon stopped before it restored anything".into())
        }
        _ => RestoreEnd::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookups_that_keep_failing_are_given_up_after_a_minute() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut l = Lookups::default();
        assert!(!l.given_up(at(0)));
        assert!(!l.given_up(at(59)));
        assert!(l.given_up(at(60)));
        // One that worked begins anew.
        l = Lookups::default();
        assert!(!l.given_up(at(61)));
    }
}

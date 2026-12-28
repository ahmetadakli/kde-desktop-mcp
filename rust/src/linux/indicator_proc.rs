//! The process that shows what the server does (`indicator`).

use std::time::Duration;

use tokio::io::AsyncWriteExt;

use crate::linux::LinuxBackend;

/// The `--indicator` child process, started on the first action.
#[derive(Default)]
pub(super) struct IndicatorProc {
    pub(super) child: Option<(
        tokio::process::Child,
        tokio::process::ChildStdin,
        tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    )>,
    /// Turned off by DESKTOP_MCP_INDICATOR=0, or after the child failed.
    pub(super) off: bool,
}

impl IndicatorProc {
    pub(super) fn spawn(&mut self) -> bool {
        if self.off {
            return false;
        }
        if self.child.is_some() {
            return true;
        }
        let env_off = std::env::var("DESKTOP_MCP_INDICATOR").is_ok_and(|v| v == "0");
        let child = std::env::current_exe()
            .ok()
            .filter(|_| !env_off)
            .and_then(|exe| {
                tokio::process::Command::new(exe)
                    .arg("--indicator")
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .ok()
            });
        let Some(mut child) = child else {
            self.off = true;
            return false;
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            self.off = true;
            return false;
        };
        use tokio::io::AsyncBufReadExt;
        let lines = tokio::io::BufReader::new(stdout).lines();
        self.child = Some((child, stdin, lines));
        true
    }

    pub(super) async fn write(&mut self, line: &str) -> bool {
        let Some((_, stdin, _)) = self.child.as_mut() else {
            return false;
        };
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .is_ok()
            && stdin.flush().await.is_ok()
    }

    /// Drop a child that stopped answering. It may come back only when it
    /// ended cleanly, i.e. on its idle exit; whether it did.
    fn drop_child(&mut self) -> bool {
        let idle_exit = match self.child.as_mut() {
            Some((child, _, _)) => matches!(child.try_wait(), Ok(Some(s)) if s.success()),
            None => false,
        };
        self.child = None;
        self.off |= !idle_exit;
        idle_exit
    }

    /// Send one command line. A child that cannot take it is dropped; after
    /// its idle exit, with `restart`, a fresh one gets the line. The
    /// indicator stays off after a child failed, or when a fresh one cannot
    /// take the line either.
    pub(super) async fn send(&mut self, line: &str, restart: bool) -> bool {
        if self.write(line).await {
            return true;
        }
        if !self.drop_child() || !restart {
            return false;
        }
        if self.spawn() && self.write(line).await {
            return true;
        }
        self.child = None;
        self.off = true;
        false
    }
}

/// How long a screenshot waits for the indicator to clear the screen.
const INDICATOR_HIDE_WAIT: Duration = Duration::from_millis(300);

impl LinuxBackend {
    /// Clear the indicator off the screen before a capture, waiting for it
    /// to confirm (briefly; a stuck indicator is dropped).
    pub(super) async fn hide_indicator(&self) {
        let mut ind = self.indicator.lock().await;
        // A child that exited shows nothing: no need for a new one.
        if ind.child.is_none() || !ind.send("hide", false).await {
            return;
        }
        let answered = match ind.child.as_mut() {
            Some((_, _, lines)) => {
                tokio::time::timeout(INDICATOR_HIDE_WAIT, lines.next_line()).await
            }
            None => return,
        };
        match answered {
            Ok(Ok(Some(l))) if l == "hidden" => {}
            // Closed: it may just have reached its idle exit.
            Ok(Ok(None)) => {
                ind.drop_child();
            }
            _ => {
                ind.child = None;
                ind.off = true;
            }
        }
    }
}

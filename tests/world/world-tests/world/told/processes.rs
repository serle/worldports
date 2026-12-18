//! Every call of the processes part but the worker's start and `exit` (`super::ending`), each made once at a site.

use std::time::Duration;

use worldports::{Command, Stdio, World, conformance::Breach, prelude::*, processes_calls};

use super::{Lines, told};

/// One child's life; its answer is the lines the calls were made on.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a `Program`")]
pub(crate) fn processes<W: World>(w: W, _: &str) -> Result<String, Breach> {
    let (w, lines) = (&w, &mut Lines::default());
    let soon = |w: &W| w.clock().now() + Duration::from_millis(1);
    let mut sleep = Command::new("sleep");
    sleep.args = vec!["30".into()];
    (sleep.stdin, sleep.stdout) = (Stdio::Pipe, Stdio::Pipe);
    let (child, pipes) = told!(lines, w, processes_calls::Spawn, spawn(&sleep, &[])).expect("spawn");
    let (input, out) = (pipes.stdin.expect("stdin"), pipes.stdout.expect("stdout"));
    let _ = told!(lines, w, processes_calls::ChildPid, pid(&child));
    let _ = told!(lines, w, processes_calls::Read, read(&out, &mut [0; 8]));
    // The child writes nothing, reads nothing and does not end, so each wait reaches its deadline.
    let _ = told!(lines, w, processes_calls::ReadBy, read_by(&out, &mut [0; 8], soon(w)));
    let quotes = [b'5'; 4096];
    while told!(lines, w, processes_calls::Write, write(&input, &quotes)).expect("write").is_some() {}
    let _ = told!(lines, w, processes_calls::WriteBy, write_by(&input, &quotes, soon(w)));
    let _ = told!(lines, w, processes_calls::Wait, wait(&child));
    let _ = told!(lines, w, processes_calls::WaitBy, wait_by(&child, soon(w)));
    let _ = told!(lines, w, processes_calls::Stdin, stdin());
    Ok(lines.text())
}

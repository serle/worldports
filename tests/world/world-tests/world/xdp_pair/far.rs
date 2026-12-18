//! The far end of a cabled pair: a socket that does what the near end tells it, one line a
//! command on its standard input, one line an answer on its standard output.
//!
//! A command or an answer is what follows the `@` of its line: the test harness prints its own
//! words on the same pipe, and may leave some before it.

use std::{
    io::{self, Write as _},
    process,
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use worldports::{Outgoing, Received, prelude::*};
use worldports_host::Host;

use super::end::{BURST, End, Mode, SOON, carrier, frame_len, frame_number, pin};
use crate::xdp::steer::{Attach, Steering};

/// The CPU the far end's thread stays on.
const CPU: u32 = 4;

/// What the far end does with the frames that arrive.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Sends each of the cases' frames back as it came.
    Echo,
    /// Counts the cases' frames.
    Sink,
}

/// The frames a sink counted, and when the first and the last of them came.
#[derive(Default)]
struct Counted {
    frames: u64,
    span: Option<(Instant, Instant)>,
}

/// One turn of the echo: what arrived goes back out of the chunk it arrived in, and the chunks
/// of what was sent go back to the fill ring.
#[inline]
fn echo(end: &mut End, got: &mut Received<BURST>, out: &mut Outgoing<BURST>) {
    // The receive side is kicked only when nothing is waiting: a driver raises the flag at the
    // end of every pass, and a kick with frames on the ring is an interrupt for nothing.
    if end.rx.receive(got) == 0 {
        end.wake_rx();
    }
    while let Some(frame) = got.pop() {
        if frame_number(frame.bytes(&end.umem)).is_none() {
            end.recycle(frame.into_frame());
        } else if let Err(frame) = out.push_received(frame) {
            end.recycle(frame.into_frame());
        }
    }
    if !out.is_empty() {
        end.transmit(out);
        end.wake_tx();
    }
    end.refill();
}

/// One turn of the sink: what arrived is counted, and its chunks go back to the fill ring.
#[inline]
fn sink(end: &mut End, got: &mut Received<BURST>, counted: &mut Counted) {
    if end.rx.receive(got) == 0 {
        end.wake_rx();
        return;
    }
    let now = Instant::now();
    while let Some(frame) = got.pop() {
        if frame_number(frame.bytes(&end.umem)).is_some() {
            counted.frames += 1;
            counted.span = Some((counted.span.map_or(now, |(first, _)| first), now));
        }
        end.recycle(frame.into_frame());
    }
    end.refill();
}

/// The far end's state between commands.
struct Far {
    ifname: String,
    ifindex: u32,
    steering: Option<Steering>,
    end: Option<End>,
    role: Role,
    counted: Counted,
}

impl Far {
    /// Does `command`, and returns the words after `ok` of its answer.
    fn obey(&mut self, command: &str) -> io::Result<String> {
        let mut words = command.split_whitespace();
        match words.next() {
            Some("bind") => {
                let mode = Mode {
                    zero_copy: words.next() == Some("zc"),
                    need_wakeup: words.next() == Some("1"),
                    busy_poll: words.next() == Some("1"),
                };
                // The socket before leaves its queue first.
                self.end = None;
                if self.steering.is_none() {
                    self.steering = Some(Steering::attach(self.ifindex, Attach::Native)?);
                }
                let steering = self.steering.as_ref().expect("attached above");
                let mut end = End::bind(self.ifindex, 0, mode, 2048, steering)?;
                end.give(2048);
                end.wake_rx();
                let deadline = Instant::now() + SOON;
                while !carrier(&self.ifname) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                let granted = end.rx.zero_copy();
                (self.end, self.role) = (Some(end), Role::Echo);
                Ok(format!("zc={}", u8::from(granted)))
            }
            Some("echo") => {
                self.role = Role::Echo;
                Ok(String::new())
            }
            Some("sink") => {
                (self.role, self.counted) = (Role::Sink, Counted::default());
                Ok(String::new())
            }
            Some("count") => {
                let nanos = self.counted.span.map_or(0, |(first, last)| last.duration_since(first).as_nanos());
                let kicks = self.end.as_ref().map_or(0, |end| end.kicks.rx);
                Ok(format!("{} {nanos} {kicks}", self.counted.frames))
            }
            Some("send") => {
                let number = |word: Option<&str>| word.and_then(|w| w.parse::<u8>().ok()).ok_or_else(|| io::Error::other("send <first> <count>"));
                let (first, count) = (number(words.next())?, number(words.next())?);
                let end = self.end.as_mut().ok_or_else(|| io::Error::other("no socket is bound"))?;
                end.send((0..count).map(|i| first.wrapping_add(i)), frame_len);
                end.reap_all(usize::from(count));
                Ok(String::new())
            }
            Some("unbind") => {
                self.end = None;
                Ok(String::new())
            }
            _ => Err(io::Error::other(format!("no such command: {command}"))),
        }
    }
}

/// Runs the far end on the interface `ifname` until its standard input ends.
pub(super) fn far(ifname: &str) -> ! {
    let (commands, lines) = mpsc::channel::<String>();
    thread::spawn(move || {
        for line in io::stdin().lines() {
            let Ok(line) = line else { break };
            if let Some((_, command)) = line.rsplit_once('@')
                && commands.send(command.to_owned()).is_err()
            {
                break;
            }
        }
        // The near end is gone: the kernel closes the sockets and detaches the program.
        process::exit(0);
    });
    pin(CPU);
    let ifindex = Host.net().if_nametoindex(ifname).expect("the far end's interface");
    let mut far = Far {
        ifname: ifname.to_owned(),
        ifindex,
        steering: None,
        end: None,
        role: Role::Echo,
        counted: Counted::default(),
    };
    serve(&mut far, &lines)
}

/// Serves commands and moves frames between them.
fn serve(far: &mut Far, lines: &Receiver<String>) -> ! {
    // Made anew for each socket: a container is of one UMEM.
    let mut containers = None;
    loop {
        if let Ok(command) = lines.try_recv() {
            containers = None;
            let answer = match far.obey(&command) {
                Ok(words) => format!("@ok {words}"),
                Err(e) => format!("@err {command}: {e}"),
            };
            let _ = writeln!(io::stdout(), "{answer}");
        }
        let Some(end) = far.end.as_mut() else {
            thread::sleep(Duration::from_millis(1));
            continue;
        };
        let (got, out) = containers.get_or_insert_with(|| (Received::<BURST>::new(&end.umem), Outgoing::<BURST>::new(&end.umem)));
        match far.role {
            Role::Echo => echo(end, got, out),
            Role::Sink => sink(end, got, &mut far.counted),
        }
    }
}

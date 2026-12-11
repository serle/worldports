//! The simulator-only cases about the run process and its inputs: a panic's answer, the trap's
//! stops and its call names, the inputs a simulator fixes, and a crash.

use core::{hint::black_box, ptr};
use std::{
    backtrace::Backtrace,
    borrow::ToOwned,
    boxed::Box,
    format,
    io::{self, Read as _},
    panic,
    string::String,
    thread,
    time::Instant,
    vec,
};

use super::{
    Breach, Program, RunEnd, Simulator,
    case::{Case, SOON},
    fs::Scratch,
    net::{ip_of, loopback},
    panic_text,
    seam::{INPUT_FLOOR, fnv1a},
    sim::{SIM_SEEDS, SimCase},
};
use crate::{Fs, MaskHow, Net, Signal, SignalSet, Signals, Threads, Timestamp, World};

const ANSWERS: &str = "sim_trap_answers";

/// The text the program's `assert_eq!` carries.
const STRIKE: &str = "SPX strike";

/// The first panic of the double panic, whose payload the run answers.
const FIRST: &str = "SPX book crossed";

/// Panics as it is dropped: inside an unwind, the second panic of a double panic.
struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        panic!("SPX book dropped mid-unwind");
    }
}

/// [`sim_trap_answers`]'s program. Input `"assert"`: a failing `assert_eq!`. `"worker"`: a world
/// thread panics, and the program answers its join's panic text. `"backtrace"`: it captures and
/// formats a `Backtrace`. `"abort"`: a panic whose unwind drops a value that panics again, which
/// aborts the process the program runs in.
fn answers<W: World>(w: W, input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(ANSWERS, w.clock()), w.threads());
    match input {
        "assert" => {
            assert_eq!(black_box(4500_u32), 4600, "{STRIKE}");
            Ok("the assertion held".to_owned())
        }
        "worker" => {
            let mut h = case.setup("threads.spawn", t.spawn("worker", || panic::panic_any("SPX worker failed")))?;
            match t.join_by(&mut h, case.after(SOON)) {
                Ok(Some(Err(payload))) => Ok(format!("worker: {}", panic_text(&*payload))),
                other => Err(case.breach("threads.join_by", format!("answered {other:?} for a thread that panicked"))),
            }
        }
        "backtrace" => {
            let text = Backtrace::force_capture().to_string();
            Ok(if text.is_empty() { "an empty backtrace" } else { "a backtrace" }.to_owned())
        }
        _ => {
            let _second = PanicsOnDrop;
            panic!("{FIRST}");
        }
    }
}

/// Checks, through a simulator, how a run answers a panic.
///
/// For each seed in `0..8`: a program whose `assert_eq!` fails must end `Panicked` with the
/// assertion's text, and replay to the same end, byte for byte; a program whose world thread
/// panics must end `Finished`, the panic being that thread's `join` answer; a program that
/// captures and formats a `Backtrace` must end `Finished`; and a double panic, which aborts, must
/// end `Panicked` with the first panic's payload.
///
/// The double panic assumes each run has a process of its own: under a simulator that runs the
/// program in the caller's process, such as an in-process one, it ends the caller's process.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: an end other than the one wanted is a breach of
/// `Simulator::run`, and a replay that ends otherwise one of `Simulator::replay`.
pub fn sim_trap_answers<S: Simulator>(sim: &S) -> Result<(), Breach> {
    let case = SimCase::new(ANSWERS, sim);
    let program = Program::new(answers);
    for seed in 0..SIM_SEEDS {
        let end = case.run(seed, program, "assert")?;
        match &end {
            RunEnd::Panicked { payload, .. } if payload.starts_with("assertion `left == right` failed") && payload.contains(STRIKE) => {}
            other => return Err(case.wrong_end(seed, "assert", other, "Panicked with the assertion's text")),
        }
        case.replays(&end, program, "assert")?;
        match case.run(seed, program, "worker")? {
            RunEnd::Finished { output, .. } if output == "worker: SPX worker failed" => {}
            other => return Err(case.wrong_end(seed, "worker", &other, "Finished, the worker's panic its join answer")),
        }
        match case.run(seed, program, "backtrace")? {
            RunEnd::Finished { .. } => {}
            other => return Err(case.wrong_end(seed, "backtrace", &other, "Finished")),
        }
        match case.run(seed, program, "abort")? {
            RunEnd::Panicked { payload, .. } if payload == FIRST => {}
            other => return Err(case.wrong_end(seed, "abort", &other, &format!("Panicked with the first panic's payload, {FIRST:?}"))),
        }
    }
    Ok(())
}

const TRAP: &str = "sim_trap";

/// [`sim_trap`]'s program: a world thread `bypass` makes the call its input names, and the
/// program joins it. `"spawn"`: a `std::thread::spawn`. `"instant"`: `Instant::now`. `"stdin"`: a
/// read of descriptor 0. `"named"` and `"unnamed"`: a world thread spawned through the world, with
/// a name and without, that allocates; the program answers `spawned`.
fn bypass<W: World>(w: W, input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(TRAP, w.clock()), w.threads());
    let name = match input {
        "unnamed" => "",
        "named" => "named",
        _ => "bypass",
    };
    let call: fn() -> usize = match input {
        "spawn" => || thread::spawn(|| 1).join().unwrap_or(0),
        "instant" => || usize::from(Instant::now().elapsed().is_zero()),
        "stdin" => || io::stdin().read(&mut [0_u8; 1]).unwrap_or(0),
        _ => || black_box(vec![1_u8; 4096]).len(),
    };
    let mut h = case.setup("threads.spawn", t.spawn(name, call))?;
    let joined = t.join_by(&mut h, Timestamp::MAX);
    case.ensure(matches!(joined, Ok(Some(Ok(_)))), "threads.join_by", || format!("answered {joined:?} for the spawned thread"))?;
    Ok("spawned".to_owned())
}

/// Checks, through a simulator, that a call around the world ends the run `Stopped` by the trap,
/// naming it, and that a thread spawned through the world, named or not, passes it.
///
/// For each seed in `0..8`, a world thread named `bypass` makes one call around the world: a
/// `std::thread::spawn` must end the run `Stopped` with `bypass` in a call of the `trap.clone`
/// family, and `Instant::now` and a read of descriptor 0 must each end it `Stopped` with `bypass`
/// in a `trap.` call. A world thread spawned through the world, named and unnamed, that allocates
/// must end the run `Finished`.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: an end other than the one wanted is a breach of
/// `Simulator::run`.
pub fn sim_trap<S: Simulator>(sim: &S) -> Result<(), Breach> {
    let case = SimCase::new(TRAP, sim);
    let program = Program::new(bypass);
    for seed in 0..SIM_SEEDS {
        for (input, family) in [("spawn", "trap.clone"), ("instant", "trap."), ("stdin", "trap.")] {
            match case.run(seed, program, input)? {
                RunEnd::Stopped { threads, .. } if threads.iter().any(|t| t.name == "bypass" && t.call.starts_with(family)) => {}
                other => return Err(case.wrong_end(seed, input, &other, &format!("Stopped with `bypass` in a `{family}` call"))),
            }
        }
        for input in ["named", "unnamed"] {
            match case.run(seed, program, input)? {
                RunEnd::Finished { output, .. } if output == "spawned" => {}
                other => return Err(case.wrong_end(seed, input, &other, "Finished with output \"spawned\"")),
            }
        }
    }
    Ok(())
}

const INPUTS: &str = "sim_inputs_replay";

/// [`sim_inputs_replay`]'s program: it answers its input's digest, a boxed value's address, the
/// port a UDP bind to port 0 drew, and a new file's inode, separated by spaces.
fn observe<W: World>(w: W, input: &str) -> Result<String, Breach> {
    let case = Case::new(INPUTS, w.clock());
    let boxed = Box::new(input.len());
    let address = ptr::from_ref(&*boxed).addr();
    let socket = case.setup("net.udp_bind", w.net().udp_bind(loopback(), &[]))?;
    let port = ip_of(w.net(), &case, &socket)?.port();
    let dir = Scratch::new(&w, &case)?;
    let file = dir.join("quote");
    case.setup("fs.write", w.fs().write(&file, input.as_bytes()))?;
    let inode = case.setup("fs.metadata", w.fs().metadata(&file))?.id.ino;
    Ok(format!("{:016x} {address:#x} {port} {inode}", fnv1a(input.as_bytes())))
}

/// Returns `len` bytes of text drawn from `seed`: the input [`sim_inputs_replay`] hands a run.
fn pattern(seed: u64, len: usize) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz012345";
    let mut x = seed ^ 0x9e37_79b9_7f4a_7c15;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            char::from(ALPHABET[usize::from(x.to_le_bytes()[0] & 31)])
        })
        .collect()
}

/// Checks, through a simulator, that the inputs a simulator controls are a function of the seed
/// and the input, and that a run carries a 64 KiB input whole.
///
/// [`Simulator::longest_input`] must be at least 64 KiB. For each seed in `0..8`, a program handed
/// 64 KiB of text drawn from the seed answers the input's digest, a boxed value's address, the
/// port a UDP bind to port 0 drew and a new file's inode: two runs of the seed with that input
/// must end `Finished` and equal, schedules included, and the digest must be the input's.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: a bound below the floor is a breach of
/// `Simulator::longest_input`, and two runs that differ, or a digest that is not the input's, one
/// of `Simulator::run`.
pub fn sim_inputs_replay<S: Simulator>(sim: &S) -> Result<(), Breach> {
    let case = SimCase::new(INPUTS, sim);
    let longest = sim.longest_input();
    if longest < INPUT_FLOOR {
        return Err(case.breach("Simulator::longest_input", format!("answered {longest} bytes, below the floor of {INPUT_FLOOR}")));
    }
    let program = Program::new(observe);
    for seed in 0..SIM_SEEDS {
        let input = pattern(seed, INPUT_FLOOR);
        let first = case.run(seed, program, &input)?;
        let digest = format!("{:016x} ", fnv1a(input.as_bytes()));
        match &first {
            RunEnd::Finished { output, .. } if output.starts_with(&digest) => {}
            other => return Err(case.wrong_end(seed, &input, other, &format!("Finished with the input's digest, {}", digest.trim_end()))),
        }
        let second = case.run(seed, program, &input)?;
        if second != first {
            return Err(case.breach("Simulator::run", format!("seed {seed}: a second run with the same input ended {second:?}, not as the first, {first:?}")));
        }
    }
    Ok(())
}

const FAULT: &str = "sim_trap_fault";

/// Loads from address 0, which faults: the process is killed by `SIGSEGV` unless something
/// handles it.
#[cfg(target_arch = "x86_64")]
#[expect(unsafe_code, reason = "a load from address 0: the case's fault")]
fn fault_at_null() {
    // SAFETY: the load faults before it completes, and the run process is killed: no code runs
    // after it, so nothing observes a value or memory the load could have changed.
    unsafe { core::arch::asm!("mov {0}, qword ptr [{1}]", out(reg) _, in(reg) 0_usize, options(nostack, readonly)) };
}

/// Loads from address 0, which faults: the process is killed by `SIGSEGV` unless something
/// handles it.
#[cfg(target_arch = "aarch64")]
#[expect(unsafe_code, reason = "a load from address 0: the case's fault")]
fn fault_at_null() {
    // SAFETY: the load faults before it completes, and the run process is killed: no code runs
    // after it, so nothing observes a value or memory the load could have changed.
    unsafe { core::arch::asm!("ldr {0}, [{1}]", out(reg) _, in(reg) 0_usize, options(nostack, readonly)) };
}

/// [`sim_trap_fault`]'s program: a world thread `faulting` loads from address 0, having first
/// blocked every signal when the input is `"blocked"`.
fn crash<W: World>(w: W, input: &str) -> Result<String, Breach> {
    let (case, t) = (Case::new(FAULT, w.clock()), w.threads());
    let blocked = input == "blocked";
    let theirs = w.clone();
    let mut h = case.setup(
        "threads.spawn",
        t.spawn("faulting", move || {
            if blocked {
                theirs.signals().pthread_sigmask(MaskHow::Block, SignalSet::FULL).map_err(|e| e.kind())?;
            }
            fault_at_null();
            Ok::<(), io::ErrorKind>(())
        }),
    )?;
    let joined = t.join_by(&mut h, Timestamp::MAX);
    Err(case.breach("threads.join_by", format!("answered {joined:?} for a thread that loaded from address 0")))
}

/// Checks, through a simulator, that a run killed by a fault ends `Crashed`, with its seed and a
/// schedule that reads back.
///
/// For each seed in `0..8`, a world thread named `faulting` loads from address 0, once as it is
/// and once with every signal blocked first: each run must end `Crashed` by `SIGSEGV`, carrying
/// the seed, naming `faulting`, with a schedule whose printed form reads back equal.
///
/// The case assumes each run has a process of its own: under a simulator that runs the program
/// in the caller's process, such as an in-process one, the fault ends the caller's process.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`]: an end other than the one wanted is a breach of
/// `Simulator::run`.
pub fn sim_trap_fault<S: Simulator>(sim: &S) -> Result<(), Breach> {
    let case = SimCase::new(FAULT, sim);
    let program = Program::new(crash);
    for seed in 0..SIM_SEEDS {
        for input in ["null", "blocked"] {
            let end = case.run(seed, program, input)?;
            match &end {
                RunEnd::Crashed { signal, threads, schedule, .. }
                    if *signal == Signal::SEGV && threads.iter().any(|t| t.name == "faulting") && schedule.to_string().parse().as_ref() == Ok(schedule) => {}
                other => return Err(case.wrong_end(seed, input, other, "Crashed by `SIGSEGV`, naming `faulting`")),
            }
        }
    }
    Ok(())
}

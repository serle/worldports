//! The seam's values: a schedule's printed forms, the ends' seed and schedule, a stopped thread,
//! a program's handle and the panic text.

use std::{
    borrow::ToOwned,
    format,
    panic::{catch_unwind, panic_any},
    string::{String, ToString},
    vec,
    vec::Vec,
};

use super::{ParseScheduleError, Program, RunEnd, Schedule, StoppedThread, fnv1a, panic_text};
use crate::Signal;

#[test]
fn a_schedule_prints_as_hex_and_reads_back_equal() {
    let schedule = Schedule::new(vec![0x00, 0x0f, 0xa0, 0xff]);
    assert_eq!(schedule.to_string(), "000fa0ff");
    assert_eq!("000fa0ff".parse(), Ok(schedule.clone()));
    assert_eq!("000FA0FF".parse(), Ok(schedule));
    assert_eq!("".parse(), Ok(Schedule::new(vec![])));
    assert_eq!(Schedule::new(vec![7, 9]).as_bytes(), [7, 9]);
}

#[test]
fn text_that_is_not_hex_is_refused_at_its_first_wrong_digit() {
    assert_eq!("0g".parse::<Schedule>(), Err(ParseScheduleError { offset: 1 }));
    assert_eq!("g0".parse::<Schedule>(), Err(ParseScheduleError { offset: 0 }));
    assert_eq!("00zz".parse::<Schedule>(), Err(ParseScheduleError { offset: 2 }));
    assert_eq!("abc".parse::<Schedule>(), Err(ParseScheduleError { offset: 2 }));
    assert_eq!("g0a".parse::<Schedule>(), Err(ParseScheduleError { offset: 0 }), "a wrong digit before an unpaired tail");
    assert_eq!("0g1".parse::<Schedule>(), Err(ParseScheduleError { offset: 1 }));
    assert_eq!("é".parse::<Schedule>().map_err(|e| e.offset()), Err(0));
    assert_eq!(ParseScheduleError { offset: 3 }.to_string(), "not a schedule: no hex pair at byte 3");
}

#[test]
fn a_long_schedule_debugs_on_one_short_line_that_tells_two_apart() {
    let mut bytes: Vec<u8> = (0..100_000_u32).map(|i| i.to_le_bytes()[0]).collect();
    let a = Schedule::new(bytes.clone());
    if let Some(last) = bytes.last_mut() {
        *last ^= 1;
    }
    let b = Schedule::new(bytes);
    let (shown_a, shown_b) = (format!("{a:?}"), format!("{b:?}"));
    for shown in [&shown_a, &shown_b] {
        assert!(!shown.contains('\n') && shown.len() < 80, "{shown}");
        assert!(shown.starts_with("Schedule { len: 100000, digest: "), "{shown}");
    }
    assert_ne!(shown_a, shown_b, "two schedules that differ only in their last byte");
    assert_eq!(format!("{:?}", Schedule::new(vec![])), "Schedule { len: 0, digest: cbf29ce484222325 }");
}

#[test]
fn the_digest_is_fnv1a_64() {
    assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
}

#[test]
fn every_end_answers_its_seed_and_schedule() {
    let schedule = Schedule::new(vec![0x5f]);
    let ends = [
        RunEnd::Finished {
            seed: 1,
            schedule: schedule.clone(),
            output: "SPX".into(),
        },
        RunEnd::Failed {
            seed: 2,
            schedule: schedule.clone(),
            message: "no quote".into(),
        },
        RunEnd::Panicked {
            seed: 3,
            schedule: schedule.clone(),
            payload: "crossed".into(),
        },
        RunEnd::Stopped {
            seed: 4,
            schedule: schedule.clone(),
            threads: vec![],
            unreplayable: false,
        },
        RunEnd::Crashed {
            seed: 5,
            schedule: schedule.clone(),
            signal: Signal::SEGV,
            threads: vec![],
        },
    ];
    for (n, end) in (1..).zip(&ends) {
        assert_eq!((end.seed(), end.schedule()), (n, &schedule), "{end:?}");
    }
}

#[test]
fn a_stopped_thread_is_built_by_new() {
    let t = StoppedThread::new("a", String::from("trap.clone3"));
    assert_eq!(
        t,
        StoppedThread {
            name: "a".into(),
            call: "trap.clone3".into()
        }
    );
    assert!(t.call.starts_with("trap.clone"));
}

/// A program for the tests: its world is a number.
fn quoted(strike: u16, input: &str) -> Result<String, crate::conformance::Breach> {
    Ok(format!("{input} {strike}"))
}

#[test]
fn a_program_is_a_copyable_function_that_a_closure_without_captures_coerces_to() {
    let program = Program::new(quoted);
    let copy = program;
    assert_eq!(program.call(4500, "SPX").ok(), Some("SPX 4500".to_owned()));
    assert_eq!((copy.as_fn())(4600, "SPX").ok(), Some("SPX 4600".to_owned()));
    let closure: Program<u16> = Program::new(|_, input| Ok(input.to_owned()));
    assert_eq!(closure.call(0, "echo").ok(), Some("echo".to_owned()));
    let shown = format!("{program:?}");
    assert!(shown.starts_with("Program(0x") && shown.ends_with(')'), "{shown}");
}

#[test]
fn panic_text_reads_a_str_a_string_or_names_any_other() {
    let of = |f: fn()| catch_unwind(f).expect_err("it panics");
    assert_eq!(panic_text(&*of(|| panic!("SPX crossed"))), "SPX crossed");
    assert_eq!(panic_text(&*of(|| panic!("SPX strike {}", 4500))), "SPX strike 4500");
    assert_eq!(panic_text(&*of(|| panic_any(String::from("owned")))), "owned");
    assert_eq!(panic_text(&*of(|| panic_any(7_u8))), "Box<dyn Any>");
}

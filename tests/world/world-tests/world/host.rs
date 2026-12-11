//! `Host`: zero-sized, its kernel check, and its parts as the direct calls.

use std::mem::size_of_val;

use outside::Bench;
use worldports::{Cells, KernelVersion, World};
use worldports_host::{DlLoader, Host, Parts, PosixShm, StdEnv, StdFs, SystemClock, parts, running_kernel};

#[test]
fn host_and_its_parts_are_zero_sized() {
    assert_eq!(size_of::<Cells>(), 8);
    assert_eq!(size_of_val(&Host), 0);
    assert_eq!(size_of_val(&parts! {}), size_of::<Cells>(), "a composed world holds only its cells");
    assert_eq!(size_of_val(Host.fs()), 0);
    assert_eq!(size_of_val(Host.env()), 0);
    assert_eq!(size_of_val(Host.os()), 0);
    assert_eq!(size_of_val(Host.shm()), 0);
    assert_eq!(size_of_val(Host.loader()), 0);
    assert_eq!(size_of_val(&Host.clock()), 0);
}

#[test]
fn the_constant_the_constructor_and_the_default_are_one_value() {
    assert_eq!(Host, Host::default());
    assert_eq!(Host, Host::<SystemClock>::default());
    assert_eq!(format!("{Host:?}"), "Host<SystemClock>");
    let w = Parts::host();
    assert_eq!((w.clock, w.fs, w.env), (SystemClock, StdFs, StdEnv));
    assert_eq!((w.shm, w.loader), (PosixShm, DlLoader));
}

#[test]
fn the_startup_check_passes_on_this_kernel_and_agrees_across_worlds() {
    let running = running_kernel().expect("these tests run on Linux 7.0 or later");
    assert!(running >= KernelVersion::REQUIRED);
    assert_eq!(Host::checked(), Ok(Host));
    assert_eq!(Host.check_kernel(), Ok(()));
    assert_eq!(parts! {}.check_kernel(), Ok(()));
    assert_eq!(Bench::new().check_kernel(), Ok(()));
}

#[test]
fn a_world_that_declares_an_old_kernel_is_refused_with_its_release() {
    let bench = Bench {
        release: "6.8.0-49-generic",
        ..Bench::new()
    };
    let refused = bench.check_kernel().unwrap_err();
    assert_eq!(refused.found(), "6.8.0-49-generic");
    assert_eq!(refused.required(), KernelVersion::REQUIRED);
    assert_eq!(refused.to_string(), "the kernel is `6.8.0-49-generic`, and worldports needs Linux 7.0 or later");
}

#[test]
fn releases_are_read_by_major_and_minor() {
    assert_eq!(KernelVersion::of_release("7.0.0-44-generic"), Some(KernelVersion::new(7, 0)));
    assert_eq!(KernelVersion::of_release("7.12-rc3"), Some(KernelVersion::new(7, 12)));
    assert_eq!(KernelVersion::of_release("7"), None);
    assert_eq!(KernelVersion::of_release("seven.0"), None);
    assert_eq!(KernelVersion::check_release("10.1").map(KernelVersion::major), Ok(10));
    assert!(KernelVersion::check_release("").is_err());
    assert_eq!(KernelVersion::REQUIRED.to_string(), "7.0");
}

//! Unit tests of the kernel floor's values.

use super::KernelVersion;

#[test]
fn every_release_of_the_table_parses_as_it_says() {
    // The parser and this table are kept identical with the other one that guards Linux 7.0:
    // change one only with the other.
    const RELEASES: &[(&str, Option<(u32, u32)>)] = &[
        ("7.0.0-48-generic", Some((7, 0))),
        ("7.0.0-44-generic", Some((7, 0))),
        ("6.8.0-49-generic", Some((6, 8))),
        ("6.15.2", Some((6, 15))),
        ("7.1-rc3", Some((7, 1))),
        ("7.1.3", Some((7, 1))),
        ("12.04", Some((12, 4))),
        ("10.2", Some((10, 2))),
        ("", None),
        ("7", None),
        ("7.x", None),
        ("seven.0", None),
        ("generic", None),
        ("+7.0", None),
        ("7.+1", None),
        (".7", None),
    ];

    for &(release, version) in RELEASES {
        assert_eq!(KernelVersion::of_release(release), version.map(|(major, minor)| KernelVersion::new(major, minor)), "{release:?}");
    }
    assert_eq!(KernelVersion::of_release("7.0.0-48-generic\n"), Some(KernelVersion::REQUIRED), "trailing whitespace is ignored");
}

#[test]
fn a_release_names_its_version_only_by_digits() {
    assert_eq!(KernelVersion::of_release("+7.0"), None);
    assert_eq!(KernelVersion::of_release("7.+1"), None);
    assert_eq!(KernelVersion::of_release(".7"), None);
    assert_eq!(KernelVersion::of_release("7.1.3"), Some(KernelVersion::new(7, 1)));
    assert_eq!(KernelVersion::of_release("12.04"), Some(KernelVersion::new(12, 4)));
    let v = KernelVersion::new(7, 12);
    assert_eq!((v.major(), v.minor(), v.to_string()), (7, 12, "7.12".to_owned()));
}

#[test]
fn an_old_or_unreadable_release_is_refused_with_its_text() {
    let refused = KernelVersion::check_release("6.8.0-49-generic").unwrap_err();
    assert_eq!((refused.found(), refused.required()), ("6.8.0-49-generic", KernelVersion::REQUIRED));
    assert_eq!(KernelVersion::check_release("seven").unwrap_err().found(), "seven");
    assert_eq!(KernelVersion::check_release("7.0.0-48-generic"), Ok(KernelVersion::REQUIRED));
}

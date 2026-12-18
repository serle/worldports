//! The cases of a descriptor crossing to a library and back: lent, given away and adopted, and
//! given up as a bare number a library may or may not have closed, and duplicated to a number high
//! above the ones the program reuses.

use core::cmp::Ordering;
use std::{
    format,
    io::ErrorKind,
    os::fd::{AsRawFd, IntoRawFd, RawFd},
};

use super::{Breach, case::Case};
use crate::{IntoOwnedFd, LendFd, MemfdFlags, Os, RlimitResource, ShareFds};

const LEND: &str = "LendFd::lend_fd";
const GIVE: &str = "IntoOwnedFd::into_owned_fd";
const ADOPT: &str = "os.adopt_fd";
const FLAGS: &str = "os.fcntl_getfd";
const NUMBER: &str = "os.kcmp_file_number";
const ADOPT_NUMBER: &str = "os.adopt_fd_number";
const FROM: &str = "os.dup_cloexec_from";

/// Checks the three crossings of a descriptor, on a memfd the world makes.
///
/// **Lent**, it is a real open descriptor (a number that is not negative), or the world refuses
/// with `Unsupported`: a world never lends a number of its own table. **Given away**, it is an
/// `OwnedFd`, or the world refuses and hands back the same resource, which lends as it did.
/// **Adopted** again, the `OwnedFd` is a resource of the world its calls take, or the world
/// refuses and hands the `OwnedFd` back, the same descriptor, still open. So whatever a world
/// answers, the descriptor has one owner at every step and none is lost.
///
/// The case is not in [`cases`](super::cases): it needs [`ShareFds`], which a world may lack.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn descriptor_crossing<W: ShareFds>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("descriptor_crossing", w.clock()), w.os());
    let fd = case.setup("os.memfd_create", os.memfd_create(c"case-crossing", MemfdFlags::CLOEXEC))?;
    let lent = match fd.lend_fd() {
        Ok(lent) => {
            let number = lent.as_raw_fd();
            case.ensure(number >= 0, LEND, || format!("lent the number {number}"))?;
            Some(number)
        }
        Err(e) => {
            case.ensure(e.kind() == ErrorKind::Unsupported, LEND, || {
                format!("refused with {e:?}, where a world with no real descriptor answers `Unsupported`")
            })?;
            None
        }
    };
    let owned = match fd.into_owned_fd() {
        Ok(owned) => owned,
        Err(refused) => {
            let again = refused.into_inner().lend_fd().ok().map(|fd| fd.as_raw_fd());
            return case.ensure(again == lent, GIVE, || format!("handed back a resource that lends {again:?}, where the one given lent {lent:?}"));
        }
    };
    let number = owned.as_raw_fd();
    match os.adopt_fd(owned) {
        Ok(adopted) => {
            let flags = case.setup(FLAGS, os.fcntl_getfd(&adopted))?;
            case.ensure(flags & 1 == 1, ADOPT, || "the adopted descriptor lost its close-on-exec flag, which adoption does not change".into())?;
            match adopted.lend_fd() {
                Ok(lent) => case.ensure(lent.as_raw_fd() == number, ADOPT, || format!("adopted the descriptor {number} and lends {}", lent.as_raw_fd())),
                Err(e) => Err(case.breach(LEND, format!("refused with {e:?} for a descriptor the world adopted, which is a real one"))),
            }
        }
        Err(back) => case.ensure(back.value.as_raw_fd() == number, ADOPT, || {
            format!("refused with {:?} and handed back the descriptor {}, where it was given {number}", back.error, back.value.as_raw_fd())
        }),
    }
}

/// Checks a descriptor given up as a bare number, as a program hands one to a library.
///
/// The library may close it: a duplicate kept beside it says whether the number is still its
/// file, and the number is taken back into the world only then.
///
/// While the number is open, [`Os::kcmp_file_number`] answers `Equal` against the duplicate and
/// not against another file. Adopted with [`Os::adopt_fd_number`], it is that file again
/// ([`Os::kcmp_file`] answers `Equal`). Once the adopted descriptor is dropped the number is
/// closed: the look answers `EBADF`, or names another file another thread opened there since,
/// never the duplicate's.
///
/// The case is not in [`cases`](super::cases): it needs [`ShareFds`], which a world may lack.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
#[expect(unsafe_code, reason = "the case adopts a number it gave up and holds alone")]
pub fn descriptor_given_up<W: ShareFds>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("descriptor_given_up", w.clock()), w.os());
    let fd = case.setup("os.memfd_create", os.memfd_create(c"case-given-up", MemfdFlags::CLOEXEC))?;
    let other = case.setup("os.memfd_create", os.memfd_create(c"case-other", MemfdFlags::CLOEXEC))?;
    let keep = case.setup("os.dup_cloexec", os.dup_cloexec(&fd))?;
    let Ok(owned) = fd.into_owned_fd() else {
        return Err(case.unserved(GIVE));
    };
    let number = owned.into_raw_fd();
    let same = os.kcmp_file_number(&keep, number);
    if same.as_ref().is_err_and(|e| e.kind() == ErrorKind::Unsupported) {
        // SAFETY: `number` was given up above and nothing else holds it.
        let _ = unsafe { os.adopt_fd_number(number) };
        return Err(case.unserved(NUMBER));
    }
    let apart = os.kcmp_file_number(&other, number).map_err(|e| e.raw_os_error());
    let same = same.map_err(|e| e.raw_os_error());
    // SAFETY: `number` was given up above, nothing else holds it, and the look said it is still
    // the duplicate's file.
    let adopted = match unsafe { os.adopt_fd_number(number) } {
        Ok(adopted) => adopted,
        Err(back) if back.error.kind() == ErrorKind::Unsupported => return Err(case.unserved(ADOPT_NUMBER)),
        Err(back) => return Err(case.breach(ADOPT_NUMBER, format!("refused the open number {number} with {:?}", back.error))),
    };
    case.ensure(same == Ok(Ordering::Equal), NUMBER, || format!("answered {same:?} for the number of the duplicate's file, not `Equal`"))?;
    case.ensure(apart.is_ok_and(|o| o != Ordering::Equal), NUMBER, || {
        format!("answered {apart:?} against another file, not a difference")
    })?;
    let back = case.setup("os.kcmp_file", os.kcmp_file(&adopted, &keep))?;
    case.ensure(back == Ordering::Equal, ADOPT_NUMBER, || format!("the adopted number is {back:?} to the duplicate, not the same file"))?;
    drop(adopted);
    let closed = os.kcmp_file_number(&keep, number).map_err(|e| e.raw_os_error());
    case.ensure(closed != Ok(Ordering::Equal), NUMBER, || format!("answered {closed:?} for the number after its descriptor was dropped"))
}

/// Checks a duplicate made at or above a floor near the descriptor limit.
///
/// [`Os::dup_cloexec_from`] with a floor 64 below the soft `RLIMIT_NOFILE` (or 2^20 below an
/// infinite one) answers a number at or above the floor, of the same file
/// ([`Os::kcmp_file_number`] answers `Equal`); a floor at the soft limit is `InvalidInput`.
///
/// The case is not in [`cases`](super::cases): it hands a real descriptor out of the world, which
/// needs [`ShareFds`], as its siblings do.
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
pub fn descriptor_duplicated_high<W: ShareFds>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("descriptor_duplicated_high", w.clock()), w.os());
    let fd = case.setup("os.memfd_create", os.memfd_create(c"case-high", MemfdFlags::CLOEXEC))?;
    let limit = case.setup("os.getrlimit", os.getrlimit(RlimitResource::Nofile))?;
    let soft = RawFd::try_from(limit.soft.unwrap_or(1 << 20).min(1 << 20)).unwrap_or(1 << 20);
    let floor = soft.saturating_sub(64).max(0);
    let high = match os.dup_cloexec_from(&fd, floor) {
        Err(e) if e.kind() == ErrorKind::Unsupported => return Err(case.unserved(FROM)),
        made => case.setup(FROM, made)?,
    };
    let number = high.as_raw_fd();
    case.ensure(number >= floor, FROM, || format!("answered number {number} for a floor of {floor}"))?;
    let same = os.kcmp_file_number(&fd, number);
    if same.as_ref().is_err_and(|e| e.kind() == ErrorKind::Unsupported) {
        return Err(case.unserved(NUMBER));
    }
    let same = same.map_err(|e| e.raw_os_error());
    case.ensure(same == Ok(Ordering::Equal), FROM, || format!("the duplicate's number answered {same:?}, not the same file"))?;
    let past = os.dup_cloexec_from(&fd, soft).map(drop).map_err(|e| e.kind());
    case.ensure(past == Err(ErrorKind::InvalidInput), FROM, || {
        format!("answered {past:?} for a floor at the soft limit {soft}, not `InvalidInput`")
    })
}

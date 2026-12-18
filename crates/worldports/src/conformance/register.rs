//! The case of the register door: a word written and read whole, and watched by a spin.

use std::format;

use super::{
    Breach,
    case::{Case, SOON},
};
use crate::world::{MapFlags, Os as _, Prot, Register, Watched, World};

/// Checks the register accesses over a page of memory.
///
/// A write of each width is read back and leaves the words beside it alone. A spin that watches
/// registers answers at once when its predicate holds. An offset that is
/// misaligned or past the run makes no [`Register`].
///
/// # Errors
///
/// The first rule broken, as a [`Breach`].
#[expect(unsafe_code, reason = "a register is made by a promise about its page")]
pub fn register_access<W: World>(w: &W) -> Result<(), Breach> {
    let (case, os) = (Case::new("register_access", w.clock()), w.os());
    let page = os.page_size().get();
    let map = case.setup("os.mmap_anon", os.mmap_anon(page, Prot::READ_WRITE, MapFlags::PRIVATE))?;
    let narrow = |offset| {
        // SAFETY: `map` is this case's own page, mapped readable and writable until it returns;
        // one thread accesses it, through registers alone.
        unsafe { Register::<u32>::new(&map, offset) }
    };
    let wide = |offset| {
        // SAFETY: as above.
        unsafe { Register::<u64>::new(&map, offset) }
    };
    let refused = narrow(2).is_none() && narrow(page).is_none() && narrow(usize::MAX - 3).is_none() && wide(4).is_none() && wide(page - 4).is_none();
    case.ensure(refused, "os.mmap_anon", || "made a register of a misaligned word, or one past the run".into())?;
    let (Some(before), Some(control), Some(after), Some(counter)) = (narrow(0), narrow(4), narrow(8), wide(page - 8)) else {
        return case.ensure(false, "os.mmap_anon", || "made no register of an aligned word of the run".into());
    };
    os.mmio_write32(control, 0xA5A5_0001);
    let read = (os.mmio_read32(before), os.mmio_read32(control), os.mmio_read32(after));
    case.ensure(read == (0, 0xA5A5_0001, 0), "os.mmio_write32", || format!("left {read:x?} around a 32-bit register written 0xa5a50001"))?;
    os.mmio_write64(counter, u64::MAX - 1);
    let read = os.mmio_read64(counter);
    case.ensure(read == u64::MAX - 1, "os.mmio_read64", || format!("read {read:#x} from a register written 2^64 - 2"))?;
    let done = case.at_once("os.spin_until_by", || {
        os.spin_until_by(&[control.into(), Watched::Register64(counter)], case.after(SOON), || (os.mmio_read32(control) != 0).then_some(1))
    })?;
    case.ensure(done == Some(1), "os.spin_until_by", || format!("answered {done:?} for a register that is set"))
}

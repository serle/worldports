//! `Os`'s accesses of a device's registers.

/// Expands to `Os`'s register accesses.
macro_rules! mmio_calls {
    () => {
        // ------------------------------------------------------------------ device registers

        /// Reads a 32-bit device register: one volatile access of its width, never torn, merged
        /// or left out, since the read itself may act on the device.
        ///
        /// It orders nothing against ordinary memory: a program that reads a buffer because of
        /// what the register said puts an `Acquire` fence between the two. A simulated world
        /// with a model of the device answers from the model; one without reads the page.
        #[inline]
        fn mmio_read32(&self, register: Register<'_, u32>) -> u32 {
            register.read()
        }
        /// Reads a 64-bit device register, as [`Os::mmio_read32`] reads a 32-bit one.
        #[inline]
        fn mmio_read64(&self, register: Register<'_, u64>) -> u64 {
            register.read()
        }
        /// Writes a 32-bit device register: one volatile access of its width, made even when the
        /// register already holds `value`.
        ///
        /// It orders nothing against ordinary memory: a doorbell for an entry just written needs
        /// a `Release` fence before it, and a write-combined mapping its own flush.
        #[inline]
        fn mmio_write32(&self, register: Register<'_, u32>, value: u32) {
            register.write(value);
        }
        /// Writes a 64-bit device register, as [`Os::mmio_write32`] writes a 32-bit one.
        #[inline]
        fn mmio_write64(&self, register: Register<'_, u64>, value: u64) {
            register.write(value);
        }
    };
}

pub(super) use mmio_calls;

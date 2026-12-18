//! A ring's completions as a [`Lend`] source, over the calls as they are.

use std::{
    fs::File,
    io,
    os::{fd::AsFd, unix::fs::FileExt},
    time::Duration,
};

use worldports::{AnyThread, Completion, Lend, MemfdFlags, RingOf, RingOp, RwFlags, Token, World, prelude::*};
use worldports_host::Host;

use crate::os_ring::small;

/// The completions posted on a ring.
struct Posted<'s, W: World> {
    world: &'s W,
    ring: &'s mut RingOf<W>,
}

impl<W: World> Lend for Posted<'_, W> {
    type Item<'a>
        = io::Result<<W::Os as Os>::Completion<'a, AnyThread>>
    where
        Self: 'a;
    fn take(&mut self) -> Option<Self::Item<'_>> {
        self.world.os().ring_next(self.ring).transpose()
    }
}

/// Two reads' bytes are read where the kernel put them, each lent through the source, which is
/// dry after.
#[test]
#[cfg_attr(miri, ignore = "real system calls")]
fn a_rings_completions_are_lent_through_a_source() {
    let (w, os) = (&Host, Host.os());
    let quotes = os.memfd_create(c"quotes", MemfdFlags::CLOEXEC).expect("memfd_create");
    let file = File::from(quotes.as_fd().try_clone_to_owned().expect("a duplicate"));
    file.write_all_at(b"5912SPX", 0).expect("write_all_at");
    let mut ring = os.ring_setup(small()).expect("ring_setup");
    let file = os.ring_register(&mut ring, &quotes).expect("ring_register");
    for (token, at) in [(1, 0), (2, 4)] {
        let slot = os.ring_take_slot(&mut ring).expect("ring_take_slot").expect("a slot");
        os.ring_push(&mut ring, RingOp::read(&file, Some(at), slot, RwFlags::empty(), Token(token))).expect("ring_push");
    }
    os.ring_enter_by(&mut ring, 2, w.clock().now() + Duration::from_secs(5)).expect("ring_enter_by");
    let mut posted = Posted { world: w, ring: &mut ring };
    let mut read = Vec::new();
    while let Some(completion) = posted.take() {
        let completion = completion.expect("a completion");
        read.push((completion.token(), completion.bytes().to_vec()));
    }
    read.sort_unstable_by_key(|(token, _)| token.0);
    assert_eq!(read, [(Token(1), b"5912SPX".to_vec()), (Token(2), b"SPX".to_vec())]);
    os.ring_unregister(&mut ring, file).expect("ring_unregister");
}

//! The books' rules, one case each.

use super::{Ended, Entry, Ledger, OpBook, Owner, Place, Refusal, Return, Unregistered};

fn op(token: u64) -> OpBook {
    OpBook::new(Owner::Program(token))
}

#[test]
fn a_lent_slot_has_one_holder_and_a_stale_copy_is_refused() {
    let mut l = Ledger::new(2, 1, 4);
    let (i, g) = l.lend().unwrap();
    l.check_lent(i, g).unwrap();
    assert_eq!(l.give_back(i, g), Ok(Return::Send));
    assert_eq!(l.check_lent(i, g), Err(Refusal::StaleSlot), "given back: the byte is not lent");
    let (j, h) = l.lend().unwrap();
    assert_eq!(j, i, "the send pool is a stack");
    assert_ne!(h, g);
    assert_eq!(l.check_lent(i, g), Err(Refusal::StaleSlot), "lent again: the generation tells the copies apart");
    assert_eq!(l.give_back(i, g), Err(Refusal::StaleSlot));
}

#[test]
fn a_pushed_slot_is_the_kernels_until_its_final_completion() {
    let mut l = Ledger::new(1, 1, 4);
    let (i, g) = l.lend().unwrap();
    let ud = l.begin(OpBook { slot: Some(i), ..op(7) });
    assert_eq!(l.place(i), Place::Kernel);
    assert_eq!(l.check_lent(i, g), Err(Refusal::StaleSlot), "a copy kept past the push");
    assert!(l.lend().is_none());
    let (ended, _) = l.end(ud).unwrap();
    assert_eq!(ended.owner, Owner::Program(7));
    assert_eq!(l.place(i), Place::Done);
    assert_eq!(l.release(i), Return::Send);
    assert!(l.end(ud).is_none(), "an operation ends once");
}

#[test]
fn a_chain_naming_one_slot_twice_is_refused_before_anything_moves() {
    let mut l = Ledger::new(2, 1, 4);
    let (i, g) = l.lend().unwrap();
    assert_eq!(l.check_chain(&[(i, g), (i, g)]), Err(Refusal::RepeatedSlot));
    assert_eq!(l.place(i), Place::Lent);
}

#[test]
fn a_returned_slot_tops_up_its_own_pool_then_the_setups_then_the_send_pool() {
    let mut l = Ledger::new(1, 1, 4);
    let (setup, s0) = l.add_pool(1);
    let (noisy, n0) = l.add_pool(1);
    l.picked(noisy, n0, 10, 64).unwrap();
    assert_eq!(l.release(n0), Return::Pool(noisy), "its own pool is short");
    l.picked(setup, s0, 10, 64).unwrap();
    let g = l.take(s0);
    assert_eq!(l.give_back(s0, g), Ok(Return::Pool(setup)), "a reply's slot goes home to the receive pool");
    let (i, g) = l.lend().unwrap();
    assert_eq!(l.give_back(i, g), Ok(Return::Send), "every pool is full");
}

#[test]
fn a_picked_slots_length_stops_at_its_end() {
    let mut l = Ledger::new(1, 1, 4);
    let (g, s) = l.add_pool(1);
    assert!(l.picked(g, s, 4096, 64).is_some());
    assert_eq!(l.len(s), 64, "a length past the slot would name the next slot's bytes");
}

#[test]
fn a_pick_from_the_wrong_pool_is_refused() {
    let mut l = Ledger::new(1, 1, 4);
    let (g0, s0) = l.add_pool(1);
    let (g1, _) = l.add_pool(1);
    assert!(l.picked(g1, s0, 1, 64).is_none());
    assert!(l.picked(g0, s0, 1, 64).is_some());
    assert!(l.picked(g0, s0, 1, 64).is_none(), "a slot is picked once");
}

#[test]
fn an_entry_named_by_an_operation_closes_and_empties_at_its_last_completion() {
    let mut l = Ledger::new(0, 2, 4);
    let i = l.vacant_entry().unwrap();
    let gen0 = l.opened(i, None);
    let ud = l.begin(OpBook { file: Some(i), ..op(1) });
    assert_eq!(l.unregister(i, gen0), Ok(Unregistered::Cancel));
    assert_eq!(l.counts().1, 1);
    assert_ne!(l.vacant_entry(), Some(i), "a closing entry is occupied");
    assert_eq!(l.check_open(i, gen0), Err(Refusal::StaleFile), "every copy is stale from the unregister");
    let cancel = l.begin(OpBook {
        file: Some(i),
        ..OpBook::new(Owner::Recancel)
    });
    assert!(l.cancelling(i));
    assert_eq!(l.end(cancel).unwrap().1, Ended::Nothing);
    assert_eq!(l.end(ud).unwrap().1, Ended::EmptyNow);
    l.empty(i, true);
    assert_eq!(l.counts().1, 0);
    assert_eq!(l.vacant_entry(), Some(i));
}

#[test]
fn an_entry_nothing_names_empties_at_once_and_a_refused_empty_out_is_stuck() {
    let mut l = Ledger::new(0, 1, 4);
    let i = l.vacant_entry().unwrap();
    let generation = l.opened(i, Some(0xee01));
    assert_eq!(l.rdev(i), Some(0xee01));
    assert_eq!(l.unregister(i, generation), Ok(Unregistered::EmptyNow));
    l.empty(i, false);
    assert_eq!(l.counts(), (0, 1, 1));
    assert_eq!(l.vacant_entry(), None, "a stuck entry keeps its file");
}

#[test]
fn the_unregister_watches_every_linked_operation_not_ended_until_each_has() {
    let mut l = Ledger::new(0, 2, 8);
    let i = l.vacant_entry().unwrap();
    let generation = l.opened(i, None);
    let head = l.begin(OpBook { file: Some(1), ..op(1) });
    let link = l.begin(OpBook { file: Some(i), linked: true, ..op(2) });
    let _ = l.end(head);
    assert_eq!(l.unregister(i, generation), Ok(Unregistered::Cancel));
    assert!(l.recancels(i), "a link whose head was reaped before the unregister is watched");
    let cancel = l.begin(OpBook {
        file: Some(i),
        ..OpBook::new(Owner::Recancel)
    });
    let _ = l.end(cancel);
    assert!(l.recancels(i), "the cancel's own completion says nothing of its target");
    assert_eq!(l.end(link).unwrap().1, Ended::EmptyNow);
    assert!(!l.recancels(i));
    assert_eq!(l.entry(i), Entry::Closing { stuck: false });
}

#[test]
fn a_user_data_of_an_ended_operation_names_nothing() {
    let mut l = Ledger::new(0, 1, 1);
    let ud = l.begin(op(1));
    assert!(l.op(ud).is_some());
    let _ = l.end(ud).unwrap();
    assert!(!l.room_for(2));
    let again = l.begin(op(2));
    assert_ne!(again, ud, "the slot of the table is reused at a new generation");
    assert!(l.op(ud).is_none());
    assert!(l.end(ud).is_none());
}

impl Ledger {
    fn entry(&self, i: u32) -> Entry {
        self.files[i as usize].entry
    }
}

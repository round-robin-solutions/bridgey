//! The rules of docs/protocol.md "Accounts", each with the attack it is there for.

use super::engine::{self, Me, NOTICE_MS};
use super::entry::*;
use super::list::{self, List, Relation};
use super::recovery::{self, RecoveryKey};
use super::sealing::Keys;
use super::*;
use crate::b64;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use serde_json::{json, Value};
use std::collections::BTreeMap;

struct Identity {
    id: [u8; 16],
    pair: EcdsaKeyPair,
}

impl Identity {
    fn new(n: u8) -> Identity {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        Identity { id: [n; 16], pair: EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng).unwrap() }
    }

    fn key(&self) -> [u8; 65] {
        self.pair.public_key().as_ref().try_into().unwrap()
    }

    fn sign(&self, data: &[u8]) -> Vec<u8> {
        self.pair.sign(&SystemRandom::new(), data).unwrap().as_ref().to_vec()
    }

    fn device(&self, platform: Platform) -> Device {
        let keys = Keys::device(&[self.id[0]; 32]);
        Device { id: self.id, key: self.key(), seal: keys.seal, write: keys.write_public(), platform, name: format!("Device {}", self.id[0]) }
    }
}

impl Io for &Identity {
    fn random(&mut self, out: &mut [u8]) {
        SystemRandom::new().fill(out).unwrap();
    }
    fn sign(&mut self, data: &[u8]) -> Vec<u8> {
        Identity::sign(self, data)
    }
}

// MARK: the list alone

/// A device with its own copy of the list, that can also be made to lie about what it had seen.
struct Copy {
    who: Identity,
    platform: Platform,
    list: List,
}

fn first(n: u8, platform: Platform) -> Copy {
    let who = Identity::new(n);
    let body = Body { signer: Signer::Itself, at: 1, prev: vec![], fields: Fields::Start { device: who.device(platform), random: [n; 16], key: NewKey::new(1, &[n; 32]) } };
    let list = List::start(Entry::new(body, |d| who.sign(d)));
    Copy { who, platform, list }
}

impl Copy {
    fn joins(who: Identity, platform: Platform, from: &Copy) -> Copy {
        Copy { who, platform, list: List::anchor(&from.list.encode()).unwrap() }
    }
    fn target(&self) -> Id {
        self.who.device(self.platform).target()
    }
    fn place(&self) -> Signer {
        Signer::Device(self.list.view().member(&self.target()).expect("listed").entry)
    }
    fn put(&mut self, fields: Fields) -> Result<Id, Fault> {
        let place = self.place();
        let who = &self.who;
        self.list.append(place, 2, fields, |d| who.sign(d))
    }
    fn add(&mut self, other: &Identity, platform: Platform, via: Via) -> Id {
        self.put(Fields::Add { device: other.device(platform), via }).unwrap()
    }
    fn remove(&mut self, target: Id) -> Id {
        let epoch = self.list.next_epoch();
        let mut key = [0u8; 32];
        SystemRandom::new().fill(&mut key).unwrap();
        self.put(Fields::Remove { target, key: Some(NewKey::new(epoch, &key)) }).unwrap()
    }
    fn hears(&mut self, other: &Copy) -> Relation {
        self.list.merge(&other.list.encode()).unwrap()
    }
    fn on(&self, n: u8) -> bool {
        self.list.view().members.iter().any(|m| m.device.id == [n; 16])
    }
    fn names(&self) -> Vec<u8> {
        self.list.view().members.iter().map(|m| m.device.id[0]).collect()
    }
}

/// Offers entries to a list as another device's copy would.
fn offer(list: &mut List, entries: &[Entry]) -> Result<Relation, Fault> {
    let mut blob = list.encode();
    entries.iter().for_each(|e| e.encode(&mut blob));
    list.merge(&blob)
}

fn recovery_fields(key: &RecoveryKey) -> Fields {
    Fields::Recovery { keys: recovery::public(&key.keys()) }
}

fn three() -> (Copy, Copy, Copy) {
    let mut a = first(1, Platform::Macos);
    let (b, c) = (Identity::new(2), Identity::new(3));
    a.add(&b, Platform::Android, Via::Account);
    a.add(&c, Platform::Linux, Via::Account);
    let (b, c) = (Copy::joins(b, Platform::Android, &a), Copy::joins(c, Platform::Linux, &a));
    (a, b, c)
}

#[test]
fn two_changes_at_once_merge_the_same_way_everywhere() {
    let (mut a, mut b, mut c) = three();
    let (d, e) = (Identity::new(4), Identity::new(5));
    a.add(&d, Platform::Windows, Via::Account);
    b.add(&e, Platform::Ios, Via::Account);
    assert_eq!(a.hears(&b), Relation::Both);
    assert_eq!(b.hears(&a), Relation::Ahead);
    assert_eq!(c.hears(&b), Relation::Ahead);
    assert_eq!(a.hears(&c), Relation::Same);
    assert_eq!(a.names(), [1, 2, 3, 4, 5]);
    assert!(a.list.view() == b.list.view() && b.list.view() == c.list.view());
    assert_eq!(a.list.heads(), c.list.heads());
}

#[test]
fn nobody_who_is_not_listed_adds_anyone() {
    let (mut a, _, _) = three();
    let (stranger, friend) = (Identity::new(8), Identity::new(9));
    let place = a.place();
    let Signer::Device(entry) = place else { panic!() };
    let prev = a.list.heads();
    let before = a.list.encode();
    let add = |signer, who: &Identity| Entry::new(Body { signer, at: 9, prev: prev.clone(), fields: Fields::Add { device: friend.device(Platform::Linux), via: Via::Account } }, |d| who.sign(d));
    // In the name of a listed device, with the stranger's own key; standing on nothing; as the recovery key there is not.
    for forged in [add(Signer::Device(entry), &stranger), add(Signer::Device([7; 32]), &stranger), add(Signer::Recovery(entry), &stranger), add(Signer::Recovery([0; 32]), &stranger)] {
        assert_eq!(offer(&mut a.list, &[forged]), Ok(Relation::Same));
    }
    assert_eq!(a.list.encode(), before, "nothing of it is kept or passed on");
    // Adding itself first does not help: that entry does not count either, and so nothing on it does.
    let itself = Entry::new(Body { signer: Signer::Device(entry), at: 9, prev: prev.clone(), fields: Fields::Add { device: stranger.device(Platform::Linux), via: Via::Account } }, |d| stranger.sign(d));
    let next = Entry::new(Body { signer: Signer::Device(itself.id), at: 9, prev: vec![itself.id], fields: Fields::Add { device: friend.device(Platform::Linux), via: Via::Account } }, |d| stranger.sign(d));
    offer(&mut a.list, &[next, itself]).unwrap();
    assert_eq!(a.list.encode(), before);
}

#[test]
fn a_list_that_starts_elsewhere_is_refused_whole() {
    let (mut a, _, _) = three();
    let other = first(6, Platform::Linux);
    assert_eq!(a.list.merge(&other.list.encode()), Err(Fault::OtherList));
    // The same with this list's name on it.
    let mut blob = other.list.encode();
    blob[..32].copy_from_slice(&a.list.first);
    let before = a.list.view();
    a.list.merge(&blob).unwrap();
    assert_eq!(a.list.view(), before);
    assert!(List::anchor(&blob).is_err());
}

#[test]
fn any_changed_byte_spoils_an_entry() {
    let (a, _, _) = three();
    let good = a.list.encode();
    let (mut spoiled, step) = (0, 7);
    for i in (32..good.len()).step_by(step) {
        let mut blob = good.clone();
        blob[i] ^= 1;
        assert!(List::anchor(&blob).is_err(), "byte {i}");
        spoiled += 1;
    }
    assert!(spoiled > 100);
    for cut in [0, 31, 32, 33, good.len() - 1] {
        assert!(List::anchor(&good[..cut]).is_err());
    }
}

#[test]
fn a_type_or_version_this_build_does_not_know_refuses_the_list() {
    let (a, _, _) = three();
    let blob = a.list.encode();
    for at in [34, 35] {
        let mut newer = blob.clone();
        newer[at] = 99;
        assert_eq!(list::read(&newer).unwrap_err(), Fault::Newer);
        assert_eq!(a.list.clone().merge(&newer), Err(Fault::Newer));
    }
}

#[test]
fn a_removal_beats_an_add_it_did_not_know_about() {
    let (mut a, mut b, mut c) = three();
    // B is taken off while B, not knowing, adds a device of its own, and that one adds another.
    let (d, e) = (Identity::new(4), Identity::new(5));
    b.add(&d, Platform::Linux, Via::Account);
    let mut d = Copy::joins(d, Platform::Linux, &b);
    d.add(&e, Platform::Linux, Via::Account);
    let target = b.target();
    a.remove(target);
    a.hears(&d);
    assert_eq!(a.names(), [1, 3], "the device, what it added, and what that added");
    // The other way round, and through a third.
    c.hears(&d);
    assert!(c.on(4) && c.on(5), "until it hears of the removal");
    c.hears(&a);
    assert_eq!(c.names(), [1, 3]);
    assert_eq!(a.list.view(), c.list.view());
}

#[test]
fn a_removal_beats_the_same_device_being_added_elsewhere_at_the_same_time() {
    let mut a = first(1, Platform::Macos);
    let (b, d) = (Identity::new(2), Identity::new(4));
    a.add(&b, Platform::Android, Via::Account);
    let mut b = Copy::joins(b, Platform::Android, &a);
    // Both add D; A then takes it off, having seen only its own add.
    a.add(&d, Platform::Linux, Via::Account);
    b.add(&d, Platform::Linux, Via::Account);
    a.remove(d.device(Platform::Linux).target());
    a.hears(&b);
    b.hears(&a);
    assert!(!a.on(4) && !b.on(4));
    // By somebody who knows of the removal it can come back.
    b.add(&d, Platform::Linux, Via::Account);
    a.hears(&b);
    assert!(a.on(4));
}

#[test]
fn a_removed_device_cannot_backdate_its_way_back() {
    let (mut a, b, _) = three();
    let (place, old_heads) = (b.place(), b.list.heads());
    a.remove(b.target());
    // B signs as if it had never heard of the removal: itself, a friend, a check, a new recovery key, a new box key.
    let friend = Identity::new(9);
    let as_before = |fields| Entry::new(Body { signer: place, at: 0, prev: old_heads.clone(), fields }, |d| b.who.sign(d));
    let mine = RecoveryKey::from_bytes([9; 16]);
    let recovery = as_before(recovery_fields(&mine));
    let by_recovery = Entry::new(Body { signer: Signer::Recovery(recovery.id), at: 0, prev: vec![recovery.id], fields: Fields::Add { device: friend.device(Platform::Linux), via: Via::Recovery } }, |d| mine.keys().sign.sign(d).as_ref().to_vec());
    let tricks = [
        as_before(Fields::Add { device: b.who.device(Platform::Android), via: Via::Account }),
        as_before(Fields::Add { device: friend.device(Platform::Linux), via: Via::Account }),
        as_before(Fields::Key { key: NewKey::new(2, &[0; 32]) }),
        recovery,
        by_recovery,
    ];
    let key = a.list.view().key;
    offer(&mut a.list, &tricks).unwrap();
    let v = a.list.view();
    assert_eq!(a.names(), [1, 3]);
    assert!(v.recovery.is_empty());
    assert_eq!(v.key, key, "nor does its key come into force");
    // An epoch out of order is not an entry at all.
    assert!(offer(&mut a.list, &[as_before(Fields::Key { key: NewKey::new(900, &[0; 32]) })]).is_ok());
    assert_eq!(a.list.view().key, key);
}

#[test]
fn a_stolen_device_can_take_others_off_once_and_never_again() {
    let (mut a, mut b, mut c) = three();
    let (place, old_heads) = (b.place(), b.list.heads());
    a.remove(b.target());
    let take_off = |n: u32, of: &Copy| {
        let key = Some(NewKey::new(2, &[n as u8; 32]));
        Entry::new(Body { signer: place, at: u64::from(n), prev: old_heads.clone(), fields: Fields::Remove { target: of.target(), key } }, |d| b.who.sign(d))
    };
    // B's own removals still count, so that a removal can never be argued away.
    let once = take_off(1, &c);
    offer(&mut a.list, &[once]).unwrap();
    assert_eq!(a.names(), [1]);
    // Added again by A, which knows about B, C is out of its reach.
    a.add(&c.who, Platform::Linux, Via::Account);
    for n in 2..5 {
        offer(&mut a.list, &[take_off(n, &c)]).unwrap();
        assert_eq!(a.names(), [1, 3]);
    }
    c.hears(&a);
    b.hears(&a);
    assert_eq!(c.names(), [1, 3]);
    assert_eq!(b.names(), [1, 3], "even B reads the same");
}

#[test]
fn two_devices_that_remove_each_other_are_both_off() {
    let (mut a, mut b, mut c) = three();
    let (ta, tb) = (a.target(), b.target());
    a.remove(tb);
    b.remove(ta);
    c.hears(&a);
    c.hears(&b);
    a.hears(&b);
    assert_eq!(c.names(), [3]);
    assert_eq!(a.list.view(), c.list.view());
}

#[test]
fn the_box_key_after_two_removals_at_once_is_known_to_neither_device() {
    let mut a = first(1, Platform::Macos);
    let ids: Vec<Identity> = (2..=4).map(Identity::new).collect();
    ids.iter().for_each(|i| {
        a.add(i, Platform::Linux, Via::Account);
    });
    let mut ids = ids.into_iter();
    let mut b = Copy::joins(ids.next().unwrap(), Platform::Linux, &a);
    let (c, d) = (ids.next().unwrap().device(Platform::Linux).target(), ids.next().unwrap().device(Platform::Linux).target());
    a.remove(c);
    b.remove(d);
    let (ka, kb) = (a.list.view().key.unwrap(), b.list.view().key.unwrap());
    assert!(a.list.view().key_clean && b.list.view().key_clean && ka.epoch == kb.epoch);
    a.hears(&b);
    b.hears(&a);
    let v = a.list.view();
    assert_eq!(v.key.unwrap(), if ka.id < kb.id { ka } else { kb }, "the lower ID, on both");
    assert_eq!(v, b.list.view());
    // A still gave its key to D, and B its own to C.
    assert!(!v.key_clean);
    a.put(Fields::Key { key: NewKey::new(a.list.next_epoch(), &[9; 32]) }).unwrap();
    let v = a.list.view();
    assert!(v.key_clean && v.key.unwrap().epoch == 3);
}

#[test]
fn over_tailscale_a_listed_computer_has_to_check() {
    let mut mac = first(1, Platform::Macos);
    let (phone, new) = (Identity::new(2), Identity::new(3));
    mac.add(&phone, Platform::Android, Via::Account);
    let mut phone = Copy::joins(phone, Platform::Android, &mac);
    let target = new.device(Platform::Linux).target();
    phone.add(&new, Platform::Linux, Via::Tailscale);
    let v = phone.list.view();
    assert!(!phone.on(3) && v.waiting.len() == 1);
    // Not by a phone, not by the new device itself, and the new device can sign nothing yet.
    assert_eq!(phone.put(Fields::Check { target }), Err(Fault::NotListed));
    let place = Signer::Device(v.waiting[0].entry);
    let by_itself = Entry::new(Body { signer: place, at: 3, prev: phone.list.heads(), fields: Fields::Check { target } }, |d| new.sign(d));
    offer(&mut phone.list, &[by_itself]).unwrap();
    assert!(!phone.on(3));
    mac.hears(&phone);
    mac.put(Fields::Check { target }).unwrap();
    phone.hears(&mac);
    assert!(phone.on(3) && phone.list.view().waiting.is_empty());
}

#[test]
fn without_another_computer_the_code_is_enough_and_a_wiped_one_counts_until_removed() {
    let mut phone = first(1, Platform::Android);
    let mac = Identity::new(2);
    phone.add(&mac, Platform::Macos, Via::Tailscale);
    assert!(phone.on(2), "the new computer is not another one");
    let again = Identity::new(3);
    phone.add(&again, Platform::Macos, Via::Tailscale);
    assert!(!phone.on(3));
    phone.remove(mac.device(Platform::Macos).target());
    assert!(!phone.on(3), "what it had seen when it was added decides");
    phone.remove(again.device(Platform::Macos).target());
    phone.add(&again, Platform::Macos, Via::Tailscale);
    assert!(phone.on(3));
}

#[test]
fn a_check_goes_with_the_computer_that_made_it() {
    let mut phone = first(1, Platform::Android);
    let (mac, new) = (Identity::new(2), Identity::new(3));
    phone.add(&mac, Platform::Macos, Via::Account);
    let mut mac = Copy::joins(mac, Platform::Macos, &phone);
    phone.add(&new, Platform::Linux, Via::Tailscale);
    mac.hears(&phone);
    mac.put(Fields::Check { target: new.device(Platform::Linux).target() }).unwrap();
    // The phone had not seen that check when it took the computer off.
    phone.remove(mac.target());
    phone.hears(&mac);
    assert_eq!(phone.names(), [1]);
}

#[test]
fn one_device_id_with_two_keys_lists_neither() {
    let (mut a, mut b, _) = three();
    let (one, two) = (Identity::new(7), Identity::new(7));
    a.add(&one, Platform::Linux, Via::Account);
    b.add(&two, Platform::Linux, Via::Account);
    a.hears(&b);
    assert!(!a.on(7));
    assert_eq!(a.list.view().clashing.len(), 2);
    a.remove(two.device(Platform::Linux).target());
    assert!(a.on(7));
}

#[test]
fn a_new_recovery_key_from_one_device_does_not_end_the_old_one() {
    let (mut owner, mut stolen, _) = three();
    let (paper, thiefs) = (RecoveryKey::from_bytes([1; 16]), RecoveryKey::from_bytes([2; 16]));
    owner.put(recovery_fields(&paper)).unwrap();
    stolen.hears(&owner);
    let new = stolen.put(recovery_fields(&thiefs)).unwrap();
    let keys = |c: &Copy| {
        let mut keys = c.list.view().recovery.iter().map(|r| (r.keys.sign == paper.keys().sign_public(), r.unsettled)).collect::<Vec<_>>();
        // The paper's first: the list has them by their IDs, which are random.
        keys.sort_unstable_by(|a, b| b.cmp(a));
        keys
    };
    assert_eq!(keys(&stolen), [(true, false), (false, true)]);
    assert_eq!(stolen.put(Fields::Settle { recovery: new }), Err(Fault::NotListed), "never by its maker");
    // The owner removes the phone before anyone settled it: the paper still works, the thief's key does not.
    let mut warned = Copy { who: Identity::new(0), platform: owner.platform, list: owner.list.clone() };
    std::mem::swap(&mut warned.who, &mut owner.who);
    warned.hears(&stolen);
    warned.remove(stolen.target());
    assert_eq!(keys(&warned), [(true, false)]);
    // Even a device it added with that key, backdated.
    let friend = Identity::new(9);
    let by_new = Entry::new(Body { signer: Signer::Recovery(new), at: 0, prev: stolen.list.heads(), fields: Fields::Add { device: friend.device(Platform::Linux), via: Via::Recovery } }, |d| thiefs.keys().sign.sign(d).as_ref().to_vec());
    offer(&mut warned.list, &[by_new]).unwrap();
    assert!(!warned.on(9));
}

#[test]
fn a_settled_recovery_key_ends_the_old_one_for_good() {
    let (mut a, mut b, _) = three();
    let (old, new) = (RecoveryKey::from_bytes([1; 16]), RecoveryKey::from_bytes([2; 16]));
    let set = a.put(recovery_fields(&old)).unwrap();
    let before = a.list.heads();
    let made = a.put(recovery_fields(&new)).unwrap();
    b.hears(&a);
    b.put(Fields::Settle { recovery: made }).unwrap();
    a.hears(&b);
    let v = a.list.view();
    assert!(v.recovery.len() == 1 && v.recovery[0].entry == made && !v.recovery[0].unsettled);
    // Whoever finds the old paper: no add, backdated or not, and no clean start.
    let friend = Identity::new(9);
    let sign = |d: &[u8]| old.keys().sign.sign(d).as_ref().to_vec();
    for prev in [before.clone(), a.list.heads()] {
        let add = Entry::new(Body { signer: Signer::Recovery(set), at: 0, prev, fields: Fields::Add { device: friend.device(Platform::Linux), via: Via::Recovery } }, sign);
        offer(&mut a.list, &[add]).unwrap();
        assert!(!a.on(9));
    }
    let keys = recovery::public(&RecoveryKey::from_bytes([3; 16]).keys());
    let reset = Entry::new(Body { signer: Signer::Recovery(set), at: 0, prev: before, fields: Fields::Reset { device: friend.device(Platform::Linux), random: [0; 16], key: NewKey::new(2, &[5; 32]), recovery: keys } }, sign);
    assert!(offer(&mut a.list, &[reset]).is_err());
    assert_eq!(a.names(), [1, 2, 3]);
    // Taking the maker off later leaves a settled key alone.
    b.hears(&a);
    b.remove(a.target());
    assert_eq!(b.list.view().recovery.len(), 1);
}

#[test]
fn the_old_recovery_key_can_end_itself_at_once() {
    let (mut a, _, _) = three();
    let (old, new) = (RecoveryKey::from_bytes([1; 16]), RecoveryKey::from_bytes([2; 16]));
    let set = a.put(recovery_fields(&old)).unwrap();
    a.list.append(Signer::Recovery(set), 3, recovery_fields(&new), |d| old.keys().sign.sign(d).as_ref().to_vec()).unwrap();
    let v = a.list.view();
    assert!(v.recovery.len() == 1 && v.recovery[0].keys.sign == new.keys().sign_public() && !v.recovery[0].unsettled);
}

#[test]
fn a_backdated_recovery_key_beside_the_owners_goes_with_its_maker() {
    let (mut a, b, _) = three();
    let (place, prev) = (b.place(), b.list.heads());
    let paper = RecoveryKey::from_bytes([1; 16]);
    a.put(recovery_fields(&paper)).unwrap();
    let thiefs = Entry::new(Body { signer: place, at: 0, prev, fields: recovery_fields(&RecoveryKey::from_bytes([2; 16])) }, |d| b.who.sign(d));
    offer(&mut a.list, &[thiefs]).unwrap();
    assert_eq!(a.list.view().recovery.len(), 2);
    a.remove(b.target());
    let v = a.list.view();
    assert!(v.recovery.len() == 1 && v.recovery[0].keys.sign == paper.keys().sign_public());
}

#[test]
fn a_clean_list_leaves_every_old_device_and_entry_behind() {
    let (mut a, mut b, mut c) = three();
    let paper = RecoveryKey::from_bytes([1; 16]);
    let set = a.put(recovery_fields(&paper)).unwrap();
    b.hears(&a);
    c.hears(&a);
    let new = Identity::new(6);
    let sign = |d: &[u8]| paper.keys().sign.sign(d).as_ref().to_vec();
    let clean = |epoch| Fields::Reset { device: new.device(Platform::Android), random: [0; 16], key: NewKey::new(epoch, &[5; 32]), recovery: recovery::public(&RecoveryKey::from_bytes([3; 16]).keys()) };
    let mut fresh = List::anchor(&a.list.encode()).unwrap();
    fresh.reset(set, 9, clean(2), sign).unwrap();
    assert_eq!(fresh.view().members.len(), 1);
    assert_eq!(fresh.len(), 1, "the old entries are gone");
    // Another device, with something new of its own.
    b.add(&Identity::new(7), Platform::Linux, Via::Account);
    assert_eq!(b.list.merge(&fresh.encode()), Ok(Relation::Ahead));
    assert_eq!(b.names(), [6]);
    // What the old list still says does not come back.
    c.add(&Identity::new(8), Platform::Linux, Via::Account);
    assert_eq!(b.hears(&c), Relation::Behind);
    assert_eq!(b.names(), [6]);
    // The same paper cannot start clean twice.
    let mut second = List::anchor(&a.list.encode()).unwrap();
    second.reset(set, 9, clean(2), sign).unwrap();
    assert_eq!(b.list.merge(&second.encode()), if second.encode() == fresh.encode() { Ok(Relation::Same) } else { Err(Fault::Conflict) });
    // And a copy with only the clean start in it can be read by a device that joins.
    assert_eq!(List::anchor(&b.list.encode()).unwrap().view(), b.list.view());
    // Nobody but the recovery key starts clean.
    let place = a.place();
    let Signer::Device(entry) = place else { panic!() };
    for signer in [place, Signer::Recovery(entry), Signer::Recovery(set)] {
        let forged = Entry::new(Body { signer, at: 0, prev: a.list.heads(), fields: clean(2) }, |d| a.who.sign(d));
        let _ = offer(&mut a.list, &[forged]);
        assert_eq!(a.names(), [1, 2, 3]);
    }
}

#[test]
fn a_full_list_still_takes_devices_off() {
    let mut a = first(1, Platform::Macos);
    let mut n = 0;
    let refused = loop {
        let who = Identity::new(2);
        match a.put(Fields::Add { device: who.device(Platform::Linux), via: Via::Account }) {
            Ok(_) => a.remove(who.device(Platform::Linux).target()),
            Err(e) => break e,
        };
        n += 1;
    };
    assert_eq!(refused, Fault::Full);
    assert!(n > 40, "{n} devices came and went");
    assert!(a.list.encode().len() <= 32 + MAX_LIST);
    a.put(Fields::Key { key: NewKey::new(a.list.next_epoch(), &[1; 32]) }).unwrap();
    assert!(b64::url_encode(&[0; 32 + MAX_LIST]).len() + 1_000 < MAX_MESSAGE, "a whole list fits in one message");
}

#[test]
fn at_most_twenty_devices() {
    let mut a = first(1, Platform::Macos);
    for n in 2..=20 {
        a.add(&Identity::new(n), Platform::Linux, Via::Account);
    }
    assert_eq!(a.put(Fields::Add { device: Identity::new(21).device(Platform::Linux), via: Via::Account }), Err(Fault::TooMany));
}

/// Devices add, remove, check, make keys and settle, hear of each other or not, and at the end everyone has everything.
/// Whatever the order, all of them must read the same list, and nobody may be on it whom only cancelled entries put there.
#[test]
fn every_order_of_merging_gives_the_same_answer() {
    let mut dice = Dice(0x5eed);
    for round in 0..16 {
        let mut a = first(1, Platform::Macos);
        let ids: Vec<Identity> = (2..=5).map(Identity::new).collect();
        ids.iter().enumerate().for_each(|(i, d)| {
            a.add(d, if i % 2 == 0 { Platform::Android } else { Platform::Linux }, Via::Account);
        });
        let mut all: Vec<Copy> = ids.into_iter().enumerate().map(|(i, d)| Copy::joins(d, if i % 2 == 0 { Platform::Android } else { Platform::Linux }, &a)).collect();
        all.push(a);
        for step in 0..14u8 {
            let who = dice.under(all.len());
            if !all[who].on(all[who].who.id[0]) {
                continue;
            }
            let other = all[dice.under(all.len())].target();
            let own = all[who].target();
            let c = &mut all[who];
            match dice.under(6) {
                0 => drop(c.put(Fields::Add { device: Identity::new(20 + step).device(Platform::Linux), via: if step % 2 == 0 { Via::Account } else { Via::Tailscale } })),
                1 if other != own => drop(c.remove(other)),
                2 => drop(c.put(recovery_fields(&RecoveryKey::from_bytes([step; 16])))),
                3 => {
                    let v = c.list.view();
                    if let Some(r) = v.recovery.iter().find(|r| r.unsettled && r.by != Some(own)) {
                        c.put(Fields::Settle { recovery: r.entry }).unwrap();
                    }
                    if let Some(w) = v.waiting.first().filter(|_| c.platform.computer()) {
                        c.put(Fields::Check { target: w.device.target() }).unwrap();
                    }
                }
                _ => {
                    let from = all[dice.under(all.len())].list.encode();
                    all[who].list.merge(&from).unwrap();
                }
            }
        }
        // Everyone hears everyone, each in another order; twice, so that all of it has gone round.
        let n = all.len();
        for turn in 0..2 * n {
            let to = turn % n;
            let mut order: Vec<usize> = (0..n).collect();
            for i in (1..n).rev() {
                order.swap(i, dice.under(i + 1));
            }
            for from in order {
                let blob = all[from].list.encode();
                all[to].list.merge(&blob).unwrap();
            }
        }
        let views: Vec<_> = all.iter().map(|c| { c.list.view() }).collect();
        assert!(views.windows(2).all(|w| w[0] == w[1]), "round {round}");
        assert!(all.windows(2).all(|w| w[0].list.heads() == w[1].list.heads()), "round {round}");
        // Read afresh, and backwards.
        let (id, mut entries) = list::read(&all[0].list.encode()).unwrap();
        entries.reverse();
        let mut blob = id.to_vec();
        entries.iter().for_each(|e| e.encode(&mut blob));
        assert_eq!(List::anchor(&blob).unwrap().view().members, views[0].members, "round {round}");
    }
}

struct Dice(u64);

impl Dice {
    fn under(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
}

// MARK: recovery key

#[test]
fn recovery_keys_read_back_and_a_slip_is_caught() {
    let mut who = &Identity::new(1);
    for _ in 0..50 {
        let key = RecoveryKey::new(&mut who);
        let text = key.text();
        assert_eq!(text.len(), 34);
        let read = |t: &str| RecoveryKey::read(t).map(|k| k.text());
        assert_eq!(read(&text).as_deref(), Ok(text.as_str()));
        assert_eq!(read(&format!(" {} ", text.to_lowercase().replace('-', " "))).as_deref(), Ok(text.as_str()));
        assert_eq!(read(&text.replace('0', "O").replace('1', "l")).as_deref(), Ok(text.as_str()));
        assert_eq!(read(&text[..33]), Err(Fault::Length));
        assert_eq!(read(&format!("{text}7")), Err(Fault::Length));
        assert_eq!(read(&text.replacen(&text[..1], "U", 1)), Err(Fault::Characters));
    }
    // 12 bits: one slip in 4,096 gets through and then opens nothing.
    let text = RecoveryKey::from_bytes([0x5a; 16]).text();
    let wrong = (0..text.len()).filter(|i| text.as_bytes()[*i] != b'-').map(|i| {
        let mut t = text.clone().into_bytes();
        t[i] = if t[i] == b'7' { b'8' } else { b'7' };
        RecoveryKey::read(std::str::from_utf8(&t).unwrap()).is_err()
    });
    assert!(wrong.filter(|bad| *bad).count() >= 27);
}

// MARK: whole devices

struct Sim {
    who: Identity,
    me: Me,
    state: Option<String>,
    now: u64,
    news: Vec<Value>,
    trust: Value,
    status: Value,
}

impl Sim {
    fn new(n: u8, platform: &str) -> Sim {
        let who = Identity::new(n);
        let me = Me { device_id: uuid_text(&who.id), key: b64::std_encode(&who.key()), platform: platform.into(), name: format!("Device {n}") };
        Sim { who, me, state: None, now: 1_800_000_000_000, news: vec![], trust: Value::Null, status: Value::Null }
    }

    fn peer(&self) -> Value {
        json!({"deviceId": self.me.device_id, "key": self.me.key})
    }

    fn run(&mut self, cmd: Value) -> Value {
        let mut io = &self.who;
        let reply = engine::run(&self.me, self.state.as_deref(), self.now, &cmd, &mut io);
        if reply["ok"] == true {
            if let Some(s) = reply["state"].as_str() {
                self.state = Some(s.into());
            }
            self.news.extend(reply["news"].as_array().unwrap().iter().cloned());
            (self.trust, self.status) = (reply["trust"].clone(), reply["status"].clone());
        }
        reply
    }

    fn ok(&mut self, cmd: Value) -> Value {
        let reply = self.run(cmd.clone());
        assert_eq!(reply["ok"], true, "{cmd}: {reply}");
        reply
    }

    fn error(&mut self, cmd: Value) -> String {
        let before = self.state.clone();
        let reply = self.run(cmd);
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(self.state, before);
        reply["error"].as_str().unwrap().into()
    }

    fn members(&self) -> Vec<String> {
        self.trust["members"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap().to_string()).collect()
    }

    fn heard(&self, what: &str) -> Option<&Value> {
        self.news.iter().rev().find(|n| n["what"] == what)
    }
}

/// Carries every message until nobody has anything more to say. `cut`: pairs that cannot reach each other.
fn carry(sims: &mut [&mut Sim], from: usize, reply: &Value, cut: &[(usize, usize)]) -> usize {
    let mut queue: Vec<(usize, Value)> = reply["send"].as_array().unwrap().iter().map(|m| (from, m.clone())).collect();
    let mut carried = 0;
    while !queue.is_empty() {
        let (from, m) = queue.remove(0);
        let Some(to) = sims.iter().position(|s| s.me.device_id == m["to"].as_str().unwrap()) else { continue };
        if cut.contains(&(from, to)) || cut.contains(&(to, from)) {
            continue;
        }
        carried += 1;
        assert!(carried < 200, "two devices never stop talking");
        assert!(m["plaintext"].as_str().unwrap().len() <= MAX_MESSAGE);
        let peer = sims[from].peer();
        let answer = sims[to].run(json!({"op": "receive", "device": peer, "kind": m["kind"], "plaintext": m["plaintext"]}));
        if answer["ok"] == true {
            queue.extend(answer["send"].as_array().unwrap().iter().map(|m| (to, m.clone())));
        }
    }
    carried
}

fn meet(sims: &mut [&mut Sim], a: usize, b: usize) {
    for (from, to) in [(a, b), (b, a)] {
        let peer = sims[to].peer();
        let reply = sims[from].ok(json!({"op": "connected", "device": peer}));
        carry(sims, from, &reply, &[]);
    }
}

/// The code was compared: N asks, L answers with `scope`.
fn join(sims: &mut [&mut Sim], n: usize, l: usize, via: &str, scope: &str, vouched: bool) -> Value {
    sims[n].ok(json!({"op": "join.start", "via": via}));
    let (peer_l, peer_n) = (sims[l].peer(), sims[n].peer());
    let reply = sims[n].ok(json!({"op": "join.paired", "device": peer_l}));
    carry(sims, n, &reply, &[]);
    assert!(sims[l].heard("join_request").is_some());
    let approve = json!({"op": "approve", "device": peer_n, "name": sims[n].me.name, "platform": sims[n].me.platform, "scope": scope, "restricted": false, "unlocked": true, "vouched": vouched});
    let reply = sims[l].ok(approve);
    carry(sims, l, &reply, &[]);
    reply
}

fn put(sim: &mut Sim, server: &mut Option<(String, Value)>, reply: &Value) -> Result<(), &'static str> {
    use ring::signature::{UnparsedPublicKey, ED25519};
    let write = &reply["write"];
    let body: Value = serde_json::from_str(write["body"].as_str().unwrap()).unwrap();
    let (key, sig) = (b64::url_decode(write["writer"].as_str().unwrap()).unwrap(), b64::url_decode(write["signature"].as_str().unwrap()).unwrap());
    let signed = [&b"bridgey-accounts-write-v1\n"[..], write["body"].as_str().unwrap().as_bytes()].concat();
    UnparsedPublicKey::new(&ED25519, key).verify(&signed, &sig).expect("signed");
    let now = server.as_ref().map(|s| &s.1).unwrap_or(&body);
    let listed = now["writers"].as_array().unwrap().contains(&write["writer"]) || now["recoveryWriter"] == write["writer"];
    if !listed {
        return Err("not_a_writer");
    }
    if body["previous"].as_str() != server.as_ref().map(|s| s.0.as_str()) {
        return Err("changed");
    }
    let mut revision = [0u8; 16];
    SystemRandom::new().fill(&mut revision).unwrap();
    let revision = b64::url_encode(&revision);
    *server = Some((revision.clone(), body));
    sim.ok(json!({"op": "box.wrote", "revision": revision}));
    Ok(())
}

fn write(sim: &mut Sim, server: &mut Option<(String, Value)>) {
    let reply = sim.ok(json!({"op": "box.write"}));
    put(sim, server, &reply).unwrap();
}

fn read(server: &Option<(String, Value)>) -> Value {
    let (revision, body) = server.as_ref().unwrap();
    json!({"op": "box.read", "box": body["box"], "revision": revision})
}

#[test]
fn an_account_from_the_first_device_to_the_third_and_off_again() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    let mut server = None;
    let started = mac.ok(json!({"op": "start", "via": "account"}));
    assert_eq!(started["status"]["recovery"], "unsaved");
    assert_eq!(started["status"]["write"], true);
    mac.ok(json!({"op": "recovery.saved"}));
    write(&mut mac, &mut server);
    assert_eq!(mac.ok(json!({"op": "status"}))["status"]["write"], false);

    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    assert_eq!(phone.status["state"], "on");
    assert_eq!(phone.status["keyMissing"], false);
    assert_eq!(phone.members(), ["Device 1", "Device 2"]);
    assert_eq!(phone.heard("joined").unwrap()["scope"], "all");
    assert_eq!(mac.heard("added").unwrap()["here"], true);
    // The phone may write once the box that lists it is there.
    let early = phone.ok(json!({"op": "box.write"}));
    assert_eq!(put(&mut phone, &mut server.clone(), &early), Err("not_a_writer"));
    write(&mut mac, &mut server);
    phone.ok(read(&server));
    write(&mut phone, &mut server);

    // The phone approves the computer; the Mac hears of it from the phone.
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 1, "account", "all", false);
    meet(&mut [&mut mac, &mut phone, &mut pc], 0, 1);
    for d in [&mac, &phone, &pc] {
        assert_eq!(d.members(), ["Device 1", "Device 2", "Device 3"]);
    }
    assert_eq!(mac.heard("added").unwrap()["by"], json!(phone.me.device_id));

    // Off again, with the PC away. It learns it from the service: the box is not for it any more.
    let peer = pc.me.device_id.clone();
    let reply = mac.ok(json!({"op": "remove", "deviceId": peer, "unlocked": true}));
    let gone = &reply["trust"]["removed"][0];
    assert_eq!((gone["deviceId"].clone(), gone["key"].clone()), (json!(pc.me.device_id), json!(pc.me.key)));
    assert!(gone["removal"].is_string());
    carry(&mut [&mut mac, &mut phone, &mut pc], 0, &reply, &[(0, 2)]);
    assert_eq!(phone.members(), ["Device 1", "Device 2"]);
    assert_eq!(phone.status["keyMissing"], false, "the new box key came with the list");
    mac.ok(read(&server));
    write(&mut mac, &mut server);
    assert_eq!(pc.error(read(&server)), "not_listed");
    let late = pc.ok(json!({"op": "box.write"}));
    assert_eq!(put(&mut pc, &mut server.clone(), &late), Err("not_a_writer"));
    // And if it hears the list itself, it takes itself off.
    let list = mac.ok(json!({"op": "status"}));
    assert_eq!(list["status"]["devices"], 2);
}

#[test]
fn a_device_that_was_away_for_months_catches_up_from_the_box_or_from_a_device() {
    let (mut mac, mut phone, mut pc, mut old) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"), Sim::new(4, "linux"));
    let mut server = None;
    mac.ok(json!({"op": "start", "via": "account"}));
    write(&mut mac, &mut server);
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 0, "account", "all", false);
    join(&mut [&mut mac, &mut phone, &mut pc, &mut old], 3, 0, "account", "all", false);
    meet(&mut [&mut mac, &mut pc], 0, 1);
    // Two box keys later.
    for gone in [&old.me.device_id, &phone.me.device_id] {
        mac.ok(json!({"op": "remove", "deviceId": gone, "unlocked": true}));
    }
    write(&mut mac, &mut server);
    pc.now += 200 * 24 * 3_600_000;
    let mut by_box = Sim { who: Identity::new(3), me: pc.me.clone(), state: pc.state.clone(), now: pc.now, news: vec![], trust: Value::Null, status: Value::Null };
    std::mem::swap(&mut by_box.who, &mut pc.who);
    let reply = by_box.ok(read(&server));
    assert_eq!(reply["relation"], "ahead");
    assert_eq!(by_box.members(), ["Device 1", "Device 3"]);
    assert_eq!(by_box.status["keyMissing"], false, "wrapped for it, though it was away");
    std::mem::swap(&mut by_box.who, &mut pc.who);
    meet(&mut [&mut mac, &mut pc], 0, 1);
    assert_eq!(pc.members(), ["Device 1", "Device 3"]);
    assert_eq!(pc.status["keyMissing"], false);
}

#[test]
fn only_this_device_signs_nothing_and_tells_the_new_one_nothing() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    let reply = join(&mut [&mut mac, &mut phone], 1, 0, "account", "device", false);
    assert_eq!(reply["send"].as_array().unwrap().len(), 1);
    assert_eq!(reply["send"][0]["plaintext"], json!({"version": 1, "scope": "device"}).to_string());
    assert_eq!(mac.members(), ["Device 1"]);
    assert_eq!(phone.status["state"], "device");
    // It approves for itself only.
    let mut third = Sim::new(3, "linux");
    third.ok(json!({"op": "join.start", "via": "account"}));
    let reply = third.ok(json!({"op": "join.paired", "device": phone.peer()}));
    carry(&mut [&mut phone, &mut third], 1, &reply, &[]);
    let ask = |scope: &str, d: &Sim| json!({"op": "approve", "device": d.peer(), "name": "x", "platform": "linux", "scope": scope, "restricted": false, "unlocked": true});
    assert_eq!(phone.error(ask("all", &third)), "off");
    phone.ok(ask("device", &third));
    // Later, without a new code.
    let reply = mac.ok(json!({"op": "approve", "device": phone.peer(), "name": "Device 2", "platform": "android", "scope": "all", "restricted": false, "unlocked": true}));
    carry(&mut [&mut mac, &mut phone], 0, &reply, &[]);
    assert_eq!((phone.status["state"].clone(), phone.members().len()), (json!("on"), 2));
}

#[test]
fn servers_guests_and_an_unlocked_screen_get_nowhere() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    phone.ok(json!({"op": "join.start", "via": "account"}));
    let reply = phone.ok(json!({"op": "join.paired", "device": mac.peer()}));
    carry(&mut [&mut mac, &mut phone], 1, &reply, &[]);
    let base = json!({"op": "approve", "device": phone.peer(), "name": "x", "platform": "android", "scope": "all", "restricted": false, "unlocked": true});
    let with = |key: &str, v: Value| { let mut c = base.clone(); c[key] = v; c };
    assert_eq!(mac.error(with("unlocked", json!(false))), "needs_unlock");
    assert_eq!(mac.error(with("restricted", json!(true))), "restricted");
    assert_eq!(mac.error(with("restricted", Value::Null)), "restricted", "left out is not no");
    assert_eq!(mac.error(with("platform", json!("cli"))), "restricted");
    // Another key under the same device ID than the one that asked.
    assert_eq!(mac.error(with("device", json!({"deviceId": phone.me.device_id, "key": mac.me.key}))), "unknown_device");
    for op in ["remove", "recovery.new", "invite.paired"] {
        assert_eq!(mac.error(json!({"op": op, "deviceId": phone.me.device_id})), "needs_unlock");
    }
    // A server that says it is one cannot even ask.
    let ask = json!({"version": 1, "via": "account", "platform": "cli", "seal": b64::url_encode(&[1; 32]), "write": b64::url_encode(&[1; 32])});
    assert_eq!(mac.error(json!({"op": "receive", "device": phone.peer(), "kind": "account.join", "plaintext": ask.to_string()})), "restricted");
    let server = Me { platform: "cli".into(), ..phone.me.clone() };
    assert_eq!(engine::run(&server, None, 1, &json!({"op": "start", "via": "account"}), &mut &phone.who)["error"], "restricted");
}

#[test]
fn a_new_device_listens_only_to_the_one_whose_code_was_compared() {
    let (mut mac, mut phone, mut evil) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(9, "linux"));
    mac.ok(json!({"op": "start", "via": "account"}));
    phone.ok(json!({"op": "join.start", "via": "account"}));
    evil.ok(json!({"op": "start", "via": "account"}));
    let ask = phone.ok(json!({"op": "join.paired", "device": mac.peer()}));
    // The same request reaches another device, which adds the phone to its own list.
    let m = &ask["send"][0];
    evil.ok(json!({"op": "receive", "device": phone.peer(), "kind": m["kind"], "plaintext": m["plaintext"]}));
    let theirs = evil.ok(json!({"op": "approve", "device": phone.peer(), "name": "x", "platform": "android", "scope": "all", "restricted": false, "unlocked": true}));
    for m in theirs["send"].as_array().unwrap() {
        phone.run(json!({"op": "receive", "device": evil.peer(), "kind": m["kind"], "plaintext": m["plaintext"]}));
        assert_eq!(phone.status["state"], "joining");
    }
    // From the right device, a list the phone is not on.
    let empty = mac.ok(json!({"op": "status"}));
    assert_eq!(empty["status"]["devices"], 1);
    let body = json!({"version": 1, "list": "", "heads": [], "key": null, "data": "", "entries": serde_json::from_str::<Value>(mac.state.as_ref().unwrap()).unwrap()["list"]});
    assert_eq!(phone.error(json!({"op": "receive", "device": mac.peer(), "kind": "account.list", "plaintext": body.to_string()})), "not_listed");
}

#[test]
fn a_phone_approves_over_tailscale_and_a_computer_checks() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    let started = mac.ok(json!({"op": "start", "via": "tailscale"}));
    assert!(started["recoveryKey"].is_null() && started["status"]["write"] == false, "nothing for the service");
    // The Mac saw the phone on its own Tailscale: it approves and checks at once.
    join(&mut [&mut mac, &mut phone], 1, 0, "tailscale", "all", true);
    assert_eq!(phone.status["state"], "on");
    // The PC says it uses an account, which would need no check. This list has none.
    let reply = join(&mut [&mut mac, &mut phone, &mut pc], 2, 1, "account", "all", true);
    assert_eq!(reply["waiting"], true, "a phone's word that Tailscale vouched counts for nothing");
    assert_eq!(pc.status["state"], "waiting");
    assert_eq!(pc.trust["waiting"], json!([mac.peer()]));
    assert!(pc.members().is_empty());
    assert!(!pc.state.as_ref().unwrap().contains("Device 2"), "no names before the check");
    meet(&mut [&mut mac, &mut phone, &mut pc], 0, 1);
    assert_eq!(mac.trust["waiting"], json!([{"deviceId": pc.me.device_id, "key": pc.me.key, "platform": "windows"}]));
    assert_eq!(mac.members().len(), 2);
    // The computer checked it on a connection of its own, which is gone. The next time they meet the PC asks, and is told.
    let reply = mac.ok(json!({"op": "vouched", "device": pc.peer()}));
    let mut by_phone = Sim { who: Identity::new(3), me: pc.me.clone(), state: pc.state.clone(), now: pc.now, news: vec![], trust: Value::Null, status: Value::Null };
    std::mem::swap(&mut by_phone.who, &mut pc.who);
    let (mac_was, phone_was) = (mac.state.clone(), phone.state.clone());
    // The phone that approved it hears of the check and passes the list on.
    carry(&mut [&mut mac, &mut phone, &mut by_phone], 0, &reply, &[(0, 2)]);
    assert_eq!((by_phone.members().len(), by_phone.status["keyMissing"].clone()), (3, json!(false)));
    std::mem::swap(&mut by_phone.who, &mut pc.who);
    (mac.state, phone.state) = (mac_was, phone_was);
    // Without the phone, the computer that checked it tells it.
    carry(&mut [&mut mac, &mut phone, &mut pc], 0, &reply, &[(0, 2), (1, 2)]);
    assert_eq!(pc.status["state"], "waiting");
    meet(&mut [&mut mac, &mut phone, &mut pc], 0, 2);
    for d in [&mac, &phone, &pc] {
        assert_eq!(d.members().len(), 3);
    }
    assert_eq!(pc.status["keyMissing"], false);
    // An account later: a recovery key on the same list, and nobody joins again.
    let key = phone.ok(json!({"op": "recovery.new", "unlocked": true}));
    assert!(key["recoveryKey"].is_string() && key["status"]["via"] == json!(["account", "tailscale"]));
    carry(&mut [&mut mac, &mut phone, &mut pc], 1, &key, &[]);
    assert_eq!(mac.heard("recovery_changed").unwrap()["endsAt"], Value::Null, "the first one is in force at once");
}

#[test]
fn a_device_paired_again_after_a_removal_stays_until_the_next_one() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    let id = phone.me.device_id.clone();
    mac.ok(json!({"op": "remove", "deviceId": id, "unlocked": true}));
    let removed = |s: &Sim| s.trust["removed"].as_array().unwrap().iter().map(|r| r["removal"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let first = removed(&mac);
    mac.ok(json!({"op": "status"}));
    assert_eq!((first.len(), removed(&mac)), (1, first.clone()), "the same one, however often it is read");
    // Paired again by a person, for this device alone.
    mac.ok(json!({"op": "paired", "device": phone.peer()}));
    assert!(removed(&mac).is_empty());
    mac.ok(json!({"op": "settings.put", "values": {"display.reduce_motion": true}}));
    assert!(removed(&mac).is_empty(), "and it stays");
    // On the list again and off again: a new removal.
    phone.state = None;
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    assert_eq!(mac.members().len(), 2);
    mac.ok(json!({"op": "remove", "deviceId": id, "unlocked": true}));
    let second = removed(&mac);
    assert!(second.len() == 1 && second != first);
}

#[test]
fn not_me_and_no_answer_both_end_the_wait() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    let ask = |phone: &mut Sim, mac: &mut Sim| {
        phone.ok(json!({"op": "join.start", "via": "account"}));
        let reply = phone.ok(json!({"op": "join.paired", "device": mac.peer()}));
        carry(&mut [mac, phone], 1, &reply, &[]);
    };
    ask(&mut phone, &mut mac);
    let reply = mac.ok(json!({"op": "decline", "device": phone.peer()}));
    carry(&mut [&mut mac, &mut phone], 0, &reply, &[]);
    assert_eq!(phone.status["state"], "off");
    assert_eq!(phone.heard("declined").unwrap()["deviceId"], json!(mac.me.device_id));
    let late = json!({"op": "approve", "device": phone.peer(), "name": "x", "platform": "android", "scope": "all", "restricted": false, "unlocked": true});
    assert_eq!(mac.error(late), "unknown_device", "a new code first");
    ask(&mut phone, &mut mac);
    phone.now += engine::JOIN_MS - 1;
    phone.ok(json!({"op": "status"}));
    assert_eq!(phone.status["state"], "joining");
    phone.now += 1;
    phone.ok(json!({"op": "status"}));
    assert_eq!(phone.status["state"], "off");
    assert!(phone.heard("expired").is_some());
    // The other way round: a paired device that says no is not asked again.
    let reply = mac.ok(json!({"op": "invite.paired", "device": phone.peer(), "name": "x", "platform": "android", "restricted": false, "unlocked": true}));
    carry(&mut [&mut mac, &mut phone], 0, &reply, &[]);
    let reply = phone.ok(json!({"op": "invite.answer", "device": mac.peer(), "yes": false}));
    carry(&mut [&mut mac, &mut phone], 1, &reply, &[]);
    assert!(mac.heard("declined").is_some());
    let again = mac.ok(json!({"op": "connected", "device": phone.peer()}));
    assert!(again["send"].as_array().unwrap().is_empty());
}

#[test]
fn an_account_added_by_another_device_is_this_ones_too() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "tailscale"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "tailscale", "all", true);
    assert_eq!(mac.error(json!({"op": "box.write"})), "off");
    let reply = phone.ok(json!({"op": "recovery.new", "unlocked": true}));
    carry(&mut [&mut mac, &mut phone], 1, &reply, &[]);
    assert_eq!((mac.status["via"].clone(), mac.status["write"].clone()), (json!(["account", "tailscale"]), json!(true)));
    write(&mut mac, &mut None);
}

#[test]
fn restoring_twice_on_one_device_leaves_it_on_the_list_once_with_its_new_keys() {
    let (mut mac, mut new) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    let mut server = None;
    let key = mac.ok(json!({"op": "start", "via": "account"}))["recoveryKey"].clone();
    write(&mut mac, &mut server);
    // The first time the app ended after the box was written and before it kept the state.
    for _ in 0..3 {
        new.state = None;
        let (revision, body) = server.clone().unwrap();
        let reply = new.ok(json!({"op": "restore", "recoveryKey": key, "box": body["box"], "revision": revision, "accept": true, "unlocked": true}));
        put(&mut new, &mut server, &reply).unwrap();
        assert_eq!(new.members(), ["Device 1", "Device 2"]);
        write(&mut new, &mut server);
        assert_eq!(new.ok(read(&server))["relation"], "same");
    }
    mac.ok(read(&server));
    assert_eq!(mac.members(), ["Device 1", "Device 2"]);
}

#[test]
fn an_already_paired_device_is_added_only_after_its_own_yes() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    let ask = json!({"op": "invite.paired", "device": phone.peer(), "name": "Device 2", "platform": "android", "restricted": false, "unlocked": true});
    let mut no = ask.clone();
    no["restricted"] = json!(true);
    assert_eq!(mac.error(no), "restricted");
    let reply = mac.ok(ask);
    carry(&mut [&mut mac, &mut phone], 0, &reply, &[]);
    assert_eq!(mac.members(), ["Device 1"]);
    assert_eq!(phone.heard("invited").unwrap()["deviceId"], json!(mac.me.device_id));
    let reply = phone.ok(json!({"op": "invite.answer", "device": mac.peer(), "yes": true}));
    carry(&mut [&mut mac, &mut phone], 1, &reply, &[]);
    assert_eq!((mac.members().len(), phone.members().len()), (2, 2));
    assert!(mac.members().contains(&"Device 2".to_string()));
}

#[test]
fn restoring_with_the_recovery_key_alone() {
    let (mut mac, mut new) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    let mut server = None;
    let key = mac.ok(json!({"op": "start", "via": "account"}))["recoveryKey"].clone();
    mac.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    write(&mut mac, &mut server);
    let (revision, body) = server.clone().unwrap();
    let mut cmd = json!({"op": "restore", "recoveryKey": key, "box": body["box"], "revision": revision});
    let shown = new.ok(cmd.clone());
    assert_eq!(shown["devices"][0]["name"], "Device 1");
    assert_eq!(shown["lastChange"], json!(mac.now));
    assert_eq!(new.status["state"], "off", "showing changes nothing");
    cmd["accept"] = json!(true);
    assert_eq!(new.error(cmd.clone()), "needs_unlock");
    cmd["unlocked"] = json!(true);
    let reply = new.ok(cmd.clone());
    put(&mut new, &mut server, &reply).unwrap();
    assert_eq!(new.members().len(), 2);
    assert_eq!(new.status["unconfirmed"], true);
    assert_eq!(new.ok(json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"], "merge");
    mac.ok(read(&server));
    assert_eq!(mac.heard("added").unwrap()["name"], "Device 2");
    meet(&mut [&mut mac, &mut new], 0, 1);
    assert_eq!(new.status["unconfirmed"], false);
    // Another key opens nothing, and a slip is told apart from it.
    cmd["recoveryKey"] = json!(RecoveryKey::from_bytes([9; 16]).text());
    let mut other = Sim::new(3, "linux");
    assert_eq!(other.error(cmd.clone()), "wrong_key");
    cmd["recoveryKey"] = json!("ABCD");
    assert_eq!(other.error(cmd), "length");
}

#[test]
fn starting_clean_after_a_theft() {
    let (mut mac, mut stolen, mut new) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "android"));
    let mut server = None;
    let key = mac.ok(json!({"op": "start", "via": "account"}))["recoveryKey"].clone();
    mac.ok(json!({"op": "settings.put", "values": {"display.reduce_motion": true}}));
    join(&mut [&mut mac, &mut stolen], 1, 0, "account", "all", false);
    write(&mut mac, &mut server);
    let (revision, body) = server.clone().unwrap();
    let cmd = json!({"op": "restore", "recoveryKey": key, "box": body["box"], "revision": revision, "clean": true, "accept": true, "unlocked": true});
    let reply = new.ok(cmd.clone());
    let fresh = reply["recoveryKey"].clone();
    assert!(fresh.is_string() && fresh != key);
    put(&mut new, &mut server, &reply).unwrap();
    assert_eq!(new.members(), ["Device 3"]);
    assert_eq!(new.trust["removed"].as_array().unwrap().len(), 2);
    assert_eq!(new.ok(json!({"op": "data"}))["settings"]["display.reduce_motion"]["value"], true, "signed again by the one that is left");
    // The others cannot open it, and the old key does nothing more.
    assert_eq!(stolen.error(read(&server)), "not_listed");
    let (revision, body) = server.clone().unwrap();
    let mut again = cmd;
    (again["box"], again["revision"]) = (body["box"].clone(), json!(revision));
    assert_eq!(Sim::new(4, "linux").error(again), "wrong_key");
    // One that reads the new list goes to `reset`, trusts nobody on it, and can join again.
    let list = serde_json::from_str::<Value>(new.state.as_ref().unwrap()).unwrap()["list"].clone();
    let id = new.status["list"].clone();
    let m = json!({"version": 1, "list": id, "heads": [], "key": null, "data": "", "entries": list});
    mac.ok(json!({"op": "receive", "device": stolen.peer(), "kind": "account.list", "plaintext": m.to_string()}));
    assert_eq!(mac.status["state"], "reset");
    assert!(mac.members().is_empty());
    join(&mut [&mut mac, &mut new], 0, 1, "account", "all", false);
    assert_eq!(mac.members(), ["Device 1", "Device 3"]);
}

#[test]
fn a_box_deleted_or_replaced_at_the_service() {
    let (mut mac, mut evil) = (Sim::new(1, "macos"), Sim::new(9, "linux"));
    let mut server = None;
    let key = mac.ok(json!({"op": "start", "via": "account"}))["recoveryKey"].clone();
    write(&mut mac, &mut server);
    let kept = server.clone().unwrap();
    // Somebody with the password makes a new box. It is not ours, and we do not take it.
    let mut theirs = None;
    evil.ok(json!({"op": "start", "via": "account"}));
    write(&mut evil, &mut theirs);
    assert_eq!(mac.error(read(&theirs)), "not_listed");
    // Gone: nothing is remade until the person says so.
    let reply = mac.ok(json!({"op": "box.write"}));
    assert_eq!(put(&mut mac, &mut theirs.clone(), &reply), Err("not_a_writer"));
    mac.ok(json!({"op": "box.gone"}));
    let mut server = None;
    write(&mut mac, &mut server);
    // With every device gone: an older version of the box, a clean list, and no box to follow.
    let mut new = Sim::new(3, "android");
    let reply = new.ok(json!({"op": "restore", "recoveryKey": key, "box": kept.1["box"], "clean": true, "accept": true, "unlocked": true}));
    let mut empty = None;
    put(&mut new, &mut empty, &reply).unwrap();
    assert_eq!(new.members(), ["Device 3"]);
}

#[test]
fn a_replayed_old_box_changes_nothing_and_is_noticed() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    let mut server = None;
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    write(&mut mac, &mut server);
    let old = server.clone();
    mac.ok(json!({"op": "remove", "deviceId": phone.me.device_id, "unlocked": true}));
    write(&mut mac, &mut server);
    assert_eq!(mac.ok(read(&server))["rolledBack"], false);
    let reply = mac.ok(read(&old));
    assert_eq!((reply["rolledBack"].clone(), reply["relation"].clone()), (json!(true), json!("behind")));
    assert_eq!(mac.members(), ["Device 1"], "the removed phone stays off");
    assert_eq!(reply["status"]["write"], true);
}

#[test]
fn a_box_is_taken_only_whole_and_only_under_the_key_the_list_names() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    let mut server = None;
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    write(&mut mac, &mut server);
    let good = b64::url_decode(server.as_ref().unwrap().1["box"].as_str().unwrap()).unwrap();
    assert!(good.len() % 4096 < 512, "padded");
    for i in (0..good.len()).step_by(97) {
        let mut bad = good.clone();
        bad[i] ^= 1;
        let e = phone.run(json!({"op": "box.read", "box": b64::url_encode(&bad), "revision": "r"}));
        assert_eq!(e["ok"], false, "byte {i}");
    }
    // A device that was removed knows the seal keys of the others and the list. It locks the list, and settings of its own,
    // under a key of its own and wraps that for the Mac.
    let state: Value = serde_json::from_str(phone.state.as_ref().unwrap()).unwrap();
    let list = List::anchor(&b64::url_decode(state["list"].as_str().unwrap()).unwrap()).unwrap();
    let mut view = list.view();
    let (own_key, epoch) = ([7u8; 32], view.key.unwrap().epoch);
    view.key = Some(NewKey::new(epoch, &own_key));
    let forged = locked::lock(&view, &own_key, &list.encode(), &BTreeMap::new(), &BTreeMap::new(), &[], &mut &phone.who).unwrap();
    assert_eq!(mac.error(json!({"op": "box.read", "box": b64::url_encode(&forged), "revision": "r"})), "cannot_open");
    // A box for a newer build says so.
    let mut newer = good;
    newer[4] = 2;
    assert_eq!(mac.error(json!({"op": "box.read", "box": b64::url_encode(&newer), "revision": "r"})), "newer");
}

#[test]
fn a_box_that_is_too_full_leaves_own_data_out_and_stops_there() {
    let mut mac = Sim::new(1, "macos");
    let mut server = None;
    mac.ok(json!({"op": "start", "via": "account"}));
    let mut others: Vec<Sim> = (2..=20).map(|n| Sim::new(n, "linux")).collect();
    let apps: serde_json::Map<String, Value> = (0..80).map(|i| (format!("org.example.{i:03}.{}", "a".repeat(24)), json!(false))).collect();
    for o in &mut others {
        join(&mut [&mut mac, o], 1, 0, "account", "all", false);
        let reply = o.ok(json!({"op": "own.put", "data": {"apps": apps}}));
        carry(&mut [&mut mac, o], 1, &reply, &[]);
    }
    write(&mut mac, &mut server);
    let bytes = b64::url_decode(server.as_ref().unwrap().1["box"].as_str().unwrap()).unwrap();
    assert!(bytes.len() <= locked::MAX_BOX && bytes.len() > 60_000);
    assert_eq!(server.as_ref().unwrap().1["writers"].as_array().unwrap().len(), 20);
    assert_eq!(mac.ok(read(&server))["status"]["write"], false, "not written again and again");
}

#[test]
fn the_notice_for_a_new_recovery_key_runs_seven_days_on_another_device() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    let made = phone.ok(json!({"op": "recovery.new", "unlocked": true}));
    // The phone's clock is moved on by the thief. That settles nothing.
    phone.now += 30 * NOTICE_MS;
    phone.ok(json!({"op": "status"}));
    carry(&mut [&mut mac, &mut phone], 1, &made, &[]);
    let notice = &mac.status["recoveryNotice"];
    assert_eq!(notice["by"]["name"], "Device 2");
    assert_eq!(notice["endsAt"], json!(mac.now + NOTICE_MS));
    assert_eq!(phone.status["recoveryNotice"], Value::Null);
    let recovery = |s: &Sim| {
        let state: Value = serde_json::from_str(s.state.as_ref().unwrap()).unwrap();
        List::anchor(&b64::url_decode(state["list"].as_str().unwrap()).unwrap()).unwrap().view().recovery.len()
    };
    mac.now += NOTICE_MS - 1;
    mac.ok(json!({"op": "status"}));
    assert_eq!(recovery(&mac), 2);
    mac.now += 1;
    let reply = mac.ok(json!({"op": "status"}));
    assert_eq!(recovery(&mac), 1);
    carry(&mut [&mut mac, &mut phone], 0, &reply, &[]);
    assert_eq!(recovery(&phone), 1);
}

#[test]
fn both_recovery_keys_open_the_box_while_the_notice_runs() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    let mut server = None;
    let old = mac.ok(json!({"op": "start", "via": "account"}))["recoveryKey"].clone();
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    let made = phone.ok(json!({"op": "recovery.new", "unlocked": true}));
    let new = made["recoveryKey"].clone();
    carry(&mut [&mut mac, &mut phone], 1, &made, &[]);
    write(&mut mac, &mut server);
    let (revision, body) = server.clone().unwrap();
    for key in [&old, &new] {
        let mut d = Sim::new(5, "linux");
        let reply = d.ok(json!({"op": "restore", "recoveryKey": key, "box": body["box"], "revision": revision, "accept": true, "unlocked": true}));
        put(&mut d, &mut server.clone(), &reply).expect("both may write");
    }
    // Typed, the old one ends itself.
    let reply = mac.ok(json!({"op": "recovery.new", "unlocked": true, "oldKey": old}));
    assert_eq!(mac.error(json!({"op": "recovery.new", "unlocked": true, "oldKey": old})), "wrong_key");
    assert!(reply["recoveryKey"].is_string());
}

#[test]
fn settings_are_signed_and_go_through_any_listed_device() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 0, "account", "all", false);
    // The PC and the phone never meet: the Mac passes it on.
    let reply = pc.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge", "a_later.setting": "blue"}}));
    carry(&mut [&mut mac, &mut phone, &mut pc], 2, &reply, &[(1, 2)]);
    let data = phone.ok(json!({"op": "data"}));
    assert_eq!(data["settings"]["files.folder_conflict"]["value"], "merge");
    assert_eq!(data["settings"]["files.folder_conflict"]["deviceId"], json!(pc.me.device_id));
    assert_eq!(data["settings"]["a_later.setting"]["value"], "blue", "one this build does not know is passed on");
    assert_eq!(phone.heard("settings").unwrap()["keys"], json!(["a_later.setting", "files.folder_conflict"]));
    // Nothing but settings.
    for bad in [json!({"files.folder_conflict": "delete"}), json!({"display.reduce_motion": "yes"}), json!({"x": 123456}), json!({"x": "123456"}), json!({"x": "Hello there"}), json!({"A B": true}), json!({"x": {"a": 1}}), json!({})] {
        assert_eq!(mac.error(json!({"op": "settings.put", "values": bad})), "invalid");
    }
    for bad in [json!({"password": "x"}), json!({"name": "a\u{202e}b"}), json!({"apps": {"org.example": "123456"}}), json!({"switches": {"x": {}}}), json!({"keeps": {"display.reduce_motion": 5}}), json!([])] {
        assert_eq!(mac.error(json!({"op": "own.put", "data": bad})), "invalid");
    }
    mac.ok(json!({"op": "own.put", "data": {"name": "Device 1", "switches": {pc.me.device_id.clone(): {"files": true}}, "apps": {"org.example.app": false}, "keeps": {"files.folder_conflict": "ask"}}}));
}

/// The list comes first and the settings after it: until then a joining device must not take the others for having none.
#[test]
fn a_joining_device_knows_when_the_settings_have_come() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    assert!(mac.ok(json!({"op": "data"}))["pending"].is_null(), "the first device has nobody to wait for");
    mac.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    phone.ok(json!({"op": "join.start", "via": "account"}));
    let (peer_l, peer_n) = (mac.peer(), phone.peer());
    let asked = phone.ok(json!({"op": "join.paired", "device": peer_l}));
    mac.ok(json!({"op": "receive", "device": peer_n, "kind": "account.join", "plaintext": asked["send"][0]["plaintext"]}));
    let answer = mac.ok(json!({"op": "approve", "device": peer_n, "name": "Device 2", "platform": "android", "scope": "all", "restricted": false, "unlocked": true}));
    let mut waited = false;
    for m in answer["send"].as_array().unwrap().iter().filter(|m| m["to"] == peer_n["deviceId"]) {
        // On the list already, it has no use for the `account.joined` behind it.
        phone.run(json!({"op": "receive", "device": peer_l, "kind": m["kind"], "plaintext": m["plaintext"]}));
        if phone.status["state"] == "on" {
            let data = phone.ok(json!({"op": "data"}));
            assert_eq!(data["pending"] == true, data["settings"] == json!({}), "{data}");
            waited |= data["pending"] == true;
        }
    }
    assert!(waited);
    assert_eq!(phone.ok(json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"], "merge");
    // Two that have nothing to say do not wait for each other.
    let (mut a, mut b) = (Sim::new(3, "macos"), Sim::new(4, "android"));
    a.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut a, &mut b], 1, 0, "account", "all", false);
    assert!(b.ok(json!({"op": "data"}))["pending"].is_null());
}

#[test]
fn a_removed_devices_settings_stop_counting_and_the_remover_keeps_what_it_had() {
    let (mut mac, mut stolen, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut stolen], 1, 0, "account", "all", false);
    join(&mut [&mut mac, &mut stolen, &mut pc], 2, 0, "account", "all", false);
    let reply = stolen.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "merge"}}));
    carry(&mut [&mut mac, &mut stolen, &mut pc], 1, &reply, &[]);
    let value = |s: &mut Sim| s.ok(json!({"op": "data"}))["settings"]["files.folder_conflict"].clone();
    let state = |s: &Sim| serde_json::from_str::<Value>(s.state.as_ref().unwrap()).unwrap();
    let honest = state(&mac)["settings"]["files.folder_conflict"].clone();
    let entry = honest["by"].clone();
    assert_eq!(mac.ok(json!({"op": "signer", "entry": entry}))["deviceId"], json!(stolen.me.device_id));
    assert_eq!(mac.ok(json!({"op": "settings.check", "key": "files.folder_conflict", "record": honest}))["counts"], true);
    assert_eq!(mac.ok(json!({"op": "settings.check", "key": "files.folder_destination", "record": honest}))["counts"], false, "for one setting only");

    let reply = mac.ok(json!({"op": "remove", "deviceId": stolen.me.device_id, "unlocked": true}));
    // The thief changes it once more and reaches the PC, which has not heard.
    stolen.now += 1_000;
    let late = stolen.ok(json!({"op": "settings.put", "values": {"files.folder_conflict": "replace"}}));
    let n = late["send"].as_array().unwrap().len();
    // With the Mac in reach the PC would pass it on, and get the removal back in the same breath.
    let carried = carry(&mut [&mut mac, &mut stolen, &mut pc], 1, &late, &[(0, 1), (0, 2)]);
    assert_eq!((n, carried), (2, 1), "{}", late["send"]);
    assert_eq!(value(&mut pc)["value"], "replace", "until it hears");
    carry(&mut [&mut mac, &mut stolen, &mut pc], 0, &reply, &[(0, 1)]);
    meet(&mut [&mut mac, &mut pc], 0, 1);
    for s in [&mut mac, &mut pc] {
        assert_eq!(value(s)["value"], "merge");
        assert_eq!(value(s)["deviceId"], json!(uuid_text(&[1; 16])));
        assert_eq!(s.ok(json!({"op": "signer", "entry": entry}))["listed"], false);
        assert_eq!(s.ok(json!({"op": "settings.check", "key": "files.folder_conflict", "record": honest}))["counts"], false);
    }
}

#[test]
fn a_device_that_leaves_hands_over_nothing_it_can_still_read() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    mac.ok(json!({"op": "start", "via": "tailscale"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "tailscale", "all", true);
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 0, "tailscale", "all", true);
    meet(&mut [&mut mac, &mut phone, &mut pc], 0, 1);
    let set = phone.ok(json!({"op": "settings.put", "values": {"display.reduce_motion": true}}));
    carry(&mut [&mut mac, &mut phone, &mut pc], 1, &set, &[]);
    let old = serde_json::from_str::<Value>(phone.state.as_ref().unwrap()).unwrap()["keys"].clone();
    let reply = phone.ok(json!({"op": "leave"}));
    assert_eq!(phone.status["state"], "off");
    carry(&mut [&mut mac, &mut phone, &mut pc], 1, &reply, &[]);
    meet(&mut [&mut mac, &mut pc], 0, 1);
    for s in [&mut mac, &mut pc] {
        assert_eq!(s.members(), ["Device 1", "Device 3"]);
        assert_eq!(s.status["keyMissing"], false);
        let keys = serde_json::from_str::<Value>(s.state.as_ref().unwrap()).unwrap()["keys"].clone();
        assert!(!old.as_array().unwrap().contains(&keys[0]), "a box key it never had");
        assert_eq!(s.ok(json!({"op": "data"}))["settings"]["display.reduce_motion"]["value"], true);
    }
}

#[test]
fn a_box_key_from_anywhere_but_the_list_is_not_taken() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    let before = mac.state.clone();
    let m = json!({"version": 1, "epoch": 9, "key": b64::url_encode(&[7; 32])}).to_string();
    mac.ok(json!({"op": "receive", "device": phone.peer(), "kind": "account.key", "plaintext": m}));
    assert_eq!(mac.state, before);
    assert_eq!(mac.error(json!({"op": "receive", "device": Sim::new(8, "linux").peer(), "kind": "account.key", "plaintext": m})), "unknown_device");
}

#[test]
fn clocks_change_nothing_about_trust() {
    let (mut mac, mut phone) = (Sim::new(1, "macos"), Sim::new(2, "android"));
    (mac.now, phone.now) = (0, u64::MAX / 4);
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    assert_eq!(phone.members().len(), 2);
    // A setting from a clock that is years ahead would win for good. It is not taken.
    let far = phone.ok(json!({"op": "settings.put", "values": {"display.reduce_motion": true}}));
    carry(&mut [&mut mac, &mut phone], 1, &far, &[]);
    assert!(mac.ok(json!({"op": "data"}))["settings"]["display.reduce_motion"].is_null());
    let reply = phone.ok(json!({"op": "remove", "deviceId": mac.me.device_id, "unlocked": true}));
    // A removed device is not told: it is refused. If the list reaches it all the same, it takes itself off.
    assert!(reply["send"].as_array().unwrap().is_empty());
    let list = serde_json::from_str::<Value>(phone.state.as_ref().unwrap()).unwrap()["list"].clone();
    let m = json!({"version": 1, "list": phone.status["list"], "heads": [], "key": null, "data": "", "entries": list});
    mac.ok(json!({"op": "receive", "device": phone.peer(), "kind": "account.list", "plaintext": m.to_string()}));
    assert_eq!(mac.status["state"], "removed");
    assert!(mac.members().is_empty());
}

#[test]
fn an_approval_request_carries_no_name() {
    let mut phone = Sim::new(2, "android");
    phone.ok(json!({"op": "join.start", "via": "account"}));
    let link = |name: &str| crate::invite::Invite::new([1; 32], "wss://a/v1/ws", name, "android", 1_800_000_000_000).unwrap().link();
    assert_eq!(phone.error(json!({"op": "request.make", "link": link("Ana's phone")})), "invalid");
    let offer = phone.ok(json!({"op": "request.make", "link": link("")}))["offer"].clone();
    let mut mac = Sim::new(1, "macos");
    let read = mac.ok(json!({"op": "request.read", "offer": offer}));
    assert_eq!((read["link"].clone(), read["platform"].clone()), (json!(link("")), json!("android")));
    mac.now += 601_000;
    assert_eq!(mac.error(json!({"op": "request.read", "offer": offer})), "expired");
    assert_eq!(mac.error(json!({"op": "request.read", "offer": "AAAA"})), "invalid");
}

#[test]
fn nothing_secret_is_shown_and_an_unreadable_state_is_kept() {
    let mut mac = Sim::new(1, "macos");
    mac.ok(json!({"op": "start", "via": "account"}));
    let state: Value = serde_json::from_str(mac.state.as_ref().unwrap()).unwrap();
    let copy = mac.ok(json!({"op": "export"}))["copy"].to_string();
    for secret in [state["seed"].as_str().unwrap(), state["keys"][0].as_str().unwrap()] {
        assert!(!copy.contains(secret) && !mac.status.to_string().contains(secret) && !mac.trust.to_string().contains(secret));
    }
    assert!(!mac.state.as_ref().unwrap().contains("recoveryKey"));
    for broken in ["{", "[]", r#"{"version":2}"#, r#"{"version":1,"mode":"on","list":"AAAA"}"#] {
        assert_eq!(engine::run(&mac.me, Some(broken), 1, &json!({"op": "status"}), &mut &mac.who)["error"], "state", "{broken}");
    }
}

#[test]
fn two_listed_devices_share_a_secret_nobody_else_has() {
    let (mut mac, mut phone, mut pc) = (Sim::new(1, "macos"), Sim::new(2, "android"), Sim::new(3, "windows"));
    mac.ok(json!({"op": "start", "via": "account"}));
    join(&mut [&mut mac, &mut phone], 1, 0, "account", "all", false);
    join(&mut [&mut mac, &mut phone, &mut pc], 2, 0, "account", "all", false);
    let with = |a: &mut Sim, b: &str| a.ok(json!({"op": "pair.secret", "deviceId": b}))["pairSecret"].clone();
    let ids: Vec<String> = [&mac, &phone, &pc].iter().map(|s| s.me.device_id.clone()).collect();
    assert_eq!(with(&mut mac, &ids[1]), with(&mut phone, &ids[0]));
    assert_ne!(with(&mut mac, &ids[1]), with(&mut mac, &ids[2]));
    assert_eq!(mac.error(json!({"op": "pair.secret", "deviceId": ids[0]})), "unknown_device");
    assert!(Keys::device(&[1; 32]).pair_secret(&[0; 32], ("a", "b")).is_none());
}

// MARK: hosts that sign themselves

#[test]
fn a_host_signs_with_its_own_key_in_two_steps() {
    let who = Identity::new(1);
    let me = json!({"deviceId": uuid_text(&who.id), "key": b64::std_encode(&who.key()), "platform": "android", "name": "Phone"});
    let call = json!({"c": "account", "state": null, "me": me, "now": 5, "cmd": {"op": "start", "via": "account"}});
    let ask = call::command(&call).unwrap();
    let to_sign: Vec<Vec<u8>> = ask["sign"].as_array().unwrap().iter().map(|s| b64::std_decode(s.as_str().unwrap()).unwrap()).collect();
    assert_eq!(to_sign.len(), 2, "the start and the recovery key");
    assert!(ask["state"].is_null() && ask["recoveryKey"].is_null(), "nothing has happened yet");
    let finish = |signatures: Vec<String>| call::command(&json!({"c": "account.signed", "resume": ask["resume"], "signatures": signatures})).unwrap();
    let good: Vec<String> = to_sign.iter().map(|d| b64::std_encode(&who.sign(d))).collect();
    let done = finish(good.clone());
    assert_eq!(done["ok"], true);
    assert!(done["state"].is_string() && done["recoveryKey"].is_string());
    let list = List::anchor(&b64::url_decode(serde_json::from_str::<Value>(done["state"].as_str().unwrap()).unwrap()["list"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(list.view().members.len(), 1, "the signatures hold");
    let other = Identity::new(2);
    for bad in [vec![], vec![good[0].clone()], vec![good[1].clone(), good[0].clone()], to_sign.iter().map(|d| b64::std_encode(&other.sign(d))).collect()] {
        assert_eq!(finish(bad)["error"], "invalid");
    }
    let status = call::command(&json!({"c": "account", "state": done["state"], "me": me, "now": 6, "cmd": {"op": "status"}})).unwrap();
    assert!(status["sign"].is_null() && status["status"]["state"] == "on");
    assert!(call::command(&json!({"c": "invite.make"})).is_none());
}

// MARK: vectors made by protocol/tools/account_vectors.py, which shares no code with this

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../../../protocol/test-vectors/account-v1.json")).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    b64::url_decode(v.as_str().unwrap()).unwrap()
}

#[test]
fn vectors_recovery_key_and_device_keys() {
    let v = vectors();
    for r in v["recovery"].as_array().unwrap() {
        let key = RecoveryKey::from_bytes(bytes(&r["secret"]).try_into().unwrap());
        assert_eq!(key.text(), r["text"].as_str().unwrap());
        let public = recovery::public(&key.keys());
        assert_eq!(json!([b64::url_encode(&public.sign), b64::url_encode(&public.seal), b64::url_encode(&public.write)]), json!([r["sign"], r["seal"], r["write"]]));
    }
    for r in v["recoveryTexts"].as_array().unwrap() {
        let got = RecoveryKey::read(r["text"].as_str().unwrap()).map(|_| "ok").unwrap_or_else(|e| e.as_str());
        assert_eq!(got, r["expect"].as_str().unwrap(), "{}", r["text"]);
    }
    for d in v["devices"].as_array().unwrap() {
        let keys = Keys::device(&bytes(&d["seed"]).try_into().unwrap());
        assert_eq!((b64::url_encode(&keys.seal), b64::url_encode(&keys.write_public())), (d["seal"].as_str().unwrap().into(), d["write"].as_str().unwrap().into()));
        let t = target(&uuid_bytes(d["deviceId"].as_str().unwrap()).unwrap(), &b64::std_decode(d["key"].as_str().unwrap()).unwrap().try_into().unwrap());
        assert_eq!(b64::url_encode(&t), d["target"].as_str().unwrap());
    }
}

#[test]
fn vectors_lists() {
    for l in vectors()["lists"].as_array().unwrap() {
        let name = l["name"].as_str().unwrap();
        let blob = bytes(&l["blob"]);
        if let Some(e) = l["error"].as_str() {
            assert_eq!(List::anchor(&blob).map(|_| "read").unwrap_or_else(|f| f.as_str()), e, "{name}");
            continue;
        }
        let (_, entries) = list::read(&blob).unwrap();
        assert_eq!(json!(entries.iter().map(|e| b64::url_encode(&e.id)).collect::<Vec<_>>()), l["ids"], "{name}");
        let list = List::anchor(&blob).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(list.encode(), blob, "{name}: one encoding");
        let v = list.view();
        let names = |m: &[list::Member]| json!(m.iter().map(|m| m.device.name.clone()).collect::<Vec<_>>());
        assert_eq!(names(&v.members), l["members"], "{name}");
        assert_eq!(names(&v.waiting), l["waiting"], "{name}");
        assert_eq!(json!(v.recovery.len()), l["recoveryKeys"], "{name}");
        let key = v.key.unwrap();
        assert_eq!((json!(key.epoch), json!(b64::url_encode(&key.id)), json!(v.key_clean)), (l["epoch"].clone(), l["keyId"].clone(), l["keyClean"].clone()), "{name}");
    }
}

#[test]
fn vectors_box_and_signed_data() {
    let v = vectors();
    let b = &v["box"];
    let device = Keys::device(&bytes(&b["seed"]).try_into().unwrap());
    let paper = RecoveryKey::read(b["recoveryKey"].as_str().unwrap()).unwrap().keys();
    for keys in [&device, &paper] {
        let c = locked::open(&bytes(&b["bytes"]), keys, &[]).unwrap();
        assert_eq!(b64::url_encode(&c.key), b["boxKey"].as_str().unwrap());
        assert_eq!(b64::url_encode(&c.list), b["list"].as_str().unwrap());
        assert_eq!((c.settings, c.own), (b["settings"].clone(), b["own"].clone()));
        assert_eq!(c.extra, vec![(200, b"later".to_vec())], "a section of a newer build is kept");
        let list = List::anchor(&c.list).unwrap();
        let view = list.view();
        let (mut settings, mut own) = (BTreeMap::new(), BTreeMap::new());
        assert_eq!(data::merge_settings(&mut settings, &b["settings"], &list.first, &view, b["now"].as_u64().unwrap()).len(), b["settingsThatCount"].as_u64().unwrap() as usize);
        assert!(data::merge_own(&mut own, &b["own"], |t| view.member(t).map(|m| m.device.key), b["now"].as_u64().unwrap()));
    }
    assert_eq!(locked::open(&bytes(&b["bytes"]), &Keys::device(&[0; 32]), &[]).err(), Some(Fault::NotListed));
}

/// The stored state as the first build with accounts wrote it (docs/upgrade-policy.md). Never edit the fixture: add one.
#[test]
fn migration_state_v1_is_read_whole() {
    let f: Value = serde_json::from_str(include_str!("../../../../protocol/test-vectors/migrations/client/account.v1.json")).unwrap();
    let me: Me = serde_json::from_value(f["me"].clone()).unwrap();
    let who = Identity::new(1);
    let run = |op: Value| engine::run(&me, Some(&f["state"].to_string()), f["now"].as_u64().unwrap(), &op, &mut &who);
    let status = run(json!({"op": "status"}));
    assert_eq!((status["ok"].clone(), status["status"]["state"].clone()), (json!(true), json!("on")), "{status}");
    assert_eq!(status["status"]["keyMissing"], false);
    assert_eq!(json!(status["trust"]["members"].as_array().unwrap().iter().map(|m| m["name"].clone()).collect::<Vec<_>>()), f["members"]);
    assert_eq!(run(json!({"op": "data"}))["settings"]["files.folder_conflict"]["value"], "merge");
}

/// The largest list a listed device could make others read: a phone must not hang on it.
#[test]
fn a_full_list_is_read_quickly() {
    let mut a = first(1, Platform::Macos);
    let who = Identity::new(2);
    while a.put(Fields::Add { device: who.device(Platform::Linux), via: Via::Account }).is_ok() {
        a.remove(who.device(Platform::Linux).target());
    }
    let blob = a.list.encode();
    let began = std::time::Instant::now();
    let list = List::anchor(&blob).unwrap();
    println!("{} entries, {} bytes: {:?}", list.len(), blob.len(), began.elapsed());
}

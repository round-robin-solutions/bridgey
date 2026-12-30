//! The list against devices that do as they please: they sign what they like with their own keys, hold back what they like,
//! and bring it to whom they like in any order. First random histories, checked against the promises in docs/protocol.md, then
//! each attack that was ever found, by itself.

use super::entry::*;
use super::list::{self, List, Relation};
use super::recovery::{self, RecoveryKey};
use super::tests::Identity;
use super::*;
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

pub struct Dice(pub u64);

impl Dice {
    pub fn under(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.under(n) == 0
    }
    fn some<T: Clone>(&mut self, of: &[T], one_in: usize) -> Vec<T> {
        of.iter().filter(|_| self.under(one_in) == 0).cloned().collect()
    }
}

/// A device with fixed keys: one membership.
struct Who {
    identity: Identity,
    device: Device,
    id: Id,
}

impl Who {
    fn new(n: u8, platform: Platform) -> Who {
        let identity = Identity::new(n);
        let device = identity.device(platform);
        let id = device.member();
        Who { identity, device, id }
    }
    fn signs(&self, root: &Id, at: u64, fields: Fields) -> Entry {
        Entry::new(root, at, fields, |d| self.identity.sign(d))
    }
    fn adds(&self, root: &Id, other: &Who, check: bool) -> Entry {
        self.signs(root, 2, Fields::Add { by: Some(self.id), device: other.device.clone(), check })
    }
    fn removes(&self, root: &Id, other: &Who, keep: &[&Entry]) -> Entry {
        self.signs(root, 3, Fields::Remove { by: self.id, member: other.id, keep: keep.iter().map(|e| e.id).collect() })
    }
    fn starts(&self, key: Option<&RecoveryKey>) -> List {
        let fields = Fields::Start { device: self.device.clone(), recovery: key.map(|k| recovery::public(&k.keys())), random: random() };
        let root = Entry::new(&[0; 32], 1, fields, |d| self.identity.sign(d));
        List::start(match key {
            Some(k) => root.cosigned(|d| k.keys().sign.sign(d).as_ref().to_vec()),
            None => root,
        })
    }
}

/// Everything a device signed that counts, for a removal that lets all of it stay.
fn all_of(list: &List, member: &Id) -> Vec<Id> {
    list.signed_by(member).into_iter().map(|(entry, _)| entry).take(MAX_KEEP).collect()
}

fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    SystemRandom::new().fill(&mut out).unwrap();
    out
}

fn restarts(list: &mut List, old: &RecoveryKey, new: &RecoveryKey, who: &Who, keep: &[&Who]) {
    let fields = Fields::Reset { before: list.root().id, device: who.device.clone(), recovery: recovery::public(&new.keys()), random: random() };
    let root = Entry::new(&[0; 32], 5, fields, |d| old.keys().sign.sign(d).as_ref().to_vec()).cosigned(|d| new.keys().sign.sign(d).as_ref().to_vec());
    let id = root.id;
    list.restart(root);
    keep.iter().for_each(|k| list.put(who.adds(&id, k, false)));
}

fn entries(list: &List) -> Vec<Entry> {
    list::read(&list.encode()).unwrap().2
}

/// Offers entries to a list as another device's copy would.
fn offer(list: &mut List, some: &[Entry]) -> Result<Relation, Fault> {
    let all = list.encode();
    let mut blob = all[..all.len() - entries_of(list)].to_vec();
    some.iter().for_each(|e| e.encode(&mut blob));
    list.merge(&blob)
}

/// The last root alone.
fn list_root(list: &List) -> Vec<u8> {
    let mut out = vec![];
    list.root().encode(&mut out);
    out
}

/// How many bytes the entries after the roots take.
fn entries_of(list: &List) -> usize {
    let all = list.encode();
    let (mut at, mut roots) = (32, 32);
    while at < all.len() {
        let kind = all[at + 3];
        for _ in 0..3 {
            at += 2 + usize::from(u16::from_be_bytes([all[at], all[at + 1]]));
        }
        if kind <= 2 {
            roots = at;
        }
    }
    all.len() - roots
}

fn on(list: &List) -> BTreeSet<Id> {
    list.view().members.iter().map(|m| m.id).collect()
}

fn names(list: &List) -> Vec<u8> {
    list.view().members.iter().map(|m| m.device.id[0]).collect()
}

// MARK: random histories

/// The rules once more, written from their description alone and with nothing left out for speed or size: who is on the
/// list and who is off, from every entry there ever was.
fn plain(root: &Who, all: &BTreeMap<Id, Entry>, computers: &HashSet<Id>) -> (BTreeSet<Id>, BTreeSet<Id>) {
    let spread = |rounds: usize, leads: &dyn Fn(&Id, &Id) -> bool| {
        let mut found = HashSet::from([root.id]);
        for _ in 0..rounds {
            let mut next = found.clone();
            for e in all.values() {
                let Fields::Add { by: Some(by), device, check } = &e.fields else { continue };
                let to = device.member();
                let checked = || all.values().any(|c| matches!(&c.fields, Fields::Check { by, member } if *member == to && *by != to && computers.contains(by) && found.contains(by) && leads(by, &c.id)));
                if found.contains(by) && leads(by, &e.id) && (!check || checked()) {
                    next.insert(to);
                }
            }
            if next == found {
                break;
            }
            found = next;
        }
        found
    };
    let ever = spread(8, &|_, _| true);
    let known: HashSet<Id> = all.values().filter_map(|e| if let Fields::Add { by: Some(by), device, .. } = &e.fields { ever.contains(by).then(|| device.member()) } else { None }).chain(ever.iter().copied()).collect();
    let mut keeps: HashMap<Id, BTreeSet<Vec<Id>>> = HashMap::new();
    for e in all.values() {
        if let Fields::Remove { by, member, keep } = &e.fields {
            if ever.contains(by) && known.contains(member) {
                keeps.entry(*member).or_default().insert(keep.clone());
            }
        }
    }
    let placed = spread(usize::MAX, &|by, entry| keeps.get(by).is_none_or(|k| k.len() < 3 && k.iter().all(|k| k.contains(entry))));
    let on = placed.iter().filter(|id| ever.contains(*id) && !keeps.contains_key(*id)).copied().collect();
    (on, keeps.into_keys().collect())
}

struct Cast {
    all: Vec<Who>,
    computers: HashSet<Id>,
    keys: [RecoveryKey; 2],
}

fn cast() -> &'static Cast {
    static CAST: OnceLock<Cast> = OnceLock::new();
    CAST.get_or_init(|| {
        let mut all: Vec<Who> = (1..=12).map(|n| Who::new(n, Platform::ALL[usize::from(n) % 5])).collect();
        // The last ones claim the ID of a device that is there from early on, one of them with that device's identity key too.
        for (twin, of) in [(9, 0), (10, 1), (11, 1)] {
            all[twin].device.id = all[of].device.id;
            all[twin].id = all[twin].device.member();
        }
        let computers = all.iter().filter(|w| w.device.platform.computer()).map(|w| w.id).collect();
        Cast { all, computers, keys: [RecoveryKey::from_bytes([1; 16]), RecoveryKey::from_bytes([2; 16])] }
    })
}

/// One history. Each device has its own copy of the list; `stolen` ones have every entry there is, and sign what they like.
fn history(seed: u64) -> Result<(), String> {
    let mut dice = Dice(seed);
    let c = cast();
    let who = &c.all;
    let root_who = &who[dice.under(3)];
    let start = root_who.starts(Some(&c.keys[0]));
    let root = start.root().id;
    let first = who.iter().position(|w| w.id == root_who.id).unwrap();
    // By place in the cast. A device that is stolen keeps its place; its copy is no longer looked at.
    let mut copies: BTreeMap<usize, List> = BTreeMap::from([(first, start)]);
    let mut stolen: BTreeSet<usize> = BTreeSet::new();
    let mut world: BTreeMap<Id, Entry> = BTreeMap::new();
    let mut signed_by_stolen: HashSet<Id> = HashSet::new();
    // What reached each copy, whole, and whom it has seen come off.
    let mut heard: BTreeMap<usize, BTreeMap<Id, Entry>> = BTreeMap::from([(first, BTreeMap::new())]);
    let mut off: BTreeMap<usize, BTreeSet<Id>> = BTreeMap::new();
    let steps = 12 + dice.under(30);
    for step in 0..steps {
        let honest: Vec<usize> = copies.keys().filter(|i| !stolen.contains(i)).copied().collect();
        let Some(&me) = honest.get(dice.under(honest.len().max(1))) else { break };
        let here = on(&copies[&me]).contains(&who[me].id);
        let mut touched = vec![];
        match dice.under(10) {
            // Somebody adds a device that has not been on this list, or one that another device has added too.
            0..=2 if here => {
                let known = off.get(&me).cloned().unwrap_or_default();
                let again: Vec<usize> = copies.keys().filter(|i| !known.contains(&who[**i].id) && !on(&copies[&me]).contains(&who[**i].id)).copied().collect();
                let next = (0..who.len()).find(|i| !copies.contains_key(i) && !stolen.contains(i));
                let Some(new) = next.filter(|_| again.is_empty() || !dice.one_in(3)).or(again.get(dice.under(again.len().max(1))).copied()) else { continue };
                let e = who[me].adds(&root, &who[new], dice.one_in(4));
                world.insert(e.id, e.clone());
                copies.get_mut(&me).unwrap().put(e.clone());
                heard.get_mut(&me).unwrap().insert(e.id, e);
                let copy = List::anchor(&copies[&me].encode()).map_err(|e| format!("a good list is refused: {e:?}"))?;
                if let std::collections::btree_map::Entry::Vacant(place) = copies.entry(new) {
                    place.insert(copy);
                    let same = heard[&me].clone();
                    heard.insert(new, same);
                    off.insert(new, known);
                    touched = vec![me, new];
                }
            }
            // Somebody takes a device off, and says what stays of what it brought. It holds here at once.
            3 if here => {
                let list = copies.get_mut(&me).unwrap();
                let v = list.view();
                let there: Vec<Id> = v.members.iter().chain(&v.waiting).map(|m| m.id).filter(|id| *id != who[me].id).collect();
                if there.is_empty() {
                    continue;
                }
                let target = there[dice.under(there.len())];
                let mut keep = dice.some(&all_of(list, &target), 2);
                if list.falls_with(&target, keep.clone()).iter().any(|m| m.id == who[me].id) {
                    keep = all_of(list, &target);
                }
                let falls: Vec<Id> = list.falls_with(&target, keep.clone()).iter().map(|m| m.id).collect();
                let e = who[me].signs(&root, step as u64, Fields::Remove { by: who[me].id, member: target, keep });
                world.insert(e.id, e.clone());
                list.put(e.clone());
                heard.get_mut(&me).unwrap().insert(e.id, e);
                let now = list.view();
                if now.members.iter().any(|m| m.id == target || falls.contains(&m.id)) || now.waiting.iter().any(|m| m.id == target) {
                    return Err("a removal did not take off the device and what it brought".into());
                }
                if now.member(&who[me].id).is_none() {
                    return Err("a removal took off the one that made it".into());
                }
                if !now.removed.iter().any(|(id, _)| *id == target) {
                    return Err("a removal is not shown".into());
                }
                touched = vec![me];
            }
            4 if here && c.computers.contains(&who[me].id) => {
                let waiting = copies[&me].view().waiting;
                if waiting.is_empty() {
                    continue;
                }
                let e = who[me].signs(&root, 2, Fields::Check { by: who[me].id, member: waiting[dice.under(waiting.len())].id });
                world.insert(e.id, e.clone());
                copies.get_mut(&me).unwrap().put(e.clone());
                heard.get_mut(&me).unwrap().insert(e.id, e);
                touched = vec![me];
            }
            // One more is stolen. Its devices never seen before are the thief's own.
            5 if stolen.len() < 3 && !world.is_empty() => {
                stolen.insert(honest[dice.under(honest.len())]);
            }
            // The thief signs whatever it likes with the keys it has: the stolen devices' and those of its own devices.
            5..=7 if !stolen.is_empty() => {
                let own = who.len() - 3..who.len();
                let hands: Vec<usize> = stolen.iter().copied().chain(own.filter(|i| !copies.contains_key(i))).collect();
                for _ in 0..1 + dice.under(4) {
                    let hand = &who[hands[dice.under(hands.len())]];
                    let to = &who[dice.under(who.len())];
                    let ids: Vec<Id> = world.keys().copied().collect();
                    let some = |dice: &mut Dice| dice.some(&ids, 2).into_iter().take(MAX_KEEP).collect();
                    // Now and then in somebody else's name, or as the recovery key.
                    let by = if dice.one_in(6) { who[dice.under(who.len())].id } else { hand.id };
                    let fields = match dice.under(5) {
                        0 | 1 => Fields::Add { by: Some(by).filter(|_| !dice.one_in(8)), device: to.device.clone(), check: dice.one_in(3) },
                        2 | 3 => Fields::Remove { by, member: to.id, keep: some(&mut dice) },
                        _ => Fields::Check { by, member: to.id },
                    };
                    let good = matches!(&fields, Fields::Add { by: Some(by), .. } | Fields::Remove { by, .. } | Fields::Check { by, .. } if *by == hand.id);
                    let e = hand.signs(&root, dice.under(9) as u64, fields);
                    if good {
                        signed_by_stolen.insert(e.id);
                        world.insert(e.id, e);
                    } else {
                        // Nothing of it may get anywhere.
                        let copy = copies.get_mut(&me).unwrap();
                        let before = copy.encode();
                        offer(copy, &[e]).map_err(|e| format!("{e:?}"))?;
                        if copy.encode() != before {
                            return Err("an entry in another device's name was taken".into());
                        }
                    }
                }
            }
            // The thief brings a device some of everything there is.
            8 if !stolen.is_empty() => {
                let all: Vec<Entry> = world.values().cloned().collect();
                let some = dice.some(&all, 1 + dice.0 as usize % 3);
                let copy = copies.get_mut(&me).unwrap();
                let was = copy.clone();
                let before = on(copy);
                let there: HashSet<Id> = entries(&was).iter().map(|e| e.id).collect();
                let only_theirs = some.iter().all(|e| signed_by_stolen.contains(&e.id) || there.contains(&e.id));
                let bad = |id: &Id| stolen.iter().any(|s| who[*s].id == *id) || who[who.len() - 3..].iter().any(|w| w.id == *id);
                // Every one of them is off, and taken off by somebody honest: a thief that signs its own device off can name an
                // add that it shows only later (docs/protocol.md, "What it cannot prevent").
                let honestly = |id: &Id| entries(&was).iter().any(|e| matches!(&e.fields, Fields::Remove { by, member, .. } if member == id && !bad(by)));
                let none_of_them = !before.iter().any(bad) && was.view().removed.iter().all(|(id, _)| !bad(id) || honestly(id));
                offer(copy, &some).map_err(|e| format!("a thief's entries spoil a list: {e:?}"))?;
                // Only what can be checked with what is there counts as heard.
                if only_theirs && none_of_them && !on(copy).is_subset(&before) {
                    show("before", &entries(&was));
                    show("offered", &some);
                    show("after", &entries(copy));
                    println!("{before:x?} {:x?}", on(copy));
                    return Err("a removed device put somebody on the list".into());
                }
                let (known, h) = (entries(copy), heard.get_mut(&me).unwrap());
                h.extend(known.into_iter().map(|e| (e.id, e)));
                touched = vec![];
                check_off(me, copy, off.entry(me).or_default()).inspect_err(|_| {
                    show("before", &entries(&was));
                    show("offered", &some);
                    show("after", &entries(copy));
                })?;
            }
            // Two devices compare lists.
            _ => {
                let other = honest[dice.under(honest.len())];
                let was = copies[&me].clone();
                let blob = copies[&other].encode();
                copies.get_mut(&me).unwrap().merge(&blob).map_err(|e| format!("a good list is refused: {e:?}"))?;
                let theirs = heard[&other].clone();
                heard.get_mut(&me).unwrap().extend(theirs);
                check_off(me, &copies[&me], off.entry(me).or_default()).inspect_err(|_| {
                    show("before", &entries(&was));
                    show("heard", &entries(&copies[&other]));
                    show("after", &entries(&copies[&me]));
                })?;
                touched = vec![me];
            }
        }
        for i in touched {
            let copy = &copies[&i];
            // Kept, read again and sent, it is the same.
            if List::load(&copy.encode()).map(|l| l.view()) != Ok(copy.view()) || dice.one_in(4) && List::anchor(&copy.encode()).map(|l| l.encode()) != Ok(copy.encode()) {
                return Err("a list does not read back as it was".into());
            }
            check_off(i, copy, off.entry(i).or_default())?;
        }
    }
    // Everybody hears everything, each in another order and in other portions, and the honest ones compare lists.
    let honest: Vec<usize> = copies.keys().filter(|i| !stolen.contains(i)).copied().collect();
    for i in &honest {
        let mut all: Vec<Entry> = world.values().cloned().collect();
        for n in (1..all.len()).rev() {
            all.swap(n, dice.under(n + 1));
        }
        let copy = copies.get_mut(i).unwrap();
        for part in all.chunks(1 + dice.under(8)) {
            offer(copy, part).map_err(|e| format!("{e:?}"))?;
        }
        offer(copy, &all).map_err(|e| format!("{e:?}"))?;
        check_off(*i, copy, off.entry(*i).or_default()).inspect_err(|_| show("everything", &all))?;
    }
    for _ in 0..2 {
        for (a, b) in honest.iter().flat_map(|a| honest.iter().map(move |b| (*a, *b))) {
            let blob = copies[&b].encode();
            copies.get_mut(&a).unwrap().merge(&blob).map_err(|e| format!("{e:?}"))?;
        }
    }
    let Some(one) = honest.first().map(|i| copies[i].clone()) else { return Ok(()) };
    for i in &honest {
        if copies[i].view() != one.view() || copies[i].digest() != one.digest() {
            return Err("two devices that heard the same do not agree".into());
        }
    }
    let (want, _) = plain(root_who, &world, &c.computers);
    if on(&one) != want {
        return Err(format!("the list and the plain rules differ: {:?} for {:?}", names(&one), who.iter().filter(|w| want.contains(&w.id)).map(|w| w.device.id[0]).collect::<Vec<_>>()));
    }
    // Whoever is on it can still take off anybody else, and the one that did stays.
    let v = one.view();
    for m in &v.members {
        let Some(other) = v.members.iter().find(|o| o.id != m.id) else { break };
        let signer = who.iter().find(|w| w.id == m.id).unwrap();
        let mut copy = one.clone();
        let keep = all_of(&copy, &other.id);
        copy.put(signer.signs(&root, 9, Fields::Remove { by: m.id, member: other.id, keep }));
        if on(&copy).contains(&other.id) || !on(&copy).contains(&m.id) {
            return Err("a listed device cannot take another off".into());
        }
    }
    // The recovery key: nobody makes one that counts without it, and with it exactly those named are on.
    let thief = &who[who.len() - 1];
    let mut taken = one.clone();
    restarts(&mut taken, &c.keys[1], &c.keys[1], thief, &[]);
    if one.clone().merge(&taken.encode()) != Err(Fault::Invalid) && one.clone().merge(&taken.encode()) != Err(Fault::OtherList) {
        return Err("a list was started again without its recovery key".into());
    }
    // The same with nothing but the new root, so that no root before it speaks against it.
    let lone = |taken: &List| [&one.first[..], &list_root(taken)].concat();
    let mut hears = one.clone();
    if hears.merge(&lone(&taken)).is_ok() || hears.digest() != one.digest() {
        return Err("a list was started again by a root that came alone".into());
    }
    let keep: Vec<&Who> = who.iter().filter(|_| dice.one_in(3)).collect();
    let mut clean = copies[&honest[0]].clone();
    restarts(&mut clean, &c.keys[0], &c.keys[1], &who[honest[0]], &keep);
    let named: BTreeSet<Id> = keep.iter().map(|w| w.id).chain([who[honest[0]].id]).collect();
    for i in &honest {
        let copy = copies.get_mut(i).unwrap();
        copy.merge(&clean.encode()).map_err(|e| format!("a clean list is refused: {e:?}"))?;
        // Neither does anything signed for the old one mean anything now.
        let old: Vec<Entry> = world.values().cloned().collect();
        offer(copy, &old).map_err(|e| format!("{e:?}"))?;
        if on(copy) != named {
            return Err("a clean list has others on it than those named".into());
        }
    }
    Ok(())
}

/// The entries of a history that failed, by place in the cast.
fn show(what: &str, all: &[Entry]) {
    let n = |id: &Id| cast().all.iter().position(|w| w.id == *id).map_or(0, |i| i + 1);
    println!("{what}");
    for e in all {
        let short = |id: &Id| format!("{:02x}{:02x}", id[0], id[1]);
        match &e.fields {
            Fields::Add { by, device, check } => println!("  {} {:?} adds {}{}", short(&e.id), by.as_ref().map(n), n(&device.member()), if *check { ", to check" } else { "" }),
            Fields::Remove { by, member, keep } => println!("  {} {} removes {}, stays {:?}", short(&e.id), n(by), n(member), keep.iter().map(short).collect::<Vec<_>>()),
            Fields::Check { by, member } => println!("  {} {} checks {}", short(&e.id), n(by), n(member)),
            _ => {}
        }
    }
}

/// Whoever this copy has seen come off is still off.
fn check_off(i: usize, copy: &List, off: &mut BTreeSet<Id>) -> Result<(), String> {
    let v = copy.view();
    if let Some(m) = v.members.iter().find(|m| off.contains(&m.id)) {
        return Err(format!("device {} is back on the copy of {}", m.device.id[0], i + 1));
    }
    off.extend(v.removed.iter().map(|(id, _)| *id));
    Ok(())
}

/// `BRIDGEY_HISTORIES` for more of them, `BRIDGEY_SEED` for the same ones again.
#[test]
fn random_hostile_histories_keep_every_promise() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let (count, seed) = (number("BRIDGEY_HISTORIES").unwrap_or(400), number("BRIDGEY_SEED").unwrap_or_else(|| u64::from_be_bytes(random()) >> 16));
    println!("{count} histories, BRIDGEY_SEED={seed}");
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(6)) as u64;
    let failed: Vec<String> = std::thread::scope(|s| {
        let runs: Vec<_> = (0..threads)
            .map(|t| s.spawn(move || (0..count).filter(|n| n % threads == t).filter_map(|n| history(seed + n * 7_919).err().map(|e| format!("BRIDGEY_HISTORIES=1 BRIDGEY_SEED={}: {e}", seed + n * 7_919))).take(5).collect::<Vec<_>>()))
            .collect();
        runs.into_iter().flat_map(|r| r.join().expect("no panic")).collect()
    });
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

// MARK: every attack found so far, by itself

/// A Mac that started, a phone and a PC it added, and the recovery key.
fn three() -> (List, Who, Who, Who, RecoveryKey) {
    let (a, b, c, key) = (Who::new(1, Platform::Macos), Who::new(2, Platform::Android), Who::new(3, Platform::Linux), RecoveryKey::from_bytes([1; 16]));
    let mut list = a.starts(Some(&key));
    let root = list.root().id;
    list.put(a.adds(&root, &b, false));
    list.put(a.adds(&root, &c, false));
    (list, a, b, c, key)
}

#[test]
fn nobody_who_is_not_listed_adds_anyone() {
    let (mut list, a, _, _, _) = three();
    let root = list.root().id;
    let (stranger, friend) = (Who::new(8, Platform::Linux), Who::new(9, Platform::Linux));
    let before = list.encode();
    let add = |by: Option<Id>| stranger.signs(&root, 9, Fields::Add { by, device: friend.device.clone(), check: false });
    // In a listed device's name with its own key, in its own, in nobody's, and as the recovery key.
    for forged in [add(Some(a.id)), add(Some(stranger.id)), add(Some([7; 32])), add(None)] {
        assert_eq!(offer(&mut list, &[forged]), Ok(Relation::Behind));
    }
    offer(&mut list, &[stranger.adds(&root, &stranger, false), stranger.adds(&root, &friend, false), friend.adds(&root, &stranger, false)]).unwrap();
    assert_eq!(list.encode(), before, "nothing of it is kept or passed on");
}

#[test]
fn a_removed_device_does_not_come_back_by_itself_or_through_a_friend() {
    let (mut list, a, b, _, _) = three();
    let root = list.root().id;
    let (friend, other) = (Who::new(8, Platform::Linux), Who::new(9, Platform::Windows));
    list.put(a.removes(&root, &b, &[]));
    let tricks = [
        // Itself again, with the same keys and through a device of its own; a friend, and the friend's friend; checks.
        b.adds(&root, &b, false), b.adds(&root, &friend, false), friend.adds(&root, &b, false), friend.adds(&root, &other, false),
        b.signs(&root, 0, Fields::Add { by: None, device: b.device.clone(), check: false }),
        b.adds(&root, &other, true), friend.signs(&root, 0, Fields::Check { by: friend.id, member: other.id }),
        // It takes itself off with a word for its friends.
        b.removes(&root, &b, &[&b.adds(&root, &friend, false), &b.adds(&root, &other, true)]),
        // It takes off whoever removed it.
        b.signs(&root, 3, Fields::Remove { by: b.id, member: a.id, keep: all_of(&list, &a.id) }),
    ];
    let mut forward = list.clone();
    for e in &tricks {
        offer(&mut forward, std::slice::from_ref(e)).unwrap();
        offer(&mut forward, &tricks).unwrap();
        assert!(!on(&forward).contains(&b.id) && !on(&forward).contains(&friend.id) && !on(&forward).contains(&other.id));
    }
    // What it can still do: take off the devices it knows. That is all of it.
    assert_eq!(names(&forward), [3]);
    // And a device that hears it all the other way round says the same.
    let mut late = List::anchor(&list.encode()).unwrap();
    offer(&mut late, &tricks.iter().rev().cloned().collect::<Vec<_>>()).unwrap();
    assert_eq!((late.view(), late.digest()), (forward.view(), forward.digest()));
}

#[test]
fn a_device_stays_when_the_one_that_removes_says_so_and_nothing_undoes_that_but_a_removal() {
    let (mut list, a, b, c, _) = three();
    let root = list.root().id;
    let (tablet, laptop) = (Who::new(4, Platform::Ios), Who::new(5, Platform::Windows));
    let brings = b.adds(&root, &tablet, false);
    list.put(brings.clone());
    list.put(tablet.adds(&root, &laptop, false));
    assert_eq!(list.falls_with(&b.id, vec![]).iter().map(|m| m.device.id[0]).collect::<Vec<_>>(), [4, 5]);
    list.put(a.removes(&root, &b, &[&brings]));
    assert_eq!(names(&list), [1, 3, 4, 5], "and what the tablet brought");
    // The thief brings the tablet's place forward again, with a stranger beside it.
    let stranger = Who::new(9, Platform::Linux);
    offer(&mut list, &[b.adds(&root, &tablet, false), b.adds(&root, &stranger, false), b.adds(&root, &tablet, true)]).unwrap();
    assert_eq!(names(&list), [1, 3, 4, 5]);
    // Removing itself, it says that nobody stays. That takes off what it brought, and puts nobody on.
    offer(&mut list, &[b.removes(&root, &b, &[])]).unwrap();
    assert_eq!(names(&list), [1, 3]);
    list.put(c.adds(&root, &tablet, false));
    assert_eq!(names(&list), [1, 3, 4], "a listed device can bring it back; the laptop asks again");
}

#[test]
fn two_devices_that_remove_each_other_are_both_off() {
    let (list, a, b, _, _) = three();
    let root = list.root().id;
    let (mut one, mut two) = (list.clone(), list.clone());
    one.put(a.removes(&root, &b, &[]));
    let c = [3u8];
    let keep = all_of(&two, &a.id);
    two.put(b.signs(&root, 3, Fields::Remove { by: b.id, member: a.id, keep }));
    assert_eq!(names(&two), [2, 3]);
    one.merge(&two.encode()).unwrap();
    two.merge(&one.encode()).unwrap();
    assert!(names(&one) == c && names(&two) == c);
    assert_eq!(one.view(), two.view());
}

#[test]
fn a_removal_beats_the_same_device_being_added_elsewhere_at_the_same_time() {
    let (list, a, b, _, _) = three();
    let root = list.root().id;
    let d = Who::new(4, Platform::Linux);
    let (mut one, mut two) = (list.clone(), list.clone());
    one.put(a.adds(&root, &d, false));
    two.put(b.adds(&root, &d, false));
    one.put(a.removes(&root, &d, &[]));
    one.merge(&two.encode()).unwrap();
    two.merge(&one.encode()).unwrap();
    assert!(!on(&one).contains(&d.id) && !on(&two).contains(&d.id));
    // By joining again it has new keys, and is somebody else to the list.
    let mut again = Who::new(4, Platform::Linux);
    again.device.seal = [9; 32];
    again.id = again.device.member();
    two.put(b.adds(&root, &again, false));
    one.merge(&two.encode()).unwrap();
    assert!(on(&one).contains(&again.id));
}

/// Off with everything it stood on, and then a listed device that has not heard brings its add.
#[test]
fn a_removed_device_stays_off_when_its_own_adder_goes_too() {
    let (mut list, a, b, c, _) = three();
    let root = list.root().id;
    let d = Who::new(4, Platform::Linux);
    list.put(b.adds(&root, &d, false));
    list.put(a.removes(&root, &d, &[]));
    list.put(a.removes(&root, &b, &[]));
    assert_eq!(names(&list), [1, 3]);
    offer(&mut list, &[c.adds(&root, &d, false)]).unwrap();
    assert_eq!(names(&list), [1, 3]);
    assert!(list.view().removed.iter().any(|(id, _)| *id == d.id));
}

/// The same, and the device that signed the removal has gone as well, with the one that brought it.
#[test]
fn a_removal_outlives_the_device_that_signed_it() {
    let (mut list, a, b, c, _) = three();
    let root = list.root().id;
    let (tablet, d) = (Who::new(4, Platform::Ios), Who::new(5, Platform::Linux));
    list.put(b.adds(&root, &tablet, false));
    list.put(tablet.adds(&root, &d, false));
    list.put(tablet.removes(&root, &d, &[]));
    list.put(a.removes(&root, &b, &[]));
    assert_eq!(names(&list), [1, 3]);
    offer(&mut list, &[c.adds(&root, &d, false)]).unwrap();
    assert_eq!(names(&list), [1, 3]);
}

#[test]
fn over_tailscale_a_listed_computer_has_to_check() {
    let (mut list, a, b, _, _) = three();
    let root = list.root().id;
    let (d, e) = (Who::new(4, Platform::Android), Who::new(5, Platform::Linux));
    list.put(b.adds(&root, &d, true));
    assert!(!on(&list).contains(&d.id) && list.view().waiting[0].id == d.id);
    let check = |by: &Who, member: &Who| by.signs(&root, 2, Fields::Check { by: by.id, member: member.id });
    // A phone cannot look, a waiting device is not listed and nobody checks itself.
    list.put(b.adds(&root, &e, true));
    offer(&mut list, &[check(&b, &d), check(&e, &d), check(&d, &d), check(&e, &e)]).unwrap();
    assert_eq!(names(&list), [1, 2, 3]);
    list.put(check(&a, &d));
    assert_eq!(names(&list), [1, 2, 3, 4]);
    assert_eq!(list.view().waiting.len(), 1);
    // A waiting device comes off like any other.
    list.put(a.removes(&root, &e, &[]));
    assert!(list.view().waiting.is_empty() && list.view().removed.len() == 1);
}

#[test]
fn only_the_recovery_key_starts_a_list_again() {
    let (list, a, b, c, key) = three();
    let (theirs, new) = (RecoveryKey::from_bytes([9; 16]), RecoveryKey::from_bytes([2; 16]));
    // The thief with a recovery key of its own, then with the owner's name on it.
    let mut taken = list.clone();
    restarts(&mut taken, &theirs, &theirs, &b, &[]);
    assert!(list.clone().merge(&taken.encode()).is_err());
    let mut taken = list.clone();
    restarts(&mut taken, &theirs, &new, &b, &[]);
    assert!(list.clone().merge(&taken.encode()).is_err());
    // The owner, from the PC, whatever the thief did before: everybody struck, a full list, and more to come.
    let root = list.root().id;
    let mut struck = list.clone();
    let keep = all_of(&list, &a.id);
    offer(&mut struck, &[b.signs(&root, 3, Fields::Remove { by: b.id, member: a.id, keep }), b.removes(&root, &c, &[])]).unwrap();
    assert_eq!(names(&struck), [2]);
    let mut clean = struck.clone();
    restarts(&mut clean, &key, &new, &c, &[&a]);
    for mut copy in [list.clone(), struck] {
        copy.merge(&clean.encode()).unwrap();
        assert_eq!(names(&copy), [1, 3]);
        assert_eq!(copy.view().recovery, Some(recovery::public(&new.keys())));
        // Neither the old key nor anything signed for the old list does anything now.
        offer(&mut copy, &[b.removes(&root, &c, &[]), b.adds(&root, &b, false)]).unwrap();
        assert_eq!(names(&copy), [1, 3]);
        let mut twice = copy.clone();
        restarts(&mut twice, &key, &key, &b, &[]);
        assert!(copy.merge(&twice.encode()).is_err());
    }
    // A device that missed the first of two new starts takes the second.
    let mut later = clean.clone();
    restarts(&mut later, &new, &theirs, &c, &[]);
    let mut away = list.clone();
    away.merge(&later.encode()).unwrap();
    assert_eq!(names(&away), [3]);
    // And one that is ahead does not go back.
    assert_eq!(away.merge(&clean.encode()), Ok(Relation::Behind));
    assert_eq!(names(&away), [3]);
}

/// Whoever is on the list can read the recovery key's public half. It cannot make a list that seems to be its owner's.
#[test]
fn a_list_in_the_name_of_a_recovery_key_needs_that_key() {
    let (list, _, b, _, key) = three();
    let public = list.view().recovery.unwrap();
    let start = Entry::new(&[0; 32], 1, Fields::Start { device: b.device.clone(), recovery: Some(public), random: [0; 16] }, |d| b.identity.sign(d));
    let other = RecoveryKey::from_bytes([9; 16]);
    for by in [&other, &key] {
        let planted = List::start(start.clone().cosigned(|d| by.keys().sign.sign(d).as_ref().to_vec()));
        assert_eq!(List::anchor(&planted.encode()).is_ok(), std::ptr::eq(by, &key));
    }
    assert_eq!(List::anchor(&List::start(start).encode()).err(), Some(Fault::Invalid));
}

#[test]
fn a_list_that_starts_elsewhere_is_refused_whole() {
    let (mut list, ..) = three();
    let (other, ..) = three();
    assert_eq!(list.merge(&other.encode()), Err(Fault::OtherList));
    // The same with this list's name on it.
    let mut blob = other.encode();
    blob[..32].copy_from_slice(&list.first);
    let before = list.view();
    assert_eq!(list.merge(&blob), Err(Fault::Conflict));
    assert_eq!(list.view(), before);
    assert!(List::anchor(&blob).is_err());
}

/// The same bytes twice, a byte changed, a piece missing: nothing of it harms the list that hears it.
#[test]
fn spoiled_bytes_never_spoil_a_list() {
    let (list, a, b, _, _) = three();
    let root = list.root().id;
    let twice = [b.adds(&root, &Who::new(7, Platform::Linux), false)];
    let mut copy = list.clone();
    offer(&mut copy, &[twice.clone(), twice].concat()).unwrap();
    assert_eq!(copy.len(), 3);
    copy.put(a.removes(&root, &b, &[]));
    assert_eq!(names(&List::load(&copy.encode()).unwrap()), [1, 3]);
    assert_eq!(names(&List::anchor(&copy.encode()).unwrap()), [1, 3]);
    let good = list.encode();
    let before = list.view();
    for i in (32..good.len()).step_by(7) {
        let mut blob = good.clone();
        blob[i] ^= 1;
        let _ = copy.clone().merge(&blob);
        let mut hears = list.clone();
        let _ = hears.merge(&blob);
        assert_eq!(hears.view(), before, "byte {i}");
        assert!(List::anchor(&blob).map_or(true, |l| l.len() < 2), "byte {i}");
    }
    for cut in [0, 31, 32, 33, good.len() - 1] {
        assert!(List::anchor(&good[..cut]).is_err());
    }
    for at in [34, 35] {
        let mut newer = good.clone();
        newer[at] = 99;
        assert_eq!(list::read(&newer).unwrap_err(), Fault::Newer);
        assert_eq!(list.clone().merge(&newer), Err(Fault::Newer));
    }
}

/// A listed device does its worst for size. The list can still be read, and one removal ends it.
#[test]
fn a_flood_leaves_a_list_that_works_and_one_removal_ends_it() {
    let (mut list, a, b, c, _) = three();
    let root = list.root().id;
    let mut fakes: Vec<Who> = vec![];
    let base = Who::new(100, Platform::Linux);
    for n in 0..160u8 {
        let mut w = Who { identity: base.identity.copy(), device: base.device.clone(), id: [0; 32] };
        w.device.id = [100 + n / 2; 16];
        w.device.seal = [n; 32];
        w.id = w.device.member();
        fakes.push(w);
    }
    let mut dice = Dice(4);
    let adds: Vec<Entry> = fakes.iter().map(|f| b.adds(&root, f, false)).collect();
    let ids: Vec<Id> = adds.iter().map(|e| e.id).collect();
    let mut flood: Vec<Entry> = vec![];
    for _ in 0..600 {
        let (x, y) = (&fakes[dice.under(fakes.len())], &fakes[dice.under(fakes.len())]);
        let keep = dice.some(&ids, 12);
        flood.push(match dice.under(4) {
            0 => x.adds(&root, y, dice.one_in(2)),
            1 => x.signs(&root, 0, Fields::Check { by: x.id, member: y.id }),
            _ => x.signs(&root, 0, Fields::Remove { by: x.id, member: y.id, keep: keep.into_iter().take(MAX_KEEP).collect() }),
        });
    }
    let began = std::time::Instant::now();
    let mut most = 0;
    for part in flood.chunks(150) {
        // Each time with everything that shows who signed it.
        offer(&mut list, &[&adds, part].concat()).unwrap();
        most = most.max(list.encode().len());
        assert!(on(&list).contains(&a.id) && on(&list).contains(&c.id));
    }
    println!("{} entries, {most} bytes at most, after {:?}", list.len(), began.elapsed());
    assert!(most > 40_000 && most <= MAX_LIST + 1_000);
    assert_eq!(List::load(&list.encode()).unwrap().view(), list.view());
    let mut other = List::anchor(&list.encode()).unwrap();
    list.put(a.removes(&root, &b, &[]));
    assert_eq!(names(&list), [1, 3]);
    assert!(list.encode().len() < 20_000, "{}", list.encode().len());
    other.merge(&list.encode()).unwrap();
    assert_eq!(names(&other), [1, 3]);
    assert!(list.room(Some(&a.id)).is_ok());
    // Offered all of it again, nothing of it stays.
    let small = list.encode().len();
    offer(&mut list, &[&adds, &flood[..200]].concat()).unwrap();
    assert_eq!(names(&list), [1, 3]);
    assert!(list.encode().len() <= small + 200, "{} then {}", small, list.encode().len());
}

/// The thief fills the list first, so that nothing more would go in. The removal still does.
#[test]
fn a_full_list_still_takes_a_removal() {
    let (mut list, a, b, c, _) = three();
    let root = list.root().id;
    let base = Identity::new(100);
    let flood: Vec<Entry> = (0..60u8)
        .map(|n| {
            let mut device = base.device(Platform::Linux);
            device.id = [100 + n; 16];
            b.signs(&root, 0, Fields::Add { by: Some(b.id), device, check: false })
        })
        .collect();
    for part in flood.chunks(15) {
        offer(&mut list, part).unwrap();
    }
    assert_eq!(list.room(Some(&a.id)), Err(Fault::TooMany));
    // On a copy that has heard it from elsewhere, where the removal comes with everything else.
    let mut theirs = List::anchor(&list.encode()).unwrap();
    theirs.put(c.removes(&root, &b, &[]));
    list.merge(&theirs.encode()).unwrap();
    assert_eq!(names(&list), [1, 3]);
}

/// Who is off hears that it is, and nothing about who came later.
#[test]
fn the_notice_for_a_removed_device_says_only_who_is_off() {
    let (mut list, a, b, _, _) = three();
    let root = list.root().id;
    let mut theirs = list.clone();
    list.put(a.removes(&root, &b, &[]));
    list.put(a.adds(&root, &Who::new(7, Platform::Windows), false));
    let notice = list.notice(None);
    assert!(!notice.windows(8).any(|w| w == b"Device 7"));
    theirs.merge(&notice).unwrap();
    assert!(!on(&theirs).contains(&b.id));
}

/// A thief's computer brought a device that still waits for its check. It may stay, and only a listed computer lets it in.
#[test]
fn a_waiting_device_is_not_let_in_by_the_removed_one() {
    let (mut list, a, _, c, _) = three();
    let root = list.root().id;
    let d = Who::new(4, Platform::Android);
    let brings = c.adds(&root, &d, true);
    list.put(brings.clone());
    list.put(a.removes(&root, &c, &[&brings]));
    offer(&mut list, &[c.signs(&root, 0, Fields::Check { by: c.id, member: d.id }), c.adds(&root, &d, false)]).unwrap();
    assert_eq!((names(&list), list.view().waiting.len()), (vec![1, 2], 1));
    list.put(a.signs(&root, 0, Fields::Check { by: a.id, member: d.id }));
    assert_eq!(names(&list), [1, 2, 4]);
}

/// What shows who signed a removal is kept whole, also when a part of it is there for another reason: here the phone's add of
/// the tablet, which stays, while the add that made the phone's word count does not.
#[test]
fn a_tidied_list_is_tidy() {
    let (a, b, c, d, e) = (Who::new(1, Platform::Macos), Who::new(2, Platform::Linux), Who::new(3, Platform::Linux), Who::new(4, Platform::Android), Who::new(5, Platform::Ios));
    let mut list = a.starts(None);
    let root = list.root().id;
    // B stands on A directly and on C; D on B's word with A's check, and on C.
    let (cc, bc) = (a.adds(&root, &c, false), c.adds(&root, &b, false));
    let direct = c.adds(&root, &d, false);
    offer(&mut list, &[a.adds(&root, &b, false), cc.clone(), bc, b.adds(&root, &d, true), a.signs(&root, 0, Fields::Check { by: a.id, member: d.id }), direct, d.adds(&root, &e, false)]).unwrap();
    offer(&mut list, &[d.removes(&root, &a, &[&cc]), d.removes(&root, &e, &[])]).unwrap();
    let again = List::anchor(&list.encode()).unwrap();
    assert_eq!((again.encode(), again.view()), (list.encode(), list.view()));
    assert_eq!(names(&list), [2, 3, 4]);
}

//! Who is on the list (docs/protocol.md "Who is listed"). The promises it keeps are there too, and
//! `hostile.rs` checks them on random hostile histories.
//!
//! A list is a **set** of signed entries under one root. Nothing depends on the order they came in, on a clock, or on what
//! a signer says it knew, because a stolen device says what suits it. [List::evaluate] reads the set:
//!
//! 1. **Ever**: the devices that a chain of adds leads to from the root, removals not looked at. What any of them removes is
//!    removed, for good. So a removal can never be argued away, not even by removing whoever signed it.
//! 2. **Placed**: the same, but nothing a removed device signed leads on, unless every removal of it names that very entry.
//! 3. **Members** are placed and not removed.
//!
//! More entries by a removed device, or by anybody only it brought, can therefore only take devices off. They never put one on.
//! What does not matter to the answer is dropped again ([List::settle]), so a device cannot fill the list for others either.

use super::entry::{hash, Device, Entry, Fields, Id, Platform, Reader, RecoveryKeys};
use super::{Fault, FULL_LIST, MAX_DEVICES, MAX_LIST};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// How long a chain of adds may be. An honest one grows by one when a device added by the newest one replaces the oldest.
const MAX_DEPTH: usize = 8;
/// Devices with a place, the removed ones included. A new list with the recovery key starts from nothing again.
const MAX_PLACES: usize = 48;
/// Removals of devices without a place that are kept, for each device that signed them, and for all those together that a
/// device brought and that have no place themselves any more.
const MAX_LOOSE: usize = 16;
const MAX_LOOSE_FALLEN: usize = 4;
/// How many different `keep`s the removals of one device can have before nothing of it stays.
const MAX_KEEPS: usize = 2;
/// Roots kept, for a device that missed some.
const MAX_ROOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// The first device of this root.
    Start,
    Account,
    Tailscale,
    Recovery,
}

/// A listed or waiting device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub device: Device,
    /// Its membership ([Device::member]).
    pub id: Id,
    pub at: u64,
    pub via: Via,
    /// The membership that added it. None for the first device and for the recovery key.
    pub by: Option<Id>,
}

/// What the list says now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// By device ID.
    pub members: Vec<Member>,
    /// Added over Tailscale and not checked yet. Not listed.
    pub waiting: Vec<Member>,
    /// Taken off, with their memberships.
    pub removed: Vec<(Id, Device)>,
    /// Those of them that nobody but themselves took off.
    pub left: Vec<Id>,
    pub recovery: Option<RecoveryKeys>,
    pub root: Id,
    /// Stands for the root and everybody taken off: a box key is good for exactly one of these.
    pub out: Id,
    /// The latest `at`, for showing.
    pub last_change: u64,
}

impl View {
    pub fn member(&self, id: &Id) -> Option<&Member> {
        self.members.iter().find(|m| m.id == *id)
    }

    /// The membership of the device with this ID and identity key, whichever time it joined.
    pub fn device(&self, id: &[u8; 16], key: &[u8; 65]) -> Option<&Member> {
        self.members.iter().find(|m| m.device.is(id, key))
    }
}

/// What another copy was, next to this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Same,
    Ahead,
    Behind,
    Both,
}

impl Relation {
    pub fn as_str(self) -> &'static str {
        match self {
            Relation::Same => "same",
            Relation::Ahead => "ahead",
            Relation::Behind => "behind",
            Relation::Both => "both",
        }
    }
}

type Set = BTreeMap<Id, Entry>;

#[derive(Clone, Debug)]
pub struct List {
    /// The ID of its first root ever, which names it. Kept when it is started again.
    pub first: Id,
    /// The present root last, the ones before it as far back as they are kept.
    roots: Vec<Entry>,
    entries: Set,
}

/// The rules' reading of a set. Devices by membership.
struct Read<'a> {
    devices: HashMap<Id, &'a Entry>,
    /// Steps from the root, and the add (and check) of the shortest way there.
    ever: HashMap<Id, (usize, Vec<Id>)>,
    /// Who is removed, by which entries.
    gone: HashMap<Id, Vec<&'a Entry>>,
    placed: HashSet<Id>,
    waiting: HashSet<Id>,
    /// The adds and checks that give those places.
    good: BTreeSet<Id>,
    /// Removals of devices that have no place just now. Kept, so that such a device does not come back with an add nobody
    /// here has heard of yet.
    loose: BTreeSet<Id>,
}

impl Read<'_> {
    fn has_place(&self, id: &Id) -> bool {
        self.placed.contains(id) || self.waiting.contains(id)
    }

    fn places(&self) -> usize {
        self.placed.len() + self.waiting.len()
    }
}

fn device_of(e: &Entry) -> &Device {
    e.fields.device().expect("brings a device")
}

fn brought(e: &Entry) -> Id {
    e.brings.expect("brings a device")
}

/// Reads a list's bytes without judging them: its ID, its roots and its entries, each once.
pub fn read(blob: &[u8]) -> Result<(Id, Vec<Entry>, Vec<Entry>), Fault> {
    read_after(blob, &[])
}

/// The same, by one that has checked `known` before.
fn read_after(blob: &[u8], known: &[Entry]) -> Result<(Id, Vec<Entry>, Vec<Entry>), Fault> {
    if blob.len() > 32 + 2 * MAX_LIST {
        return Err(Fault::Invalid);
    }
    let mut r = Reader(blob);
    let first = r.array()?;
    let (mut roots, mut entries): (Vec<Entry>, Set) = (vec![], Set::new());
    while !r.0.is_empty() {
        let e = Entry::read(&mut r, &roots.last().map(|z| z.id).unwrap_or_default())?;
        if e.fields.root() {
            // The roots come first, each naming the one before.
            if !entries.is_empty() || roots.len() >= MAX_ROOTS || roots.last().is_some_and(|z| !matches!(&e.fields, Fields::Reset { before, .. } if *before == z.id)) {
                return Err(Fault::Invalid);
            }
            roots.push(e);
        } else {
            entries.insert(e.id, e);
        }
    }
    // Each later root by the recovery key of the one before it.
    let new = |z: &Entry| !known.contains(z);
    let follow = roots.windows(2).all(|w| !(new(&w[0]) || new(&w[1])) || w[0].fields.recovery().is_some_and(|k| w[1].signed_by_recovery(&[0; 32], &k.sign)));
    if roots.is_empty() || !follow || !roots.iter().all(|z| !new(z) || z.stands()) {
        return Err(Fault::Invalid);
    }
    Ok((first, roots, entries.into_values().collect()))
}

/// Of removals that say the same, the one with the lowest ID.
fn trim(set: &mut Set) {
    let mut seen: HashSet<(Id, Id, Vec<Id>)> = HashSet::new();
    set.retain(|_, e| match &e.fields {
        Fields::Remove { by, member, keep } => seen.insert((*by, *member, keep.clone())),
        _ => true,
    });
}

/// Everybody a round of adds leads to. `leads(by, entry)`: whether that entry of `by` counts.
fn reach(root: Id, set: &Set, rounds: usize, checks: &HashMap<Id, Vec<(Id, Id)>>, leads: &dyn Fn(&Id, &Id) -> bool) -> HashMap<Id, (usize, Vec<Id>)> {
    let mut found: HashMap<Id, (usize, Vec<Id>)> = HashMap::from([(root, (0, vec![]))]);
    let adds: Vec<(Id, Option<Id>, Id, bool)> = set
        .values()
        .filter_map(|e| match &e.fields {
            Fields::Add { by, check, .. } => Some((e.id, *by, brought(e), *check)),
            _ => None,
        })
        .collect();
    for round in 1..=rounds {
        let mut next: BTreeMap<Id, Vec<Id>> = BTreeMap::new();
        for (id, by, to, check) in &adds {
            if found.contains_key(to) || next.contains_key(to) || !by.is_none_or(|by| found.contains_key(&by) && leads(&by, id)) {
                continue;
            }
            if !check {
                next.insert(*to, vec![*id]);
            } else if let Some((c, _)) = checks.get(to).into_iter().flatten().find(|(c, by)| found.contains_key(by) && leads(by, c)) {
                next.insert(*to, vec![*id, *c]);
            }
        }
        if next.is_empty() {
            break;
        }
        found.extend(next.into_iter().map(|(to, why)| (to, (round, why))));
    }
    found
}

impl List {
    pub fn start(root: Entry) -> List {
        List { first: root.id, roots: vec![root], entries: Set::new() }
    }

    /// A list this device has no earlier copy of. Its root cannot be checked against anything but its own recovery key, so the
    /// caller must have the bytes from someone it trusts for that: the device whose code a person compared, or a box the
    /// recovery key opened and a root it signed.
    pub fn anchor(blob: &[u8]) -> Result<List, Fault> {
        let (first, roots, entries) = read(blob)?;
        let root = roots.last().expect("one").clone();
        let ok = match &root.fields {
            // A first root signs for itself. Of a later one, its own recovery key's word is all there is to see.
            Fields::Start { device, .. } => root.id == first && root.signed_by_device(&[0; 32], &device.key),
            _ => true,
        };
        if !ok {
            return Err(Fault::Invalid);
        }
        let mut list = List { first, roots, entries: Set::new() };
        list.take(entries)?;
        Ok(list)
    }

    /// This device's own stored list. It was checked when it came, so it is only read: no limit and no rule can shut a
    /// device out of what it already has.
    pub fn load(blob: &[u8]) -> Result<List, Fault> {
        let mut r = Reader(blob);
        let first = r.array()?;
        let (mut roots, mut entries): (Vec<Entry>, Set) = (vec![], Set::new());
        while !r.0.is_empty() {
            let e = Entry::read(&mut r, &roots.last().map(|z| z.id).unwrap_or_default())?;
            if e.fields.root() { roots.push(e) } else { drop(entries.insert(e.id, e)) }
        }
        if roots.is_empty() { Err(Fault::Invalid) } else { Ok(List { first, roots, entries }) }
    }

    /// Takes what `blob` has and this list has not.
    pub fn merge(&mut self, blob: &[u8]) -> Result<Relation, Fault> {
        let (first, roots, entries) = read_after(blob, &self.roots)?;
        if first != self.first {
            return Err(Fault::OtherList);
        }
        let mine = self.root().id;
        let before = self.ids();
        let theirs: HashSet<Id> = roots.last().map(|z| z.id).into_iter().chain(entries.iter().map(|e| e.id)).collect();
        if roots.last().is_some_and(|z| z.id == mine) {
            self.take(entries)?;
        } else if let Some(i) = roots.iter().position(|z| matches!(&z.fields, Fields::Reset { before, .. } if *before == mine)) {
            // Started again with the recovery key, once or more. Only that key is asked, and nothing in here is.
            if !self.root().fields.recovery().is_some_and(|k| roots[i].signed_by_recovery(&[0; 32], &k.sign)) {
                return Err(Fault::OtherList);
            }
            (self.roots, self.entries) = (roots, Set::new());
            self.take(entries)?;
        } else if !self.roots.iter().any(|z| roots.last().is_some_and(|t| t.id == z.id)) {
            // Two lists begun from the same one with one recovery key. The one that is here stays.
            return Err(Fault::Conflict);
        }
        let after = self.ids();
        Ok(match (after != before, after.iter().any(|id| !theirs.contains(id))) {
            (false, false) => Relation::Same,
            (true, false) => Relation::Ahead,
            (false, true) => Relation::Behind,
            (true, true) => Relation::Both,
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        self.encoded(self.entries.values())
    }

    fn encoded<'a>(&'a self, entries: impl Iterator<Item = &'a Entry>) -> Vec<u8> {
        let mut out = self.first.to_vec();
        self.roots.iter().chain(entries).for_each(|e| e.encode(&mut out));
        out
    }

    /// For a device that is off the list: what shows that `cause` is, the device itself or the one that brought it. Nothing
    /// about anybody else, but for whoever signed that. Without `cause`: everybody who is off.
    pub fn notice(&self, cause: Option<&Id>) -> Vec<u8> {
        let read = self.evaluate(&self.entries);
        let mut show = BTreeSet::new();
        for (member, removals) in read.gone.iter().filter(|(member, _)| cause.is_none_or(|c| c == *member)) {
            for removal in removals {
                show.insert(removal.id);
                if let Fields::Remove { by, .. } = &removal.fields {
                    self.way(&read, by, &mut show);
                }
            }
            self.way(&read, member, &mut show);
        }
        self.encoded(show.iter().map(|id| &self.entries[id]))
    }

    /// The same for two lists exactly when they have the same entries.
    pub fn digest(&self) -> Id {
        let ids = self.ids();
        hash(b"bridgey-account-state-v1\0", &ids.iter().map(|id| &id[..]).collect::<Vec<_>>())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn root(&self) -> &Entry {
        self.roots.last().expect("never empty")
    }

    pub fn view(&self) -> View {
        let read = self.evaluate(&self.entries);
        let member = |id: &Id| self.shown(&read, id, true);
        let sorted = |ids: Vec<&Id>| {
            let mut out: Vec<Member> = ids.into_iter().map(member).collect();
            out.sort_by_key(|m| (m.device.id, m.id));
            out
        };
        let loose = read.loose.iter().filter_map(|e| match &self.entries[e].fields {
            Fields::Remove { member, .. } => Some(member),
            _ => None,
        });
        let off: BTreeSet<&Id> = read.gone.keys().filter(|id| read.has_place(id)).chain(loose).collect();
        let removed: Vec<(Id, Device)> = off.into_iter().map(|id| (*id, device_of(read.devices[id]).clone())).collect();
        let by_itself = |e: &&Entry| matches!(&e.fields, Fields::Remove { by, member, .. } if by == member);
        let left = removed.iter().map(|(id, _)| *id).filter(|id| read.gone[id].iter().all(by_itself)).collect();
        let root = self.root();
        let out: Vec<&[u8]> = std::iter::once(&root.id[..]).chain(removed.iter().map(|(id, _)| &id[..])).collect();
        View {
            members: sorted(read.placed.iter().filter(|id| !read.gone.contains_key(*id)).collect()),
            waiting: sorted(read.waiting.iter().filter(|id| !read.gone.contains_key(*id)).collect()),
            recovery: root.fields.recovery().copied(),
            root: root.id,
            out: hash(b"bridgey-account-out-v1\0", &out),
            last_change: self.entries.values().map(|e| e.at).chain([root.at]).max().unwrap_or(0),
            removed,
            left,
        }
    }

    /// A device of this list, also one that is off: what an `add` says of it, and who signed that. The first device is what it
    /// says itself. Of several adds the one by the device nearest to the first counts here, so that nobody further out speaks
    /// over it. `good`: only of those that give a place.
    fn shown(&self, read: &Read, id: &Id, good: bool) -> Member {
        let near = |a: &&Entry| match &a.fields {
            Fields::Add { by: Some(by), .. } => read.ever.get(by).map_or(usize::MAX, |(steps, _)| *steps),
            _ => 0,
        };
        let adds = self.entries.values().filter(|a| a.brings == Some(*id) && (!good || read.good.contains(&a.id)));
        let add = if *id == brought(self.root()) { self.root() } else { adds.min_by_key(|a| (near(a), a.id)).unwrap_or(read.devices[id]) };
        let (via, by) = match &add.fields {
            Fields::Add { by: None, .. } => (Via::Recovery, None),
            Fields::Add { by, check, .. } => (if *check { Via::Tailscale } else { Via::Account }, *by),
            _ => (Via::Start, None),
        };
        Member { device: device_of(add).clone(), id: *id, at: add.at, via, by }
    }

    /// The same for one that is not on the list now.
    pub fn about(&self, id: &Id) -> Option<Member> {
        let read = self.evaluate(&self.entries);
        read.devices.contains_key(id).then(|| self.shown(&read, id, false))
    }

    /// Who would fall with a device if only `keep` of what it added stayed.
    pub fn falls_with(&self, member: &Id, keep: Vec<Id>) -> Vec<Member> {
        let now = self.view();
        let mut without = self.clone();
        // Unsigned and never kept: only to see.
        let e = Entry::new(&now.root, 0, Fields::Remove { by: brought(self.root()), member: *member, keep }, |_| vec![0]);
        without.entries.insert(e.id, e);
        let then = without.view();
        // One whose check goes with it is not listed any more either.
        let listed = now.members.iter().filter(|m| then.member(&m.id).is_none());
        let waiting = now.waiting.iter().filter(|m| !then.members.iter().chain(&then.waiting).any(|t| t.id == m.id));
        listed.chain(waiting).filter(|m| m.id != *member).cloned().collect()
    }

    /// What `member` signed that gives somebody a place, with the device it is about: what a removal of it can keep.
    pub fn signed_by(&self, member: &Id) -> Vec<(Id, Id)> {
        let read = self.evaluate(&self.entries);
        let about = |id: &Id| match &self.entries[id].fields {
            Fields::Add { by: Some(by), .. } if by == member => Some((*id, brought(&self.entries[id]))),
            Fields::Check { by, member: to } if by == member => Some((*id, *to)),
            _ => None,
        };
        read.good.iter().filter_map(about).filter(|(_, to)| to != member).collect()
    }

    /// Whether adding one more would leave this list with room to work.
    pub fn room(&self, by: Option<&Id>) -> Result<(), Fault> {
        let read = self.evaluate(&self.entries);
        let v = self.view();
        if v.members.len() + v.waiting.len() >= MAX_DEVICES {
            return Err(Fault::TooMany);
        }
        let deep = by.is_some_and(|by| read.ever.get(by).is_none_or(|(steps, _)| *steps >= MAX_DEPTH));
        if deep || self.size() >= FULL_LIST || read.places() + 4 > MAX_PLACES {
            return Err(Fault::Full);
        }
        Ok(())
    }

    /// Short names of the entries, to see later that a copy has lost some.
    pub fn marks(&self) -> BTreeSet<String> {
        self.ids().iter().map(|id| crate::b64::url_encode(&id[..6])).collect()
    }

    /// Adds an entry this device just signed.
    pub fn put(&mut self, entry: Entry) {
        self.entries.insert(entry.id, entry);
        self.settle();
    }

    /// Starts again from this list with a root its recovery key signed. Asks nothing of the old entries.
    pub fn restart(&mut self, root: Entry) {
        self.roots.push(root);
        if self.roots.len() > MAX_ROOTS {
            self.roots.remove(0);
        }
        self.entries.clear();
    }

    // The rest is private.

    fn ids(&self) -> BTreeSet<Id> {
        self.entries.keys().copied().chain([self.root().id]).collect()
    }

    fn size(&self) -> usize {
        self.entries.values().map(Entry::encoded_len).sum()
    }

    /// Checks signatures and takes the entries. A bad one is left out by itself.
    fn take(&mut self, entries: Vec<Entry>) -> Result<(), Fault> {
        let root = self.root().id;
        let recovery = self.root().fields.recovery().copied();
        // A membership is a hash of the device's keys, so whoever names a device cannot give it another key.
        let mut keys: HashMap<Id, [u8; 65]> = HashMap::from([(brought(self.root()), device_of(self.root()).key)]);
        for e in self.entries.values().chain(&entries) {
            if let Fields::Add { device, .. } = &e.fields {
                keys.insert(brought(e), device.key);
            }
        }
        let by_device = |e: &Entry, by: &Id| keys.get(by).is_some_and(|k| e.signed_by_device(&root, k));
        let fresh: Vec<Entry> = entries
            .into_iter()
            .filter(|e| !self.entries.contains_key(&e.id))
            .filter(|e| match &e.fields {
                Fields::Add { by: None, .. } => recovery.is_some_and(|k| e.signed_by_recovery(&root, &k.sign)),
                Fields::Add { by: Some(by), .. } | Fields::Remove { by, .. } | Fields::Check { by, .. } => by_device(e, by),
                _ => false,
            })
            .collect();
        if fresh.is_empty() {
            return Ok(());
        }
        let mut all = List { first: self.first, roots: self.roots.clone(), entries: self.entries.clone() };
        all.entries.extend(fresh.iter().map(|e| (e.id, e.clone())));
        trim(&mut all.entries);
        let here = self.evaluate(&self.entries);
        let read = all.evaluate(&all.entries);
        if read.places() > MAX_PLACES || all.size() > MAX_LIST {
            // Somebody still listed is filling it. What takes devices off always gets in, with what shows who signed it.
            // Past the last limit, only what takes off devices that have a place here.
            let removals = |any: bool| {
                let mut only = BTreeSet::new();
                for e in all.entries.values() {
                    if let Fields::Remove { by, member, .. } = &e.fields {
                        if any || here.has_place(member) {
                            only.insert(e.id);
                            all.way(&read, by, &mut only);
                            all.way(&read, member, &mut only);
                        }
                    }
                }
                let mut less = all.clone();
                less.entries.retain(|id, _| self.entries.contains_key(id) || only.contains(id));
                less.settle();
                less
            };
            let less = removals(true);
            let less = if less.size() > MAX_LIST { removals(false) } else { less };
            self.entries = less.entries;
            return Ok(());
        }
        all.settle();
        self.entries = all.entries;
        Ok(())
    }

    fn evaluate<'a>(&'a self, set: &'a Set) -> Read<'a> {
        let root = brought(self.root());
        let mut devices: HashMap<Id, &Entry> = HashMap::from([(root, self.root())]);
        for e in set.values() {
            if let Fields::Add { .. } = &e.fields {
                devices.entry(brought(e)).or_insert(e);
            }
        }
        // Only a computer can ask its Tailscale, and none for itself.
        let mut checks: HashMap<Id, Vec<(Id, Id)>> = HashMap::new();
        for e in set.values() {
            if let Fields::Check { by, member } = &e.fields {
                if by != member && devices.get(by).is_some_and(|e| device_of(e).platform.computer()) {
                    checks.entry(*member).or_default().push((e.id, *by));
                }
            }
        }
        let ever = reach(root, set, MAX_DEPTH, &checks, &|_, _| true);
        // Known to the list: somebody on it added it, checked or not.
        let mut known: HashSet<Id> = ever.keys().copied().collect();
        for e in set.values() {
            if let Fields::Add { by, .. } = &e.fields {
                if by.is_none_or(|by| ever.contains_key(&by)) {
                    known.insert(brought(e));
                }
            }
        }
        let mut gone: HashMap<Id, Vec<&Entry>> = HashMap::new();
        for e in set.values() {
            if let Fields::Remove { by, member, .. } = &e.fields {
                if ever.contains_key(by) && known.contains(member) {
                    gone.entry(*member).or_default().push(e);
                }
            }
        }
        // What stays of a removed device: what every removal of it names. Many that differ are nobody's doing but a thief's.
        let keeps: HashMap<Id, Option<HashSet<Id>>> = gone
            .iter()
            .map(|(id, all)| {
                let each: HashSet<&Vec<Id>> = all.iter().filter_map(|e| if let Fields::Remove { keep, .. } = &e.fields { Some(keep) } else { None }).collect();
                let first = all.first().and_then(|e| if let Fields::Remove { keep, .. } = &e.fields { Some(keep) } else { None });
                let stay = (each.len() <= MAX_KEEPS).then(|| first.into_iter().flatten().filter(|e| each.iter().all(|k| k.binary_search(e).is_ok())).copied().collect());
                (*id, stay)
            })
            .collect();
        let stays = |by: &Id, entry: &Id| keeps.get(by).is_none_or(|k| k.as_ref().is_some_and(|k| k.contains(entry)));
        let mut placed: HashSet<Id> = reach(root, set, set.len() + 1, &checks, &stays).into_keys().collect();
        placed.retain(|id| ever.contains_key(id));
        let mut good = BTreeSet::new();
        let mut waiting = HashSet::new();
        for e in set.values() {
            match &e.fields {
                Fields::Add { by, .. } => {
                    let to = brought(e);
                    if by.is_none_or(|by| placed.contains(&by) && stays(&by, &e.id)) {
                        good.insert(e.id);
                        if !placed.contains(&to) {
                            waiting.insert(to);
                        }
                    }
                }
                Fields::Check { by, member } if placed.contains(by) && stays(by, &e.id) && checks.get(member).is_some_and(|c| c.iter().any(|(id, _)| *id == e.id)) => {
                    good.insert(e.id);
                }
                _ => {}
            }
        }
        // Of entries that say the same, the first. A check for nobody who is here says nothing.
        let mut seen: HashSet<(u8, Option<Id>, Id)> = HashSet::new();
        good.retain(|id| match &set[id].fields {
            Fields::Add { by, check, .. } => seen.insert((u8::from(*check), *by, brought(&set[id]))),
            Fields::Check { by, member } => seen.insert((2, Some(*by), *member)),
            _ => false,
        });
        good.retain(|id| !matches!(&set[id].fields, Fields::Check { member, .. } if !placed.contains(member) && !waiting.contains(member)));
        // Whose word it is: the signer's, or that of the nearest device with a place that leads to the signer.
        let answers = |by: &Id| {
            let mut at = *by;
            while !placed.contains(&at) {
                match ever.get(&at).and_then(|(_, why)| why.first()).map(|add| &set[add].fields) {
                    Some(Fields::Add { by: Some(by), .. }) => at = *by,
                    _ => return (root, false),
                }
            }
            (at, at == *by)
        };
        let mut loose = BTreeSet::new();
        let mut signed: HashMap<(Id, bool), HashSet<Id>> = HashMap::new();
        for e in set.values() {
            if let Fields::Remove { by, member, .. } = &e.fields {
                if ever.contains_key(by) && gone.contains_key(member) && !placed.contains(member) && !waiting.contains(member) {
                    let who = answers(by);
                    let theirs = signed.entry(who).or_default();
                    if theirs.len() < if who.1 { MAX_LOOSE } else { MAX_LOOSE_FALLEN } && theirs.insert(*member) {
                        loose.insert(e.id);
                    }
                }
            }
        }
        Read { devices, ever, gone, placed, waiting, good, loose }
    }

    /// The entries that show a device was ever on the list: all of them, whatever `into` has already for another reason.
    fn way(&self, read: &Read, member: &Id, into: &mut BTreeSet<Id>) {
        let (mut next, mut seen) = (vec![*member], HashSet::new());
        while let Some(member) = next.pop() {
            if !seen.insert(member) {
                continue;
            }
            // Known but never checked: its add shows it.
            let added = || self.entries.values().find(|e| matches!(&e.fields, Fields::Add { by, .. } if brought(e) == member && by.is_none_or(|by| read.ever.contains_key(&by))));
            let why = read.ever.get(&member).map(|(_, why)| why.clone()).unwrap_or_else(|| added().map(|e| e.id).into_iter().collect());
            for id in why {
                into.insert(id);
                if let Fields::Add { by: Some(by), .. } | Fields::Check { by, .. } = &self.entries[&id].fields {
                    next.push(*by);
                }
            }
        }
    }

    /// Drops what no longer matters: what a removed device added and nobody kept, and removals that say nothing more than
    /// another. The answer stays the same.
    fn settle(&mut self) {
        trim(&mut self.entries);
        let read = self.evaluate(&self.entries);
        let mut stay: BTreeSet<Id> = read.good.union(&read.loose).copied().collect();
        for (member, removals) in &read.gone {
            if !read.has_place(member) {
                continue;
            }
            // One for each `keep`, the easiest to show, and no more of them than it takes to say that nothing stays.
            let mut removals = removals.clone();
            removals.sort_by_key(|e| {
                let Fields::Remove { by, .. } = &e.fields else { unreachable!("a removal") };
                (!read.placed.contains(by), read.ever[by].0, e.id)
            });
            let mut keeps: HashSet<&Vec<Id>> = HashSet::new();
            for e in removals {
                let Fields::Remove { keep, .. } = &e.fields else { continue };
                if keeps.len() <= MAX_KEEPS && keeps.insert(keep) {
                    stay.insert(e.id);
                }
            }
        }
        for id in stay.clone() {
            if let Fields::Remove { by, member, .. } = &self.entries[&id].fields {
                self.way(&read, by, &mut stay);
                self.way(&read, member, &mut stay);
            }
        }
        self.entries.retain(|id, _| stay.contains(id));
    }
}

/// The platforms a name in an op or a message may be.
pub fn platform(text: &str) -> Result<Platform, Fault> {
    Platform::read(text).ok_or(Fault::Restricted)
}

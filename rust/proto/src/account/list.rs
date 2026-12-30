//! The signed list: which entries count, who is listed, and which box key and recovery key are in force
//! (docs/protocol.md "Who is listed").
//!
//! Two devices can change the list at once, so it is a set of entries and not a chain. Every entry names the newest ones its
//! signer had, and everything they lead back to is what the signer had **seen**. Two lists merge into their union, and
//! [List::evaluate] reads the same answer from the same set on every device, whatever order the entries came in.
//!
//! Three steps keep that free of circles. Whether an entry was *allowed* is worked out once, from what it had seen, so nothing
//! that comes later changes it. Removals act on that alone. Everything else then *counts* only if it rests on entries that
//! count, starting from the first one.

use super::entry::{Body, Device, Entry, Fields, Id, NewKey, Platform, Reader, RecoveryKeys, Signer, Via, MAX_PREV};
use super::{Fault, FULL_LIST, MAX_DEVICES, MAX_LIST};
use std::collections::HashSet;

/// A set of positions in the list. The smallest entry is over 130 bytes, so 256 hold any list of [MAX_LIST] bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Bits([u64; 4]);

const MAX_ENTRIES: usize = 256;

impl Bits {
    fn set(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }
    fn has(&self, i: usize) -> bool {
        self.0[i / 64] >> (i % 64) & 1 == 1
    }
    fn join(&mut self, other: &Bits) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a |= b;
        }
    }
}

#[derive(Clone, Debug)]
struct Node {
    entry: Entry,
    /// Everything the signer had seen.
    past: Bits,
    /// The entry its signer stands on: the one that listed the device, or that set the recovery key.
    stands_on: Option<usize>,
    /// The device that signed it, and the device it lists, as removals name them. Kept, because the rules ask often.
    signer: Option<Id>,
    lists: Option<Id>,
    /// It waits for another entry: an add over Tailscale for a computer's check, a recovery key made beside an older one
    /// for another device to settle it.
    pending: bool,
}

/// A listed or waiting device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub device: Device,
    /// The entry that put it on the list: what its own entries name as their signer.
    pub entry: Id,
    pub at: u64,
    pub via: Option<Via>,
    /// The device that signed the entry. None for the first device and for the recovery key.
    pub by: Option<Id>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recovery {
    /// The entry that set it: what an entry it signs names as its signer.
    pub entry: Id,
    pub keys: RecoveryKeys,
    /// The device that made it.
    pub by: Option<Id>,
    /// New: an older one still works beside it.
    pub unsettled: bool,
}

/// What the list says now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// By device ID, one for each device.
    pub members: Vec<Member>,
    /// Added over Tailscale and not checked yet. Not listed.
    pub waiting: Vec<Member>,
    /// Put on the list once and not there now.
    pub removed: Vec<Device>,
    /// Devices with one ID and different keys: listed by nobody until one is removed.
    pub clashing: Vec<Device>,
    /// Usually one. Two when two devices each made one at the same time.
    pub recovery: Vec<Recovery>,
    pub key: Option<NewKey>,
    /// False when a removal was not seen by whoever made the key: the removed device may hold it.
    pub key_clean: bool,
    /// Every entry that lists a device now, with that device. A device added twice at once has two.
    pub entries: Vec<(Id, Device)>,
    /// The latest `at`, for showing.
    pub last_change: u64,
}

impl View {
    /// The device an entry lists now. Once an entry is taken off it never lists anyone again.
    pub fn listed_by(&self, entry: &Id) -> Option<&Device> {
        self.entries.iter().find(|(id, _)| id == entry).map(|(_, d)| d)
    }

    pub fn member(&self, target: &Id) -> Option<&Member> {
        self.members.iter().find(|m| m.device.target() == *target)
    }
}

struct Counted {
    scope: Vec<usize>,
    counted: Bits,
    /// Positions of the entries that list a device now, and of those that wait.
    live: Vec<usize>,
    clash: Vec<usize>,
    waiting: Vec<usize>,
    recovery: Vec<usize>,
    unsettled: Vec<usize>,
    key: Option<usize>,
    key_clean: bool,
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

#[derive(Clone, Debug)]
pub struct List {
    /// The ID of its first entry ever, which names it. Kept when a clean list drops that entry.
    pub first: Id,
    nodes: Vec<Node>,
}

/// Reads a list's bytes without judging them: its ID and its entries.
pub fn read(blob: &[u8]) -> Result<(Id, Vec<Entry>), Fault> {
    if blob.len() > 32 + MAX_LIST {
        return Err(Fault::Invalid);
    }
    let mut r = Reader(blob);
    let first = r.array()?;
    let mut entries = Vec::new();
    while !r.0.is_empty() {
        entries.push(Entry::read(&mut r)?);
        if entries.len() > MAX_ENTRIES {
            return Err(Fault::Invalid);
        }
    }
    Ok((first, entries))
}

impl List {
    /// A new list with its first entry.
    pub fn start(entry: Entry) -> List {
        let mut list = List { first: entry.id, nodes: Vec::new() };
        list.push(entry, false);
        list
    }

    /// A list this device has no earlier copy of. Its first entry (or its clean start) cannot be checked against anything,
    /// so the caller must have the bytes from someone it trusts for that: the device whose code a person compared, or a
    /// box the recovery key opened. Everything after it is checked as always.
    pub fn anchor(blob: &[u8]) -> Result<List, Fault> {
        let (first, entries) = read(blob)?;
        let mut list = List { first, nodes: Vec::new() };
        let wanted = entries.len();
        let merged = list.take(entries, true)?;
        // From one honest copy every entry fits. Anything left over is not a list to begin with.
        if list.nodes.is_empty() || merged.taken != wanted {
            return Err(Fault::Invalid);
        }
        Ok(list)
    }

    /// Takes what `blob` has and this list has not. Nothing here is ever dropped because the other copy lacks it.
    pub fn merge(&mut self, blob: &[u8]) -> Result<Relation, Fault> {
        let (first, entries) = read(blob)?;
        if first != self.first {
            return Err(Fault::OtherList);
        }
        let theirs: HashSet<Id> = entries.iter().map(|e| e.id).collect();
        let merged = self.take(entries, false)?;
        // After taking, what is here and not there. A clean list may have dropped the rest.
        let behind = self.nodes.iter().any(|n| !theirs.contains(&n.entry.id));
        Ok(match (merged.taken > 0, behind) {
            (false, false) => Relation::Same,
            (true, false) => Relation::Ahead,
            (false, true) => Relation::Behind,
            (true, true) => Relation::Both,
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.first.to_vec();
        for node in &self.nodes {
            node.entry.encode(&mut out);
        }
        out
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn has(&self, id: &Id) -> bool {
        self.index(id).is_some()
    }

    /// The newest entries: what the next one names. Two lists are the same exactly when these are.
    pub fn heads(&self) -> Vec<Id> {
        let root = self.newest_reset(&self.all());
        let mut seen = Bits::default();
        for node in &self.nodes {
            seen.join(&node.past);
        }
        let mut heads: Vec<Id> = (0..self.nodes.len())
            .filter(|i| !seen.has(*i) && root.is_none_or(|z| *i == z || self.nodes[*i].past.has(z)))
            .map(|i| self.nodes[i].entry.id)
            .collect();
        heads.sort_unstable();
        heads
    }

    pub fn view(&self) -> View {
        let all = self.all();
        let c = self.evaluate(&all);
        let device = |i: usize| self.nodes[i].entry.body.fields.device().expect("lists a device");
        let member = |i: &usize| {
            let node = &self.nodes[*i];
            Member {
                device: device(*i).clone(),
                entry: node.entry.id,
                at: node.entry.body.at,
                via: if let Fields::Add { via, .. } = node.entry.body.fields { Some(via) } else { None },
                by: node.signer.filter(|_| matches!(node.entry.body.signer, Signer::Device(_))),
            }
        };
        let once = |list: &[usize]| {
            let mut out: Vec<Member> = list.iter().map(member).collect();
            // Listed twice: the entry that had seen the other (a device that came back with new keys), else the lower ID (two
            // devices added it at once). The same one everywhere.
            let replaced = |m: &Member| list.iter().any(|i| self.nodes[*i].lists == Some(m.device.target()) && self.index(&m.entry).is_some_and(|old| self.nodes[*i].past.has(old)));
            out.sort_by_cached_key(|m| (m.device.id, replaced(m), m.entry));
            out.dedup_by_key(|m| m.device.id);
            out
        };
        let members = once(&c.live);
        let mut waiting = once(&c.waiting);
        waiting.retain(|w| !members.iter().any(|m| m.device.target() == w.device.target()));
        let mut removed: Vec<Device> = Vec::new();
        for node in &self.nodes {
            if let Some(d) = node.entry.body.fields.device() {
                let t = d.target();
                if ![&members, &waiting].iter().any(|l| l.iter().any(|m| m.device.target() == t)) && !removed.iter().any(|r| r.target() == t) {
                    removed.push(d.clone());
                }
            }
        }
        // In an order of their own, not the one they came in: every device shows the same.
        removed.sort_by_key(Device::target);
        let mut clashing: Vec<Device> = c.clash.iter().map(|i| device(*i).clone()).collect();
        clashing.sort_by_key(Device::target);
        let mut recovery: Vec<Recovery> = c
            .recovery
            .iter()
            .map(|i| Recovery { entry: self.nodes[*i].entry.id, keys: *self.nodes[*i].entry.body.fields.recovery().expect("sets a key"), by: self.nodes[*i].signer, unsettled: c.unsettled.contains(i) })
            .collect();
        recovery.sort_by_key(|r| r.entry);
        let mut entries: Vec<(Id, Device)> = c.live.iter().map(|i| (self.nodes[*i].entry.id, device(*i).clone())).collect();
        entries.sort_by_key(|(id, _)| *id);
        View {
            members,
            waiting,
            removed,
            clashing,
            recovery,
            key: c.key.and_then(|i| self.nodes[i].entry.body.fields.new_key()),
            key_clean: c.key_clean,
            entries,
            last_change: self.nodes.iter().map(|n| n.entry.body.at).max().unwrap_or(0),
        }
    }

    pub fn next_epoch(&self) -> u32 {
        self.highest_epoch(&self.all()).saturating_add(1)
    }

    /// Signs and adds an entry that has seen everything here. The same rules as for one that comes in, plus the limits
    /// that only apply to making one.
    pub fn append(&mut self, signer: Signer, at: u64, fields: Fields, sign: impl FnOnce(&[u8]) -> Vec<u8>) -> Result<Id, Fault> {
        if matches!(fields, Fields::Add { .. }) {
            let v = self.view();
            if v.members.len() + v.waiting.len() >= MAX_DEVICES {
                return Err(Fault::TooMany);
            }
            if self.size() >= FULL_LIST {
                return Err(Fault::Full);
            }
        }
        let mut prev = self.heads();
        prev.truncate(MAX_PREV);
        let entry = Entry::new(Body { signer, at, prev, fields }, sign);
        let id = entry.id;
        if self.size() + entry.encoded_len() > MAX_LIST || self.nodes.len() >= MAX_ENTRIES {
            return Err(Fault::Full);
        }
        let (past, _) = self.past_of(&entry);
        let pending = self.allowed(&entry, &past).ok_or(Fault::NotListed)?;
        self.push(entry, pending);
        self.prune();
        Ok(id)
    }

    // The rest is private.

    fn all(&self) -> Bits {
        let mut all = Bits::default();
        (0..self.nodes.len()).for_each(|i| all.set(i));
        all
    }

    fn size(&self) -> usize {
        self.nodes.iter().map(|n| n.entry.encoded_len()).sum()
    }

    fn index(&self, id: &Id) -> Option<usize> {
        self.nodes.iter().position(|n| n.entry.id == *id)
    }

    /// What the entry had seen of this list, and whether every entry it names is here.
    fn past_of(&self, entry: &Entry) -> (Bits, bool) {
        let (mut past, mut complete) = (Bits::default(), true);
        for id in &entry.body.prev {
            match self.index(id) {
                Some(i) => {
                    past.set(i);
                    past.join(&self.nodes[i].past);
                }
                None => complete = false,
            }
        }
        (past, complete)
    }

    fn push(&mut self, entry: Entry, pending: bool) {
        let (past, _) = self.past_of(&entry);
        let stands_on = match entry.body.signer {
            Signer::Itself => None,
            Signer::Device(id) | Signer::Recovery(id) => self.index(&id),
        };
        let signer = match entry.body.signer {
            Signer::Itself => entry.body.fields.device().map(Device::target),
            Signer::Device(_) => stands_on.and_then(|i| self.nodes[i].lists),
            Signer::Recovery(_) => None,
        };
        let lists = entry.body.fields.device().map(Device::target);
        self.nodes.push(Node { entry, past, stands_on, signer, lists, pending });
    }

    /// Once a clean list is here, the old entries say nothing any more. Earlier clean starts stay, for a device that missed one.
    fn prune(&mut self) {
        let Some(z) = self.newest_reset(&self.all()) else { return };
        let keep: Vec<(Entry, bool)> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(i, n)| *i == z || n.past.has(z) || is_reset(&n.entry))
            .map(|(_, n)| (n.entry.clone(), n.pending))
            .collect();
        if keep.len() < self.nodes.len() {
            self.nodes.clear();
            for (entry, pending) in keep {
                self.push(entry, pending);
            }
        }
    }

    fn newest_reset(&self, mask: &Bits) -> Option<usize> {
        // Clean starts follow one another (`take` refuses any other), so the highest epoch is the newest.
        (0..self.nodes.len()).filter(|i| mask.has(*i) && is_reset(&self.nodes[*i].entry)).max_by_key(|i| self.nodes[*i].entry.body.fields.new_key().map(|k| k.epoch))
    }

    fn highest_epoch(&self, mask: &Bits) -> u32 {
        (0..self.nodes.len()).filter(|i| mask.has(*i)).filter_map(|i| self.nodes[i].entry.body.fields.new_key()).map(|k| k.epoch).max().unwrap_or(0)
    }

    /// The rules of the module's head comment, over the entries in `mask` (which holds everything its entries had seen).
    fn evaluate(&self, mask: &Bits) -> Counted {
        let n = &self.nodes;
        let root = self.newest_reset(mask);
        let scope: Vec<usize> = (0..n.len()).filter(|i| mask.has(*i) && root.is_none_or(|z| *i == z || n[*i].past.has(z))).collect();
        let lists = |i: usize| n[i].lists;
        let removes = |i: usize| if let Fields::Remove { target, .. } = &n[i].entry.body.fields { Some(*target) } else { None };
        let removals: Vec<usize> = scope.iter().copied().filter(|i| removes(*i).is_some()).collect();
        let seen = |by: usize, what: usize| n[by].past.has(what);

        // A removal acts on what had not seen it. The exception: its signer had been removed itself, and whoever signed `what`
        // knew that while the remover did not. Otherwise a stolen device could take others off again and again.
        let acts_on = |r: usize, what: usize| {
            let outdated = !seen(r, what) && removals.iter().any(|q| seen(what, *q) && removes(*q) == n[r].signer && !seen(*q, r));
            r != what && !seen(what, r) && !outdated
        };
        // Signed by a device that was removed, and not seen by the one that removed it.
        let cancelled: Vec<bool> = (0..n.len()).map(|e| n[e].signer.is_some() && removals.iter().any(|r| removes(*r) == n[e].signer && !seen(*r, e) && acts_on(*r, e))).collect();
        let off = |slot: usize| removals.iter().any(|r| removes(*r) == lists(slot) && acts_on(*r, slot));
        let checked = |slot: usize, counted: &Bits| {
            !n[slot].pending
                || scope.iter().any(|c| matches!(&n[*c].entry.body.fields, Fields::Check { target } if Some(*target) == lists(slot)) && seen(*c, slot) && counted.has(*c))
        };
        let sets_recovery = |i: &usize| n[*i].entry.body.fields.recovery().is_some();

        // The least set that holds itself up: an entry joins once what it stands on has. Entries that only hold each other up never do.
        let count = |stale: &[bool]| {
            let mut counted = Bits::default();
            loop {
                let before = counted;
                for &e in &scope {
                    let ok = counted.has(e)
                        || Some(e) == root
                        || match (n[e].entry.body.signer, n[e].stands_on) {
                            (Signer::Itself, _) => true,
                            (Signer::Device(_), Some(slot)) => counted.has(slot) && checked(slot, &counted) && !cancelled[e],
                            (Signer::Recovery(_), Some(set)) => counted.has(set) && !stale[e],
                            _ => false,
                        };
                    if ok {
                        counted.set(e);
                    }
                }
                if counted == before {
                    return counted;
                }
            }
        };
        let first = count(&vec![false; n.len()]);
        // A recovery key made by a device works beside the older one until another device settles it. A removal of its maker
        // that had not seen it settled ends it instead.
        let ended_by = |r: usize, key: usize| removes(r).is_some() && removes(r) == n[key].signer && acts_on(r, key);
        let settling = |key: usize| {
            scope.iter().copied().find(|s| {
                matches!(&n[*s].entry.body.fields, Fields::Settle { recovery } if *recovery == n[key].entry.id) && first.has(*s) && !removals.iter().any(|r| ended_by(*r, key) && !seen(*r, *s))
            })
        };
        // (old, end): from the entry `end` on, the recovery key `old` is dead.
        let mut ends: Vec<(usize, usize)> = Vec::new();
        let keys: Vec<usize> = scope.iter().copied().filter(|i| sets_recovery(i) && first.has(*i)).collect();
        let mut unsettled = Vec::new();
        for &new in &keys {
            let settled = if n[new].pending { settling(new) } else { Some(new) };
            if let Some(end) = settled {
                ends.extend(keys.iter().filter(|old| seen(new, **old)).map(|old| (*old, end)));
                // Two made at once, neither knowing of the other: one of them may be backdated. Taking its maker off ends it too.
                let beside = keys.iter().any(|k| *k != new && n[*k].signer != n[new].signer && !seen(*k, new) && !seen(new, *k));
                if beside && !n[new].pending {
                    ends.extend(removals.iter().filter(|r| ended_by(**r, new)).map(|r| (new, *r)));
                }
            } else {
                unsettled.push(new);
                ends.extend(removals.iter().filter(|r| ended_by(**r, new)).map(|r| (new, *r)));
                // Its maker's own earlier try, never settled either.
                ends.extend(keys.iter().filter(|old| n[**old].pending && settling(**old).is_none() && n[**old].signer == n[new].signer && seen(new, **old)).map(|old| (*old, new)));
            }
        }
        // Signed by a recovery key that had been replaced, without having seen that: an old key cannot backdate.
        let stale: Vec<bool> = (0..n.len())
            .map(|e| {
                let by_recovery = matches!(n[e].entry.body.signer, Signer::Recovery(_));
                by_recovery && ends.iter().any(|(old, end)| Some(*old) == n[e].stands_on && *end != e && !seen(e, *end) && !seen(*end, e))
            })
            .collect();
        let counted = count(&stale);

        let slots = || scope.iter().copied().filter(|i| lists(*i).is_some() && counted.has(*i) && !off(*i));
        let mut live: Vec<usize> = slots().filter(|i| checked(*i, &counted)).collect();
        let id = |i: usize| n[i].entry.body.fields.device().map(|d| d.id);
        // One device ID with two keys: neither, until one is removed.
        let clash: Vec<usize> = live.iter().copied().filter(|a| live.iter().any(|b| id(*a) == id(*b) && lists(*a) != lists(*b))).collect();
        live.retain(|i| !clash.contains(i));
        let waiting = slots().filter(|i| !checked(*i, &counted)).collect();
        let recovery: Vec<usize> = keys.iter().copied().filter(|i| counted.has(*i) && !ends.iter().any(|(old, _)| old == i)).collect();
        let key = scope
            .iter()
            .copied()
            .filter(|i| counted.has(*i))
            .filter_map(|i| n[i].entry.body.fields.new_key().map(|k| (i, k)))
            .max_by_key(|(_, k)| (k.epoch, std::cmp::Reverse(k.id)))
            .map(|(i, _)| i);
        let key_clean = key.is_some_and(|k| removals.iter().all(|r| *r == k || seen(k, *r)));
        Counted { scope, counted, live, clash, waiting, recovery, unsettled, key, key_clean }
    }

    /// Whether the entry's signer could sign it, by what it had seen. `Some(true)`: allowed, and it waits for another entry.
    fn allowed(&self, entry: &Entry, past: &Bits) -> Option<bool> {
        if is_reset(entry) {
            return Some(false);
        }
        let v = self.evaluate(past);
        let n = &self.nodes;
        let next = |key: &NewKey| key.epoch == self.highest_epoch(past).saturating_add(1);
        let (device, recovery) = match entry.body.signer {
            Signer::Itself => return None,
            Signer::Device(id) => (self.index(&id).filter(|i| v.live.contains(i)).and_then(|i| n[i].entry.body.fields.device()), false),
            Signer::Recovery(id) => (None, self.index(&id).is_some_and(|i| v.recovery.contains(&i))),
        };
        if device.is_none() && !recovery {
            return None;
        }
        let was_listed = |t: &Id| v.scope.iter().any(|i| v.counted.has(*i) && n[*i].lists == Some(*t));
        match &entry.body.fields {
            Fields::Add { via, .. } if recovery => (*via == Via::Recovery).then_some(false),
            Fields::Add { device: new, via } => match via {
                Via::Account => Some(false),
                Via::Tailscale => Some(v.live.iter().any(|i| n[*i].entry.body.fields.device().is_some_and(|d| d.platform.computer() && d.target() != new.target()))),
                Via::Recovery => None,
            },
            // The first recovery key is in force at once, and so is one signed by the key it replaces.
            Fields::Recovery { .. } => Some(!recovery && !v.recovery.is_empty()),
            Fields::Settle { recovery: key } => {
                let by_another = |i: &usize| n[*i].entry.id == *key && v.unsettled.contains(i) && n[*i].signer != Some(device.map(Device::target).unwrap_or_default());
                (device.is_some() && v.recovery.iter().any(by_another)).then_some(false)
            }
            Fields::Remove { target, key } => {
                let own = device?.target() == *target;
                let key_ok = if own { key.is_none() } else { key.as_ref().is_some_and(next) };
                (key_ok && was_listed(target)).then_some(false)
            }
            Fields::Check { target } => (device?.platform.computer() && device?.target() != *target && was_listed(target)).then_some(false),
            Fields::Key { key } => (device.is_some() && next(key)).then_some(false),
            Fields::Start { .. } | Fields::Reset { .. } => None,
        }
    }

    fn take(&mut self, entries: Vec<Entry>, fresh: bool) -> Result<Taken, Fault> {
        let (mut taken, mut refused_reset) = (0, None);
        let known: HashSet<Id> = self.nodes.iter().map(|n| n.entry.id).collect();
        let (mut resets, mut todo): (Vec<Entry>, Vec<Entry>) = entries.into_iter().filter(|e| !known.contains(&e.id)).partition(is_reset);
        // Clean starts first, oldest first: most of the rest only makes sense after them.
        resets.sort_by_key(|e| e.body.fields.new_key().map(|k| k.epoch));
        // In a copy with nothing before it, a clean start whose own beginnings are gone is the beginning.
        let has_start = todo.iter().any(|e| e.body.signer == Signer::Itself);
        if fresh && !has_start {
            for reset in resets.drain(..) {
                self.push(reset, false);
                taken += 1;
            }
        }
        loop {
            let mut progress = false;
            let mut later = Vec::new();
            for entry in todo.drain(..) {
                match self.admit(&entry, fresh) {
                    Admit::Take(pending) => {
                        self.push(entry, pending);
                        taken += 1;
                        progress = true;
                    }
                    Admit::Later => later.push(entry),
                    Admit::Refuse => {}
                }
            }
            todo = later;
            if !progress && !resets.is_empty() {
                let reset = resets.remove(0);
                match self.admit_reset(&reset) {
                    Ok(true) => {
                        self.push(reset, false);
                        self.prune();
                        taken += 1;
                    }
                    Ok(false) => {}
                    Err(e) => refused_reset = Some(e),
                }
                progress = true;
            }
            if !progress {
                break;
            }
        }
        match refused_reset {
            // Someone started clean and this device cannot tell whether they could. It keeps its own list and says so.
            Some(e) if taken == 0 => Err(e),
            _ => Ok(Taken { taken }),
        }
    }

    fn admit(&self, entry: &Entry, fresh: bool) -> Admit {
        let (past, complete) = self.past_of(entry);
        let size = self.size() + entry.encoded_len();
        // The last part of the room is for taking devices off and what follows from that.
        let room = if matches!(entry.body.fields, Fields::Remove { .. } | Fields::Key { .. }) { MAX_LIST } else { (MAX_LIST + FULL_LIST) / 2 };
        if size > room || self.nodes.len() >= MAX_ENTRIES {
            return Admit::Refuse;
        }
        if let (Signer::Itself, Some(device)) = (entry.body.signer, entry.body.fields.device()) {
            let first = fresh && self.nodes.is_empty() && entry.id == self.first && entry.body.fields.new_key().is_some_and(|k| k.epoch == 1);
            return if first && entry.signed_by_device(&device.key) { Admit::Take(false) } else { Admit::Refuse };
        }
        if !complete {
            return Admit::Later;
        }
        if self.newest_reset(&self.all()).is_some_and(|z| !past.has(z)) {
            // From before the clean start.
            return Admit::Refuse;
        }
        let signer = match entry.body.signer {
            Signer::Device(id) | Signer::Recovery(id) => self.index(&id).filter(|i| past.has(*i)),
            Signer::Itself => None,
        };
        let Some(fields) = signer.map(|i| &self.nodes[i].entry.body.fields) else { return Admit::Refuse };
        let signed = match entry.body.signer {
            Signer::Device(_) => fields.device().is_some_and(|d| entry.signed_by_device(&d.key)),
            _ => fields.recovery().is_some_and(|k| entry.signed_by_recovery(&k.sign)),
        };
        match signed.then(|| self.allowed(entry, &past)).flatten() {
            Some(pending) => Admit::Take(pending),
            None => Admit::Refuse,
        }
    }

    /// A clean start needs the recovery key in force in the list as it is here.
    fn admit_reset(&self, entry: &Entry) -> Result<bool, Fault> {
        let Signer::Recovery(set) = entry.body.signer else { return Ok(false) };
        // Two clean starts by one recovery key: the first one here stays.
        if self.nodes.iter().any(|n| is_reset(&n.entry) && n.entry.body.signer == entry.body.signer) {
            return Err(Fault::Conflict);
        }
        let Some(i) = self.index(&set) else { return Err(Fault::OtherList) };
        let v = self.evaluate(&self.all());
        if !v.recovery.contains(&i) {
            // An older clean start than the one here, or an old key.
            return if self.newest_reset(&self.all()).is_some() { Ok(false) } else { Err(Fault::Conflict) };
        }
        let keys = self.nodes[i].entry.body.fields.recovery().expect("sets a key");
        let (past, complete) = self.past_of(entry);
        let epoch = entry.body.fields.new_key().map(|k| k.epoch).unwrap_or(0);
        let highest = self.highest_epoch(&past);
        let epoch_ok = if complete { epoch == highest.saturating_add(1) } else { epoch > highest };
        if self.size() + entry.encoded_len() > MAX_LIST || self.nodes.len() >= MAX_ENTRIES {
            return Err(Fault::Full);
        }
        Ok(epoch_ok && entry.signed_by_recovery(&keys.sign))
    }

    /// Starts clean with the recovery key: one device, a new box key and a new recovery key.
    pub fn reset(&mut self, set: Id, at: u64, fields: Fields, sign: impl FnOnce(&[u8]) -> Vec<u8>) -> Result<Id, Fault> {
        let mut prev = self.heads();
        prev.truncate(MAX_PREV);
        let entry = Entry::new(Body { signer: Signer::Recovery(set), at, prev, fields }, sign);
        if !is_reset(&entry) || !self.admit_reset(&entry)? {
            return Err(Fault::WrongKey);
        }
        let id = entry.id;
        self.push(entry, false);
        self.prune();
        Ok(id)
    }

    /// The device an entry put on the list, whether or not it is still there.
    pub fn added(&self, entry: &Id) -> Option<&Device> {
        self.index(entry).and_then(|i| self.nodes[i].entry.body.fields.device())
    }

    /// Names the way a device came off the list. The same for as long as nothing new takes it off: a host that has dropped
    /// the device for it, or that has paired it again since, need not do so twice.
    pub fn removal(&self, target: &Id) -> Id {
        let mut why: Vec<Id> = self
            .nodes
            .iter()
            .filter(|n| n.lists == Some(*target) || matches!(&n.entry.body.fields, Fields::Remove { target: t, .. } if t == target))
            .map(|n| n.entry.id)
            .collect();
        why.sort_unstable();
        super::entry::hash(b"bridgey-account-removal-v1\0", &why.iter().map(|id| &id[..]).collect::<Vec<_>>())
    }

    /// Devices that took themselves off.
    pub fn left(&self) -> Vec<Id> {
        self.nodes.iter().filter_map(|n| if let Fields::Remove { target, key: None } = n.entry.body.fields { Some(target) } else { None }).collect()
    }
}

struct Taken {
    taken: usize,
}

enum Admit {
    Take(bool),
    /// It names an entry that is not here (yet).
    Later,
    Refuse,
}

fn is_reset(entry: &Entry) -> bool {
    matches!(entry.body.fields, Fields::Reset { .. })
}

/// The platforms a name in an op or a message may be.
pub fn platform(text: &str) -> Result<Platform, Fault> {
    Platform::read(text).ok_or(Fault::Restricted)
}

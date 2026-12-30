//! Random histories of whole devices: the engine on each honest one, as an app runs it, and a thief who has one of them,
//! signs what it likes, claims the IDs and names of others and reaches whom it likes. What the lists say is checked in
//! hostile.rs; this is about whom a device then trusts, under which ID and name, and what the recovery key brings back.

use super::*;
use crate::account::hostile::Dice;
use std::collections::BTreeSet;

struct World {
    /// The second one is stolen. All of them are who they say.
    sims: Vec<Sim>,
    key: String,
    dice: Dice,
    /// What the thief has signed, with its own keys or with those of a device it made up.
    dark: Vec<Entry>,
    made: Vec<(Identity, Device)>,
    /// By device: the names it has shown by membership, and the memberships it has trusted by ID.
    shown: Vec<BTreeMap<String, String>>,
    real: Vec<BTreeMap<String, String>>,
    /// Who has been told of a connection with whom, and which device a made-up one has been connected to under whose ID.
    met: BTreeSet<(usize, usize)>,
    fooled: BTreeSet<(usize, u8)>,
    log: Vec<String>,
}

const STOLEN: usize = 1;

fn entry_of(m: &Value) -> String {
    m["entry"].as_str().unwrap().into()
}

impl World {
    fn new(seed: u64) -> World {
        let mut dice = Dice(seed);
        let kinds = ["macos", "android", "windows", "ios"];
        let (sims, key, _) = started(&kinds[..3 + dice.under(2)]);
        let n = sims.len();
        let mut w = World { sims, key, dice, dark: vec![], made: vec![], shown: vec![BTreeMap::new(); n], real: vec![BTreeMap::new(); n], met: BTreeSet::new(), fooled: BTreeSet::new(), log: vec![] };
        // The first one has met the others.
        w.met.extend((1..n).flat_map(|i| [(0, i), (i, 0)]));
        w.look().expect("a good start");
        w
    }

    fn on(&self, i: usize) -> bool {
        i != STOLEN && self.sims[i].status["state"] == "on"
    }

    fn honest(&mut self) -> Option<usize> {
        let all: Vec<usize> = (0..self.sims.len()).filter(|i| self.on(*i)).collect();
        (!all.is_empty()).then(|| all[self.dice.under(all.len())])
    }

    /// A session needs the right key at both ends.
    fn reach(&self, from: usize, to: usize) -> bool {
        let pins = |a: usize, b: usize| {
            let (id, trust) = (self.sims[b].me.device_id.as_str(), &self.sims[a].trust);
            let there = ["members", "waiting"].iter().flat_map(|l| trust[*l].as_array().into_iter().flatten()).find(|m| m["deviceId"] == id).map(|m| m["key"] == self.sims[b].me.key.as_str());
            there.unwrap_or(false)
        };
        pins(from, to) && pins(to, from)
    }

    fn carry(&mut self, from: usize, reply: &Value) {
        let mut queue: Vec<(usize, Value)> = reply["send"].as_array().unwrap().iter().map(|m| (from, m.clone())).collect();
        let mut carried = 0;
        while !queue.is_empty() {
            let (from, m) = queue.remove(0);
            let Some(to) = self.sims.iter().position(|s| m["to"] == s.me.device_id.as_str()) else { continue };
            // The thief hears nothing here; what it says goes by `strike`.
            if to == STOLEN || !self.reach(from, to) {
                continue;
            }
            carried += 1;
            assert!(carried < 400, "devices never stop talking");
            let peer = self.sims[from].peer();
            let answer = tell(&mut self.sims[to], &peer, m["kind"].as_str().unwrap(), serde_json::from_str(m["plaintext"].as_str().unwrap()).unwrap());
            if answer["ok"] == true {
                self.met.insert((to, from));
            }
            queue.extend(answer["send"].as_array().into_iter().flatten().map(|m| (to, m.clone())));
        }
    }

    fn meet(&mut self, a: usize, b: usize) {
        for (from, to) in [(a, b), (b, a)] {
            if self.reach(from, to) {
                let peer = self.sims[to].peer();
                let reply = self.sims[from].ok(json!({"op": "connected", "device": peer}));
                self.met.insert((from, to));
                self.carry(from, &reply);
            }
        }
    }

    fn joins(&mut self, through: usize) {
        let n = self.sims.len() as u8 + 1;
        if n > 7 {
            return;
        }
        let mut new = Sim::new(n, ["linux", "ios", "macos", "android"][self.dice.under(4)]);
        join(&mut [&mut self.sims[through], &mut new], 1, 0, "account", "all", false);
        self.sims.push(new);
        self.shown.push(BTreeMap::new());
        self.real.push(BTreeMap::new());
    }

    fn removes(&mut self, by: usize) {
        let all: Vec<Value> = ["members", "doubles"].iter().flat_map(|l| self.sims[by].trust[*l].as_array().unwrap().clone()).filter(|m| m["self"] != true).collect();
        if all.is_empty() {
            return;
        }
        let who = &all[self.dice.under(all.len())];
        let double = who["self"].is_null();
        let mut cmd = json!({"op": "remove", "unlocked": true});
        if double { cmd["entry"] = who["entry"].clone() } else { cmd["deviceId"] = who["deviceId"].clone() }
        let mut reply = self.sims[by].run(cmd.clone());
        if reply["error"] == "brought" {
            let rows = reply["devices"].as_array().unwrap().clone();
            cmd["keep"] = rows.iter().filter(|_| self.dice.under(2) == 0).map(|r| r["deviceId"].clone()).collect();
            reply = self.sims[by].run(cmd);
        }
        assert_eq!(reply["ok"], true, "a removal: {}", reply["error"]);
        assert!(!["members", "doubles"].iter().any(|l| reply["trust"][*l].as_array().unwrap().iter().any(|m| m["entry"] == who["entry"])));
        self.carry(by, &reply);
    }

    /// The recovery key, on a device that is on the list or came off it. The person ticks the devices they own, and where two
    /// claim one ID, one of them.
    fn starts_clean(&mut self, by: usize) -> Result<(), String> {
        let look = self.sims[by].run(json!({"op": "restore", "recoveryKey": self.key, "clean": true}));
        if look["ok"] != true {
            return Ok(());
        }
        let stolen = self.sims[STOLEN].me.device_id.clone();
        let (mut keep, mut ids): (Vec<String>, BTreeSet<String>) = (vec![], BTreeSet::new());
        for row in ["devices", "removed"].iter().flat_map(|l| look[*l].as_array().unwrap()) {
            let (id, twice) = (row["deviceId"].as_str().unwrap(), row["same"] == true);
            let own = self.sims.iter().any(|s| s.me.device_id == id && s.me.key == row["key"].as_str().unwrap_or_default());
            let knows = self.real[by].contains_key(id) && self.sims.iter().position(|s| s.me.device_id == id).is_some_and(|o| self.met.contains(&(by, o)));
            if knows && !own {
                return Err("a clean start offers another key under an ID this device knows".into());
            }
            if knows && twice {
                return Err("a clean start offers two for an ID this device knows".into());
            }
            if id != stolen && own && self.dice.under(4) > 0 && ids.insert(id.into()) {
                keep.push(entry_of(row));
            }
        }
        let reply = self.sims[by].run(json!({"op": "restore", "recoveryKey": self.key, "keep": keep, "accept": true, "unlocked": true}));
        if reply["ok"] != true {
            return Err(format!("a clean start is refused: {}", reply["error"]));
        }
        self.key = reply["recoveryKey"].as_str().unwrap().into();
        self.sims[by].ok(json!({"op": "recovery.saved"}));
        let on: BTreeSet<String> = reply["trust"]["members"].as_array().unwrap().iter().filter(|m| m["self"] != true).map(entry_of).collect();
        if on != keep.into_iter().collect() || !reply["trust"]["doubles"].as_array().unwrap().is_empty() {
            return Err("a clean list has others on it than those ticked".into());
        }
        for to in 0..self.sims.len() {
            self.meet(by, to);
        }
        Ok(())
    }

    /// The thief signs something and brings it to somebody.
    fn strikes(&mut self) {
        let list = self.sims[STOLEN].list();
        let root = list.root().id;
        let me = list.view().device(&self.sims[STOLEN].who.id, &self.sims[STOLEN].who.key()).map(|m| m.id);
        let Some(me) = me else { return };
        // Of the devices there are, as the lists around have them.
        let there: Vec<Device> = (0..self.sims.len()).filter(|i| *i != STOLEN).filter_map(|i| self.sims[i].state.as_ref().and_then(|_| self.sims[i].stored()["list"].as_str().filter(|l| !l.is_empty()).map(|_| self.sims[i].list()))).filter(|l| l.root().id == root).flat_map(|l| l.view().members).map(|m| m.device).collect();
        if there.is_empty() {
            return;
        }
        let victim = there[self.dice.under(there.len())].clone();
        for _ in 0..1 + self.dice.under(3) {
            let ids: Vec<Id> = self.dark.iter().map(|e| e.id).chain(list.signed_by(&victim.member()).into_iter().map(|(e, _)| e)).collect();
            let keep: Vec<Id> = ids.into_iter().filter(|_| self.dice.under(3) > 0).take(MAX_KEEP).collect();
            let fields = match self.dice.under(7) {
                // Under somebody's ID and name: with a key of its own, or with that device's and other keys beside it.
                0..=2 => {
                    let who = Identity::new(victim.id[0]);
                    let twin = twin_of(if self.dice.under(3) == 0 { victim.key } else { who.key() }, &victim);
                    self.made.push((who, twin.clone()));
                    Fields::Add { by: Some(me), device: twin, check: false }
                }
                3 => Fields::Add { by: Some(me), device: Device { name: "Old laptop".into(), ..victim.clone() }, check: false },
                4 => Fields::Remove { by: me, member: victim.member(), keep },
                5 => Fields::Remove { by: me, member: me, keep },
                _ => Fields::Add { by: Some(me), device: Identity::new(200).device(Platform::Linux), check: false },
            };
            // Its place in the order is the thief's to choose.
            let at = (0..4).map(|_| self.dice.under(1 << 30) as u64).min_by_key(|at| Entry::new(&root, *at, fields.clone(), |_| vec![0]).id).unwrap();
            let e = Entry::new(&root, at, fields, |d| self.sims[STOLEN].who.sign(d));
            self.dark.push(e);
            // And one a device it made up signs.
            if let Some((who, d)) = self.made.last().filter(|(who, d)| who.key() == d.key && self.dice.under(3) == 0) {
                self.dark.push(Entry::new(&root, 1, Fields::Remove { by: d.member(), member: victim.member(), keep: vec![] }, |x| who.sign(x)));
            }
        }
        for to in 0..self.sims.len() {
            if to != STOLEN && self.dice.under(2) == 0 {
                let mut blob = list.encode();
                self.dark.iter().filter(|_| self.dice.under(4) > 0).for_each(|e| e.encode(&mut blob));
                let m = self.sims[STOLEN].says(&blob);
                let mut from = self.sims[STOLEN].peer();
                if let Some((_, d)) = self.made.last().filter(|_| self.dice.under(3) == 0) {
                    self.fooled.insert((to, d.id[0]));
                    from = json!({"deviceId": uuid_text(&d.id), "key": b64::std_encode(&d.key)});
                }
                let reply = tell(&mut self.sims[to], &from, "account.list", m);
                if reply["ok"] == true {
                    self.carry(to, &reply);
                }
            }
        }
    }

    /// What has to hold on every honest device at every moment.
    fn look(&mut self) -> Result<(), String> {
        for i in 0..self.sims.len() {
            if !self.on(i) {
                // What it knew of the others ends when it leaves or joins; off the list it is kept.
                if !matches!(self.sims[i].status["state"].as_str(), Some("removed" | "reset")) {
                    (self.shown[i], self.real[i]) = Default::default();
                }
                continue;
            }
            let (mut shown, mut known) = (std::mem::take(&mut self.shown[i]), std::mem::take(&mut self.real[i]));
            let s = &self.sims[i];
            let members = s.trust["members"].as_array().unwrap();
            let ids: BTreeSet<&str> = members.iter().map(|m| m["deviceId"].as_str().unwrap()).collect();
            if ids.len() != members.len() {
                return Err(format!("device {} trusts two under one ID", i + 1));
            }
            let raw = s.list().view();
            for m in members {
                let (id, entry, name) = (m["deviceId"].as_str().unwrap(), entry_of(m), m["name"].as_str().unwrap());
                let Some(of) = self.sims.iter().find(|s| s.me.device_id == id) else { continue };
                // The real one, by the key it was made with and the keys it made when it joined.
                let real = m["key"] == of.me.key.as_str();
                let mine = super::entry(of);
                let there = raw.members.iter().any(|r| b64::url_encode(&r.id) == mine);
                let o = usize::from(of.who.id[0]) - 1;
                // Once it has trusted the real one and been connected with it, nobody else. Before that whoever came first, until
                // the real one has seen to it: see the end of a history.
                let sure = known.contains_key(id) && self.met.contains(&(i, o)) && !self.fooled.contains(&(i, of.who.id[0]));
                if !real && sure {
                    return Err(format!("device {} trusts another key as device {}", i + 1, o + 1));
                }
                if there && sure && o != STOLEN && known.get(id) == Some(&mine) && entry != mine {
                    return Err(format!("device {} takes keys made up for device {}", i + 1, o + 1));
                }
                // Before it has heard from a device itself it goes by what was signed of it. After that by nothing else.
                if let Some(was) = shown.insert(entry.clone(), name.into()).filter(|was| was != name && name != of.me.name) {
                    return Err(format!("device {} shows {was} as {name}", i + 1));
                }
                if real {
                    known.insert(id.into(), entry);
                }
            }
            // Whoever is on the list and is not trusted is shown as what it is.
            let told: BTreeSet<String> = s.trust["doubles"].as_array().unwrap().iter().chain(members).map(entry_of).collect();
            if let Some(m) = raw.members.iter().find(|m| !told.contains(&b64::url_encode(&m.id))) {
                return Err(format!("device {} says nothing of a second device {}", i + 1, m.device.id[0]));
            }
            (self.shown[i], self.real[i]) = (shown, known);
        }
        Ok(())
    }

    /// Every device's list, for a history that failed.
    fn show(&self) {
        for (i, s) in self.sims.iter().enumerate() {
            let list = if s.stored()["list"] == "" { "".into() } else { s.list().view().members.iter().map(|m| format!("{}/{} by {}", m.device.id[0], &b64::url_encode(&m.id)[..5], m.by.map_or("-".into(), |b| b64::url_encode(&b)[..5].to_string()))).collect::<Vec<_>>().join(", ") };
            println!("device {} is {} {}: {list}; trusts {:?}; seats {:?}", i + 1, super::entry(s).chars().take(5).collect::<String>(), s.status["state"], s.trust["members"].as_array().unwrap().iter().map(|m| format!("{}/{}", m["name"], &entry_of(m)[..5])).collect::<Vec<_>>(), s.stored()["seats"].as_object().unwrap().iter().map(|(id, s)| format!("{}/{:.5}{}", &id[..2], s["member"].as_str().unwrap(), if s["sure"] == true { "!" } else { "" })).collect::<Vec<_>>());
            println!("   doubles {:?} met {:?}", s.trust["doubles"].as_array().unwrap().iter().map(|m| format!("{}/{}", &m["deviceId"].as_str().unwrap()[..2], &entry_of(m)[..5])).collect::<Vec<_>>(), self.met.iter().filter(|(a, _)| *a == i).map(|(_, b)| b + 1).collect::<Vec<_>>());
        }
    }

    fn run(&mut self) -> Result<(), String> {
        for _ in 0..8 + self.dice.under(10) {
            let Some(a) = self.honest() else { break };
            let what = self.dice.under(12);
            self.log.push(format!("{what} by {}", a + 1));
            match what {
                0 | 1 => self.joins(a),
                2 => self.removes(a),
                3 if self.dice.under(4) == 0 => {
                    let reply = self.sims[a].ok(json!({"op": "leave"}));
                    self.carry(a, &reply);
                }
                4 => {
                    // On one that is on the list, or was.
                    let b = self.dice.under(self.sims.len());
                    if b != STOLEN {
                        self.starts_clean(b)?;
                    }
                }
                5..=8 => self.strikes(),
                _ => {
                    let b = self.honest().expect("one");
                    if a != b {
                        self.meet(a, b);
                    }
                }
            }
            self.look()?;
        }
        // Everybody meets. Then whoever is on a list has seen to it that nobody else has its ID there.
        let all = self.sims.len();
        for _ in 0..3 {
            for (a, b) in (0..all).flat_map(|a| (0..all).map(move |b| (a, b))).filter(|(a, b)| a != b) {
                if self.on(a) && self.on(b) {
                    self.meet(a, b);
                }
            }
            self.look()?;
        }
        for i in (0..all).filter(|i| self.on(*i)) {
            let (list, trust) = (self.sims[i].list(), &self.sims[i].trust);
            for o in (0..all).filter(|o| *o != i && self.on(*o) && self.sims[*o].list().root().id == list.root().id) {
                // Both are on the same list and it lists the other on either, and they have met: then under its ID there is it and
                // nobody else. (Two that never met may have heard of a second claim first. Then neither counts, and that is shown.)
                let (id, mine) = (self.sims[o].me.device_id.as_str(), super::entry(&self.sims[o]));
                let on = list.view().members.iter().any(|m| b64::url_encode(&m.id) == mine);
                let back = self.sims[o].list().view().members.iter().any(|m| b64::url_encode(&m.id) == super::entry(&self.sims[i]));
                if !on || !back || !self.met.contains(&(i, o)) || self.fooled.contains(&(i, o as u8 + 1)) {
                    continue;
                }
                let of = |l: &str| trust[l].as_array().unwrap().iter().filter(|m| m["deviceId"] == id).map(entry_of).collect::<Vec<_>>();
                if of("members") != [mine] || !of("doubles").is_empty() {
                    return Err(format!("device {} does not know device {} in the end", i + 1, o + 1));
                }
            }
        }
        Ok(())
    }
}

/// `BRIDGEY_HISTORIES` and `BRIDGEY_SEED` as in hostile.rs.
#[test]
fn random_histories_of_whole_devices() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let mut fresh = [0u8; 8];
    SystemRandom::new().fill(&mut fresh).unwrap();
    let (count, seed) = (number("BRIDGEY_HISTORIES").unwrap_or(400) / 4 + 1, number("BRIDGEY_SEED").unwrap_or(u64::from_be_bytes(fresh) >> 16));
    println!("{count} histories of whole devices, BRIDGEY_SEED={seed}");
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(6)) as u64;
    let failed: Vec<String> = std::thread::scope(|s| {
        let one = |seed: u64| {
            let mut w = World::new(seed);
            w.run().err().map(|e| { if count == 1 { w.show(); } e }).map(|e| format!("BRIDGEY_HISTORIES=1 BRIDGEY_SEED={seed}: {e} ({})", w.log.join(", ")))
        };
        let runs: Vec<_> = (0..threads).map(|t| s.spawn(move || (0..count).filter(|n| n % threads == t).filter_map(|n| one(seed + n * 7_919)).take(3).collect::<Vec<_>>())).collect();
        runs.into_iter().flat_map(|r| r.join().expect("no panic")).collect()
    });
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

//! The limit per address. Addresses are kept in memory only, and forgotten once their allowance has refilled: about a
//! minute after the last request.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Mutex;
use std::time::Instant;

/// Past this many addresses the counters start again, so a flood cannot fill the memory.
const MAX_ADDRESSES: usize = 200_000;

/// What a refused token costs, in requests: guessing runs out sooner than polling.
pub const REFUSED_COST: f64 = 5.0;

pub struct PerAddress {
    per_minute: f64,
    seen: Mutex<HashMap<IpAddr, (f64, Instant)>>,
}

impl PerAddress {
    pub fn new(per_minute: u32) -> PerAddress {
        PerAddress { per_minute: f64::from(per_minute), seen: Mutex::default() }
    }

    /// Takes `cost` from the address's allowance, or says how many seconds to wait. An allowance never goes below
    /// zero, so a refused token cannot shut out a shared address for longer than a minute.
    pub fn take(&self, ip: IpAddr, cost: f64) -> Result<(), u64> {
        let now = Instant::now();
        let mut seen = self.seen.lock().unwrap();
        if seen.len() >= MAX_ADDRESSES {
            seen.clear();
        }
        let (left, at) = seen.entry(group(ip)).or_insert((self.per_minute, now));
        *left = (*left + now.duration_since(*at).as_secs_f64() * self.per_minute / 60.0).min(self.per_minute);
        *at = now;
        if *left < 1.0 {
            return Err(((1.0 - *left) * 60.0 / self.per_minute).ceil().max(1.0) as u64);
        }
        *left = (*left - cost).max(0.0);
        Ok(())
    }

    pub fn forget_idle(&self) {
        self.seen.lock().unwrap().retain(|_, (_, at)| at.elapsed().as_secs() < 60);
    }
}

/// An IPv4 address, or the /64 an IPv6 address is in (one household or one server gets a whole /64).
fn group(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(Ipv6Addr::from(u128::from(v6) & !((1u128 << 64) - 1))),
        },
        v4 => v4,
    }
}

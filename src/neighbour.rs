//! A fixed-size neighbour table: IPv4 address to hardware address.
//!
//! Without one, every exchange starts by asking the link who owns an address,
//! and the answer is thrown away. The table remembers it, which is what makes
//! the driver usable for more than one frame.
//!
//! It is deliberately fixed-size and linear: eight entries, scanned in order.
//! A hash table would be faster and would need an allocator, a resize path and
//! a worse worst case — and at eight entries a linear scan is a handful of
//! comparisons. Eviction is by age, so a table that fills up loses the entry
//! least likely to be useful.

/// Entries the table holds.
pub const ENTRIES: usize = 8;
/// Age at which an entry is dropped. Ages are counted in `age` calls, not
/// seconds, so the caller decides what one unit means.
pub const MAX_AGE: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    ip: [u8; 4],
    mac: [u8; 6],
    age: u32,
    occupied: bool,
}

const EMPTY: Entry = Entry { ip: [0; 4], mac: [0; 6], age: 0, occupied: false };

/// What the table has been asked and how it answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub entries: usize,
    pub inserts: u64,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub expiries: u64,
}

/// A fixed table of resolved neighbours.
#[derive(Clone, Copy, Debug)]
pub struct Cache {
    entries: [Entry; ENTRIES],
    inserts: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
    expiries: u64,
}

impl Cache {
    pub const fn new() -> Self {
        Cache {
            entries: [EMPTY; ENTRIES],
            inserts: 0,
            hits: 0,
            misses: 0,
            evictions: 0,
            expiries: 0,
        }
    }

    /// Record that `ip` is at `mac`, replacing any older answer for it.
    ///
    /// When the table is full, the oldest entry is dropped — an address we have
    /// not used in a while is the one least likely to be needed next.
    pub fn insert(&mut self, ip: [u8; 4], mac: [u8; 6]) {
        self.inserts += 1;
        // An existing answer for this address is replaced, not duplicated.
        for entry in self.entries.iter_mut() {
            if entry.occupied && entry.ip == ip {
                entry.mac = mac;
                entry.age = 0;
                return;
            }
        }
        // A free slot is always preferable to evicting.
        for entry in self.entries.iter_mut() {
            if !entry.occupied {
                *entry = Entry { ip, mac, age: 0, occupied: true };
                return;
            }
        }
        // Otherwise drop the oldest.
        let mut oldest = 0;
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.age > self.entries[oldest].age {
                oldest = index;
            }
        }
        self.entries[oldest] = Entry { ip, mac, age: 0, occupied: true };
        self.evictions += 1;
    }

    /// Look up `ip`, refreshing the entry so it survives ageing.
    pub fn lookup(&mut self, ip: [u8; 4]) -> Option<[u8; 6]> {
        for entry in self.entries.iter_mut() {
            if entry.occupied && entry.ip == ip {
                entry.age = 0;
                self.hits += 1;
                return Some(entry.mac);
            }
        }
        self.misses += 1;
        None
    }

    /// Look up `ip` without refreshing it.
    pub fn peek(&self, ip: [u8; 4]) -> Option<[u8; 6]> {
        self.entries
            .iter()
            .find(|entry| entry.occupied && entry.ip == ip)
            .map(|entry| entry.mac)
    }

    /// Advance every entry's age by one, dropping the ones that have expired.
    pub fn age(&mut self) {
        for entry in self.entries.iter_mut() {
            if !entry.occupied {
                continue;
            }
            entry.age = entry.age.saturating_add(1);
            if entry.age >= MAX_AGE {
                *entry = EMPTY;
                self.expiries += 1;
            }
        }
    }

    /// Forget everything.
    pub fn clear(&mut self) {
        self.entries = [EMPTY; ENTRIES];
    }

    /// Number of occupied entries.
    pub fn len(&self) -> usize {
        self.entries.iter().filter(|entry| entry.occupied).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The `index`th occupied entry, in table order, for reporting.
    pub fn get(&self, index: usize) -> Option<([u8; 4], [u8; 6], u32)> {
        self.entries
            .iter()
            .filter(|entry| entry.occupied)
            .nth(index)
            .map(|entry| (entry.ip, entry.mac, entry.age))
    }

    pub fn report(&self) -> Report {
        Report {
            entries: self.len(),
            inserts: self.inserts,
            hits: self.hits,
            misses: self.misses,
            evictions: self.evictions,
            expiries: self.expiries,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GATEWAY: [u8; 4] = [10, 0, 2, 2];
    const DNS: [u8; 4] = [10, 0, 2, 3];
    const MAC: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];
    const OTHER: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x03];

    #[test]
    fn an_inserted_address_is_found_again() {
        let _lock = crate::test_lock::acquire();
        let mut cache = Cache::new();
        assert!(cache.is_empty());
        assert_eq!(cache.lookup(GATEWAY), None);
        assert_eq!(cache.report().misses, 1);

        cache.insert(GATEWAY, MAC);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.lookup(GATEWAY), Some(MAC));
        assert_eq!(cache.report().hits, 1);
        assert_eq!(cache.report().inserts, 1);
        // Looking up something else is still a miss.
        assert_eq!(cache.lookup(DNS), None);
        assert_eq!(cache.report().misses, 2);
    }

    #[test]
    fn a_repeated_answer_replaces_rather_than_duplicates() {
        let _lock = crate::test_lock::acquire();
        let mut cache = Cache::new();
        cache.insert(GATEWAY, MAC);
        cache.insert(GATEWAY, OTHER);
        assert_eq!(cache.len(), 1, "the same address must not take two slots");
        assert_eq!(cache.lookup(GATEWAY), Some(OTHER));
        assert_eq!(cache.report().evictions, 0);
    }

    #[test]
    fn the_oldest_entry_is_evicted_when_the_table_is_full() {
        let _lock = crate::test_lock::acquire();
        let mut cache = Cache::new();
        // Fill the table, ageing between inserts so the first is the oldest.
        for index in 0..ENTRIES {
            cache.insert([10, 0, 2, index as u8 + 1], MAC);
            cache.age();
        }
        assert_eq!(cache.len(), ENTRIES);
        // The first address is now the oldest, so it goes.
        cache.insert([10, 0, 9, 9], MAC);
        assert_eq!(cache.len(), ENTRIES, "the table never grows past its size");
        assert_eq!(cache.peek([10, 0, 2, 1]), None, "the oldest must be the one evicted");
        assert_eq!(cache.peek([10, 0, 9, 9]), Some(MAC));
        assert_eq!(cache.report().evictions, 1);
    }

    #[test]
    fn a_free_slot_is_used_before_anything_is_evicted() {
        let _lock = crate::test_lock::acquire();
        let mut cache = Cache::new();
        cache.insert(GATEWAY, MAC);
        // Age the only entry well past the others, then add a second.
        for _ in 0..(MAX_AGE - 1) {
            cache.age();
        }
        cache.insert(DNS, OTHER);
        // The table had a free slot, so nothing was evicted even though the
        // first entry is nearly expired.
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.report().evictions, 0);
        assert_eq!(cache.peek(GATEWAY), Some(MAC));
    }

    #[test]
    fn entries_expire_when_they_are_not_used() {
        let _lock = crate::test_lock::acquire();
        let mut cache = Cache::new();
        cache.insert(GATEWAY, MAC);
        for _ in 0..(MAX_AGE - 1) {
            cache.age();
        }
        // One short of the limit, still there.
        assert_eq!(cache.peek(GATEWAY), Some(MAC));
        cache.age();
        assert_eq!(cache.peek(GATEWAY), None, "the entry must expire at the limit");
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.report().expiries, 1);
    }

    #[test]
    fn looking_up_an_entry_keeps_it_alive() {
        let _lock = crate::test_lock::acquire();
        let mut cache = Cache::new();
        cache.insert(GATEWAY, MAC);
        // Age it to the brink, use it, and it should survive another full term.
        for _ in 0..(MAX_AGE - 1) {
            cache.age();
        }
        assert_eq!(cache.lookup(GATEWAY), Some(MAC));
        for _ in 0..(MAX_AGE - 1) {
            cache.age();
        }
        assert_eq!(cache.peek(GATEWAY), Some(MAC), "a used entry must not expire");
        assert_eq!(cache.report().expiries, 0);
    }

    #[test]
    fn clearing_empties_the_table_but_not_the_counters() {
        let _lock = crate::test_lock::acquire();
        let mut cache = Cache::new();
        cache.insert(GATEWAY, MAC);
        cache.lookup(GATEWAY);
        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.lookup(GATEWAY), None);
        // The counters describe what happened, not what is stored.
        assert_eq!(cache.report().inserts, 1);
        assert_eq!(cache.report().hits, 1);
    }

    #[test]
    fn entries_can_be_walked_for_reporting() {
        let _lock = crate::test_lock::acquire();
        let mut cache = Cache::new();
        cache.insert(GATEWAY, MAC);
        cache.insert(DNS, OTHER);
        let mut seen = 0;
        while let Some((ip, mac, age)) = cache.get(seen) {
            assert!(ip == GATEWAY || ip == DNS);
            assert!(mac == MAC || mac == OTHER);
            assert_eq!(age, 0);
            seen += 1;
        }
        assert_eq!(seen, 2);
        assert!(cache.get(2).is_none());
    }

    #[test]
    fn the_table_never_holds_more_than_its_size() {
        let _lock = crate::test_lock::acquire();
        let mut cache = Cache::new();
        for index in 0..(ENTRIES * 4) {
            cache.insert([10, 0, 2, index as u8], MAC);
            assert!(cache.len() <= ENTRIES, "table overflowed at insert {index}");
        }
        assert_eq!(cache.len(), ENTRIES);
        assert_eq!(cache.report().evictions as usize, ENTRIES * 4 - ENTRIES);
    }
}

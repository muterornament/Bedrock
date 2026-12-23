//! A fixed table of transport endpoints and the rule that matches a datagram to
//! one of them.
//!
//! Frames are classified now, but nothing owns a port: a received UDP datagram
//! is counted and dropped, because there is no record of anyone waiting for it.
//! This is that record.
//!
//! The matching rule is the part worth being explicit about. A bound endpoint
//! takes traffic from any peer on its port; a connected one takes traffic only
//! from the peer it was connected to. When both exist on the same port, the
//! specific endpoint wins — otherwise a connected socket would keep receiving
//! datagrams addressed to somebody else, which is how a stack leaks one peer's
//! data into another's buffer.
//!
//! It is a fixed array and a linear scan, for the same reason as the neighbour
//! table: eight entries do not justify an allocator.

use crate::udp;

/// Endpoints the table holds.
pub const ENDPOINTS: usize = 8;
/// A wildcard address, meaning "any peer".
pub const ANY_ADDRESS: [u8; 4] = [0; 4];
/// A wildcard port, meaning "any peer".
pub const ANY_PORT: u16 = 0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The slot is free.
    Closed,
    /// Listening on a local port, accepting any peer.
    Bound,
    /// Accepting datagrams only from one peer.
    Connected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub local_port: u16,
    pub remote_port: u16,
    pub remote_ip: [u8; 4],
    pub state: State,
    pub received: u64,
}

const CLOSED: Endpoint = Endpoint {
    local_port: 0,
    remote_port: 0,
    remote_ip: ANY_ADDRESS,
    state: State::Closed,
    received: 0,
};

/// What the table has been asked and how it answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub open: usize,
    pub bound: usize,
    pub connected: usize,
    pub binds: u64,
    pub matches: u64,
    pub misses: u64,
}

/// A fixed table of endpoints.
#[derive(Clone, Copy, Debug)]
pub struct Table {
    endpoints: [Endpoint; ENDPOINTS],
    binds: u64,
    matches: u64,
    misses: u64,
}

impl Table {
    pub const fn new() -> Self {
        Table { endpoints: [CLOSED; ENDPOINTS], binds: 0, matches: 0, misses: 0 }
    }

    /// Open a local port, accepting any peer. Returns the slot, or `None` when
    /// every slot is taken.
    pub fn bind(&mut self, local_port: u16) -> Option<usize> {
        if local_port == ANY_PORT {
            return None;
        }
        let index = self.endpoints.iter().position(|endpoint| endpoint.state == State::Closed)?;
        self.endpoints[index] = Endpoint {
            local_port,
            remote_port: ANY_PORT,
            remote_ip: ANY_ADDRESS,
            state: State::Bound,
            received: 0,
        };
        self.binds += 1;
        Some(index)
    }

    /// Narrow an endpoint to one peer. Returns false if the slot is not open.
    pub fn connect(&mut self, index: usize, remote_ip: [u8; 4], remote_port: u16) -> bool {
        let Some(endpoint) = self.endpoints.get_mut(index) else {
            return false;
        };
        if endpoint.state == State::Closed || remote_port == ANY_PORT {
            return false;
        }
        endpoint.remote_ip = remote_ip;
        endpoint.remote_port = remote_port;
        endpoint.state = State::Connected;
        true
    }

    /// Free a slot. The receive count goes with it.
    pub fn close(&mut self, index: usize) {
        if let Some(endpoint) = self.endpoints.get_mut(index) {
            *endpoint = CLOSED;
        }
    }

    /// Find the endpoint a datagram belongs to.
    ///
    /// A connected endpoint is preferred over a bound one on the same port, so
    /// traffic from the wrong peer cannot reach a connected socket.
    pub fn dispatch(
        &mut self,
        source_ip: [u8; 4],
        source_port: u16,
        destination_port: u16,
    ) -> Option<usize> {
        let mut fallback = None;
        for (index, endpoint) in self.endpoints.iter_mut().enumerate() {
            if endpoint.local_port != destination_port {
                continue;
            }
            match endpoint.state {
                State::Closed => {}
                State::Connected => {
                    if endpoint.remote_ip == source_ip && endpoint.remote_port == source_port {
                        endpoint.received += 1;
                        self.matches += 1;
                        return Some(index);
                    }
                }
                State::Bound => {
                    if fallback.is_none() {
                        fallback = Some(index);
                    }
                }
            }
        }
        if let Some(index) = fallback {
            self.endpoints[index].received += 1;
            self.matches += 1;
            return Some(index);
        }
        self.misses += 1;
        None
    }

    /// Match a received datagram, as the driver would hand it over.
    pub fn dispatch_datagram(&mut self, datagram: &udp::Datagram) -> Option<usize> {
        self.dispatch(datagram.source_ip, datagram.source_port, datagram.destination_port)
    }

    pub fn get(&self, index: usize) -> Option<Endpoint> {
        self.endpoints
            .get(index)
            .filter(|endpoint| endpoint.state != State::Closed)
            .copied()
    }

    pub fn report(&self) -> Report {
        let mut report = Report::default();
        for endpoint in self.endpoints.iter() {
            match endpoint.state {
                State::Closed => {}
                State::Bound => {
                    report.open += 1;
                    report.bound += 1;
                }
                State::Connected => {
                    report.open += 1;
                    report.connected += 1;
                }
            }
        }
        report.binds = self.binds;
        report.matches = self.matches;
        report.misses = self.misses;
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: [u8; 4] = [10, 0, 2, 2];
    const STRANGER: [u8; 4] = [10, 0, 2, 99];

    #[test]
    fn binding_opens_a_port_that_accepts_any_peer() {
        let _lock = crate::test_lock::acquire();
        let mut table = Table::new();
        let index = table.bind(53).expect("a free slot");
        let endpoint = table.get(index).expect("open");
        assert_eq!(endpoint.state, State::Bound);
        assert_eq!(endpoint.local_port, 53);
        assert_eq!(endpoint.remote_port, ANY_PORT);

        // Any source reaches a bound endpoint.
        assert_eq!(table.dispatch(PEER, 40000, 53), Some(index));
        assert_eq!(table.dispatch(STRANGER, 1234, 53), Some(index));
        assert_eq!(table.get(index).unwrap().received, 2);
        // A different port does not.
        assert_eq!(table.dispatch(PEER, 40000, 54), None);
        assert_eq!(table.report().matches, 2);
        assert_eq!(table.report().misses, 1);
    }

    #[test]
    fn connecting_narrows_the_endpoint_to_one_peer() {
        let _lock = crate::test_lock::acquire();
        let mut table = Table::new();
        let index = table.bind(49152).unwrap();
        assert!(table.connect(index, PEER, 53));
        assert_eq!(table.get(index).unwrap().state, State::Connected);

        // The peer it was connected to is accepted.
        assert_eq!(table.dispatch(PEER, 53, 49152), Some(index));
        // Anybody else is not, even on the right port.
        assert_eq!(table.dispatch(STRANGER, 53, 49152), None);
        // And the right host on the wrong port is not either.
        assert_eq!(table.dispatch(PEER, 54, 49152), None);
    }

    #[test]
    fn a_connected_endpoint_beats_a_bound_one_on_the_same_port() {
        let _lock = crate::test_lock::acquire();
        let mut table = Table::new();
        // The bound endpoint is created first, so a scan that returned the
        // first match would hand the datagram to the wrong one.
        let listening = table.bind(49152).unwrap();
        let connected = table.bind(49152).unwrap();
        assert!(table.connect(connected, PEER, 53));
        assert_ne!(listening, connected);

        assert_eq!(table.dispatch(PEER, 53, 49152), Some(connected));
        // A stranger still reaches the bound one.
        assert_eq!(table.dispatch(STRANGER, 53, 49152), Some(listening));
        assert_eq!(table.get(connected).unwrap().received, 1);
        assert_eq!(table.get(listening).unwrap().received, 1);
    }

    #[test]
    fn closing_frees_the_slot() {
        let _lock = crate::test_lock::acquire();
        let mut table = Table::new();
        let index = table.bind(53).unwrap();
        assert_eq!(table.report().open, 1);
        table.close(index);
        assert!(table.get(index).is_none());
        assert_eq!(table.report().open, 0);
        assert_eq!(table.dispatch(PEER, 1, 53), None);
        // The slot can be reused.
        assert_eq!(table.bind(53), Some(index));
    }

    #[test]
    fn the_table_never_holds_more_than_its_size() {
        let _lock = crate::test_lock::acquire();
        let mut table = Table::new();
        for port in 0..ENDPOINTS as u16 {
            assert!(table.bind(1000 + port).is_some(), "slot {port}");
        }
        assert_eq!(table.bind(9999), None, "a full table must refuse");
        assert_eq!(table.report().open, ENDPOINTS);
        // Closing one makes room again.
        table.close(0);
        assert!(table.bind(9999).is_some());
    }

    #[test]
    fn a_wildcard_port_cannot_be_bound() {
        let _lock = crate::test_lock::acquire();
        let mut table = Table::new();
        assert_eq!(table.bind(ANY_PORT), None, "port zero is not a port");
        assert_eq!(table.report().open, 0);
        assert_eq!(table.report().binds, 0);
    }

    #[test]
    fn connecting_needs_an_open_slot_and_a_real_remote_port() {
        let _lock = crate::test_lock::acquire();
        let mut table = Table::new();
        let index = table.bind(49152).unwrap();
        assert!(!table.connect(index, PEER, ANY_PORT), "a remote port is required");
        assert!(!table.connect(index + 1, PEER, 53), "no such slot");
        assert!(!table.connect(ENDPOINTS, PEER, 53), "past the end");
        // A closed slot cannot be connected either.
        table.close(index);
        assert!(!table.connect(index, PEER, 53));
        assert_eq!(table.report().connected, 0);
    }

    #[test]
    fn the_report_counts_what_is_open_and_what_was_asked() {
        let _lock = crate::test_lock::acquire();
        let mut table = Table::new();
        let first = table.bind(53).unwrap();
        let second = table.bind(49152).unwrap();
        table.connect(second, PEER, 53);
        table.dispatch(PEER, 53, 49152);
        table.dispatch(PEER, 1, 53);
        table.dispatch(PEER, 1, 9999);

        let report = table.report();
        assert_eq!(report.open, 2);
        assert_eq!(report.bound, 1);
        assert_eq!(report.connected, 1);
        assert_eq!(report.binds, 2);
        assert_eq!(report.matches, 2);
        assert_eq!(report.misses, 1);
        assert_eq!(table.get(first).unwrap().received, 1);
    }

    #[test]
    fn a_received_datagram_is_matched_by_its_fields() {
        let _lock = crate::test_lock::acquire();
        let mut table = Table::new();
        let index = table.bind(53).unwrap();
        let datagram = udp::Datagram {
            source_ip: PEER,
            destination_ip: [10, 0, 2, 15],
            source_port: 5353,
            destination_port: 53,
            payload_offset: 0,
            payload_bytes: 0,
        };
        assert_eq!(table.dispatch_datagram(&datagram), Some(index));

        let elsewhere = udp::Datagram { destination_port: 54, ..datagram };
        assert_eq!(table.dispatch_datagram(&elsewhere), None);
    }
}

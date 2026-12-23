//! TCP segments, sequence arithmetic, and the connection state machine.
//!
//! TCP is the first layer here where a mistake is not a wrong checksum but a
//! connection that never opens, and the two things that cause that are the
//! ones this module isolates and tests directly:
//!
//! * **Sequence arithmetic wraps.** Sequence numbers are 32-bit and compare
//!   modulo 2^32, so `a < b` is wrong across the wrap. Every comparison here
//!   goes through `before`, which uses the RFC 1982 rule.
//! * **State transitions are conditional.** A SYN-ACK only moves the connection
//!   to established if it acknowledges the exact sequence number we sent.
//!
//! The header layout, the checksum and the state machine are all pure, so they
//! are tested on the host. Nothing here performs I/O; the driver supplies the
//! segments and carries out the actions.

use crate::ipv4;

/// Protocol number of TCP.
pub const PROTOCOL_TCP: u8 = 6;
/// Bytes of TCP header with no options.
pub const HEADER_BYTES: usize = 20;
/// EtherType of IPv4.
pub const ETHERTYPE_IPV4: u16 = 0x0800;
/// Bytes of Ethernet header.
pub const ETHERNET_BYTES: usize = 14;
/// Bytes of IPv4 header with no options.
pub const IPV4_BYTES: usize = 20;
/// Smallest frame carrying an empty segment.
pub const MIN_FRAME_BYTES: usize = ETHERNET_BYTES + IPV4_BYTES + HEADER_BYTES;
/// First byte of an IPv4 header: version 4, five words.
pub const VERSION_IHL: u8 = 0x45;
/// Data offset and reserved bits for a twenty-byte header: five words.
pub const DATA_OFFSET: u8 = 0x50;
/// Hops a segment starts with.
pub const DEFAULT_TTL: u8 = 64;
/// Window we advertise, in bytes.
pub const WINDOW: u16 = 4096;

pub const FLAG_FIN: u8 = 0x01;
pub const FLAG_SYN: u8 = 0x02;
pub const FLAG_RST: u8 = 0x04;
pub const FLAG_PSH: u8 = 0x08;
pub const FLAG_ACK: u8 = 0x10;

/// Half the sequence space. Comparisons are modulo this.
const SEQUENCE_HALF: u32 = 0x8000_0000;

/// Whether `a` comes before `b` in sequence space.
///
/// Plain integer comparison is wrong across the wrap: 0xffff_fff0 is before
/// 0x0000_0010 in a live connection. The distance between them decides, and a
/// distance of exactly half the space is ambiguous, so it is treated as "not
/// before" rather than guessed.
pub fn before(a: u32, b: u32) -> bool {
    let distance = b.wrapping_sub(a);
    distance != 0 && distance < SEQUENCE_HALF
}

/// Whether `a` is at or before `b` in sequence space.
pub fn at_or_before(a: u32, b: u32) -> bool {
    a == b || before(a, b)
}

/// A received segment, once it has been checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub source_port: u16,
    pub destination_port: u16,
    pub sequence: u32,
    pub acknowledgement: u32,
    pub flags: u8,
    pub window: u16,
    pub payload_offset: usize,
    pub payload_bytes: usize,
}

impl Segment {
    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    /// Sequence space this segment consumes: the payload plus the SYN and FIN
    /// flags, each of which occupies one number.
    pub fn advance(&self) -> u32 {
        let mut advance = self.payload_bytes as u32;
        if self.has(FLAG_SYN) {
            advance += 1;
        }
        if self.has(FLAG_FIN) {
            advance += 1;
        }
        advance
    }
}

/// The TCP checksum, over the IPv4 pseudo-header and the whole segment.
pub fn checksum(source: [u8; 4], destination: [u8; 4], segment: &[u8]) -> u16 {
    ipv4::pseudo_checksum(PROTOCOL_TCP, source, destination, segment)
}

fn put(frame: &mut [u8], offset: usize, value: &[u8]) -> Option<()> {
    frame.get_mut(offset..offset + value.len())?.copy_from_slice(value);
    Some(())
}

fn read_u16(frame: &[u8], offset: usize) -> Option<u16> {
    let bytes = frame.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_u32(frame: &[u8], offset: usize) -> Option<u32> {
    let bytes = frame.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_array<const N: usize>(frame: &[u8], offset: usize) -> Option<[u8; N]> {
    let bytes = frame.get(offset..offset + N)?;
    let mut value = [0u8; N];
    value.copy_from_slice(bytes);
    Some(value)
}

/// Write one segment. Returns the frame length.
#[allow(clippy::too_many_arguments)]
pub fn build(
    frame: &mut [u8],
    source_mac: [u8; 6],
    target_mac: [u8; 6],
    source_ip: [u8; 4],
    target_ip: [u8; 4],
    source_port: u16,
    destination_port: u16,
    sequence: u32,
    acknowledgement: u32,
    flags: u8,
    window: u16,
    payload: &[u8],
) -> Option<usize> {
    let segment_bytes = HEADER_BYTES.checked_add(payload.len())?;
    if segment_bytes > usize::from(u16::MAX) {
        return None;
    }
    let total = MIN_FRAME_BYTES + payload.len();
    if frame.len() < total {
        return None;
    }
    put(frame, 0, &target_mac)?;
    put(frame, 6, &source_mac)?;
    put(frame, 12, &ETHERTYPE_IPV4.to_be_bytes())?;

    let ip = ETHERNET_BYTES;
    put(frame, ip, &[VERSION_IHL, 0])?;
    put(frame, ip + 2, &((IPV4_BYTES + segment_bytes) as u16).to_be_bytes())?;
    put(frame, ip + 4, &0u16.to_be_bytes())?;
    put(frame, ip + 6, &0u16.to_be_bytes())?;
    put(frame, ip + 8, &[DEFAULT_TTL, PROTOCOL_TCP])?;
    put(frame, ip + 10, &0u16.to_be_bytes())?;
    put(frame, ip + 12, &source_ip)?;
    put(frame, ip + 16, &target_ip)?;
    let header = ipv4::checksum(frame.get(ip..ip + IPV4_BYTES)?);
    put(frame, ip + 10, &header.to_be_bytes())?;

    let tcp = ip + IPV4_BYTES;
    put(frame, tcp, &source_port.to_be_bytes())?;
    put(frame, tcp + 2, &destination_port.to_be_bytes())?;
    put(frame, tcp + 4, &sequence.to_be_bytes())?;
    put(frame, tcp + 8, &acknowledgement.to_be_bytes())?;
    put(frame, tcp + 12, &[DATA_OFFSET, flags])?;
    put(frame, tcp + 14, &window.to_be_bytes())?;
    put(frame, tcp + 16, &0u16.to_be_bytes())?; // checksum, filled below
    put(frame, tcp + 18, &0u16.to_be_bytes())?; // urgent pointer
    put(frame, tcp + HEADER_BYTES, payload)?;
    let sum = checksum(source_ip, target_ip, frame.get(tcp..total)?);
    put(frame, tcp + 16, &sum.to_be_bytes())?;
    Some(total)
}

/// Read a segment, checking the IPv4 header, both checksums and the lengths.
pub fn parse(frame: &[u8]) -> Option<Segment> {
    if frame.len() < MIN_FRAME_BYTES {
        return None;
    }
    if read_u16(frame, 12)? != ETHERTYPE_IPV4 {
        return None;
    }
    let version = frame.get(ETHERNET_BYTES)? >> 4;
    let words = frame.get(ETHERNET_BYTES)? & 0x0f;
    if version != 4 || words < 5 {
        return None;
    }
    let header_bytes = usize::from(words) * 4;
    let ip_total = usize::from(read_u16(frame, ETHERNET_BYTES + 2)?);
    if ip_total < header_bytes + HEADER_BYTES || ETHERNET_BYTES + ip_total > frame.len() {
        return None;
    }
    if *frame.get(ETHERNET_BYTES + 9)? != PROTOCOL_TCP {
        return None;
    }
    let header = frame.get(ETHERNET_BYTES..ETHERNET_BYTES + header_bytes)?;
    if ipv4::checksum(header) != 0 {
        return None;
    }
    let source_ip = read_array(frame, ETHERNET_BYTES + 12)?;
    let destination_ip = read_array(frame, ETHERNET_BYTES + 16)?;

    let tcp = ETHERNET_BYTES + header_bytes;
    let data_offset = usize::from(*frame.get(tcp + 12)? >> 4) * 4;
    if data_offset < HEADER_BYTES || tcp + data_offset > ETHERNET_BYTES + ip_total {
        return None;
    }
    let segment_bytes = ETHERNET_BYTES + ip_total - tcp;
    let segment = frame.get(tcp..tcp + segment_bytes)?;
    if checksum(source_ip, destination_ip, segment) != 0 {
        return None;
    }
    Some(Segment {
        source_port: read_u16(frame, tcp)?,
        destination_port: read_u16(frame, tcp + 2)?,
        sequence: read_u32(frame, tcp + 4)?,
        acknowledgement: read_u32(frame, tcp + 8)?,
        flags: *frame.get(tcp + 13)?,
        window: read_u16(frame, tcp + 14)?,
        payload_offset: tcp + data_offset,
        payload_bytes: segment_bytes - data_offset,
    })
}

/// Where a connection is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Closed,
    SynSent,
    Established,
    FinWait1,
    FinWait2,
    Closing,
    TimeWait,
    CloseWait,
    LastAck,
}

/// What the caller should do in response to a transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Nothing to send.
    None,
    /// Send a segment with these fields and no payload.
    Send { flags: u8, sequence: u32, acknowledgement: u32 },
    /// The connection is open.
    Established,
    /// A reset arrived or was sent.
    Reset,
    /// The connection is finished.
    Closed,
}

/// One connection's state and sequence bookkeeping.
///
/// This models the client side of an open and both sides of a close. It does
/// not model simultaneous opens, retransmission or the TIME-WAIT timer, and it
/// says so rather than pretending otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Connection {
    pub state: State,
    pub local_port: u16,
    pub remote_port: u16,
    /// Next sequence number to send.
    pub send_next: u32,
    /// Oldest sequence number not yet acknowledged.
    pub send_unack: u32,
    /// Next sequence number expected from the peer.
    pub receive_next: u32,
    pub remote_window: u16,
}

impl Connection {
    pub const fn new(local_port: u16, remote_port: u16, initial_sequence: u32) -> Self {
        Connection {
            state: State::Closed,
            local_port,
            remote_port,
            send_next: initial_sequence,
            send_unack: initial_sequence,
            receive_next: 0,
            remote_window: 0,
        }
    }

    /// Start an active open: send a SYN and wait for the answer.
    pub fn open(&mut self) -> Action {
        if self.state != State::Closed {
            return Action::None;
        }
        let sequence = self.send_next;
        self.send_next = self.send_next.wrapping_add(1);
        self.send_unack = sequence;
        self.state = State::SynSent;
        Action::Send { flags: FLAG_SYN, sequence, acknowledgement: 0 }
    }

    /// Start a close from an established connection.
    pub fn close(&mut self) -> Action {
        match self.state {
            State::Established => {
                let sequence = self.send_next;
                self.send_next = self.send_next.wrapping_add(1);
                self.state = State::FinWait1;
                Action::Send {
                    flags: FLAG_FIN | FLAG_ACK,
                    sequence,
                    acknowledgement: self.receive_next,
                }
            }
            // The peer closed first, so this is the second half of the close.
            State::CloseWait => {
                let sequence = self.send_next;
                self.send_next = self.send_next.wrapping_add(1);
                self.state = State::LastAck;
                Action::Send {
                    flags: FLAG_FIN | FLAG_ACK,
                    sequence,
                    acknowledgement: self.receive_next,
                }
            }
            _ => Action::None,
        }
    }

    /// Fold a received segment into the state and say what to do next.
    pub fn on_segment(&mut self, segment: &Segment) -> Action {
        if segment.has(FLAG_RST) {
            self.state = State::Closed;
            return Action::Reset;
        }
        self.remote_window = segment.window;

        match self.state {
            State::SynSent => {
                // A SYN-ACK only completes the open if it acknowledges the SYN
                // we sent. Anything else is not a reply to this connection.
                // The peer must acknowledge the SYN itself, which is the
                // sequence number just past the one we sent.
                if segment.has(FLAG_SYN) && segment.has(FLAG_ACK) && segment.acknowledgement == self.send_next {
                    self.send_unack = segment.acknowledgement;
                    self.receive_next = segment.sequence.wrapping_add(1);
                    self.state = State::Established;
                    return Action::Established;
                }
                if segment.has(FLAG_ACK) && !segment.has(FLAG_SYN) {
                    self.state = State::Closed;
                    return Action::Reset;
                }
                Action::None
            }
            State::Established => {
                let mut acknowledged = false;
                if segment.has(FLAG_ACK) && segment.acknowledgement == self.send_next {
                    self.send_unack = segment.acknowledgement;
                    acknowledged = true;
                }
                if segment.sequence != self.receive_next {
                    // Out of order: acknowledge what we expect and drop it.
                    return Action::Send {
                        flags: FLAG_ACK,
                        sequence: self.send_next,
                        acknowledgement: self.receive_next,
                    };
                }
                self.receive_next = self.receive_next.wrapping_add(segment.advance());
                if segment.has(FLAG_FIN) {
                    self.state = State::CloseWait;
                }
                let _ = acknowledged;
                Action::Send {
                    flags: FLAG_ACK,
                    sequence: self.send_next,
                    acknowledgement: self.receive_next,
                }
            }
            State::FinWait1 => {
                // Our FIN is acknowledged once the peer acknowledges send_next.
                if segment.has(FLAG_ACK) && segment.acknowledgement == self.send_next {
                    self.send_unack = segment.acknowledgement;
                    self.state = State::FinWait2;
                }
                if segment.has(FLAG_FIN) {
                    if segment.sequence == self.receive_next {
                        self.receive_next = self.receive_next.wrapping_add(segment.advance());
                    }
                    if self.state == State::FinWait2 {
                        self.state = State::TimeWait;
                    } else {
                        self.state = State::Closing;
                    }
                    return Action::Send {
                        flags: FLAG_ACK,
                        sequence: self.send_next,
                        acknowledgement: self.receive_next,
                    };
                }
                Action::None
            }
            State::FinWait2 => {
                if segment.has(FLAG_FIN) {
                    if segment.sequence == self.receive_next {
                        self.receive_next = self.receive_next.wrapping_add(segment.advance());
                    }
                    self.state = State::TimeWait;
                    return Action::Send {
                        flags: FLAG_ACK,
                        sequence: self.send_next,
                        acknowledgement: self.receive_next,
                    };
                }
                Action::None
            }
            State::Closing => {
                if segment.has(FLAG_ACK) && segment.acknowledgement == self.send_next {
                    self.state = State::TimeWait;
                }
                Action::None
            }
            State::LastAck => {
                if segment.has(FLAG_ACK) && segment.acknowledgement == self.send_next {
                    self.state = State::Closed;
                    return Action::Closed;
                }
                Action::None
            }
            State::TimeWait => {
                if segment.has(FLAG_FIN) {
                    return Action::Send {
                        flags: FLAG_ACK,
                        sequence: self.send_next,
                        acknowledgement: self.receive_next,
                    };
                }
                Action::None
            }
            State::CloseWait => Action::None,
            State::Closed => Action::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE_MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
    const PEER_MAC: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];
    const GUEST: [u8; 4] = [10, 0, 2, 15];
    const PEER: [u8; 4] = [10, 0, 2, 2];

    fn segment(flags: u8, sequence: u32, acknowledgement: u32) -> Segment {
        Segment {
            source_port: 80,
            destination_port: 49152,
            sequence,
            acknowledgement,
            flags,
            window: 8192,
            payload_offset: 0,
            payload_bytes: 0,
        }
    }

    fn frame(flags: u8, sequence: u32, acknowledgement: u32, payload: &[u8]) -> [u8; MIN_FRAME_BYTES + 8] {
        let mut frame = [0u8; MIN_FRAME_BYTES + 8];
        build(
            &mut frame, SOURCE_MAC, PEER_MAC, GUEST, PEER, 49152, 80,
            sequence, acknowledgement, flags, WINDOW, payload,
        )
        .expect("built");
        frame
    }

    #[test]
    fn sequence_comparison_wraps() {
        let _lock = crate::test_lock::acquire();
        // Ordinary ordering.
        assert!(before(1, 2));
        assert!(!before(2, 1));
        assert!(!before(5, 5));
        // Across the wrap, where plain integer comparison is wrong.
        assert!(before(0xffff_fff0, 0x0000_0010));
        assert!(!before(0x0000_0010, 0xffff_fff0));
        // Exactly half the space apart is ambiguous, and is not "before".
        assert!(!before(0, SEQUENCE_HALF));
        assert!(!before(SEQUENCE_HALF, 0));
        // One less than half still is.
        assert!(before(0, SEQUENCE_HALF - 1));
        assert!(at_or_before(7, 7));
        assert!(at_or_before(7, 8));
        assert!(!at_or_before(8, 7));
    }

    #[test]
    fn a_segment_consumes_sequence_space_for_its_flags() {
        let _lock = crate::test_lock::acquire();
        let mut segment = segment(0, 0, 0);
        assert_eq!(segment.advance(), 0);
        segment.flags = FLAG_SYN;
        assert_eq!(segment.advance(), 1);
        segment.flags = FLAG_FIN;
        assert_eq!(segment.advance(), 1);
        segment.flags = FLAG_SYN | FLAG_FIN;
        assert_eq!(segment.advance(), 2);
        segment.flags = FLAG_ACK;
        segment.payload_bytes = 100;
        assert_eq!(segment.advance(), 100);
        segment.flags = FLAG_ACK | FLAG_FIN;
        assert_eq!(segment.advance(), 101);
    }

    #[test]
    fn a_segment_round_trips_through_the_header() {
        let _lock = crate::test_lock::acquire();
        let built = frame(FLAG_ACK | FLAG_PSH, 0x1122_3344, 0x5566_7788, b"hello");
        let length = MIN_FRAME_BYTES + 5;
        let parsed = parse(&built[..length]).expect("valid segment");
        assert_eq!(parsed.source_port, 49152);
        assert_eq!(parsed.destination_port, 80);
        assert_eq!(parsed.sequence, 0x1122_3344);
        assert_eq!(parsed.acknowledgement, 0x5566_7788);
        assert_eq!(parsed.flags, FLAG_ACK | FLAG_PSH);
        assert_eq!(parsed.window, WINDOW);
        assert_eq!(parsed.payload_bytes, 5);
        assert_eq!(&built[parsed.payload_offset..parsed.payload_offset + 5], b"hello");
    }

    #[test]
    fn both_checksums_validate_and_corruption_is_caught() {
        let _lock = crate::test_lock::acquire();
        let built = frame(FLAG_SYN, 1, 0, b"");
        let length = MIN_FRAME_BYTES;
        assert_eq!(ipv4::checksum(&built[ETHERNET_BYTES..ETHERNET_BYTES + IPV4_BYTES]), 0);
        assert_eq!(checksum(GUEST, PEER, &built[ETHERNET_BYTES + IPV4_BYTES..length]), 0);

        let mut wrong = built;
        wrong[length - 1] ^= 0xff;
        assert_eq!(parse(&wrong[..length]), None, "bad tcp checksum");
        let mut wrong = built;
        wrong[ETHERNET_BYTES + 10] ^= 0xff;
        assert_eq!(parse(&wrong[..length]), None, "bad ip checksum");
        // A segment addressed to another host must not validate here.
        let mut moved = [0u8; MIN_FRAME_BYTES];
        build(&mut moved, SOURCE_MAC, PEER_MAC, [10, 0, 2, 99], PEER, 1, 2, 1, 0, FLAG_SYN, WINDOW, b"").unwrap();
        assert_ne!(checksum(GUEST, PEER, &moved[ETHERNET_BYTES + IPV4_BYTES..]), 0);
    }

    #[test]
    fn an_open_completes_only_on_the_right_acknowledgement() {
        let _lock = crate::test_lock::acquire();
        let mut connection = Connection::new(49152, 80, 1000);
        assert_eq!(connection.open(), Action::Send { flags: FLAG_SYN, sequence: 1000, acknowledgement: 0 });
        assert_eq!(connection.state, State::SynSent);
        assert_eq!(connection.send_next, 1001);

        // The wrong acknowledgement must not open the connection.
        let mut wrong = connection;
        assert_eq!(wrong.on_segment(&segment(FLAG_SYN | FLAG_ACK, 5000, 999)), Action::None);
        assert_eq!(wrong.state, State::SynSent);

        // The right one must.
        let mut right = connection;
        assert_eq!(right.on_segment(&segment(FLAG_SYN | FLAG_ACK, 5000, 1001)), Action::Established);
        assert_eq!(right.state, State::Established);
        assert_eq!(right.receive_next, 5001, "the peer's SYN consumes one number");
        assert_eq!(right.send_unack, 1001);
    }

    #[test]
    fn a_bare_acknowledgement_in_syn_sent_resets() {
        let _lock = crate::test_lock::acquire();
        let mut connection = Connection::new(49152, 80, 1000);
        connection.open();
        assert_eq!(connection.on_segment(&segment(FLAG_ACK, 0, 1001)), Action::Reset);
        assert_eq!(connection.state, State::Closed);
    }

    #[test]
    fn a_reset_closes_from_any_state() {
        let _lock = crate::test_lock::acquire();
        let mut connection = Connection::new(49152, 80, 1000);
        connection.open();
        assert_eq!(connection.on_segment(&segment(FLAG_RST, 0, 0)), Action::Reset);
        assert_eq!(connection.state, State::Closed);

        let mut established = Connection::new(49152, 80, 1000);
        established.open();
        established.on_segment(&segment(FLAG_SYN | FLAG_ACK, 5000, 1001));
        assert_eq!(established.state, State::Established);
        assert_eq!(established.on_segment(&segment(FLAG_RST, 0, 0)), Action::Reset);
        assert_eq!(established.state, State::Closed);
    }

    /// Drive a connection to established with the peer's initial sequence 5000.
    fn established() -> Connection {
        let mut connection = Connection::new(49152, 80, 1000);
        connection.open();
        connection.on_segment(&segment(FLAG_SYN | FLAG_ACK, 5000, 1001));
        assert_eq!(connection.state, State::Established);
        connection
    }

    #[test]
    fn data_advances_the_receive_sequence() {
        let _lock = crate::test_lock::acquire();
        let mut connection = established();
        let mut data = segment(FLAG_ACK | FLAG_PSH, 5001, 1001);
        data.payload_bytes = 10;
        assert_eq!(
            connection.on_segment(&data),
            Action::Send { flags: FLAG_ACK, sequence: 1001, acknowledgement: 5011 }
        );
        assert_eq!(connection.receive_next, 5011);
        assert_eq!(connection.state, State::Established);
    }

    #[test]
    fn an_out_of_order_segment_is_acknowledged_and_dropped() {
        let _lock = crate::test_lock::acquire();
        let mut connection = established();
        let mut early = segment(FLAG_ACK, 5005, 1001);
        early.payload_bytes = 4;
        // We expect 5001, so this is acknowledged with what we do expect and
        // the receive sequence must not move.
        assert_eq!(
            connection.on_segment(&early),
            Action::Send { flags: FLAG_ACK, sequence: 1001, acknowledgement: 5001 }
        );
        assert_eq!(connection.receive_next, 5001);
    }

    #[test]
    fn an_active_close_walks_through_fin_wait() {
        let _lock = crate::test_lock::acquire();
        let mut connection = established();
        assert_eq!(
            connection.close(),
            Action::Send { flags: FLAG_FIN | FLAG_ACK, sequence: 1001, acknowledgement: 5001 }
        );
        assert_eq!(connection.state, State::FinWait1);
        assert_eq!(connection.send_next, 1002);

        // The peer acknowledges our FIN.
        connection.on_segment(&segment(FLAG_ACK, 5001, 1002));
        assert_eq!(connection.state, State::FinWait2);

        // Then it closes its own side.
        assert_eq!(
            connection.on_segment(&segment(FLAG_FIN | FLAG_ACK, 5001, 1002)),
            Action::Send { flags: FLAG_ACK, sequence: 1002, acknowledgement: 5002 }
        );
        assert_eq!(connection.state, State::TimeWait);
        assert_eq!(connection.receive_next, 5002);
    }

    #[test]
    fn a_passive_close_walks_through_close_wait() {
        let _lock = crate::test_lock::acquire();
        let mut connection = established();
        // The peer closes first.
        assert_eq!(
            connection.on_segment(&segment(FLAG_FIN | FLAG_ACK, 5001, 1001)),
            Action::Send { flags: FLAG_ACK, sequence: 1001, acknowledgement: 5002 }
        );
        assert_eq!(connection.state, State::CloseWait);

        // Our side closes second.
        assert_eq!(
            connection.close(),
            Action::Send { flags: FLAG_FIN | FLAG_ACK, sequence: 1001, acknowledgement: 5002 }
        );
        assert_eq!(connection.state, State::LastAck);

        // And the last acknowledgement finishes it.
        assert_eq!(connection.on_segment(&segment(FLAG_ACK, 5002, 1002)), Action::Closed);
        assert_eq!(connection.state, State::Closed);
    }

    #[test]
    fn a_fin_arriving_before_our_own_is_acknowledged_goes_to_closing() {
        let _lock = crate::test_lock::acquire();
        let mut connection = established();
        connection.close();
        assert_eq!(connection.state, State::FinWait1);
        // The peer's FIN arrives without acknowledging ours.
        assert_eq!(
            connection.on_segment(&segment(FLAG_FIN | FLAG_ACK, 5001, 1001)),
            Action::Send { flags: FLAG_ACK, sequence: 1002, acknowledgement: 5002 }
        );
        assert_eq!(connection.state, State::Closing);
        // Its acknowledgement of our FIN finishes the exchange.
        connection.on_segment(&segment(FLAG_ACK, 5002, 1002));
        assert_eq!(connection.state, State::TimeWait);
    }

    #[test]
    fn opening_or_closing_in_the_wrong_state_does_nothing() {
        let _lock = crate::test_lock::acquire();
        let mut connection = Connection::new(49152, 80, 1000);
        // Closing before opening is meaningless.
        assert_eq!(connection.close(), Action::None);
        assert_eq!(connection.state, State::Closed);
        // Opening twice does not send a second SYN.
        connection.open();
        assert_eq!(connection.open(), Action::None);
        assert_eq!(connection.send_next, 1001, "the sequence must not advance twice");
    }
}

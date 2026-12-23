//! Ethernet frame headers and frame classification.
//!
//! Everything below this reads a frame that has already been assumed to be the
//! right kind. Nothing said which kind it was — the ARP probe handed every
//! received frame to the ARP parser and the echo probe handed every frame to the
//! ICMP parser, each relying on the parser to reject what it did not expect.
//! That works, but it means the kernel has no idea what is arriving on the wire,
//! and a frame that is neither is silently dropped by two parsers in turn.
//!
//! This module answers the question once: what is this frame? It validates the
//! header, extracts the EtherType, and for IPv4 peeks at the protocol byte. It
//! is a pure function over a byte slice, so it is tested on the host.

/// Bytes of Ethernet header.
pub const HEADER_BYTES: usize = 14;
/// Smallest frame on the wire, without the trailing checksum: 64 bytes less the
/// four the hardware strips.
pub const MIN_FRAME_BYTES: usize = 60;
/// Every station on the link.
pub const BROADCAST: [u8; 6] = [0xff; 6];

pub const ETHERTYPE_IPV4: u16 = 0x0800;
pub const ETHERTYPE_ARP: u16 = 0x0806;
pub const ETHERTYPE_IPV6: u16 = 0x86dd;
/// A tag header, which carries a VLAN identifier before the real EtherType.
pub const ETHERTYPE_VLAN: u16 = 0x8100;

pub const PROTOCOL_ICMP: u8 = 1;
pub const PROTOCOL_TCP: u8 = 6;
pub const PROTOCOL_UDP: u8 = 17;

/// The addresses and type at the front of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub destination: [u8; 6],
    pub source: [u8; 6],
    pub ethertype: u16,
}

/// What a frame carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Arp,
    /// IPv4, with the protocol number from its header.
    Ipv4 { protocol: u8 },
    Ipv6,
    /// A tagged frame, or a type this kernel does not handle.
    Other(u16),
}

pub fn is_broadcast(address: [u8; 6]) -> bool {
    address == BROADCAST
}

/// Whether an address belongs to a single station. The low bit of the first
/// octet marks multicast, and broadcast is multicast too.
pub fn is_unicast(address: [u8; 6]) -> bool {
    address[0] & 1 == 0
}

/// Whether a frame is addressed to us, or to everyone.
///
/// A frame for another station is not an error — a real link carries traffic
/// for other hosts — so this is used to filter, not to reject.
pub fn is_for_us(header: &Header, ours: [u8; 6]) -> bool {
    is_broadcast(header.destination) || header.destination == ours
}

/// Read the header, checking only that the frame is long enough to hold it.
pub fn header(frame: &[u8]) -> Option<Header> {
    if frame.len() < HEADER_BYTES {
        return None;
    }
    let mut destination = [0u8; 6];
    destination.copy_from_slice(&frame[0..6]);
    let mut source = [0u8; 6];
    source.copy_from_slice(&frame[6..12]);
    Some(Header {
        destination,
        source,
        ethertype: u16::from_be_bytes([frame[12], frame[13]]),
    })
}

/// The bytes after the header.
pub fn payload(frame: &[u8]) -> Option<&[u8]> {
    frame.get(HEADER_BYTES..)
}

/// Read the header and say what the frame carries.
///
/// An IPv4 frame is only classified once its header is long enough to hold the
/// protocol byte; a truncated one is reported as the bare EtherType rather than
/// guessed at.
pub fn classify(frame: &[u8]) -> Option<(Header, Kind)> {
    let header = header(frame)?;
    let kind = match header.ethertype {
        ETHERTYPE_ARP => Kind::Arp,
        ETHERTYPE_IPV6 => Kind::Ipv6,
        ETHERTYPE_VLAN => Kind::Other(ETHERTYPE_VLAN),
        ETHERTYPE_IPV4 => {
            // The protocol byte is the tenth of the IPv4 header.
            match frame.get(HEADER_BYTES + 9) {
                Some(&protocol) => Kind::Ipv4 { protocol },
                None => Kind::Other(ETHERTYPE_IPV4),
            }
        }
        other => Kind::Other(other),
    };
    Some((header, kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    const US: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
    const PEER: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];

    /// A frame with the given header and `extra` bytes of payload.
    fn frame(destination: [u8; 6], source: [u8; 6], ethertype: u16, extra: usize) -> [u8; 64] {
        let mut frame = [0u8; 64];
        frame[0..6].copy_from_slice(&destination);
        frame[6..12].copy_from_slice(&source);
        frame[12..14].copy_from_slice(&ethertype.to_be_bytes());
        assert!(HEADER_BYTES + extra <= frame.len());
        frame
    }

    #[test]
    fn a_header_is_read_field_by_field() {
        let _lock = crate::test_lock::acquire();
        let built = frame(US, PEER, ETHERTYPE_IPV4, 20);
        let parsed = header(&built).expect("valid header");
        assert_eq!(parsed.destination, US);
        assert_eq!(parsed.source, PEER);
        assert_eq!(parsed.ethertype, ETHERTYPE_IPV4);
        // The payload starts immediately after the header.
        assert_eq!(payload(&built).map(|bytes| bytes.len()), Some(64 - HEADER_BYTES));
        // A frame too short to hold a header is refused.
        assert!(header(&built[..HEADER_BYTES - 1]).is_none());
        assert!(header(&[]).is_none());
    }

    #[test]
    fn frames_are_classified_by_what_they_carry() {
        let _lock = crate::test_lock::acquire();
        let arp = frame(BROADCAST, US, ETHERTYPE_ARP, 28);
        assert_eq!(classify(&arp).map(|(_, kind)| kind), Some(Kind::Arp));

        let ipv6 = frame(US, PEER, ETHERTYPE_IPV6, 40);
        assert_eq!(classify(&ipv6).map(|(_, kind)| kind), Some(Kind::Ipv6));

        // IPv4 carries its protocol number where the classifier looks for it.
        for (protocol, expected) in [
            (PROTOCOL_ICMP, Kind::Ipv4 { protocol: PROTOCOL_ICMP }),
            (PROTOCOL_TCP, Kind::Ipv4 { protocol: PROTOCOL_TCP }),
            (PROTOCOL_UDP, Kind::Ipv4 { protocol: PROTOCOL_UDP }),
            (99, Kind::Ipv4 { protocol: 99 }),
        ] {
            let mut built = frame(US, PEER, ETHERTYPE_IPV4, 20);
            built[HEADER_BYTES + 9] = protocol;
            assert_eq!(classify(&built).map(|(_, kind)| kind), Some(expected));
        }

        // An unknown type is reported with its number rather than dropped.
        let other = frame(US, PEER, 0x88b5, 8);
        assert_eq!(classify(&other).map(|(_, kind)| kind), Some(Kind::Other(0x88b5)));
    }

    #[test]
    fn a_tagged_frame_is_not_silently_mistaken_for_its_contents() {
        let _lock = crate::test_lock::acquire();
        // A VLAN tag shifts the real EtherType along, so a classifier that
        // ignored it would read the tag identifier as the type.
        let tagged = frame(US, PEER, ETHERTYPE_VLAN, 20);
        assert_eq!(
            classify(&tagged).map(|(_, kind)| kind),
            Some(Kind::Other(ETHERTYPE_VLAN))
        );
    }

    #[test]
    fn a_truncated_ipv4_frame_is_not_guessed_at() {
        let _lock = crate::test_lock::acquire();
        // Long enough for the Ethernet header, too short to hold the protocol
        // byte of an IPv4 header.
        let short = frame(US, PEER, ETHERTYPE_IPV4, 8);
        assert_eq!(
            classify(&short[..HEADER_BYTES + 8]).map(|(_, kind)| kind),
            Some(Kind::Other(ETHERTYPE_IPV4))
        );
    }

    #[test]
    fn broadcast_and_unicast_are_told_apart() {
        let _lock = crate::test_lock::acquire();
        assert!(is_broadcast(BROADCAST));
        assert!(!is_broadcast(US));
        assert!(is_unicast(US), "a station address is unicast");
        assert!(is_unicast(PEER));
        assert!(!is_unicast(BROADCAST), "broadcast has the multicast bit set");
        // A multicast group address is not unicast either.
        assert!(!is_unicast([0x01, 0x00, 0x5e, 0x00, 0x00, 0x01]));
    }

    #[test]
    fn only_frames_for_us_are_accepted() {
        let _lock = crate::test_lock::acquire();
        let ours = Header { destination: US, source: PEER, ethertype: ETHERTYPE_IPV4 };
        assert!(is_for_us(&ours, US));
        assert!(!is_for_us(&ours, PEER), "someone else's frame");

        let broadcast = Header { destination: BROADCAST, source: PEER, ethertype: ETHERTYPE_ARP };
        assert!(is_for_us(&broadcast, US));
        assert!(is_for_us(&broadcast, PEER), "broadcast reaches every station");
    }

    #[test]
    fn the_minimum_frame_length_matches_the_standard() {
        let _lock = crate::test_lock::acquire();
        // 64 bytes on the wire, of which the hardware strips four for the frame
        // check sequence, leaving 60 for the driver to see.
        assert_eq!(MIN_FRAME_BYTES, 60);
        assert_eq!(HEADER_BYTES, 14);
        assert_eq!(BROADCAST, [0xff; 6]);
        assert_eq!(ETHERTYPE_IPV4, 0x0800);
        assert_eq!(ETHERTYPE_ARP, 0x0806);
        assert_eq!(ETHERTYPE_IPV6, 0x86dd);
    }
}

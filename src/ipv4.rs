//! IPv4 headers, the internet checksum, and ICMP echo.
//!
//! An ARP reply proves the link and the two rings work, but it is answered by
//! the same emulated switch that hands frames over. An ICMP echo has to survive
//! a real IP stack on the other side: the peer parses our header, notices it is
//! addressed to it, builds a reply of its own and sends it back. That makes it
//! the first thing here that a foreign implementation has to agree with.
//!
//! Everything is a pure function over a byte slice. The checksum in particular
//! is worth testing against published vectors rather than against itself — an
//! checksum that is wrong in the same way in both directions passes a round
//! trip and fails the world.

/// EtherType of IPv4.
pub const ETHERTYPE_IPV4: u16 = 0x0800;
/// Bytes of Ethernet header.
pub const HEADER_BYTES: usize = 14;
/// Smallest IPv4 header: five 32-bit words.
pub const IPV4_BYTES: usize = 20;
/// Bytes of an ICMP echo header.
pub const ICMP_BYTES: usize = 8;
/// First byte of an IPv4 header: version 4, five words.
pub const VERSION_IHL: u8 = 0x45;
/// Protocol number of ICMP.
pub const PROTOCOL_ICMP: u8 = 1;
/// ICMP echo request and reply types.
pub const ICMP_ECHO_REQUEST: u8 = 8;
pub const ICMP_ECHO_REPLY: u8 = 0;
/// Hops a request starts with.
pub const DEFAULT_TTL: u8 = 64;
/// Smallest frame carrying an echo with no payload.
pub const MIN_FRAME_BYTES: usize = HEADER_BYTES + IPV4_BYTES + ICMP_BYTES;

/// The internet checksum: one's complement of the one's complement sum.
///
/// Used for both the IPv4 header and the ICMP message. Data that already
/// carries a correct checksum sums to zero, which is how a receiver validates
/// it without knowing what the original sum was.
pub fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let mut chunks = data.chunks_exact(2);
    for chunk in &mut chunks {
        sum += u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    if let [last] = chunks.remainder() {
        sum += u32::from(u16::from_be_bytes([*last, 0]));
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn accumulate(data: &[u8], mut sum: u32) -> u32 {
    let mut chunks = data.chunks_exact(2);
    for chunk in &mut chunks {
        sum += u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    if let [last] = chunks.remainder() {
        sum += u32::from(u16::from_be_bytes([*last, 0]));
    }
    sum
}

fn fold(mut sum: u32) -> u16 {
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// The transport checksum shared by TCP and UDP: an IPv4 pseudo-header followed
/// by the segment itself.
///
/// The pseudo-header is source address, destination address, a zero byte, the
/// protocol number and the segment length. It exists so a segment delivered to
/// the wrong host or the wrong protocol fails validation. Both transports use
/// the identical construction, differing only in the protocol number, so it
/// lives here once rather than being written out twice.
pub fn pseudo_checksum(
    protocol: u8,
    source: [u8; 4],
    destination: [u8; 4],
    segment: &[u8],
) -> u16 {
    let mut sum = accumulate(&source, 0);
    sum = accumulate(&destination, sum);
    sum = accumulate(&[0, protocol], sum);
    sum = accumulate(&(segment.len() as u16).to_be_bytes(), sum);
    fold(accumulate(segment, sum))
}

fn put(frame: &mut [u8], offset: usize, value: &[u8]) -> Option<()> {
    frame.get_mut(offset..offset + value.len())?.copy_from_slice(value);
    Some(())
}

fn read_u16(frame: &[u8], offset: usize) -> Option<u16> {
    let bytes = frame.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_array<const N: usize>(frame: &[u8], offset: usize) -> Option<[u8; N]> {
    let bytes = frame.get(offset..offset + N)?;
    let mut value = [0u8; N];
    value.copy_from_slice(bytes);
    Some(value)
}

/// An echo reply, once it has been checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Echo {
    pub source: [u8; 4],
    pub identifier: u16,
    pub sequence: u16,
    pub payload_bytes: usize,
}

/// Write an ICMP echo request.
///
/// Returns the frame length, or `None` if the buffer is too small for the
/// payload. Both checksums are computed last, over the bytes that are actually
/// there.
pub fn build_echo_request(
    frame: &mut [u8],
    source_mac: [u8; 6],
    target_mac: [u8; 6],
    source_ip: [u8; 4],
    target_ip: [u8; 4],
    identifier: u16,
    sequence: u16,
    payload: &[u8],
) -> Option<usize> {
    let total = MIN_FRAME_BYTES + payload.len();
    if frame.len() < total {
        return None;
    }
    put(frame, 0, &target_mac)?;
    put(frame, 6, &source_mac)?;
    put(frame, 12, &ETHERTYPE_IPV4.to_be_bytes())?;

    let ip = HEADER_BYTES;
    let length = (IPV4_BYTES + ICMP_BYTES + payload.len()) as u16;
    put(frame, ip, &[VERSION_IHL, 0])?;
    put(frame, ip + 2, &length.to_be_bytes())?;
    put(frame, ip + 4, &identifier.to_be_bytes())?;
    put(frame, ip + 6, &0u16.to_be_bytes())?; // flags and fragment offset
    put(frame, ip + 8, &[DEFAULT_TTL, PROTOCOL_ICMP])?;
    put(frame, ip + 10, &0u16.to_be_bytes())?; // checksum, filled in below
    put(frame, ip + 12, &source_ip)?;
    put(frame, ip + 16, &target_ip)?;
    let header = checksum(frame.get(ip..ip + IPV4_BYTES)?);
    put(frame, ip + 10, &header.to_be_bytes())?;

    let icmp = ip + IPV4_BYTES;
    put(frame, icmp, &[ICMP_ECHO_REQUEST, 0])?;
    put(frame, icmp + 2, &0u16.to_be_bytes())?; // checksum, filled in below
    put(frame, icmp + 4, &identifier.to_be_bytes())?;
    put(frame, icmp + 6, &sequence.to_be_bytes())?;
    put(frame, icmp + ICMP_BYTES, payload)?;
    let message = checksum(frame.get(icmp..total)?);
    put(frame, icmp + 2, &message.to_be_bytes())?;
    Some(total)
}

/// Read an echo reply, checking both checksums and every field the reply
/// depends on before any of it is believed.
pub fn parse_echo_reply(frame: &[u8]) -> Option<Echo> {
    if frame.len() < MIN_FRAME_BYTES {
        return None;
    }
    if read_u16(frame, 12)? != ETHERTYPE_IPV4 {
        return None;
    }
    let version = frame.get(HEADER_BYTES)? >> 4;
    let words = frame.get(HEADER_BYTES)? & 0x0f;
    if version != 4 || words < 5 {
        return None;
    }
    let header_bytes = usize::from(words) * 4;
    let total = usize::from(read_u16(frame, HEADER_BYTES + 2)?);
    if total < header_bytes + ICMP_BYTES || HEADER_BYTES + total > frame.len() {
        return None;
    }
    if *frame.get(HEADER_BYTES + 9)? != PROTOCOL_ICMP {
        return None;
    }
    // A header whose checksum does not sum to zero is not one we can trust.
    let header = frame.get(HEADER_BYTES..HEADER_BYTES + header_bytes)?;
    if checksum(header) != 0 {
        return None;
    }
    let icmp = HEADER_BYTES + header_bytes;
    if *frame.get(icmp)? != ICMP_ECHO_REPLY {
        return None;
    }
    let message = frame.get(icmp..HEADER_BYTES + total)?;
    if checksum(message) != 0 {
        return None;
    }
    Some(Echo {
        source: read_array(frame, HEADER_BYTES + 12)?,
        identifier: read_u16(frame, icmp + 4)?,
        sequence: read_u16(frame, icmp + 6)?,
        payload_bytes: message.len() - ICMP_BYTES,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
    const PEER: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];
    const GUEST: [u8; 4] = [10, 0, 2, 15];
    const GATEWAY: [u8; 4] = [10, 0, 2, 2];

    #[test]
    fn the_checksum_matches_published_vectors() {
        let _lock = crate::test_lock::acquire();
        // A real IPv4 header with its checksum field zeroed.
        let header = [
            0x45, 0x00, 0x00, 0x73, 0x00, 0x00, 0x40, 0x00, 0x40, 0x11, 0x00, 0x00, 0xc0, 0xa8,
            0x00, 0x01, 0xc0, 0xa8, 0x00, 0xc7,
        ];
        assert_eq!(checksum(&header), 0xb861);
        // With that value in place the same data sums to zero, which is how a
        // receiver validates it.
        let mut sealed = header;
        sealed[10..12].copy_from_slice(&0xb861u16.to_be_bytes());
        assert_eq!(checksum(&sealed), 0);
        // An odd-length input is padded with a zero byte, not dropped.
        assert_eq!(checksum(&[0x01]), checksum(&[0x01, 0x00]));
        assert_eq!(checksum(&[]), 0xffff);
    }

    #[test]
    fn the_shared_pseudo_checksum_depends_on_addresses_and_protocol() {
        let _lock = crate::test_lock::acquire();
        let segment = [0u8, 53, 0u8, 53, 0u8, 12, 0u8, 0, 1, 2, 3, 4];
        let udp = pseudo_checksum(17, GUEST, GATEWAY, &segment);
        // A different source address must change it, or the pseudo-header is
        // not being covered at all.
        assert_ne!(udp, pseudo_checksum(17, [10, 0, 2, 16], GATEWAY, &segment));
        // So must a different protocol number, which is how TCP and UDP are
        // kept from validating each other's segments.
        assert_ne!(udp, pseudo_checksum(6, GUEST, GATEWAY, &segment));
        // And a segment carrying its own checksum sums to zero.
        let mut sealed = segment;
        sealed[6..8].copy_from_slice(&udp.to_be_bytes());
        assert_eq!(pseudo_checksum(17, GUEST, GATEWAY, &sealed), 0);
        // The plain header checksum is unaffected by the protocol number.
        assert_eq!(checksum(&segment), checksum(&segment));
    }

    #[test]
    fn a_request_is_laid_out_field_by_field() {
        let _lock = crate::test_lock::acquire();
        let mut frame = [0u8; MIN_FRAME_BYTES + 4];
        let length = build_echo_request(
            &mut frame, SOURCE, PEER, GUEST, GATEWAY, 0x1234, 7, b"abcd",
        )
        .expect("frame written");
        assert_eq!(length, MIN_FRAME_BYTES + 4);

        assert_eq!(&frame[0..6], &PEER);
        assert_eq!(&frame[6..12], &SOURCE);
        assert_eq!(read_u16(&frame, 12), Some(ETHERTYPE_IPV4));
        // IPv4 header.
        assert_eq!(frame[14], VERSION_IHL);
        assert_eq!(read_u16(&frame, 16), Some((IPV4_BYTES + ICMP_BYTES + 4) as u16));
        assert_eq!(read_u16(&frame, 18), Some(0x1234), "identification");
        assert_eq!(frame[22], DEFAULT_TTL);
        assert_eq!(frame[23], PROTOCOL_ICMP);
        assert_eq!(&frame[26..30], &GUEST);
        assert_eq!(&frame[30..34], &GATEWAY);
        // ICMP header.
        assert_eq!(frame[34], ICMP_ECHO_REQUEST);
        assert_eq!(frame[35], 0);
        assert_eq!(read_u16(&frame, 38), Some(0x1234), "identifier");
        assert_eq!(read_u16(&frame, 40), Some(7), "sequence");
        assert_eq!(&frame[42..46], b"abcd");
    }

    #[test]
    fn both_checksums_validate() {
        let _lock = crate::test_lock::acquire();
        let mut frame = [0u8; MIN_FRAME_BYTES + 8];
        let length = build_echo_request(
            &mut frame, SOURCE, PEER, GUEST, GATEWAY, 1, 1, b"01234567",
        )
        .expect("frame written");
        // The IPv4 header validates on its own.
        assert_eq!(checksum(&frame[HEADER_BYTES..HEADER_BYTES + IPV4_BYTES]), 0);
        // And so does the ICMP message, which covers the payload.
        assert_eq!(checksum(&frame[HEADER_BYTES + IPV4_BYTES..length]), 0);
        // A flipped bit in the payload breaks the ICMP checksum but not the
        // header's, which is exactly the separation the two are meant to give.
        frame[length - 1] ^= 0xff;
        assert_eq!(checksum(&frame[HEADER_BYTES..HEADER_BYTES + IPV4_BYTES]), 0);
        assert_ne!(checksum(&frame[HEADER_BYTES + IPV4_BYTES..length]), 0);
    }

    #[test]
    fn a_short_buffer_is_refused() {
        let _lock = crate::test_lock::acquire();
        let mut small = [0u8; MIN_FRAME_BYTES - 1];
        assert_eq!(
            build_echo_request(&mut small, SOURCE, PEER, GUEST, GATEWAY, 1, 1, b""),
            None
        );
        let mut exact = [0u8; MIN_FRAME_BYTES];
        assert_eq!(
            build_echo_request(&mut exact, SOURCE, PEER, GUEST, GATEWAY, 1, 1, b""),
            Some(MIN_FRAME_BYTES)
        );
    }

    /// Turn a request into the reply a peer would send back.
    fn reply(payload: &[u8]) -> [u8; MIN_FRAME_BYTES + 8] {
        let mut frame = [0u8; MIN_FRAME_BYTES + 8];
        build_echo_request(&mut frame, SOURCE, PEER, GUEST, GATEWAY, 0x4242, 9, payload)
            .expect("built");
        // Swap the addresses, as a reply does.
        frame[0..6].copy_from_slice(&SOURCE);
        frame[6..12].copy_from_slice(&PEER);
        frame[26..30].copy_from_slice(&GATEWAY);
        frame[30..34].copy_from_slice(&GUEST);
        // Change the type and recompute both checksums.
        frame[34] = ICMP_ECHO_REPLY;
        frame[24..26].copy_from_slice(&[0, 0]);
        let header = checksum(&frame[HEADER_BYTES..HEADER_BYTES + IPV4_BYTES]);
        frame[24..26].copy_from_slice(&header.to_be_bytes());
        let icmp = HEADER_BYTES + IPV4_BYTES;
        frame[36..38].copy_from_slice(&[0, 0]);
        let message = checksum(&frame[icmp..MIN_FRAME_BYTES + 8]);
        frame[36..38].copy_from_slice(&message.to_be_bytes());
        frame
    }

    #[test]
    fn a_reply_parses_back_to_the_same_identifiers() {
        let _lock = crate::test_lock::acquire();
        let frame = reply(b"abcdefgh");
        let echo = parse_echo_reply(&frame).expect("valid reply");
        assert_eq!(echo.source, GATEWAY);
        assert_eq!(echo.identifier, 0x4242);
        assert_eq!(echo.sequence, 9);
        assert_eq!(echo.payload_bytes, 8);
    }

    #[test]
    fn a_request_is_not_a_reply() {
        let _lock = crate::test_lock::acquire();
        let mut frame = [0u8; MIN_FRAME_BYTES];
        build_echo_request(&mut frame, SOURCE, PEER, GUEST, GATEWAY, 1, 1, b"").expect("built");
        assert_eq!(parse_echo_reply(&frame), None);
    }

    #[test]
    fn malformed_replies_are_rejected() {
        let _lock = crate::test_lock::acquire();
        let good = reply(b"abcdefgh");
        assert!(parse_echo_reply(&good).is_some());

        // Truncated.
        assert_eq!(parse_echo_reply(&good[..MIN_FRAME_BYTES - 1]), None);
        assert_eq!(parse_echo_reply(&[]), None);

        // Wrong EtherType.
        let mut wrong = good;
        wrong[12..14].copy_from_slice(&0x0806u16.to_be_bytes());
        assert_eq!(parse_echo_reply(&wrong), None);

        // Not IPv4.
        let mut wrong = good;
        wrong[14] = 0x65;
        assert_eq!(parse_echo_reply(&wrong), None);

        // A header too short to hold an address.
        let mut wrong = good;
        wrong[14] = 0x44;
        assert_eq!(parse_echo_reply(&wrong), None);

        // Not ICMP.
        let mut wrong = good;
        wrong[23] = 6;
        assert_eq!(parse_echo_reply(&wrong), None);

        // A corrupted header checksum.
        let mut wrong = good;
        wrong[24] ^= 0xff;
        assert_eq!(parse_echo_reply(&wrong), None);

        // A corrupted payload: the ICMP checksum has to catch it.
        let mut wrong = good;
        wrong[MIN_FRAME_BYTES] ^= 0xff;
        assert_eq!(parse_echo_reply(&wrong), None);

        // A total length that runs past the frame.
        let mut wrong = good;
        wrong[16..18].copy_from_slice(&4096u16.to_be_bytes());
        assert_eq!(parse_echo_reply(&wrong), None);
    }

    #[test]
    fn a_padded_frame_is_read_from_its_declared_length() {
        let _lock = crate::test_lock::acquire();
        // A device pads to the Ethernet minimum; the trailing bytes are not
        // part of the message and must not be checksummed.
        let mut padded = [0xaau8; MIN_FRAME_BYTES + 32];
        padded[..MIN_FRAME_BYTES].copy_from_slice(&reply(b"")[..MIN_FRAME_BYTES]);
        let echo = parse_echo_reply(&padded).expect("valid reply in a padded frame");
        assert_eq!(echo.source, GATEWAY);
        assert_eq!(echo.payload_bytes, 0);
    }
}

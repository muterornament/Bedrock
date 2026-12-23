//! UDP datagrams, including the checksum that covers a pseudo-header.
//!
//! UDP's checksum is unusual: it covers not just the datagram but a
//! pseudo-header built from the IPv4 addresses, the protocol number and the
//! length. That means it cannot be computed from the datagram alone, and it is
//! the part of UDP that implementations most often get wrong — a checksum that
//! ignores the pseudo-header is self-consistent and rejected by everything
//! else.
//!
//! As with the layers below, the framing is a pure function over a byte slice,
//! so it is tested on the host and the driver only supplies the memory.

/// Protocol number of UDP.
pub const PROTOCOL_UDP: u8 = 17;
/// Bytes of UDP header.
pub const HEADER_BYTES: usize = 8;
/// EtherType of IPv4.
pub const ETHERTYPE_IPV4: u16 = 0x0800;
/// Bytes of Ethernet header.
pub const ETHERNET_BYTES: usize = 14;
/// Bytes of IPv4 header with no options.
pub const IPV4_BYTES: usize = 20;
/// Smallest frame carrying an empty datagram.
pub const MIN_FRAME_BYTES: usize = ETHERNET_BYTES + IPV4_BYTES + HEADER_BYTES;
/// First byte of an IPv4 header: version 4, five words.
pub const VERSION_IHL: u8 = 0x45;
/// Hops a datagram starts with.
pub const DEFAULT_TTL: u8 = 64;

/// A received datagram, once it has been checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Datagram {
    pub source_ip: [u8; 4],
    pub destination_ip: [u8; 4],
    pub source_port: u16,
    pub destination_port: u16,
    /// Offset of the payload within the frame that was handed in.
    pub payload_offset: usize,
    pub payload_bytes: usize,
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

/// The UDP checksum, over the IPv4 pseudo-header and the whole segment.
///
/// `segment` is the UDP header and payload together, with the checksum field
/// already zeroed.
pub fn checksum(source: [u8; 4], destination: [u8; 4], segment: &[u8]) -> u16 {
    let mut sum = accumulate(&source, 0);
    sum = accumulate(&destination, sum);
    sum = accumulate(&[0, PROTOCOL_UDP], sum);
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

/// Write one datagram. Returns the frame length, or `None` if the buffer is too
/// small or the segment is longer than a UDP length field can describe.
pub fn build(
    frame: &mut [u8],
    source_mac: [u8; 6],
    target_mac: [u8; 6],
    source_ip: [u8; 4],
    target_ip: [u8; 4],
    source_port: u16,
    destination_port: u16,
    payload: &[u8],
) -> Option<usize> {
    let segment = HEADER_BYTES.checked_add(payload.len())?;
    if segment > usize::from(u16::MAX) {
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
    let ip_total = (IPV4_BYTES + segment) as u16;
    put(frame, ip, &[VERSION_IHL, 0])?;
    put(frame, ip + 2, &ip_total.to_be_bytes())?;
    put(frame, ip + 4, &0u16.to_be_bytes())?; // identification
    put(frame, ip + 6, &0u16.to_be_bytes())?; // flags and fragment offset
    put(frame, ip + 8, &[DEFAULT_TTL, PROTOCOL_UDP])?;
    put(frame, ip + 10, &0u16.to_be_bytes())?; // header checksum, filled below
    put(frame, ip + 12, &source_ip)?;
    put(frame, ip + 16, &target_ip)?;
    let header = checksum_ipv4(frame.get(ip..ip + IPV4_BYTES)?);
    put(frame, ip + 10, &header.to_be_bytes())?;

    let udp = ip + IPV4_BYTES;
    put(frame, udp, &source_port.to_be_bytes())?;
    put(frame, udp + 2, &destination_port.to_be_bytes())?;
    put(frame, udp + 4, &(segment as u16).to_be_bytes())?;
    put(frame, udp + 6, &0u16.to_be_bytes())?; // checksum, filled below
    put(frame, udp + HEADER_BYTES, payload)?;
    let sum = checksum(source_ip, target_ip, frame.get(udp..total)?);
    // A computed zero is transmitted as all ones, because zero means "not
    // computed" on the wire.
    let sum = if sum == 0 { 0xffff } else { sum };
    put(frame, udp + 6, &sum.to_be_bytes())?;
    Some(total)
}

/// The IPv4 header checksum, which covers only the header.
fn checksum_ipv4(header: &[u8]) -> u16 {
    fold(accumulate(header, 0))
}

/// Read a datagram, checking the IPv4 header, both checksums and the lengths.
pub fn parse(frame: &[u8]) -> Option<Datagram> {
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
    if *frame.get(ETHERNET_BYTES + 9)? != PROTOCOL_UDP {
        return None;
    }
    let header = frame.get(ETHERNET_BYTES..ETHERNET_BYTES + header_bytes)?;
    if checksum_ipv4(header) != 0 {
        return None;
    }
    let source_ip = read_array(frame, ETHERNET_BYTES + 12)?;
    let destination_ip = read_array(frame, ETHERNET_BYTES + 16)?;

    let udp = ETHERNET_BYTES + header_bytes;
    let length = usize::from(read_u16(frame, udp + 4)?);
    if length < HEADER_BYTES || udp + length > ETHERNET_BYTES + ip_total {
        return None;
    }
    let segment = frame.get(udp..udp + length)?;
    let stated = read_u16(frame, udp + 6)?;
    // Zero means the sender did not compute one, which IPv4 permits.
    if stated != 0 && checksum(source_ip, destination_ip, segment) != 0 {
        return None;
    }
    Some(Datagram {
        source_ip,
        destination_ip,
        source_port: read_u16(frame, udp)?,
        destination_port: read_u16(frame, udp + 2)?,
        payload_offset: udp + HEADER_BYTES,
        payload_bytes: length - HEADER_BYTES,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE_MAC: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
    const PEER_MAC: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x03];
    const GUEST: [u8; 4] = [10, 0, 2, 15];
    const SERVER: [u8; 4] = [10, 0, 2, 3];

    fn datagram(payload: &[u8]) -> [u8; MIN_FRAME_BYTES + 16] {
        let mut frame = [0u8; MIN_FRAME_BYTES + 16];
        build(
            &mut frame, SOURCE_MAC, PEER_MAC, GUEST, SERVER, 49152, 53, payload,
        )
        .expect("built");
        frame
    }

    #[test]
    fn the_checksum_covers_the_pseudo_header() {
        let _lock = crate::test_lock::acquire();
        // The same segment with different addresses must checksum differently:
        // that is the whole point of the pseudo-header, and an implementation
        // that ignored it would pass every round trip and fail every peer.
        let segment = [0u8, 53, 0u8, 53, 0u8, 12, 0u8, 0, 1, 2, 3, 4];
        let here = checksum(GUEST, SERVER, &segment);
        let elsewhere = checksum([10, 0, 2, 16], SERVER, &segment);
        assert_ne!(here, elsewhere);
        // And the same inputs must be stable.
        assert_eq!(here, checksum(GUEST, SERVER, &segment));
        // A segment that already carries its checksum sums to zero.
        let mut sealed = segment;
        sealed[6..8].copy_from_slice(&here.to_be_bytes());
        assert_eq!(checksum(GUEST, SERVER, &sealed), 0);
    }

    #[test]
    fn a_datagram_is_laid_out_field_by_field() {
        let _lock = crate::test_lock::acquire();
        let frame = datagram(b"abcd");
        assert_eq!(&frame[0..6], &PEER_MAC);
        assert_eq!(&frame[6..12], &SOURCE_MAC);
        assert_eq!(read_u16(&frame, 12), Some(ETHERTYPE_IPV4));
        assert_eq!(frame[14], VERSION_IHL);
        assert_eq!(read_u16(&frame, 16), Some((IPV4_BYTES + HEADER_BYTES + 4) as u16));
        assert_eq!(frame[22], DEFAULT_TTL);
        assert_eq!(frame[23], PROTOCOL_UDP);
        assert_eq!(&frame[26..30], &GUEST);
        assert_eq!(&frame[30..34], &SERVER);
        // UDP header.
        assert_eq!(read_u16(&frame, 34), Some(49152));
        assert_eq!(read_u16(&frame, 36), Some(53));
        assert_eq!(read_u16(&frame, 38), Some((HEADER_BYTES + 4) as u16));
        assert_eq!(&frame[42..46], b"abcd");
    }

    #[test]
    fn a_datagram_parses_back_to_its_fields() {
        let _lock = crate::test_lock::acquire();
        let frame = datagram(b"hello");
        let parsed = parse(&frame[..MIN_FRAME_BYTES + 5]).expect("valid datagram");
        assert_eq!(parsed.source_ip, GUEST);
        assert_eq!(parsed.destination_ip, SERVER);
        assert_eq!(parsed.source_port, 49152);
        assert_eq!(parsed.destination_port, 53);
        assert_eq!(parsed.payload_bytes, 5);
        assert_eq!(&frame[parsed.payload_offset..parsed.payload_offset + 5], b"hello");
    }

    #[test]
    fn an_empty_payload_is_allowed() {
        let _lock = crate::test_lock::acquire();
        let frame = datagram(b"");
        let parsed = parse(&frame[..MIN_FRAME_BYTES]).expect("valid datagram");
        assert_eq!(parsed.payload_bytes, 0);
        assert_eq!(parsed.payload_offset, MIN_FRAME_BYTES);
    }

    #[test]
    fn a_zero_checksum_is_transmitted_as_all_ones() {
        let _lock = crate::test_lock::acquire();
        // Every built datagram carries a non-zero checksum, because zero means
        // "not computed" and a peer is entitled to skip validation.
        for payload in [&b""[..], &b"a"[..], &b"ab"[..], &b"abc"[..]] {
            let frame = datagram(payload);
            assert_ne!(read_u16(&frame, 40), Some(0), "payload {payload:?}");
            // And the datagram it produced still validates.
            assert!(parse(&frame[..MIN_FRAME_BYTES + payload.len()]).is_some());
        }
    }

    #[test]
    fn malformed_datagrams_are_rejected() {
        let _lock = crate::test_lock::acquire();
        let good = datagram(b"abcd");
        let length = MIN_FRAME_BYTES + 4;
        assert!(parse(&good[..length]).is_some());

        assert_eq!(parse(&good[..MIN_FRAME_BYTES - 1]), None, "truncated");
        assert_eq!(parse(&[]), None);

        let mut wrong = good;
        wrong[12..14].copy_from_slice(&0x0806u16.to_be_bytes());
        assert_eq!(parse(&wrong[..length]), None, "not IPv4");

        let mut wrong = good;
        wrong[23] = PROTOCOL_UDP + 1;
        assert_eq!(parse(&wrong[..length]), None, "not UDP");

        // A corrupted IPv4 header checksum.
        let mut wrong = good;
        wrong[24] ^= 0xff;
        assert_eq!(parse(&wrong[..length]), None, "bad header checksum");

        // A corrupted payload: the UDP checksum has to catch it.
        let mut wrong = good;
        wrong[length - 1] ^= 0xff;
        assert_eq!(parse(&wrong[..length]), None, "bad udp checksum");

        // A UDP length shorter than the header itself.
        let mut wrong = good;
        wrong[38..40].copy_from_slice(&4u16.to_be_bytes());
        assert_eq!(parse(&wrong[..length]), None, "udp length below header");

        // A UDP length that runs past the IP total.
        let mut wrong = good;
        wrong[38..40].copy_from_slice(&4096u16.to_be_bytes());
        assert_eq!(parse(&wrong[..length]), None, "udp length past the datagram");
    }

    #[test]
    fn a_buffer_too_small_is_refused() {
        let _lock = crate::test_lock::acquire();
        let mut small = [0u8; MIN_FRAME_BYTES - 1];
        assert_eq!(
            build(&mut small, SOURCE_MAC, PEER_MAC, GUEST, SERVER, 1, 2, b""),
            None
        );
        let mut exact = [0u8; MIN_FRAME_BYTES];
        assert_eq!(
            build(&mut exact, SOURCE_MAC, PEER_MAC, GUEST, SERVER, 1, 2, b""),
            Some(MIN_FRAME_BYTES)
        );
    }
}

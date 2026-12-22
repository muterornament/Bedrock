//! ARP framing: the smallest thing that proves a network path works.
//!
//! A transmitted frame that goes nowhere looks exactly like one that was never
//! queued, so the transmit ring can only be checked against the controller's own
//! accounting. An ARP request is different: QEMU's user-mode network answers one
//! for its gateway, so sending a request and receiving a reply exercises the
//! whole path — descriptor rings, both directions of DMA, and the framing —
//! against a peer that was not written by us.
//!
//! Both directions are pure functions over a byte slice, so they are tested on
//! the host and the driver only supplies the memory.

/// EtherType of an ARP frame.
pub const ETHERTYPE_ARP: u16 = 0x0806;
/// EtherType of IPv4, which is the protocol address ARP resolves here.
pub const ETHERTYPE_IPV4: u16 = 0x0800;
/// Bytes of Ethernet header.
pub const HEADER_BYTES: usize = 14;
/// Bytes of ARP payload for Ethernet and IPv4.
pub const ARP_BYTES: usize = 28;
/// Smallest frame that carries an ARP message.
pub const FRAME_BYTES: usize = HEADER_BYTES + ARP_BYTES;
/// ARP hardware type for Ethernet.
pub const HARDWARE_ETHERNET: u16 = 1;
pub const OPERATION_REQUEST: u16 = 1;
pub const OPERATION_REPLY: u16 = 2;
/// Length of a hardware address, in bytes.
pub const HARDWARE_BYTES: u8 = 6;
/// Length of a protocol address, in bytes.
pub const PROTOCOL_BYTES: u8 = 4;
/// Sent to every station on the link.
pub const BROADCAST: [u8; 6] = [0xff; 6];

/// What a reply says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub sender: [u8; 6],
    pub sender_ip: [u8; 4],
    pub target_ip: [u8; 4],
}

fn put(frame: &mut [u8], offset: usize, value: &[u8]) -> Option<()> {
    frame.get_mut(offset..offset + value.len())?.copy_from_slice(value);
    Some(())
}

fn put_u16(frame: &mut [u8], offset: usize, value: u16) -> Option<()> {
    put(frame, offset, &value.to_be_bytes())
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

/// Write an ARP request for `target_ip` into `frame`.
///
/// Returns the frame length, or `None` if the buffer is too small. The request
/// is broadcast, since no station has claimed the target address yet — that is
/// the question being asked.
pub fn build_request(
    frame: &mut [u8],
    source: [u8; 6],
    source_ip: [u8; 4],
    target_ip: [u8; 4],
) -> Option<usize> {
    put(frame, 0, &BROADCAST)?;
    put(frame, 6, &source)?;
    put_u16(frame, 12, ETHERTYPE_ARP)?;
    put_u16(frame, 14, HARDWARE_ETHERNET)?;
    put_u16(frame, 16, ETHERTYPE_IPV4)?;
    put(frame, 18, &[HARDWARE_BYTES])?;
    put(frame, 19, &[PROTOCOL_BYTES])?;
    put_u16(frame, 20, OPERATION_REQUEST)?;
    put(frame, 22, &source)?;
    put(frame, 28, &source_ip)?;
    // The target hardware address is unknown, which is the whole point.
    put(frame, 32, &[0u8; 6])?;
    put(frame, 38, &target_ip)?;
    Some(FRAME_BYTES)
}

/// Read an ARP reply.
///
/// Everything is checked before it is believed: a frame that is short, is not
/// ARP, is not Ethernet and IPv4, or is not a reply is rejected rather than
/// interpreted.
pub fn parse_reply(frame: &[u8]) -> Option<Reply> {
    if frame.len() < FRAME_BYTES {
        return None;
    }
    if read_u16(frame, 12)? != ETHERTYPE_ARP {
        return None;
    }
    if read_u16(frame, 14)? != HARDWARE_ETHERNET {
        return None;
    }
    if read_u16(frame, 16)? != ETHERTYPE_IPV4 {
        return None;
    }
    if *frame.get(18)? != HARDWARE_BYTES || *frame.get(19)? != PROTOCOL_BYTES {
        return None;
    }
    if read_u16(frame, 20)? != OPERATION_REPLY {
        return None;
    }
    Some(Reply {
        sender: read_array(frame, 22)?,
        sender_ip: read_array(frame, 28)?,
        target_ip: read_array(frame, 38)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: [u8; 6] = [0x52, 0x54, 0x00, 0x12, 0x34, 0x56];
    const GUEST: [u8; 4] = [10, 0, 2, 15];
    const GATEWAY: [u8; 4] = [10, 0, 2, 2];

    fn request() -> [u8; FRAME_BYTES] {
        let mut frame = [0u8; FRAME_BYTES];
        assert_eq!(build_request(&mut frame, SOURCE, GUEST, GATEWAY), Some(FRAME_BYTES));
        frame
    }

    #[test]
    fn a_request_is_laid_out_field_by_field() {
        let _lock = crate::test_lock::acquire();
        let frame = request();
        assert_eq!(&frame[0..6], &BROADCAST, "destination must be broadcast");
        assert_eq!(&frame[6..12], &SOURCE);
        assert_eq!(read_u16(&frame, 12), Some(ETHERTYPE_ARP));
        assert_eq!(read_u16(&frame, 14), Some(HARDWARE_ETHERNET));
        assert_eq!(read_u16(&frame, 16), Some(ETHERTYPE_IPV4));
        assert_eq!(frame[18], HARDWARE_BYTES);
        assert_eq!(frame[19], PROTOCOL_BYTES);
        assert_eq!(read_u16(&frame, 20), Some(OPERATION_REQUEST));
        assert_eq!(&frame[22..28], &SOURCE, "sender hardware");
        assert_eq!(&frame[28..32], &GUEST, "sender protocol");
        assert_eq!(&frame[32..38], &[0u8; 6], "target hardware is unknown");
        assert_eq!(&frame[38..42], &GATEWAY, "target protocol");
        // Exactly the frame length, so nothing past it is written.
        assert_eq!(FRAME_BYTES, 42);
    }

    #[test]
    fn a_short_buffer_is_refused_rather_than_overrun() {
        let _lock = crate::test_lock::acquire();
        let mut small = [0u8; FRAME_BYTES - 1];
        assert_eq!(build_request(&mut small, SOURCE, GUEST, GATEWAY), None);
        let mut exact = [0u8; FRAME_BYTES];
        assert_eq!(build_request(&mut exact, SOURCE, GUEST, GATEWAY), Some(FRAME_BYTES));
    }

    #[test]
    fn a_reply_round_trips_through_the_same_layout() {
        let _lock = crate::test_lock::acquire();
        // Take the request and turn it into a reply, the way a peer would.
        let mut frame = request();
        frame[0..6].copy_from_slice(&SOURCE);
        frame[20..22].copy_from_slice(&OPERATION_REPLY.to_be_bytes());
        frame[22..28].copy_from_slice(&[0x52, 0x55, 0x0a, 0x00, 0x02, 0x02]);
        frame[28..32].copy_from_slice(&GATEWAY);

        let reply = parse_reply(&frame).expect("valid reply");
        assert_eq!(reply.sender, [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02]);
        assert_eq!(reply.sender_ip, GATEWAY);
        assert_eq!(reply.target_ip, GATEWAY, "the request named the gateway");
    }

    #[test]
    fn a_request_is_not_a_reply() {
        let _lock = crate::test_lock::acquire();
        // The operation field is what separates them, and it must be checked.
        assert_eq!(parse_reply(&request()), None);
    }

    #[test]
    fn malformed_frames_are_rejected() {
        let _lock = crate::test_lock::acquire();
        let reply = {
            let mut frame = request();
            frame[20..22].copy_from_slice(&OPERATION_REPLY.to_be_bytes());
            frame
        };
        // Truncated by one byte.
        assert_eq!(parse_reply(&reply[..FRAME_BYTES - 1]), None);
        assert_eq!(parse_reply(&[]), None);

        // Wrong EtherType.
        let mut wrong = reply;
        wrong[12..14].copy_from_slice(&ETHERTYPE_IPV4.to_be_bytes());
        assert_eq!(parse_reply(&wrong), None);

        // Not Ethernet hardware.
        let mut wrong = reply;
        wrong[14..16].copy_from_slice(&6u16.to_be_bytes());
        assert_eq!(parse_reply(&wrong), None);

        // Not an IPv4 protocol address.
        let mut wrong = reply;
        wrong[16..18].copy_from_slice(&0x86ddu16.to_be_bytes());
        assert_eq!(parse_reply(&wrong), None);

        // Address lengths that do not match this layout.
        let mut wrong = reply;
        wrong[18] = 8;
        assert_eq!(parse_reply(&wrong), None);
        let mut wrong = reply;
        wrong[19] = 16;
        assert_eq!(parse_reply(&wrong), None);

        // An unknown operation.
        let mut wrong = reply;
        wrong[20..22].copy_from_slice(&3u16.to_be_bytes());
        assert_eq!(parse_reply(&wrong), None);
    }

    #[test]
    fn a_longer_frame_is_read_from_its_first_bytes() {
        let _lock = crate::test_lock::acquire();
        // A real device hands over a padded frame; the extra bytes are ignored.
        let mut padded = [0xaau8; FRAME_BYTES + 18];
        padded[..FRAME_BYTES].copy_from_slice(&request());
        padded[20..22].copy_from_slice(&OPERATION_REPLY.to_be_bytes());
        let reply = parse_reply(&padded).expect("valid reply in a padded frame");
        assert_eq!(reply.target_ip, GATEWAY);
    }
}

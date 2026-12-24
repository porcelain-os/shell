//! The start of every packet on every network device, from the kernel.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::{AsFd, AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd};

use anyhow::Context as _;

pub const ICMP: u8 = 1;
pub const TCP: u8 = 6;
pub const UDP: u8 = 17;
pub const ICMP6: u8 = 58;

/// In a TCP packet's flags.
const RESET: u8 = 4;

/// Enough for the addresses and ports. The rest isn't even copied.
const START: u32 = 128; // not a design value
const BUFFER: libc::c_int = 8 * 1024 * 1024; // not a design value

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Flow {
    pub protocol: u8,
    pub local: SocketAddr,
    pub peer: SocketAddr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    In,
    Out,
}

pub struct Wire(OwnedFd);

impl AsFd for Wire {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl Wire {
    pub fn open() -> anyhow::Result<Self> {
        let kind = libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        // No protocol yet, so nothing arrives before the filter is there.
        // SAFETY: a plain system call; the descriptor is checked and owned at once.
        let fd = unsafe { libc::socket(libc::AF_PACKET, kind, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error()).context("can't see the network");
        }
        // SAFETY: just made, and nobody else has it.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };

        // A program for the kernel with one step: keep the start of the packet.
        let mut step = libc::sock_filter {
            code: (libc::BPF_RET | libc::BPF_K) as u16,
            jt: 0,
            jf: 0,
            k: START,
        };
        let filter = libc::sock_fprog {
            len: 1,
            filter: &raw mut step,
        };
        set(&fd, libc::SO_ATTACH_FILTER, &filter)?;
        // For busy lines. Fine without.
        let _ = set(&fd, libc::SO_RCVBUFFORCE, &BUFFER);

        // SAFETY: all zeros is a valid address of this kind.
        let mut address: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
        address.sll_family = libc::AF_PACKET as u16;
        address.sll_protocol = (libc::ETH_P_ALL as u16).to_be();
        // SAFETY: the pointer and the size are those of `address`.
        let bound = unsafe {
            libc::bind(
                fd.as_raw_fd(),
                (&raw const address).cast(),
                size_of_val(&address) as u32,
            )
        };
        if bound < 0 {
            return Err(io::Error::last_os_error()).context("can't see the network");
        }
        Ok(Self(fd))
    }

    /// The next packet between this computer and another one; `None` when there is none yet.
    pub fn next(&self) -> io::Result<Option<(Flow, Way, u64)>> {
        loop {
            let mut packet = [0_u8; START as usize];
            // SAFETY: as above.
            let mut from: libc::sockaddr_ll = unsafe { std::mem::zeroed() };
            let mut size = size_of_val(&from) as u32;
            // SAFETY: both pointers and sizes are those of the variables above.
            let count = unsafe {
                libc::recvfrom(
                    self.0.as_raw_fd(),
                    packet.as_mut_ptr().cast(),
                    packet.len(),
                    0,
                    (&raw mut from).cast(),
                    &raw mut size,
                )
            };
            if count < 0 {
                let err = io::Error::last_os_error();
                return match err.kind() {
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => Ok(None),
                    // A device went away or down. The others go on.
                    _ if err.raw_os_error() == Some(libc::ENETDOWN) => Ok(None),
                    _ => Err(err),
                };
            }
            if from.sll_hatype == libc::ARPHRD_LOOPBACK {
                continue;
            }
            let way = match from.sll_pkttype {
                libc::PACKET_OUTGOING => Way::Out,
                libc::PACKET_HOST => Way::In,
                // For everyone, or for someone else.
                _ => continue,
            };
            if let Some((flow, bytes)) = read(&packet[..count.unsigned_abs()], way) {
                return Ok(Some((flow, way, bytes)));
            }
        }
    }
}

fn set<T>(fd: &OwnedFd, option: libc::c_int, value: &T) -> io::Result<()> {
    // SAFETY: the pointer and the size are those of `value`.
    let done = unsafe {
        libc::setsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            option,
            (value as *const T).cast(),
            size_of::<T>() as u32,
        )
    };
    if done < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Reads an IP packet's start: between whom, and how long the whole packet is.
fn read(packet: &[u8], way: Way) -> Option<(Flow, u64)> {
    let word = |at: usize| Some(u16::from_be_bytes([*packet.get(at)?, *packet.get(at + 1)?]));
    let (from, to, protocol, bytes, inside): (IpAddr, IpAddr, u8, u64, usize) =
        match packet.first()? >> 4 {
            4 => {
                // Only the first piece of one that was cut has the ports.
                if word(6)? & 0x1fff != 0 {
                    return None;
                }
                let ip = |at: usize| {
                    let bytes: [u8; 4] = packet.get(at..at + 4)?.try_into().ok()?;
                    Some(IpAddr::from(Ipv4Addr::from(bytes)))
                };
                let inside = usize::from(packet[0] & 0xf) * 4;
                (ip(12)?, ip(16)?, *packet.get(9)?, word(2)?.into(), inside)
            }
            6 => {
                let ip = |at: usize| {
                    let bytes: [u8; 16] = packet.get(at..at + 16)?.try_into().ok()?;
                    Some(IpAddr::from(Ipv6Addr::from(bytes)))
                };
                let (mut next, mut inside) = (*packet.get(6)?, 40);
                // Hop-by-hop, routing and destination options stand before the real thing.
                while matches!(next, 0 | 43 | 60) {
                    next = *packet.get(inside)?;
                    inside += (usize::from(*packet.get(inside + 1)?) + 1) * 8;
                }
                (ip(8)?, ip(24)?, next, u64::from(word(4)?) + 40, inside)
            }
            _ => return None,
        };
    // The kernel turns something away that no program asked for.
    if protocol == TCP && packet.get(inside + 13)? & RESET != 0 {
        return None;
    }
    let ports = match protocol {
        TCP | UDP => (word(inside)?, word(inside + 2)?),
        // A ping has a number instead, which its program holds like a port. The other kinds are
        // the kernel's own.
        ICMP if matches!(packet.get(inside)?, 0 | 8) => ping(word(inside + 4)?, way),
        ICMP6 if matches!(packet.get(inside)?, 128 | 129) => ping(word(inside + 4)?, way),
        _ => return None,
    };
    let from = SocketAddr::new(from, ports.0);
    let to = SocketAddr::new(to, ports.1);
    let (local, peer) = match way {
        Way::Out => (from, to),
        Way::In => (to, from),
    };
    let flow = Flow {
        protocol,
        local,
        peer,
    };
    Some((flow, bytes))
}

fn ping(number: u16, way: Way) -> (u16, u16) {
    match way {
        Way::Out => (number, 0),
        Way::In => (0, number),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_who_talks_to_whom() {
        let mut packet = vec![0x45, 0, 0x05, 0xdc, 0, 0, 0x40, 0, 64, TCP, 0, 0];
        packet.extend([10, 0, 0, 2, 93, 184, 215, 14, 0x9c, 0x40, 0x01, 0xbb]);
        packet.extend([0, 0, 0, 0, 0, 0, 0, 0, 0x50, 0x10]);
        let (out, bytes) = read(&packet, Way::Out).unwrap();
        assert_eq!(bytes, 1500);
        assert_eq!(out.local, "10.0.0.2:40000".parse().unwrap());
        assert_eq!(out.peer, "93.184.215.14:443".parse().unwrap());
        let (back, _) = read(&packet, Way::In).unwrap();
        assert_eq!((back.local, back.peer), (out.peer, out.local));
        packet[33] = RESET;
        assert_eq!(read(&packet, Way::Out), None);
        packet[33] = 0x10;
        // A later piece, and one that ends too soon.
        packet[7] = 1;
        assert_eq!(read(&packet, Way::Out), None);
        for length in 0..packet.len() {
            assert_eq!(read(&packet[..length], Way::Out), None);
        }
    }

    #[test]
    fn reads_the_new_kind_with_options_before() {
        let mut packet = vec![0x60, 0, 0, 0, 0, 100, 60, 64];
        packet.extend([0xfe; 16]);
        packet.extend([0x20; 16]);
        packet.extend([UDP, 0, 0, 0, 0, 0, 0, 0]);
        packet.extend([0x9c, 0x40, 0x01, 0xbb]);
        let (flow, bytes) = read(&packet, Way::Out).unwrap();
        assert_eq!((flow.protocol, bytes), (UDP, 140));
        assert_eq!((flow.local.port(), flow.peer.port()), (40000, 443));
    }

    #[test]
    fn only_pings_count_among_the_small_talk() {
        let mut packet = vec![0x45, 0, 0, 84, 0, 0, 0, 0, 64, ICMP, 0, 0];
        packet.extend([10, 0, 0, 2, 1, 1, 1, 1, 8, 0, 0, 0, 0, 77]);
        let (out, _) = read(&packet, Way::Out).unwrap();
        assert_eq!((out.local.port(), out.peer.port()), (77, 0));
        packet[20] = 3;
        assert_eq!(read(&packet, Way::Out), None);
    }
}

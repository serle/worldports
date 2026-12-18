//! The ethtool reads: one `ioctl(SIOCETHTOOL)` each on a socket of its own, the command's
//! struct passed as `u32` words and read back from them.

use std::{io, os::fd::AsRawFd};

use super::{check, link::valid, owned};
use worldports::{EthtoolChannels, EthtoolDrvInfo, EthtoolRingSizes, EthtoolTsInfo, TimestampFlags};

/// `SIOCETHTOOL`.
const SIOCETHTOOL: libc::c_ulong = 0x8946;
/// `ETHTOOL_GDRVINFO`.
const ETHTOOL_GDRVINFO: u32 = 0x3;
/// `ETHTOOL_GRINGPARAM`.
const ETHTOOL_GRINGPARAM: u32 = 0x10;
/// `ETHTOOL_GCHANNELS`.
const ETHTOOL_GCHANNELS: u32 = 0x3c;
/// `ETHTOOL_GET_TS_INFO`.
const ETHTOOL_GET_TS_INFO: u32 = 0x41;
/// `ETHTOOL_GLINKSETTINGS`.
const ETHTOOL_GLINKSETTINGS: u32 = 0x4c;
/// `SPEED_UNKNOWN`.
const SPEED_UNKNOWN: u32 = u32::MAX;
/// The words of `struct ethtool_link_settings` before its link-mode masks.
const LINK_SETTINGS: usize = 12;
/// The most words a link-mode mask has: its count is an `i8`.
const MASK_WORDS: usize = 127;
/// Room for the largest command struct here: link settings with three masks of the most words.
const ROOM: usize = LINK_SETTINGS + 3 * MASK_WORDS;

/// The kernel's `struct ifreq` with `ifr_data`.
#[repr(C)]
struct IfreqData {
    name: [u8; 16],
    data: *mut u32,
    pad: [u8; 16],
}

/// Runs ethtool command `cmd` on interface `ifname`, its struct in `words` (the command in word
/// 0), and answers the struct as the kernel left it.
fn ethtool(ifname: &str, cmd: u32, mut words: [u32; ROOM]) -> io::Result<[u32; ROOM]> {
    valid(ifname)?;
    words[0] = cmd;
    // SAFETY: no pointer argument; the descriptor returned is new.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    // SAFETY: `fd` is the call's result: -1, or a new descriptor nobody else owns.
    let socket = unsafe { owned(fd) }?;
    let mut req = IfreqData {
        name: [0; 16],
        data: words.as_mut_ptr(),
        pad: [0; 16],
    };
    req.name[..ifname.len()].copy_from_slice(ifname.as_bytes());
    // SAFETY: `req` is a live `ifreq` whose data points to `words`, writable for the call and as
    // long as every command's struct this module sends (link settings with the most mask words).
    check(unsafe { libc::ioctl(socket.as_raw_fd(), SIOCETHTOOL, &raw mut req) })?;
    Ok(words)
}

/// The words as bytes, in memory order.
fn bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_ne_bytes()).collect()
}

/// A NUL-padded string as text.
fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]).into_owned()
}

/// `ETHTOOL_GDRVINFO` on `ifname`.
pub(crate) fn drvinfo(ifname: &str) -> io::Result<EthtoolDrvInfo> {
    let b = bytes(&ethtool(ifname, ETHTOOL_GDRVINFO, [0; ROOM])?);
    Ok(EthtoolDrvInfo {
        driver: text(&b[4..36]),
        version: text(&b[36..68]),
        fw_version: text(&b[68..100]),
        bus_info: text(&b[100..132]),
    })
}

/// `ETHTOOL_GCHANNELS` on `ifname`.
pub(crate) fn channels(ifname: &str) -> io::Result<EthtoolChannels> {
    let w = ethtool(ifname, ETHTOOL_GCHANNELS, [0; ROOM])?;
    Ok(EthtoolChannels {
        max_rx: w[1],
        max_tx: w[2],
        max_other: w[3],
        max_combined: w[4],
        rx_count: w[5],
        tx_count: w[6],
        other_count: w[7],
        combined_count: w[8],
    })
}

/// `ETHTOOL_GRINGPARAM` on `ifname`.
pub(crate) fn ring_sizes(ifname: &str) -> io::Result<EthtoolRingSizes> {
    let w = ethtool(ifname, ETHTOOL_GRINGPARAM, [0; ROOM])?;
    Ok(EthtoolRingSizes {
        rx_max_pending: w[1],
        rx_mini_max_pending: w[2],
        rx_jumbo_max_pending: w[3],
        tx_max_pending: w[4],
        rx_pending: w[5],
        rx_mini_pending: w[6],
        rx_jumbo_pending: w[7],
        tx_pending: w[8],
    })
}

/// `ETHTOOL_GET_TS_INFO` on `ifname`.
pub(crate) fn ts_info(ifname: &str) -> io::Result<EthtoolTsInfo> {
    let w = ethtool(ifname, ETHTOOL_GET_TS_INFO, [0; ROOM])?;
    Ok(EthtoolTsInfo {
        so_timestamping: TimestampFlags::from_bits_retain(w[1]),
        phc_index: u32::try_from(w[2].cast_signed()).ok(),
        tx_types: w[3],
        rx_filters: w[7],
    })
}

/// The speed of `ifname`'s link in Mb/s (`ETHTOOL_GLINKSETTINGS`, after the handshake that
/// learns the kernel's mask length): `None` while unknown, or for a driver without link settings.
pub(crate) fn speed_mbps(ifname: &str) -> io::Result<Option<u32>> {
    let asked = match ethtool(ifname, ETHTOOL_GLINKSETTINGS, [0; ROOM]) {
        Ok(w) => w,
        Err(e) if e.raw_os_error() == Some(libc::EOPNOTSUPP) => return Ok(None),
        Err(e) => return Err(e),
    };
    // `link_mode_masks_nwords` is the `i8` at byte 15: the handshake answers minus the kernel's.
    let nwords = bytes(&asked[3..4])[3].cast_signed();
    let Some(nwords) = nwords.checked_neg().filter(|n| *n > 0) else {
        return Err(io::Error::other("ethtool link settings without a mask length"));
    };
    let mut words = [0; ROOM];
    let mut third = asked[3].to_ne_bytes();
    third[3] = nwords.cast_unsigned();
    words[3] = u32::from_ne_bytes(third);
    let w = ethtool(ifname, ETHTOOL_GLINKSETTINGS, words)?;
    Ok(Some(w[1]).filter(|s| *s != SPEED_UNKNOWN))
}

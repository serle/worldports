//! What a card offers: the netdev family's device read (XDP features) and the ethtool family's
//! ring settings and offload features, each one generic-netlink request.

use core::sync::atomic::AtomicU16;
use std::{collections::BTreeMap, io, string::String, vec::Vec};

use super::{
    netdev::{NETLINK_GENERIC, cached_family, genl_attrs, genl_body, netdev_id},
    netlink::{self, Scope, attr, attrs, text_of, u8_of, u32_of, u64_of},
};
use worldports::{EthtoolFeature, EthtoolRings, TcpDataSplit, XdpCaps, XdpFeatures, XdpRxMetadata, XskFeatures};

/// `NETDEV_CMD_DEV_GET`.
const NETDEV_DEV_GET: u8 = 1;
/// `NETDEV_A_DEV_IFINDEX`.
const DEV_IFINDEX: u16 = 1;
/// `NETDEV_A_DEV_XDP_FEATURES`: a `u64` of `enum netdev_xdp_act`.
const DEV_XDP_FEATURES: u16 = 3;
/// `NETDEV_A_DEV_XDP_ZC_MAX_SEGS`.
const DEV_XDP_ZC_MAX_SEGS: u16 = 4;
/// `NETDEV_A_DEV_XDP_RX_METADATA_FEATURES`.
const DEV_XDP_RX_METADATA: u16 = 5;
/// `NETDEV_A_DEV_XSK_FEATURES`.
const DEV_XSK_FEATURES: u16 = 6;
/// The netdev family's version.
const NETDEV_VERSION: u8 = 1;

/// `ETHTOOL_GENL_VERSION`.
const ETHTOOL_VERSION: u8 = 1;
/// `ETHTOOL_MSG_FEATURES_GET`.
const FEATURES_GET: u8 = 11;
/// `ETHTOOL_MSG_RINGS_GET`.
const RINGS_GET: u8 = 15;
/// `ETHTOOL_A_*_HEADER`: the request's nested header, attribute 1 of every message.
const HEADER: u16 = 1;
/// `ETHTOOL_A_HEADER_DEV_NAME`.
const HEADER_DEV_NAME: u16 = 2;
/// `NLA_F_NESTED`.
const NESTED: u16 = 1 << 15;

/// `ETHTOOL_A_RINGS_RX_MAX`.
const RINGS_RX_MAX: u16 = 2;
/// `ETHTOOL_A_RINGS_TX_MAX`.
const RINGS_TX_MAX: u16 = 5;
/// `ETHTOOL_A_RINGS_RX`.
const RINGS_RX: u16 = 6;
/// `ETHTOOL_A_RINGS_TX`.
const RINGS_TX: u16 = 9;
/// `ETHTOOL_A_RINGS_RX_BUF_LEN`.
const RINGS_RX_BUF_LEN: u16 = 10;
/// `ETHTOOL_A_RINGS_TCP_DATA_SPLIT`: a `u8`, `ETHTOOL_TCP_DATA_SPLIT_*`.
const RINGS_TCP_DATA_SPLIT: u16 = 11;
/// `ETHTOOL_A_RINGS_CQE_SIZE`.
const RINGS_CQE_SIZE: u16 = 12;
/// `ETHTOOL_A_RINGS_TX_PUSH`: a `u8`.
const RINGS_TX_PUSH: u16 = 13;
/// `ETHTOOL_A_RINGS_RX_PUSH`: a `u8`.
const RINGS_RX_PUSH: u16 = 14;
/// `ETHTOOL_A_RINGS_HDS_THRESH`.
const RINGS_HDS_THRESH: u16 = 17;
/// `ETHTOOL_A_RINGS_HDS_THRESH_MAX`.
const RINGS_HDS_THRESH_MAX: u16 = 18;

/// `ETHTOOL_A_FEATURES_HW`: what the card offers to change.
const FEATURES_HW: u16 = 2;
/// `ETHTOOL_A_FEATURES_WANTED`.
const FEATURES_WANTED: u16 = 3;
/// `ETHTOOL_A_FEATURES_ACTIVE`.
const FEATURES_ACTIVE: u16 = 4;
/// `ETHTOOL_A_FEATURES_NOCHANGE`: what cannot change.
const FEATURES_NOCHANGE: u16 = 5;
/// `ETHTOOL_A_BITSET_NOMASK`: the bitset lists only the bits set.
const BITSET_NOMASK: u16 = 1;
/// `ETHTOOL_A_BITSET_BITS`: the nest of bits of a verbose bitset.
const BITSET_BITS: u16 = 3;
/// `ETHTOOL_A_BITSET_BITS_BIT`: one bit.
const BITS_BIT: u16 = 1;
/// `ETHTOOL_A_BITSET_BIT_NAME`.
const BIT_NAME: u16 = 2;
/// `ETHTOOL_A_BITSET_BIT_VALUE`: a flag, present when the bit is set.
const BIT_VALUE: u16 = 3;

/// The ethtool family's id once read: 0 until then (as the netdev family's).
static ETHTOOL_ID: AtomicU16 = AtomicU16::new(0);

/// `NETDEV_CMD_DEV_GET` for interface `ifindex`: `ENODEV` for one this namespace cannot see.
pub(crate) fn xdp_features(ifindex: u32) -> io::Result<XdpCaps> {
    let mut body = Vec::new();
    netlink::push_attr(&mut body, DEV_IFINDEX, &ifindex.to_ne_bytes());
    let mut found = XdpCaps::default();
    netlink::request(NETLINK_GENERIC, netdev_id()?, Scope::One, &genl_body(NETDEV_DEV_GET, NETDEV_VERSION, &body), |reply| {
        found = features_of(genl_attrs(reply));
        Ok(())
    })?;
    Ok(found)
}

/// A device reply's features; an attribute the kernel left out reads as empty.
fn features_of(a: &[u8]) -> XdpCaps {
    let bits = |ty| attr(a, ty).and_then(u64_of).unwrap_or(0);
    let mut f = XdpCaps::default();
    f.actions = XdpFeatures::from_bits_retain(bits(DEV_XDP_FEATURES));
    f.zc_max_segs = attr(a, DEV_XDP_ZC_MAX_SEGS).and_then(u32_of);
    f.rx_metadata = XdpRxMetadata::from_bits_retain(bits(DEV_XDP_RX_METADATA));
    f.xsk = XskFeatures::from_bits_retain(bits(DEV_XSK_FEATURES));
    f
}

/// An ethtool request body for command `cmd` on interface `ifname`: its header alone.
fn ethtool_body(cmd: u8, ifname: &str) -> Vec<u8> {
    let mut header = Vec::new();
    netlink::push_str(&mut header, HEADER_DEV_NAME, ifname);
    let mut body = Vec::new();
    netlink::push_attr(&mut body, HEADER | NESTED, &header);
    genl_body(cmd, ETHTOOL_VERSION, &body)
}

/// Sends ethtool command `cmd` for `ifname` and answers its one reply's attributes.
fn ethtool_get(cmd: u8, ifname: &str) -> io::Result<Vec<u8>> {
    super::link::valid(ifname)?;
    let id = cached_family(&ETHTOOL_ID, "ethtool")?;
    let mut found = Vec::new();
    netlink::request(NETLINK_GENERIC, id, Scope::One, &ethtool_body(cmd, ifname), |reply| {
        found = genl_attrs(reply).to_vec();
        Ok(())
    })?;
    Ok(found)
}

/// `ETHTOOL_MSG_RINGS_GET` for `ifname`: `ENODEV` for an interface this namespace cannot see,
/// `EOPNOTSUPP` for a driver without rings.
pub(crate) fn ethtool_rings(ifname: &str) -> io::Result<EthtoolRings> {
    Ok(rings_of(&ethtool_get(RINGS_GET, ifname)?))
}

/// A rings reply's settings.
fn rings_of(a: &[u8]) -> EthtoolRings {
    let word = |ty| attr(a, ty).and_then(u32_of);
    let flag = |ty| attr(a, ty).and_then(u8_of).map(|b| b != 0);
    let mut r = EthtoolRings::default();
    r.rx = word(RINGS_RX);
    r.rx_max = word(RINGS_RX_MAX);
    r.tx = word(RINGS_TX);
    r.tx_max = word(RINGS_TX_MAX);
    r.rx_buf_len = word(RINGS_RX_BUF_LEN);
    r.tcp_data_split = match attr(a, RINGS_TCP_DATA_SPLIT).and_then(u8_of) {
        Some(1) => TcpDataSplit::Disabled,
        Some(2) => TcpDataSplit::Enabled,
        _ => TcpDataSplit::Unknown,
    };
    r.cqe_size = word(RINGS_CQE_SIZE);
    r.tx_push = flag(RINGS_TX_PUSH);
    r.rx_push = flag(RINGS_RX_PUSH);
    r.hds_thresh = word(RINGS_HDS_THRESH);
    r.hds_thresh_max = word(RINGS_HDS_THRESH_MAX);
    r
}

/// `ETHTOOL_MSG_FEATURES_GET` for `ifname`, with verbose bitsets (so each bit carries its name):
/// `ENODEV` for an interface this namespace cannot see.
pub(crate) fn ethtool_features(ifname: &str) -> io::Result<Vec<EthtoolFeature>> {
    Ok(features_from(&ethtool_get(FEATURES_GET, ifname)?))
}

/// A features reply's features, in the kernel's name order.
fn features_from(a: &[u8]) -> Vec<EthtoolFeature> {
    let mut by_name: BTreeMap<String, EthtoolFeature> = BTreeMap::new();
    for (ty, set) in [(FEATURES_HW, 0), (FEATURES_WANTED, 1), (FEATURES_ACTIVE, 2), (FEATURES_NOCHANGE, 3)] {
        let Some(bitset) = attr(a, ty) else { continue };
        for name in set_bits(bitset) {
            let f = by_name.entry(name.clone()).or_insert_with(|| {
                let mut f = EthtoolFeature::default();
                f.name = name;
                f
            });
            match set {
                0 => f.offered = true,
                1 => f.wanted = true,
                2 => f.active = true,
                _ => f.fixed = true,
            }
        }
    }
    // ethtool's `[fixed]`: what the card does not offer to change cannot be changed either.
    by_name
        .into_values()
        .map(|mut f| {
            f.fixed |= !f.offered;
            f
        })
        .collect()
}

/// The names of the bits set in a verbose bitset: with `NOMASK` every bit listed is set, else a
/// bit is set when it carries `VALUE`.
fn set_bits(bitset: &[u8]) -> Vec<String> {
    let listed_are_set = attr(bitset, BITSET_NOMASK).is_some();
    let Some(bits) = attr(bitset, BITSET_BITS) else { return Vec::new() };
    attrs(bits)
        .filter(|(t, _)| *t == BITS_BIT)
        .filter(|(_, bit)| listed_are_set || attr(bit, BIT_VALUE).is_some())
        .filter_map(|(_, bit)| attr(bit, BIT_NAME).map(text_of))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::{
        BIT_NAME, BIT_VALUE, BITS_BIT, BITSET_BITS, BITSET_NOMASK, DEV_XDP_FEATURES, DEV_XSK_FEATURES, FEATURES_ACTIVE, FEATURES_HW, FEATURES_NOCHANGE, NESTED, RINGS_HDS_THRESH, RINGS_RX,
        RINGS_TCP_DATA_SPLIT, RINGS_TX_PUSH, features_from, features_of, rings_of,
    };
    use crate::linux::net::netlink::push_attr;
    use worldports::{TcpDataSplit, XdpFeatures, XskFeatures};

    #[test]
    fn a_name_the_kernel_could_not_take_is_refused_unsent() {
        for name in ["x".repeat(70_000).as_str(), "lo\0junk", ""] {
            let rings = super::ethtool_rings(name).map(drop).map_err(|e| e.raw_os_error());
            let features = super::ethtool_features(name).map(drop).map_err(|e| e.raw_os_error());
            assert_eq!((rings, features), (Err(Some(libc::ENODEV)), Err(Some(libc::ENODEV))), "{:?}", &name[..name.len().min(8)]);
        }
    }

    /// A verbose bitset of `bits` (name, value present), with `NOMASK` when `nomask`.
    fn bitset(nomask: bool, bits: &[(&str, bool)]) -> Vec<u8> {
        let mut list = Vec::new();
        for (name, set) in bits {
            let mut bit = Vec::new();
            let mut text = name.as_bytes().to_vec();
            text.push(0);
            push_attr(&mut bit, BIT_NAME, &text);
            if *set {
                push_attr(&mut bit, BIT_VALUE, &[]);
            }
            push_attr(&mut list, BITS_BIT | NESTED, &bit);
        }
        let mut b = Vec::new();
        if nomask {
            push_attr(&mut b, BITSET_NOMASK, &[]);
        }
        push_attr(&mut b, BITSET_BITS | NESTED, &list);
        b
    }

    #[test]
    fn a_features_reply_merges_its_four_bitsets_by_name() {
        let mut a = Vec::new();
        push_attr(&mut a, FEATURES_HW | NESTED, &bitset(true, &[("rx-gro", false), ("tx-checksum", false)]));
        push_attr(&mut a, FEATURES_ACTIVE | NESTED, &bitset(false, &[("rx-gro", true), ("loopback", true), ("tx-checksum", false)]));
        push_attr(&mut a, FEATURES_NOCHANGE | NESTED, &bitset(true, &[("loopback", false)]));
        let got: Vec<_> = features_from(&a).into_iter().map(|f| (f.name, f.offered, f.wanted, f.active, f.fixed)).collect();
        assert_eq!(
            got,
            [
                ("loopback".into(), false, false, true, true),
                ("rx-gro".into(), true, false, true, false),
                ("tx-checksum".into(), true, false, false, false)
            ]
        );
    }

    #[test]
    fn a_rings_reply_reads_header_split_and_its_threshold() {
        let mut a = Vec::new();
        push_attr(&mut a, RINGS_RX, &1024u32.to_ne_bytes());
        push_attr(&mut a, RINGS_TCP_DATA_SPLIT, &[2]);
        push_attr(&mut a, RINGS_TX_PUSH, &[0]);
        push_attr(&mut a, RINGS_HDS_THRESH, &0u32.to_ne_bytes());
        let r = rings_of(&a);
        assert_eq!((r.rx, r.tx, r.tcp_data_split, r.tx_push, r.hds_thresh), (Some(1024), None, TcpDataSplit::Enabled, Some(false), Some(0)));
        assert_eq!(rings_of(&[]).tcp_data_split, TcpDataSplit::Unknown);
    }

    #[test]
    fn a_device_reply_reads_its_features_and_leaves_absent_ones_empty() {
        let mut a = Vec::new();
        push_attr(&mut a, DEV_XDP_FEATURES, &(1u64 | 8 | 128).to_ne_bytes());
        push_attr(&mut a, DEV_XSK_FEATURES, &2u64.to_ne_bytes());
        let f = features_of(&a);
        assert!(f.actions.contains(XdpFeatures::BASIC | XdpFeatures::XSK_ZEROCOPY));
        assert_eq!(f.actions.bits(), 137, "an unknown bit is kept");
        assert_eq!((f.xsk, f.zc_max_segs, f.rx_metadata.is_empty()), (XskFeatures::TX_CHECKSUM, None, true));
    }
}

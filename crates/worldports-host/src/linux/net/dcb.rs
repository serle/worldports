//! `dcb_get`: an interface's data-centre bridging settings, two `RTM_GETDCB` requests.

use core::array;
use std::{io, vec::Vec};

use super::{
    link::valid,
    netlink::{self, Scope, attr, attrs, u8_of, u16_of},
};
use worldports::{Dcb, DcbApp, DcbEts, DcbPfc};

/// `RTM_GETDCB`.
const RTM_GETDCB: u16 = 78;
/// `DCB_CMD_IEEE_GET`.
const DCB_CMD_IEEE_GET: u8 = 21;
/// `DCB_CMD_GDCBX`.
const DCB_CMD_GDCBX: u8 = 22;
/// `DCB_ATTR_IFNAME`.
const DCB_ATTR_IFNAME: u16 = 1;
/// `DCB_ATTR_IEEE`: the nest of IEEE settings.
const DCB_ATTR_IEEE: u16 = 13;
/// `DCB_ATTR_DCBX`.
const DCB_ATTR_DCBX: u16 = 14;
/// `DCB_ATTR_IEEE_ETS`, within `DCB_ATTR_IEEE`.
const DCB_ATTR_IEEE_ETS: u16 = 1;
/// `DCB_ATTR_IEEE_PFC`, within `DCB_ATTR_IEEE`.
const DCB_ATTR_IEEE_PFC: u16 = 2;
/// `DCB_ATTR_IEEE_APP_TABLE`, within `DCB_ATTR_IEEE`.
const DCB_ATTR_IEEE_APP_TABLE: u16 = 3;
/// `DCB_ATTR_DCB_APP_TRUST_TABLE`, within `DCB_ATTR_IEEE`.
const DCB_ATTR_DCB_APP_TRUST_TABLE: u16 = 11;

/// One `RTM_GETDCB` of command `cmd` on `ifname`: the reply's attributes.
fn request(ifname: &str, cmd: u8) -> io::Result<Vec<u8>> {
    // `struct dcbmsg`: the family (`AF_UNSPEC`, 0), the command, padding.
    let mut body = vec![0, cmd, 0, 0];
    netlink::push_str(&mut body, DCB_ATTR_IFNAME, ifname);
    let mut answer = Vec::new();
    netlink::request(libc::NETLINK_ROUTE, RTM_GETDCB, Scope::One, &body, |reply| {
        answer = reply.get(4..).unwrap_or_default().to_vec();
        Ok(())
    })?;
    Ok(answer)
}

/// `RTM_GETDCB` with `DCB_CMD_GDCBX` and `DCB_CMD_IEEE_GET` on `ifname`.
pub(crate) fn dcb_get(ifname: &str) -> io::Result<Dcb> {
    valid(ifname)?;
    let dcbx = attr(&request(ifname, DCB_CMD_GDCBX)?, DCB_ATTR_DCBX).and_then(u8_of).unwrap_or_default();
    let ieee = request(ifname, DCB_CMD_IEEE_GET)?;
    Ok(Dcb {
        dcbx,
        ..ieee_of(attr(&ieee, DCB_ATTR_IEEE).unwrap_or_default())
    })
}

/// The settings in a `DCB_ATTR_IEEE` nest.
fn ieee_of(nest: &[u8]) -> Dcb {
    let byte = |p: &[u8], at: usize| p.get(at).copied().unwrap_or_default();
    let eight = |p: &[u8], at: usize| array::from_fn(|i| byte(p, at + i));
    Dcb {
        dcbx: 0,
        ets: attr(nest, DCB_ATTR_IEEE_ETS).map(|p| DcbEts {
            willing: byte(p, 0) != 0,
            ets_cap: byte(p, 1),
            cbs: byte(p, 2) != 0,
            tc_tx_bw: eight(p, 3),
            tc_rx_bw: eight(p, 11),
            tc_tsa: eight(p, 19),
            prio_tc: eight(p, 27),
        }),
        pfc: attr(nest, DCB_ATTR_IEEE_PFC).map(|p| DcbPfc {
            pfc_cap: byte(p, 0),
            pfc_en: byte(p, 1),
            mbc: byte(p, 2),
            delay: p.get(4..).and_then(u16_of).unwrap_or_default(),
        }),
        apps: attrs(attr(nest, DCB_ATTR_IEEE_APP_TABLE).unwrap_or_default())
            .filter(|(_, p)| p.len() >= 4)
            .map(|(_, p)| DcbApp {
                selector: p[0],
                priority: p[1],
                protocol: u16::from_ne_bytes([p[2], p[3]]),
            })
            .collect(),
        trust: attrs(attr(nest, DCB_ATTR_DCB_APP_TRUST_TABLE).unwrap_or_default()).filter_map(|(_, p)| u8_of(p)).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::{DCB_ATTR_DCB_APP_TRUST_TABLE, DCB_ATTR_IEEE_APP_TABLE, DCB_ATTR_IEEE_ETS, DCB_ATTR_IEEE_PFC, ieee_of};
    use crate::linux::net::netlink::push_attr;
    use worldports::DcbApp;

    #[test]
    fn an_ieee_nest_reads_as_its_settings() {
        let mut ets = [0u8; 59];
        ets[1] = 8;
        ets[3..11].copy_from_slice(&[50, 50, 0, 0, 0, 0, 0, 0]);
        ets[27..35].copy_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0]);
        let mut pfc = [0u8; 136];
        pfc[0] = 8;
        pfc[1] = 1 << 3;
        let (mut apps, mut trust) = (Vec::new(), Vec::new());
        push_attr(&mut apps, 1, &[5, 3, 26, 0]);
        push_attr(&mut trust, 1, &[5]);
        let mut nest = Vec::new();
        push_attr(&mut nest, DCB_ATTR_IEEE_ETS, &ets);
        push_attr(&mut nest, DCB_ATTR_IEEE_PFC, &pfc);
        push_attr(&mut nest, DCB_ATTR_IEEE_APP_TABLE, &apps);
        push_attr(&mut nest, DCB_ATTR_DCB_APP_TRUST_TABLE, &trust);
        let dcb = ieee_of(&nest);
        let ets = dcb.ets.expect("ETS");
        assert_eq!((ets.ets_cap, ets.tc_tx_bw[1], ets.prio_tc[3]), (8, 50, 1));
        assert_eq!(dcb.pfc.map(|p| p.pfc_en), Some(8));
        assert_eq!(
            dcb.apps,
            [DcbApp {
                selector: 5,
                priority: 3,
                protocol: u16::from_ne_bytes([26, 0])
            }]
        );
        assert_eq!(dcb.trust, [5]);
        assert_eq!(ieee_of(&[]), worldports::Dcb::default());
    }
}

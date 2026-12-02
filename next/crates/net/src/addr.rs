//! The address classifier: the single list of what an outbound connection may dial.
//!
//! Every check in this crate (IP literals in URLs, DNS answers, redirect targets, the operator
//! allowlist) asks [`classify`] and nothing else keeps a second list of ranges. The tables
//! follow the IANA IPv4 and IPv6 Special-Purpose Address Registries, with one deliberate
//! choice: a registry range that IANA marks "globally reachable" (the AS112, AMT and
//! anycast blocks) is still refused. Nothing in this product has business talking to them,
//! and refusing the whole registry keeps the rule auditable: **an address is global only if
//! it is outside every special-purpose block.**
//!
//! # Three classes
//!
//! * [`AddressClass::Global`]: may be dialled.
//! * [`AddressClass::Private`]: loopback, RFC 1918, CGNAT and IPv6 unique-local space, plus
//!   the same addresses in IPv4-mapped and NAT64 form. These are the only non-global ranges
//!   the operator allowlist can open, because they are the only ones on which an operator
//!   runs their own services.
//! * [`AddressClass::Forbidden`]: everything else that is not global. Link-local (which is
//!   where every cloud metadata service lives), documentation, benchmarking, multicast,
//!   reserved and protocol-internal blocks are refused even for an allowlisted host.
//!
//! # Two tables that do not overlap
//!
//! The private tables are the exact set of `Private` addresses and the forbidden tables the
//! exact set of `Forbidden` ones, so "does this CIDR contain anything an allowlist entry
//! could open" is a plain interval intersection. Two addresses have to be cut out of a
//! private block to keep that true: `100.100.100.200` (Alibaba Cloud metadata, inside the
//! CGNAT block) and, inside `fc00::/7`, `fd00:ec2::254` and `fd00:ec2::23` (the EC2 IMDS and
//! EKS pod-identity endpoints on IPv6). Without the cut, allowlisting `100.64.0.0/10` or
//! `fd00::/8` would open a metadata service.
//!
//! # IPv6 is default-deny
//!
//! Global unicast is `2000::/3`. An IPv6 address outside it is refused unless it is one of
//! the named private forms, so obsolete and unusual blocks (IPv4-compatible `::a.b.c.d`,
//! IPv4-translated `::ffff:0:a.b.c.d`, site-local `fec0::/10`, ORCHID, SRv6 SIDs, anything
//! IANA assigns elsewhere later) need no entry of their own to be blocked.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// What an outbound connection may do with an IP address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AddressClass {
    /// A globally routable unicast address. May be dialled without an allowlist entry.
    Global,
    /// Not global, but assigned to private networks: loopback, RFC 1918, CGNAT, IPv6
    /// unique-local, and the IPv4-mapped and NAT64 spellings of the same addresses.
    /// Dialled only when an operator allowlist entry covers it.
    Private,
    /// Never dialled, with or without an allowlist entry.
    Forbidden,
}

impl fmt::Display for AddressClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            AddressClass::Global => "global",
            AddressClass::Private => "private",
            AddressClass::Forbidden => "reserved",
        })
    }
}

/// Classifies an IP address.
///
/// IPv4-mapped IPv6 (`::ffff:a.b.c.d`) takes the class of `a.b.c.d`, and so does an address
/// in the NAT64 well-known prefix `64:ff9b::/96`. This function is total and pure; it never
/// fails and never consults the network.
pub fn classify(ip: IpAddr) -> AddressClass {
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => classify_v6(v6),
    }
}

/// `true` when [`classify`] says [`AddressClass::Global`].
pub fn is_global(ip: IpAddr) -> bool {
    classify(ip) == AddressClass::Global
}

/// The form in which an address is matched against the allowlist and dialled: an IPv4-mapped
/// IPv6 address *is* the IPv4 address it carries, so it is unwrapped (and an IPv4 socket is
/// used for it, which also works on hosts where IPv6 is disabled).
pub fn canonical(ip: IpAddr) -> IpAddr {
    ip.to_canonical()
}

/// An inclusive range of addresses written as a big-endian integer (`u32` for IPv4, `u128`
/// for IPv6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Span<T> {
    pub(crate) first: T,
    pub(crate) last: T,
}

impl<T: PartialOrd + Copy> Span<T> {
    const fn new(first: T, last: T) -> Self {
        Span { first, last }
    }

    fn contains(&self, address: T) -> bool {
        self.first <= address && address <= self.last
    }

    fn intersects(&self, other: &Self) -> bool {
        self.first <= other.last && other.first <= self.last
    }
}

const fn v4(a: u8, b: u8, c: u8, d: u8) -> u32 {
    u32::from_be_bytes([a, b, c, d])
}

/// Builds an IPv6 address from its leading segments; the remaining segments are `fill`.
const fn v6(head: &[u16], fill: u16) -> u128 {
    let mut address = 0u128;
    let mut index = 0;
    while index < 8 {
        let segment = if index < head.len() {
            head[index]
        } else {
            fill
        };
        address = (address << 16) | segment as u128;
        index += 1;
    }
    address
}

/// IPv4 addresses an operator may allowlist. Exactly the set classified [`AddressClass::Private`].
const PRIVATE_V4: &[Span<u32>] = &[
    // 10.0.0.0/8: Private-Use (RFC 1918).
    Span::new(v4(10, 0, 0, 0), v4(10, 255, 255, 255)),
    // 100.64.0.0/10: Shared Address Space, carrier-grade NAT (RFC 6598), minus the
    // Alibaba Cloud metadata address 100.100.100.200, which is cut out below.
    Span::new(v4(100, 64, 0, 0), v4(100, 100, 100, 199)),
    Span::new(v4(100, 100, 100, 201), v4(100, 127, 255, 255)),
    // 127.0.0.0/8: Loopback (RFC 1122).
    Span::new(v4(127, 0, 0, 0), v4(127, 255, 255, 255)),
    // 172.16.0.0/12: Private-Use (RFC 1918).
    Span::new(v4(172, 16, 0, 0), v4(172, 31, 255, 255)),
    // 192.168.0.0/16: Private-Use (RFC 1918).
    Span::new(v4(192, 168, 0, 0), v4(192, 168, 255, 255)),
];

/// IPv4 addresses that are never dialled. Exactly the set classified [`AddressClass::Forbidden`].
const FORBIDDEN_V4: &[Span<u32>] = &[
    // 0.0.0.0/8: "This network" (RFC 791), including the unspecified address. Linux routes
    // this whole block to loopback.
    Span::new(v4(0, 0, 0, 0), v4(0, 255, 255, 255)),
    // 100.100.100.200/32: Alibaba Cloud instance metadata, inside the CGNAT block.
    Span::new(v4(100, 100, 100, 200), v4(100, 100, 100, 200)),
    // 169.254.0.0/16: Link Local (RFC 3927). Every cloud metadata endpoint lives here
    // (169.254.169.254 for AWS, Azure, GCP, DigitalOcean, OpenStack and Oracle;
    // 169.254.170.2 and 169.254.170.23 for AWS ECS and EKS; 169.254.0.23 for Tencent Cloud).
    Span::new(v4(169, 254, 0, 0), v4(169, 254, 255, 255)),
    // 192.0.0.0/24: IETF Protocol Assignments (RFC 6890).
    Span::new(v4(192, 0, 0, 0), v4(192, 0, 0, 255)),
    // 192.0.2.0/24: TEST-NET-1 (RFC 5737).
    Span::new(v4(192, 0, 2, 0), v4(192, 0, 2, 255)),
    // 192.31.196.0/24: AS112 (RFC 7535).
    Span::new(v4(192, 31, 196, 0), v4(192, 31, 196, 255)),
    // 192.52.193.0/24: AMT (RFC 7450).
    Span::new(v4(192, 52, 193, 0), v4(192, 52, 193, 255)),
    // 192.88.99.0/24: deprecated 6to4 Relay Anycast (RFC 7526).
    Span::new(v4(192, 88, 99, 0), v4(192, 88, 99, 255)),
    // 192.175.48.0/24: Direct Delegation AS112 Service (RFC 7534).
    Span::new(v4(192, 175, 48, 0), v4(192, 175, 48, 255)),
    // 198.18.0.0/15: Benchmarking (RFC 2544).
    Span::new(v4(198, 18, 0, 0), v4(198, 19, 255, 255)),
    // 198.51.100.0/24: TEST-NET-2 (RFC 5737).
    Span::new(v4(198, 51, 100, 0), v4(198, 51, 100, 255)),
    // 203.0.113.0/24: TEST-NET-3 (RFC 5737).
    Span::new(v4(203, 0, 113, 0), v4(203, 0, 113, 255)),
    // 224.0.0.0/4: Multicast (RFC 1112).
    Span::new(v4(224, 0, 0, 0), v4(239, 255, 255, 255)),
    // 240.0.0.0/4: Reserved for Future Use (RFC 1112), including the broadcast address.
    Span::new(v4(240, 0, 0, 0), v4(255, 255, 255, 255)),
];

/// IPv6 addresses an operator may allowlist. Exactly the set classified [`AddressClass::Private`].
const PRIVATE_V6: &[Span<u128>] = &[
    // ::1/128: Loopback (RFC 4291).
    Span::new(
        v6(&[0, 0, 0, 0, 0, 0, 0, 1], 0),
        v6(&[0, 0, 0, 0, 0, 0, 0, 1], 0),
    ),
    // fc00::/7: Unique-Local (RFC 4193), cut around the two AWS metadata addresses below.
    Span::new(
        v6(&[0xfc00], 0),
        v6(&[0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x22], 0),
    ),
    Span::new(
        v6(&[0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x24], 0),
        v6(&[0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x253], 0),
    ),
    Span::new(
        v6(&[0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x255], 0),
        v6(&[0xfdff], 0xffff),
    ),
    // 64:ff9b:1::/48: the local-use IPv4/IPv6 translation prefix (RFC 8215).
    Span::new(
        v6(&[0x0064, 0xff9b, 0x0001], 0),
        v6(&[0x0064, 0xff9b, 0x0001], 0xffff),
    ),
];

/// IPv6 addresses that are never dialled. Together with the default-deny rule in
/// [`classify_v6`] this is exactly the set classified [`AddressClass::Forbidden`].
const FORBIDDEN_V6: &[Span<u128>] = &[
    // ::/128: Unspecified (RFC 4291).
    Span::new(v6(&[], 0), v6(&[], 0)),
    // fd00:ec2::23/128 and fd00:ec2::254/128: the AWS EKS pod-identity and EC2 instance
    // metadata endpoints on IPv6, inside unique-local space.
    Span::new(
        v6(&[0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x23], 0),
        v6(&[0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x23], 0),
    ),
    Span::new(
        v6(&[0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x254], 0),
        v6(&[0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x254], 0),
    ),
    // 2001::/23: IETF Protocol Assignments (RFC 2928). Covers Teredo 2001::/32, the
    // Benchmarking block 2001:2::/48, AMT, AS112, ORCHID and ORCHIDv2.
    Span::new(v6(&[0x2001, 0x0000], 0), v6(&[0x2001, 0x01ff], 0xffff)),
    // 2001:db8::/32: Documentation (RFC 3849).
    Span::new(v6(&[0x2001, 0x0db8], 0), v6(&[0x2001, 0x0db8], 0xffff)),
    // 2002::/16: 6to4 (RFC 7526). Embeds an IPv4 address in bits 16 to 48, so a public-looking
    // 6to4 address can name a private IPv4 target.
    Span::new(v6(&[0x2002], 0), v6(&[0x2002], 0xffff)),
    // 2620:4f:8000::/48: Direct Delegation AS112 Service (RFC 7534).
    Span::new(
        v6(&[0x2620, 0x004f, 0x8000], 0),
        v6(&[0x2620, 0x004f, 0x8000], 0xffff),
    ),
    // 3fff::/20: Documentation (RFC 9637).
    Span::new(v6(&[0x3fff, 0x0000], 0), v6(&[0x3fff, 0x0fff], 0xffff)),
];

fn classify_v4(ip: Ipv4Addr) -> AddressClass {
    let address = u32::from(ip);
    if PRIVATE_V4.iter().any(|span| span.contains(address)) {
        AddressClass::Private
    } else if FORBIDDEN_V4.iter().any(|span| span.contains(address)) {
        AddressClass::Forbidden
    } else {
        AddressClass::Global
    }
}

/// The IPv4 address carried in the NAT64 well-known prefix `64:ff9b::/96` (RFC 6052).
fn nat64_embedded(address: u128) -> Option<Ipv4Addr> {
    const NAT64_PREFIX: u128 = 0x0064_ff9b_0000_0000_0000_0000;
    (address >> 32 == NAT64_PREFIX).then(|| Ipv4Addr::from(address as u32))
}

/// The IPv4 address an IPv6 spelling carries, when it carries one: IPv4-mapped
/// (`::ffff:a.b.c.d`) or inside the NAT64 well-known prefix (`64:ff9b::a.b.c.d`).
///
/// The allowlist matches such an address against the IPv4 entry it really names, so
/// `64:ff9b::10.1.2.3` is covered by `10.0.0.0/8`.
pub(crate) fn embedded_ipv4(ip: IpAddr) -> Option<Ipv4Addr> {
    let IpAddr::V6(v6) = ip else {
        return None;
    };
    v6.to_ipv4_mapped()
        .or_else(|| nat64_embedded(u128::from(v6)))
}

fn classify_v6(ip: Ipv6Addr) -> AddressClass {
    // Invariant: embedded IPv4 is unwrapped first. These spellings sit outside the tables
    // below and take the class of the IPv4 address they carry, so ::ffff:10.0.0.1 and
    // 64:ff9b::10.0.0.1 cannot slip past as "just an IPv6 address".
    if let Some(v4) = ip.to_ipv4_mapped() {
        return classify_v4(v4);
    }

    let address = u128::from(ip);
    if let Some(v4) = nat64_embedded(address) {
        return classify_v4(v4);
    }

    if FORBIDDEN_V6.iter().any(|span| span.contains(address)) {
        AddressClass::Forbidden
    } else if PRIVATE_V6.iter().any(|span| span.contains(address)) {
        AddressClass::Private
    } else if address >> 125 == 0b001 {
        // 2000::/3, global unicast, outside every special-purpose block.
        AddressClass::Global
    } else {
        AddressClass::Forbidden
    }
}

/// `true` when any address from `first` to `last` (inclusive) is [`AddressClass::Private`].
pub(crate) fn contains_private_v4(first: u32, last: u32) -> bool {
    let range = Span::new(first, last);
    PRIVATE_V4.iter().any(|span| span.intersects(&range))
}

/// `true` when any address from `first` to `last` (inclusive) is [`AddressClass::Private`],
/// counting the IPv4-mapped and NAT64 spellings of private IPv4 addresses.
pub(crate) fn contains_private_v6(first: u128, last: u128) -> bool {
    let range = Span::new(first, last);
    PRIVATE_V6.iter().any(|span| span.intersects(&range))
        || PRIVATE_V4.iter().any(|span| {
            Span::new(mapped(span.first), mapped(span.last)).intersects(&range)
                || Span::new(nat64(span.first), nat64(span.last)).intersects(&range)
        })
}

/// `::ffff:a.b.c.d`, as an integer.
const fn mapped(v4: u32) -> u128 {
    0x0000_0000_0000_0000_0000_ffff_0000_0000 | v4 as u128
}

/// `64:ff9b::a.b.c.d`, as an integer.
const fn nat64(v4: u32) -> u128 {
    0x0064_ff9b_0000_0000_0000_0000_0000_0000 | v4 as u128
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::str::FromStr;

    use ipnet::{Ipv4Net, Ipv6Net};

    use super::*;

    /// Deterministic pseudo-random generator (xorshift64), so the property tests need no
    /// extra crate and are reproducible.
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Rng(seed | 1)
        }

        fn next_u64(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        /// A value below `bound`.
        fn below(&mut self, bound: u64) -> u64 {
            self.next_u64() % bound
        }
    }

    fn ip(text: &str) -> IpAddr {
        IpAddr::from_str(text).expect("test addresses are well formed")
    }

    fn class(text: &str) -> AddressClass {
        classify(ip(text))
    }

    fn n6(text: &str) -> u128 {
        u128::from(Ipv6Addr::from_str(text).expect("test addresses are well formed"))
    }

    /// Up to `points` evenly spread addresses from `first..=last`, both ends included (every
    /// address when the range is short).
    fn sample(first: u128, last: u128, points: u64) -> Vec<u128> {
        let span = last - first;
        if span <= u128::from(points) {
            return (first..=last).collect();
        }
        let points = u128::from(points);
        (0..=points).map(|k| first + span * k / points).collect()
    }

    /// The IANA IPv4 Special-Purpose Address Registry: the class inside each range, and the
    /// class expected of the address just before and just after it.
    const V4_RANGES: &[(
        &str,
        AddressClass,
        Option<AddressClass>,
        Option<AddressClass>,
    )] = &[
        //  CIDR                       inside                  before       after
        (
            "0.0.0.0/8",
            AddressClass::Forbidden,
            None,
            Some(AddressClass::Global),
        ),
        (
            "10.0.0.0/8",
            AddressClass::Private,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "100.64.0.0/10",
            AddressClass::Private,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "100.100.100.200/32",
            AddressClass::Forbidden,
            Some(AddressClass::Private),
            Some(AddressClass::Private),
        ),
        (
            "127.0.0.0/8",
            AddressClass::Private,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "169.254.0.0/16",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "172.16.0.0/12",
            AddressClass::Private,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "192.0.0.0/24",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "192.0.2.0/24",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "192.31.196.0/24",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "192.52.193.0/24",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "192.88.99.0/24",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "192.168.0.0/16",
            AddressClass::Private,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "192.175.48.0/24",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "198.18.0.0/15",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "198.51.100.0/24",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "203.0.113.0/24",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Global),
        ),
        (
            "224.0.0.0/4",
            AddressClass::Forbidden,
            Some(AddressClass::Global),
            Some(AddressClass::Forbidden),
        ),
        (
            "240.0.0.0/4",
            AddressClass::Forbidden,
            Some(AddressClass::Forbidden),
            None,
        ),
    ];

    /// Every address of every registry range has the range's class, and the addresses just
    /// outside it do not.
    #[test]
    fn every_special_purpose_ipv4_range_is_classified_at_its_boundaries() {
        for (cidr, inside, before, after) in V4_RANGES {
            let net = Ipv4Net::from_str(cidr).expect("test CIDRs are well formed");
            let first = u128::from(u32::from(net.network()));
            let last = u128::from(u32::from(net.broadcast()));
            for n in sample(first, last, 64) {
                assert_eq!(
                    classify_v4(Ipv4Addr::from(n as u32)),
                    *inside,
                    "{cidr}: {n}"
                );
            }
            if let Some(expected) = before {
                assert_eq!(
                    classify_v4(Ipv4Addr::from((first - 1) as u32)),
                    *expected,
                    "before {cidr}"
                );
            }
            if let Some(expected) = after {
                assert_eq!(
                    classify_v4(Ipv4Addr::from((last + 1) as u32)),
                    *expected,
                    "after {cidr}"
                );
            }
        }
    }

    /// Every IPv6 special-purpose block, including the ones IANA marks globally reachable.
    const V6_RANGES: &[(&str, AddressClass)] = &[
        ("::/128", AddressClass::Forbidden),
        ("::1/128", AddressClass::Private),
        ("64:ff9b:1::/48", AddressClass::Private),
        ("100::/64", AddressClass::Forbidden),
        ("2001::/23", AddressClass::Forbidden),
        ("2001:db8::/32", AddressClass::Forbidden),
        ("2002::/16", AddressClass::Forbidden),
        ("2620:4f:8000::/48", AddressClass::Forbidden),
        ("3fff::/20", AddressClass::Forbidden),
        ("5f00::/16", AddressClass::Forbidden),
        ("fc00::/7", AddressClass::Private),
        ("fe80::/10", AddressClass::Forbidden),
        ("fec0::/10", AddressClass::Forbidden),
        ("ff00::/8", AddressClass::Forbidden),
    ];

    /// Blocks inside global unicast, each with the first ordinary global address after it.
    const V6_ISOLATED: &[(&str, &str)] = &[
        ("2001::/23", "2001:200::"),
        ("2001:db8::/32", "2001:db9::"),
        ("2002::/16", "2003::"),
        ("2620:4f:8000::/48", "2620:4f:8001::"),
    ];

    #[test]
    fn every_special_purpose_ipv6_range_is_classified_at_its_boundaries() {
        for (cidr, inside) in V6_RANGES {
            let net = Ipv6Net::from_str(cidr).expect("test CIDRs are well formed");
            for n in sample(u128::from(net.network()), u128::from(net.broadcast()), 64) {
                assert_eq!(classify_v6(Ipv6Addr::from(n)), *inside, "{cidr}: {n}");
            }
        }

        // Blocks inside global unicast: the addresses just outside them are ordinary globals.
        for (cidr, global_after) in V6_ISOLATED {
            let net = Ipv6Net::from_str(cidr).expect("test CIDRs are well formed");
            let before = Ipv6Addr::from(u128::from(net.network()) - 1);
            assert_eq!(classify_v6(before), AddressClass::Global, "before {cidr}");
            assert_eq!(class(global_after), AddressClass::Global, "after {cidr}");
        }

        // 3fff::/20 ends where global unicast ends: 4000:: is outside 2000::/3.
        assert_eq!(class("3ffe::1"), AddressClass::Global);
        assert_eq!(class("4000::"), AddressClass::Forbidden);
        // The ends of global unicast itself.
        assert_eq!(class("2000::"), AddressClass::Global);
        assert_eq!(
            class("3fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
            AddressClass::Global
        );
        assert_eq!(
            class("1fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
            AddressClass::Forbidden
        );
    }

    #[test]
    fn embedded_ipv4_takes_the_class_of_the_ipv4_address() {
        for (text, expected) in [
            // IPv4-mapped, ::ffff:0:0/96.
            ("::ffff:8.8.8.8", AddressClass::Global),
            ("::ffff:127.0.0.1", AddressClass::Private),
            ("::ffff:10.0.0.1", AddressClass::Private),
            ("::ffff:100.100.100.200", AddressClass::Forbidden),
            ("::ffff:169.254.169.254", AddressClass::Forbidden),
            ("::ffff:224.0.0.1", AddressClass::Forbidden),
            ("::ffff:192.0.2.1", AddressClass::Forbidden),
            ("::ffff:0.0.0.0", AddressClass::Forbidden),
            ("::ffff:255.255.255.255", AddressClass::Forbidden),
            // NAT64 well-known prefix, 64:ff9b::/96.
            ("64:ff9b::808:808", AddressClass::Global),
            ("64:ff9b::7f00:1", AddressClass::Private),
            ("64:ff9b::a00:1", AddressClass::Private),
            ("64:ff9b::6464:64c8", AddressClass::Forbidden),
            ("64:ff9b::a9fe:a9fe", AddressClass::Forbidden),
            ("64:ff9b::c000:201", AddressClass::Forbidden),
        ] {
            assert_eq!(class(text), expected, "{text}");
        }
    }

    #[test]
    fn obsolete_and_transitional_ipv6_forms_are_refused() {
        for text in [
            "::10.0.0.1",        // IPv4-compatible (deprecated, RFC 4291 section 2.5.5.1)
            "::8.8.8.8",         // IPv4-compatible with a public IPv4 address
            "::ffff:0:10.0.0.1", // IPv4-translated (RFC 2765)
            "::ffff:0:8.8.8.8",  // IPv4-translated with a public IPv4 address
            "2002:0808:0808::",  // 6to4 naming a public IPv4 address
            "2002:0a00:0001::",  // 6to4 naming 10.0.0.1
            "2001:0:4136:e378:8000:63bf:3fff:fdd2", // Teredo
            "fec0::1",           // site-local (deprecated, RFC 3879)
            "100::1",            // discard-only
            "5f00::1",           // SRv6 SIDs
            "2001:10::1",        // ORCHID
            "2001:20::1",        // ORCHIDv2
            "2001:30::1",        // Drone Remote ID
            "ff02::1",           // multicast
            "4000::1",           // outside 2000::/3
            "7fff::1",           // outside 2000::/3
            "8000::1",           // outside 2000::/3
            "fe00::1",           // between unique-local and link-local
            "::2",               // low addresses without a meaning
        ] {
            assert_eq!(class(text), AddressClass::Forbidden, "{text}");
        }
    }

    #[test]
    fn cloud_metadata_addresses_are_refused_inside_allowlistable_blocks() {
        for text in ["100.100.100.200", "fd00:ec2::254", "fd00:ec2::23"] {
            assert_eq!(class(text), AddressClass::Forbidden, "{text}");
        }
        // Their neighbours stay private: allowlisting the block opens nothing wider than the
        // metadata addresses themselves would have been.
        for text in [
            "100.100.100.199",
            "100.100.100.201",
            "fd00:ec2::22",
            "fd00:ec2::24",
            "fd00:ec2::253",
            "fd00:ec2::255",
        ] {
            assert_eq!(class(text), AddressClass::Private, "{text}");
        }
    }

    #[test]
    fn ordinary_addresses_are_global() {
        for text in [
            "1.1.1.1",
            "8.8.8.8",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "126.255.255.255",
            "128.0.0.1",
            "169.253.255.255",
            "169.255.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.167.255.255",
            "192.169.0.0",
            "198.17.255.255",
            "198.20.0.0",
            "223.255.255.255",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
            "2a00:1450:4001:81b::200e",
        ] {
            assert_eq!(class(text), AddressClass::Global, "{text}");
        }
    }

    /// The private tables claim to be exactly the `Private` set. That makes "does this range
    /// contain a private address" a plain interval intersection, which is what the allowlist
    /// relies on to reject entries that could never take effect.
    #[test]
    fn contains_private_is_exact_around_the_cut_out_addresses() {
        for (first, last, expected) in [
            (v4(100, 100, 100, 200), v4(100, 100, 100, 200), false),
            (v4(100, 100, 100, 199), v4(100, 100, 100, 199), true),
            (v4(100, 100, 100, 201), v4(100, 100, 100, 201), true),
            (v4(100, 100, 100, 200), v4(100, 100, 100, 205), true),
            (v4(100, 100, 100, 195), v4(100, 100, 100, 200), true),
            (v4(100, 64, 0, 0), v4(100, 100, 100, 200), true),
            (v4(100, 100, 100, 200), v4(100, 127, 255, 255), true),
            (v4(169, 254, 0, 0), v4(169, 254, 255, 255), false),
            (v4(0, 0, 0, 0), v4(255, 255, 255, 255), true),
            (v4(192, 0, 2, 0), v4(192, 0, 2, 255), false),
            (v4(10, 0, 0, 1), v4(10, 0, 0, 1), true),
            (v4(128, 0, 0, 0), v4(168, 255, 255, 255), false),
        ] {
            assert_eq!(
                contains_private_v4(first, last),
                expected,
                "{first}..{last}"
            );
        }

        for (first, last, expected) in [
            (n6("fd00:ec2::254"), n6("fd00:ec2::254"), false),
            (n6("fd00:ec2::23"), n6("fd00:ec2::23"), false),
            (n6("fd00:ec2::24"), n6("fd00:ec2::253"), true),
            (
                n6("fd00:ec2::255"),
                n6("fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
                true,
            ),
            (n6("fd00:ec2::253"), n6("fd00:ec2::254"), true),
            (
                n6("::ffff:100.100.100.200"),
                n6("::ffff:100.100.100.200"),
                false,
            ),
            (
                n6("::ffff:100.100.100.199"),
                n6("::ffff:100.100.100.201"),
                true,
            ),
            (
                n6("64:ff9b::100.100.100.200"),
                n6("64:ff9b::100.100.100.200"),
                false,
            ),
            (n6("64:ff9b::10.0.0.0"), n6("64:ff9b::10.255.255.255"), true),
            (n6("::"), n6("::"), false),
            (n6("::"), n6("::1"), true),
            (
                n6("fe80::"),
                n6("febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
                false,
            ),
        ] {
            assert_eq!(
                contains_private_v6(first, last),
                expected,
                "{first:x}..{last:x}"
            );
        }
    }

    /// Property test: for short ranges placed around the interesting boundaries,
    /// `contains_private` agrees with classifying every address in the range.
    #[test]
    fn contains_private_agrees_with_classify() {
        let hot_v4: [u32; 17] = [
            v4(0, 0, 0, 0),
            v4(10, 0, 0, 0),
            v4(10, 255, 255, 255),
            v4(100, 64, 0, 0),
            v4(100, 100, 100, 199),
            v4(100, 100, 100, 200),
            v4(100, 100, 100, 201),
            v4(100, 127, 255, 255),
            v4(127, 0, 0, 0),
            v4(169, 254, 169, 254),
            v4(172, 16, 0, 0),
            v4(172, 31, 255, 255),
            v4(192, 168, 0, 0),
            v4(192, 168, 255, 255),
            v4(224, 0, 0, 0),
            v4(240, 0, 0, 0),
            v4(255, 255, 255, 255),
        ];
        let hot_v6: [u128; 14] = [
            n6("::"),
            n6("::1"),
            n6("::ffff:100.100.100.200"),
            n6("64:ff9b::"),
            n6("64:ff9b::100.100.100.200"),
            n6("64:ff9b:1::"),
            n6("fc00::"),
            n6("fd00:ec2::23"),
            n6("fd00:ec2::254"),
            n6("fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
            n6("fe80::"),
            n6("2000::"),
            n6("3fff::"),
            n6("3fff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"),
        ];
        let mut rng = Rng::new(0x6e65_7421);

        for _ in 0..50_000 {
            let start = if rng.below(2) == 0 {
                rng.next_u64() as u32
            } else {
                let hot = hot_v4[rng.below(hot_v4.len() as u64) as usize];
                hot.wrapping_add(rng.below(16) as u32).wrapping_sub(8)
            };
            let first = u128::from(start);
            let last = first + u128::from(rng.below(64));
            if last > u128::from(u32::MAX) {
                continue;
            }
            let expected = (first..=last)
                .any(|n| classify_v4(Ipv4Addr::from(n as u32)) == AddressClass::Private);
            assert_eq!(
                contains_private_v4(first as u32, last as u32),
                expected,
                "{first}..{last}"
            );
        }

        for _ in 0..50_000 {
            let start = if rng.below(2) == 0 {
                (u128::from(rng.next_u64()) << 64) | u128::from(rng.next_u64())
            } else {
                let hot = hot_v6[rng.below(hot_v6.len() as u64) as usize];
                hot.wrapping_add(u128::from(rng.below(16))).wrapping_sub(8)
            };
            let Some(last) = start.checked_add(u128::from(rng.below(64))) else {
                continue;
            };
            let expected =
                (start..=last).any(|n| classify_v6(Ipv6Addr::from(n)) == AddressClass::Private);
            assert_eq!(
                contains_private_v6(start, last),
                expected,
                "{start:x}..{last:x}"
            );
        }
    }

    /// A second, independent statement of the IPv4 registry as CIDR strings.
    const REFERENCE_V4: &[(&str, AddressClass)] = &[
        ("0.0.0.0/8", AddressClass::Forbidden),
        ("10.0.0.0/8", AddressClass::Private),
        ("100.64.0.0/10", AddressClass::Private),
        ("100.100.100.200/32", AddressClass::Forbidden),
        ("127.0.0.0/8", AddressClass::Private),
        ("169.254.0.0/16", AddressClass::Forbidden),
        ("172.16.0.0/12", AddressClass::Private),
        ("192.0.0.0/24", AddressClass::Forbidden),
        ("192.0.2.0/24", AddressClass::Forbidden),
        ("192.31.196.0/24", AddressClass::Forbidden),
        ("192.52.193.0/24", AddressClass::Forbidden),
        ("192.88.99.0/24", AddressClass::Forbidden),
        ("192.168.0.0/16", AddressClass::Private),
        ("192.175.48.0/24", AddressClass::Forbidden),
        ("198.18.0.0/15", AddressClass::Forbidden),
        ("198.51.100.0/24", AddressClass::Forbidden),
        ("203.0.113.0/24", AddressClass::Forbidden),
        ("224.0.0.0/4", AddressClass::Forbidden),
        ("240.0.0.0/4", AddressClass::Forbidden),
    ];

    /// Property test: the classifier agrees with the CIDR statement of the registry (half the
    /// addresses drawn from inside its ranges, half from anywhere), and never calls an
    /// address global that the standard library calls out as special.
    #[test]
    fn ipv4_classifier_agrees_with_the_reference_registry() {
        let reference: Vec<(Ipv4Net, AddressClass)> = REFERENCE_V4
            .iter()
            .map(|(cidr, class)| (Ipv4Net::from_str(cidr).expect("well formed"), *class))
            .collect();
        let std_special = |a: Ipv4Addr| {
            a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_multicast()
                || a.is_broadcast()
                || a.is_unspecified()
                || a.is_documentation()
        };
        let mut rng = Rng::new(0x7365_7276);

        for _ in 0..200_000 {
            let address = if rng.below(2) == 0 {
                Ipv4Addr::from(rng.next_u64() as u32)
            } else {
                let (net, _) = reference[rng.below(reference.len() as u64) as usize];
                Ipv4Addr::from(
                    u32::from(net.network()) | (rng.next_u64() as u32 & u32::from(net.hostmask())),
                )
            };
            // The most specific matching entry wins (100.100.100.200/32 over 100.64.0.0/10).
            let expected = reference
                .iter()
                .filter(|(net, _)| net.contains(&address))
                .max_by_key(|(net, _)| net.prefix_len())
                .map_or(AddressClass::Global, |(_, class)| *class);
            assert_eq!(classify_v4(address), expected, "{address}");
            if std_special(address) {
                assert_ne!(classify_v4(address), AddressClass::Global, "{address}");
            }
        }
    }

    /// Property test: the classifier agrees with a CIDR statement of the IPv6 registry plus
    /// the "global unicast is 2000::/3" rule, for addresses drawn from anywhere, from
    /// global unicast, from unique-local space and from around the cut-out addresses.
    #[test]
    fn ipv6_classifier_agrees_with_the_reference_registry() {
        let reference: Vec<(Ipv6Net, AddressClass)> = V6_RANGES
            .iter()
            .chain(std::iter::once(&("fec0::/10", AddressClass::Forbidden)))
            .map(|(cidr, class)| (Ipv6Net::from_str(cidr).expect("well formed"), *class))
            .collect();
        let global_unicast = Ipv6Net::from_str("2000::/3").expect("well formed");
        let unique_local = Ipv6Net::from_str("fc00::/7").expect("well formed");
        let metadata: [Ipv6Addr; 2] = [
            Ipv6Addr::from_str("fd00:ec2::23").expect("well formed"),
            Ipv6Addr::from_str("fd00:ec2::254").expect("well formed"),
        ];
        let mut rng = Rng::new(0x7365_7276_4956_3621);

        for _ in 0..200_000 {
            let address = match rng.below(4) {
                // Around the cut-out addresses inside unique-local space.
                0 => Ipv6Addr::from(
                    n6("fd00:ec2::")
                        .wrapping_add(u128::from(rng.below(16)))
                        .wrapping_sub(8),
                ),
                // Anywhere in fc00::/7.
                1 => Ipv6Addr::from(
                    u128::from(unique_local.network())
                        | (u128::from(rng.next_u64()) & u128::from(unique_local.hostmask())),
                ),
                // Anywhere in global unicast.
                2 => Ipv6Addr::from(
                    u128::from(global_unicast.network())
                        | (u128::from(rng.next_u64()) & u128::from(global_unicast.hostmask())),
                ),
                // Anywhere at all.
                _ => {
                    Ipv6Addr::from((u128::from(rng.next_u64()) << 64) | u128::from(rng.next_u64()))
                }
            };
            if address.to_ipv4_mapped().is_some() || nat64_embedded(u128::from(address)).is_some() {
                continue;
            }

            let expected = if metadata.contains(&address) {
                AddressClass::Forbidden
            } else {
                reference
                    .iter()
                    .filter(|(net, _)| net.contains(&address))
                    .max_by_key(|(net, _)| net.prefix_len())
                    .map_or(
                        if global_unicast.contains(&address) {
                            AddressClass::Global
                        } else {
                            AddressClass::Forbidden
                        },
                        |(_, class)| *class,
                    )
            };
            assert_eq!(classify_v6(address), expected, "{address}");

            if address.is_unique_local()
                || address.is_unicast_link_local()
                || address.is_multicast()
                || address.is_unspecified()
                || address.is_loopback()
            {
                assert_ne!(classify_v6(address), AddressClass::Global, "{address}");
            }
        }
    }

    /// Property test: the embedded spellings never disagree with the IPv4 address they
    /// carry, and private-looking low bits under a public IPv6 prefix stay global.
    #[test]
    fn embeddings_are_consistent_for_random_addresses() {
        let mut rng = Rng::new(0x656d_6265_6464);
        const NAT64_PREFIX: u128 = 0x0064_ff9b_0000_0000_0000_0000_0000_0000;

        for _ in 0..200_000 {
            let v4 = Ipv4Addr::from(rng.next_u64() as u32);
            let expected = classify_v4(v4);
            let mapped = v4.to_ipv6_mapped();
            let nat64 = Ipv6Addr::from(NAT64_PREFIX | u128::from(u32::from(v4)));
            assert_eq!(classify_v6(mapped), expected, "mapped {v4}");
            assert_eq!(classify_v6(nat64), expected, "NAT64 {v4}");
            assert_eq!(embedded_ipv4(IpAddr::V6(mapped)), Some(v4), "mapped {v4}");
            assert_eq!(embedded_ipv4(IpAddr::V6(nat64)), Some(v4), "NAT64 {v4}");
            assert_eq!(embedded_ipv4(IpAddr::V4(v4)), None);
            assert_eq!(embedded_ipv4(IpAddr::V6(Ipv6Addr::from(0x2001_0db8))), None);

            let prefix = 0x2000 + rng.below(0x2000);
            if prefix == 0x2001 || prefix == 0x2002 || prefix == 0x3fff || prefix == 0x2620 {
                continue;
            }
            let address = Ipv6Addr::from((u128::from(prefix) << 112) | u128::from(u32::from(v4)));
            assert_eq!(classify_v6(address), AddressClass::Global, "{address}");
        }
    }

    #[test]
    fn canonical_unwraps_only_ipv4_mapped_addresses() {
        assert_eq!(canonical(ip("::ffff:10.0.0.1")), ip("10.0.0.1"));
        assert_eq!(canonical(ip("10.0.0.1")), ip("10.0.0.1"));
        assert_eq!(canonical(ip("64:ff9b::10.0.0.1")), ip("64:ff9b::10.0.0.1"));
        assert_eq!(canonical(ip("2001:db8::1")), ip("2001:db8::1"));
    }

    #[test]
    fn is_global_and_display_follow_classify() {
        for text in ["8.8.8.8", "2606:4700::1111"] {
            assert!(is_global(ip(text)), "{text}");
        }
        for text in [
            "10.0.0.1",
            "::1",
            "169.254.169.254",
            "fe80::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!is_global(ip(text)), "{text}");
        }
        assert_eq!(class("8.8.8.8").to_string(), "global");
        assert_eq!(class("10.0.0.1").to_string(), "private");
        assert_eq!(class("169.254.169.254").to_string(), "reserved");
    }
}

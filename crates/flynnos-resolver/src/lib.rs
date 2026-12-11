//! FlynnOS offline resolver (FT-242, Portal stage 1, P8).
//!
//! A tiny DNS server for ARCADE that answers only the Portal's own host names
//! with ARCADE's LAN address, so the Portal still opens at home when the
//! internet is down. The router lists it as custom DNS with a public resolver
//! second.
//!
//! It is not a recursive resolver and forwards nothing: an A query for a
//! configured name is answered (AAAA too when an IPv6 address is set), and
//! every other question is answered REFUSED so a client moves on to the next
//! resolver. Packets are capped at 512 bytes, the parser never panics on
//! hostile input, and each source address has its own rate limit.
//!
//! The core is std only. The `service` feature adds the config file and the
//! `flynnos-resolver` binary.

pub mod dns;
pub mod limit;
pub mod server;

#[cfg(feature = "service")]
pub mod config;

/// The command line, for the GEM pages: (name, synopsis, help).
pub const COMMANDS: &[(&str, &str, &str)] = &[
    (
        "run",
        "run --config FILE",
        "answer DNS queries on the configured address (UDP, and TCP unless turned off) for the configured Portal host names only: an A record pointing at ARCADE's LAN address (AAAA too when address6 is set); every other name is refused and nothing is ever forwarded; per-source rate limit, 512-byte packet cap; binds the port itself, so the unit grants only CAP_NET_BIND_SERVICE",
    ),
    (
        "check-config",
        "check-config --config FILE",
        "check the config file and print a one-line summary; binds nothing and sends nothing",
    ),
];

/// The `[resolver]` keys in the config file, for the GEM pages.
pub const KEYS: &[(&str, &str)] = &[
    (
        "listen",
        "string, required: the address and port to answer on, such as 192.0.2.10:53 (ARCADE's LAN address); a wildcard address (0.0.0.0, ::) is refused, so it answers only on the interface the router is pointed at; port 53 needs CAP_NET_BIND_SERVICE, which the systemd unit grants to this one service",
    ),
    (
        "names",
        "list of host names, required, 1 to 8: the names answered, such as [\"portal.example.test\"] (letters, digits, dashes, at least two labels, no wildcard); compared without regard to case, exact names only (a subdomain is not answered); everything else is refused",
    ),
    (
        "address",
        "IPv4 address, required: the A record for every name, ARCADE's LAN address (reserved in the router so it does not change)",
    ),
    (
        "address6",
        "IPv6 address, optional: the AAAA record for every name; without it an AAAA query for a configured name gets an empty (NOERROR) answer",
    ),
    (
        "ttl_s",
        "whole seconds, default 60 (1 to 3600): the time to live on answers; short, because the address is ARCADE's and may change",
    ),
    (
        "rate_per_s",
        "queries a second per source address, default 20 (1 to 1000): a source over its rate is not answered at all; IPv6 sources count by /64",
    ),
    (
        "burst",
        "queries a source may send at once before the rate applies, default 40 (1 to 1000)",
    ),
    (
        "tcp",
        "true or false, default true: also answer on TCP (16 connections at once, 10 seconds each, up to 16 queries)",
    ),
];

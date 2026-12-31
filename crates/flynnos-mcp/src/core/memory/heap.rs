//! An estimate of the heap each holder takes (FT-1913): every block it owns,
//! at its `capacity`, rounded as the C allocator rounds it. A `BTreeMap` does
//! not say how full its nodes are, so that part is an estimate.

use flynnos_items::model::{
    Actor, DeviceActionRec, DeviceActionRow, Event, FieldMap, HistEntry, ItemState, Link, Meta,
    View,
};
use flynnos_links::{LinkRecord, Ref};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::mem::size_of;

/// One block of `n` bytes as glibc takes it: 8 bytes of header, steps of 16,
/// at least 32. Nothing for an empty one, which is never allocated.
fn block(n: usize) -> u64 {
    if n == 0 {
        0
    } else {
        ((n + 8 + 15) & !15).max(32) as u64
    }
}

fn string(s: &String) -> u64 {
    block(s.capacity())
}

fn opt(s: &Option<String>) -> u64 {
    s.as_ref().map_or(0, string)
}

fn slice<T>(v: &Vec<T>) -> u64 {
    block(v.capacity() * size_of::<T>())
}

fn strings(v: &Vec<String>) -> u64 {
    slice(v) + v.iter().map(string).sum::<u64>()
}

/// The nodes of a B-tree of `len` entries of type `T`. A node holds 11 and is
/// taken whole; 7 of them filled is assumed.
pub(super) fn btree<T>(len: usize) -> u64 {
    len.div_ceil(7) as u64 * block(16 + 11 * size_of::<T>())
}

/// What a parsed JSON value owns.
pub(super) fn value(v: &Value) -> u64 {
    match v {
        Value::String(s) => string(s),
        Value::Array(a) => slice(a) + a.iter().map(value).sum::<u64>(),
        Value::Object(m) => map(m),
        _ => 0,
    }
}

fn map(m: &FieldMap) -> u64 {
    btree::<(String, Value)>(m.len()) + m.iter().map(|(k, v)| string(k) + value(v)).sum::<u64>()
}

fn actor(a: &Actor) -> u64 {
    string(&a.agent) + string(&a.session)
}

pub(super) fn meta(m: &Meta) -> u64 {
    string(&m.agent) + string(&m.session)
}

fn links(l: &Vec<Link>) -> u64 {
    slice(l) + l.iter().map(|l| string(&l.ty)).sum::<u64>()
}

/// The text a device action row keeps.
pub(super) fn row_text(r: &DeviceActionRow) -> u64 {
    [
        &r.phase,
        &r.device,
        &r.action,
        &r.risk,
        &r.plan,
        &r.args_hash,
        &r.hold,
    ]
    .into_iter()
    .map(|s| s.len() as u64)
    .sum()
}

pub(super) fn device_row(r: &DeviceActionRow) -> u64 {
    [
        &r.phase,
        &r.device,
        &r.action,
        &r.risk,
        &r.plan,
        &r.args_hash,
        &r.hold,
    ]
    .into_iter()
    .map(string)
    .sum::<u64>()
        + opt(&r.code)
        + opt(&r.snapshot_hash)
}

/// The long texts of a record the read model still keeps whole, boxed.
pub(super) fn device_texts(r: &DeviceActionRec) -> u64 {
    block(size_of::<(
        Option<Value>,
        String,
        Option<String>,
        Option<Value>,
    )>())
        + string(&r.why)
        + opt(&r.summary)
        + r.args.as_ref().map_or(0, value)
        + r.snapshot.as_ref().map_or(0, value)
}

/// What a `DeviceAction` event of an item's history owns.
fn device_rec(r: &DeviceActionRec) -> u64 {
    [
        &r.phase,
        &r.device,
        &r.action,
        &r.risk,
        &r.plan,
        &r.args_hash,
        &r.why,
        &r.hold,
    ]
    .into_iter()
    .map(string)
    .sum::<u64>()
        + opt(&r.code)
        + opt(&r.summary)
        + opt(&r.snapshot_hash)
        + r.args.as_ref().map_or(0, value)
        + r.snapshot.as_ref().map_or(0, value)
}

fn event(e: &Event) -> u64 {
    match e {
        Event::Created {
            kind,
            prefix,
            fields,
            parent: _,
            links: l,
        } => string(kind) + string(prefix) + map(fields) + links(l),
        Event::Patched { set, unset, before } => map(set) + strings(unset) + map(before),
        Event::KindChanged {
            from,
            to,
            set,
            unset,
            before,
        } => string(from) + string(to) + map(set) + strings(unset) + map(before),
        Event::LinkAdded { link } | Event::LinkRemoved { link } => {
            string(&link.ty)
                + string(&link.to)
                + opt(&link.from)
                + opt(&link.note)
                + link.anchor.as_ref().map_or(0, value)
                + link.meta.as_ref().map_or(0, value)
        }
        Event::Closed { resolution } => opt(resolution),
        Event::Reopened { was } => opt(was),
        Event::Tagged { add, remove } => strings(add) + strings(remove),
        Event::ClaimAcquired {
            items,
            token_hash,
            note,
            ..
        } => slice(items) + string(token_hash) + opt(note),
        Event::ClaimReleased { reason, .. } => opt(reason),
        Event::Commented { body, .. } => string(body),
        Event::Journal { blob, touched, .. } => value(blob) + slice(touched),
        Event::DeviceAction { rec, .. } => block(size_of::<DeviceActionRec>()) + device_rec(rec),
        Event::BlobRecorded { hash, mime, .. } => string(hash) + string(mime),
        Event::BlobForgotten { hash } => string(hash),
        Event::Moved { .. }
        | Event::Voided {}
        | Event::Unvoided {}
        | Event::ClaimRenewed { .. } => 0,
    }
}

/// An item without its history.
pub(super) fn item(i: &ItemState) -> u64 {
    string(&i.kind)
        + map(&i.fields)
        + links(&i.links)
        + i.closed
            .as_ref()
            .map_or(0, |c| opt(&c.resolution) + string(&c.agent))
        + meta(&i.created)
        + meta(&i.updated)
}

pub(super) fn history(h: &Vec<HistEntry>) -> u64 {
    slice(h) + h.iter().map(|h| meta(&h.meta) + event(&h.ev)).sum::<u64>()
}

fn reference(r: &Ref) -> u64 {
    match r {
        Ref::Item { prefix, .. } => string(prefix),
        Ref::Url(s) | Ref::Blob(s) => string(s),
        Ref::Gh { repo, .. } => string(repo),
    }
}

/// A link record, with its two places in the out and in sets.
fn link_record(l: &LinkRecord) -> u64 {
    // the index keeps both ends again, as the keys of those sets
    2 * (reference(&l.from) + reference(&l.to))
        + string(&l.ty)
        + opt(&l.note)
        + l.anchor.as_ref().map_or(0, value)
        + l.meta.as_ref().map_or(0, value)
        + string(&l.by)
        + string(&l.session)
        + l.removed.as_ref().map_or(0, |r| string(&r.by))
}

fn sets<K, T>(m: &BTreeMap<K, BTreeSet<T>>) -> u64 {
    btree::<(K, BTreeSet<T>)>(m.len()) + m.values().map(|s| btree::<T>(s.len())).sum::<u64>()
}

/// The parts of the read model that are not a holder of their own: links,
/// children, claims, blobs and the counters.
pub(super) fn rest_of_view(v: &View) -> u64 {
    let n = v.links.records().count();
    sets(&v.children)
        + sets(&v.inbound)
        + v.inbound
            .values()
            .flatten()
            .map(|(t, _)| string(t))
            .sum::<u64>()
        + btree::<(u64, LinkRecord)>(n)
        + 2 * (btree::<(Ref, BTreeSet<u64>)>(n) + n as u64 * block(16 + 11 * size_of::<u64>()))
        + v.links.records().map(link_record).sum::<u64>()
        + btree::<(u64, flynnos_items::model::ClaimRec)>(v.claims.len())
        + v.claims
            .values()
            .map(|c| {
                actor(&c.holder)
                    + string(&c.token_hash)
                    + btree::<(u64, u32)>(c.items.len())
                    + opt(&c.note)
                    + c.ended
                        .as_ref()
                        .map_or(0, |e| meta(&e.meta) + opt(&e.reason))
            })
            .sum::<u64>()
        + btree::<(u64, u64)>(v.item_claim.len())
        + btree::<(u64, u32)>(v.item_gen.len())
        + btree::<(u64, u64)>(v.next_num.len())
        + btree::<(String, flynnos_items::model::BlobState)>(v.blobs.len())
        + v.blobs
            .iter()
            .map(|(k, b)| string(k) + string(&b.hash) + string(&b.mime) + meta(&b.meta))
            .sum::<u64>()
        + btree::<(String, Meta)>(v.forgotten.len())
        + v.forgotten
            .iter()
            .map(|(k, m)| string(k) + meta(m))
            .sum::<u64>()
        + slice(&v.bad)
}

/// One block for `n` bytes, for the holders counted outside this module.
pub(super) fn owned(n: usize) -> u64 {
    block(n)
}

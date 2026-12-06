# Why a changed ledger has a different head

Claim. Let `A` and `B` be two ledgers (lists of records) that both pass
`verify_chain`, and let them differ (as lists of records, or in length). Then
their heads differ, unless SHA-256 has a collision.

The head is `(seq, h)` of the last record, where `h` is the chain hash of that
record's canonical header bytes. An empty ledger has no head; a non-empty one
has one, so an empty and a non-empty ledger differ in head trivially.

This note is the written part. The parts that need no hash are checked by Kani
(`crates/disc/kani/disc_kani.rs`, run nightly). The hash is the one assumption.

## Lemmas (machine checked, no hash)

- L1 `record_decode_is_canonical`: if `Record::decode` accepts bytes, then
  `Record::encode` of the result gives back exactly the bytes used,
  `encode(decode(b)) = b`. Useful direction: two byte strings that both decode
  and differ give different records (else both would re-encode to the same
  bytes). Lifted by hand to `decode_all`, which is a loop of `Record::decode`
  on the rest of the input and refuses trailing junk: a ledger that decodes is
  the concatenation of its records' canonical bytes, so two different byte
  strings that both decode give different record lists. L1 is bounded: the
  harness uses a 139-byte buffer (a header, with or without basis, and a short
  payload), and the general case is the same code on longer input.
- L2 `different_headers_encode_differently`: two headers that both encode and
  are not equal give different bytes. So the encoding of a header is a faithful
  name for it. (Also `header_roundtrip`: encode then decode returns the header.)
- L3 `step_checks_sound` (with `step_refuses_seq`, `_prev`, `_phash`): when one
  replay step passes, the record's `seq` is its index, its `prev` is the chain
  hash of the record before (zeros for the first), its `phash` is the hash of
  its own payload, and `plen` is the payload length. What Kani proves is about
  `step_checks` and the values handed to it.

Not machine checked (by code inspection of `crates/disc/src/state.rs`): that
`replay` calls `step_checks` for every record; that the `prev` it passes is the
chain hash of the previous record (`State::push` stores it as the head hash,
and `prev_hash()` returns that, zeros when empty); and that the `payload_hash`
it passes is the hash of this record's own payload. The argument below leans on
these three facts.

## Argument

Let `A = a_0 .. a_(n-1)` and `B = b_0 .. b_(m-1)` both verify, with equal heads
`(seq, h)`. Equal `seq` fields mean the last records have the same index (L3:
`seq` is the index), so `n = m`. Write `A_i`, `B_i` for the records. We show by
downward induction on `i` that `A_i = B_i` for every `i`, which contradicts
`A != B`.

Base, `i = n-1`. The heads are equal, so the chain hashes of the two last
headers are equal: `H(tag || enc(hd_A)) = H(tag || enc(hd_B))`. If the inputs
differ, that is a SHA-256 collision. So `enc(hd_A) = enc(hd_B)`, and by L2 (the
contrapositive) `hd_A = hd_B`. The headers are equal.

Step. Suppose the headers of `A_i` and `B_i` are equal. Then:

1. `prev`: by L3, `hd.prev` of record `i` is the chain hash of record `i-1`
   (for `i = 0`, zeros). Both ledgers have the same `prev`, so the chain hashes
   of `A_(i-1)` and `B_(i-1)` are equal. As in the base case, a difference in
   their header bytes would be a SHA-256 collision, so by L2 the headers of
   `A_(i-1)` and `B_(i-1)` are equal.
2. `phash`: by L3, `hd.phash` is the payload hash of the payload, and the
   headers are equal, so the two payload hashes are equal. If the payloads
   differ, that is a SHA-256 collision (the payload hash is `H(tag || payload)`).
   So the payloads are equal, and `plen` is equal by L3. So `A_i = B_i` as
   records.

By induction every record, header and payload, is equal in both ledgers, so
`A = B`. This contradicts `A != B`; so the heads differ, or SHA-256 collides.
For `i = 0` the `prev` is zeros in both and there is nothing further back.

## What this does and does not say

- It says: any change to a verifying ledger that still verifies moves the head.
  Combined with L1 (a changed byte that still decodes is a different record
  list), a flipped byte is caught by `decode_all`, or by `verify_chain`, or it
  moves the head.
- It does not say the head is trusted: someone who can rewrite the whole ledger
  and the stored head together is not stopped by the chain. That is for whoever
  holds the head (signing, anchoring).
- The two domain tags differ (`grid/payload/1`, `grid/disc/1`), so a payload
  hash cannot be read as a chain hash; the argument above uses each hash only
  on the input it was made from, so it does not depend on that.
- Collision resistance of SHA-256 is an assumption, not proven here.

The fuzz target `fuzz/fuzz_targets/tamper.rs` checks the same claim with the
real SHA-256 on random ledgers and random byte flips.

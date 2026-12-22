# Owner by local root (interim)

Owner-only ticket ops (a top-level category, TK-010) need an owner proof, and FLYNN KEY (Touch ID, K-6) is not built. Until it is, `flynnosd owner ...` offers a simple proof: being root on the box.

How it works:

- The service makes a random secret at start and registers an `OwnerVerifier` (`LocalRoot`, key id `local-root`) with TRON. Only the owner-socket handler holds the secret.
- It listens on `<data>/disc.seg.mcp/owner.sock` (mode 0600, in the 0700 run directory; not the MCP socket; never on the network). For each connection it reads the peer's uid from the kernel (`SO_PEERCRED`) and refuses unless it is 0.
- It builds `Principal::cli("owner", "cli:local-root:<random>")`, asks `Tron::owner` for the owner principal, then plans and applies the ops through TRON as usual. The service stays the ledger's only writer; nothing else opens the ledger. `Tron::owner` already refuses the MCP channel, and no HTTP route reaches the socket.
- The batch's actor (agent `owner`, session `cli:local-root:...`) is in DISC, so the channel and proof kind are auditable and different from a future Touch ID proof.
- The client (`flynnosd owner add-category|apply`) refuses unless its own effective uid is 0 (`sudo`), then talks to the socket.

Limit: anyone with root on the box, including an agent's sudo account, can act as the owner. This is accepted for now. FLYNN KEY replaces it; the verifier then becomes a pair (local-root off, key on) without changing the command's shape.

Test hook: the `test-owner-uid` cargo feature (enabled only for this crate's own tests) lets `FLYNNOS_TEST_OWNER_UID` name one extra accepted uid so the real binaries can be tested without root. Release builds do not have it.

## How this fits with the rest

- **Interim, replaced by K-6 (#70).** The kernel spec describes the owner proof in `kernel.md` §2.2 (Owner is never inferred; `Tron::owner` checks an `OwnerProof`). This page is the stand-in verifier until FLYNN KEY exists. The owner-only ticket ops that need it are listed in `tickets-spec.md` (§4.5 rules `TK-010`, `TK-014`, `TK-015`; §8.2 `answer` and top-level `add_category`; F-025, F-026).
- **PORTAL is human, not owner (F-032).** This was the native Mac app, removed since (F-056). Its writes were Flynn's `human` role: no Touch ID for ordinary writes, and no owner powers. Answering a question, closing an unanswered one, releasing another's claim and creating a top-level category stay disabled in PORTAL. F-032 #2 plans one Touch ID per PORTAL session to unlock them; that is K-6 (#70), not built.
- **Until then, Flynn's owner actions are CLI-only:** `sudo flynnosd owner add-category ...` and `sudo flynnosd owner apply ...` on ARCADE (GEM pages `cli/flynnosd_owner_add-category` and `cli/flynnosd_owner_apply`). The same root that proves "owner" here also covers Claude's own `claude` account, which has full sudo (F-031); that is the accepted risk named above, audited by the sudo log and the batch's actor.
- **Replaced, not removed at once:** when K-6 lands the `LocalRoot` verifier is turned off and the Touch ID verifier turned on, and `flynnosd owner` keeps its shape.

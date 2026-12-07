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

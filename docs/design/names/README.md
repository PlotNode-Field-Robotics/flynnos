# Names of the Grid: built and not built

The PDF (`names-of-the-grid.pdf`, from `build.py`) was made before the renames in F-019 and is **not regenerated** here. This note is the current state on main; the PDF's own "built / building / planned" labels are older than this table.

| Name | Meaning | State on main |
|---|---|---|
| GRID (`gridd`) | the service that hosts everything | **Not renamed.** The service and binary are still `flynnosd`. It runs on ARCADE (F-029). |
| TRON (`flynnos-tron`) | the single writer | Built; final crate name. |
| DISC, TRAIL | the ledger and its views | Built; final names (`disc*`, `trail`). |
| CLU (`clu`) | the rules layer | Built (was SARK/LASER). |
| SENTRY | who may do what, and provenance stamps | **Not built** (K-3, #64). The role `human` (#201) and the interim owner proof are in `flynnos-tron`; `docs/design/kernel.md` §2.2. |
| FLYNN KEY | owner proof with Touch ID | **Not built** (K-6, #70). Interim: `sudo flynnosd owner ...` (`docs/design/owner-local-root.md`). |
| I/O TOWER, RECOGNIZER, LIGHTCYCLE | log feed, system monitor, activity feed | Built (`iotower`, `recognizer`, `lightcycle`). The System panel's real data is pending #212. |
| PORTAL | the web app (`web/`) | Built. The native Mac app that came first was removed (F-056). |
| DEREZ | the breaker that tests everything | **Not renamed.** Still `flynnos-junk`. |
| OUTLANDS | radios and mesh | Not built (a later stage). |
| ARCADE | the box | In use. |
| GEM | the help pages | Built (`docs/gem`, `gem-check`); the docs viewer and pager are pending (U-3, #78). |

The rename of the service and the junk generator is one future PR. When it lands, regenerate the PDF with a built/not-built column and delete this note.

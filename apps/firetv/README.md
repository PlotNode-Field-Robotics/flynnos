# FlynnOS TV app (FT-756)

A small app for Fire TV devices. It shows what FlynnOS sends it, full screen:
a picture, a PDF page, a text or a web page, and it opens YouTube links in the
YouTube app. It listens on port 8765 of the home network, over TLS only,
and answers only requests that carry the screen's key. When the TV sits idle
it can show one web page as its resting screen, in place of the stock
slideshow.

Plain Java and the Android SDK's own tools (`build.sh`): no Gradle and no
third-party code. GitHub builds an unsigned APK (`firetv` workflow); ARCADE,
which keeps the signing key, signs and installs it over ADB.

## Version numbers

The build gets its Android `versionCode` from `VERSION_CODE` (`build.sh`;
default 1 for a laptop build) and names the version `0.1.<code>`. The
workflow sets the code to the number of commits in the built commit's history
(`git rev-list --count HEAD`, full checkout) plus 2000. One counter serves
every build: the merge queue (`ci`) and the push to main (`firetv`) build the
same squashed commit and get the same code, and a later commit always gets a
higher one, so Android never refuses an update as a downgrade. The offset of
2000 puts the first such build (475 commits on main, so 2475) above 1757, the
highest per-workflow run number that was installed before this (FT-772).
Never set the code by hand lower than the installed one.

## Requests

Every request has the header `X-FlynnOS-Key`. The answer comes once the screen
has drawn it and says how long that took (`drawn_ms`, `total_ms`).

| Request | Body |
|---|---|
| `GET /ping` | none |
| `POST /show/picture` | the picture's bytes |
| `POST /show/pdf?page=N` | the PDF's bytes; empty to turn to page N of the open PDF |
| `POST /show/text` | UTF-8 text |
| `POST /show/web` | a web address |
| `POST /show/youtube` | a YouTube link |
| `POST /home` | none |
| `POST /rest` | the resting screen's web address; empty to clear it |

`/show/web` and `/rest` take `?width=N` (lay the page out N CSS pixels wide,
320 to 3840, fitted to the screen: a 1920 TV at 2x otherwise gives pages 960)
`?bare=1` (Home Assistant: its own kiosk mode hides
the sidebar, and the app hides the header with the view tabs) and `?fit=1`
(the view is scaled down, not laid out again, until it fits the screen's
height; rechecked as the page changes). `/show/web`
answers with the page's width in CSS pixels (`css_width`). The page is
changed only at the origin that was asked for, and the shaping stops once
the page is hidden or leaves that origin.

Put no secret in a shown or resting address (no token in a query string):
the resting address is stored in the app and `/ping` returns it. A page that
needs a sign-in is signed in to once, by the owner, in the page itself.

`/ping` (with the key) also says whether the resting screen is up, its page and the
Android API level.

## TLS

The app makes an EC key inside Android's keystore once (the key never leaves
it) with a self-signed certificate, and serves TLS 1.2 or 1.3 only. Senders
pin the certificate's SHA-256 instead of trusting a name. The app writes it
to the device log when pairing opens (`tls sha256 <hex>`), and the sender
reads it there over ADB, so a stranger on the network cannot stand in for
the screen, even while pairing.

The key and the screen's key file live in the app's own storage. Clearing
the app's data, or installing a build signed with another key (which
Android allows only after an uninstall), loses both: the screen is then
paired again, and FlynnOS pins its new certificate. An update signed with
the same key (`install -r`) keeps them, and keeps the web view's sign-ins.

## Resting screen

`RestDream` is an Android screensaver (a dream). Turn it on over ADB:

    settings put secure screensaver_components com.flynnos.tv/.RestDream
    settings put secure screensaver_enabled 1

It shows the `/rest` page full screen, or the word FlynnOS when none is set;
any remote key ends it. The screen and the resting screen share this app's
cookies and site storage, so a page that needs a sign-in is signed in to
once with `/show/web` of the same address, and the owner types the password.

## Android versions

Fire OS 6 is Android 7.1 (API 25); Fire OS 8 is Android 11. Calls newer than
API 25 live only in `NewApi.java`, each behind a version check, and the
build's API check (`API_CHECK_JAR`, set by the workflow) compiles every other
file against API 25, so a stray newer call fails the build, not the TV.

## PDFs on Fire TV

Fire OS ships no PDF engine: its `libpdfium.so` is a stub, so Android's
`PdfRenderer` reports 0 pages for any PDF. On Fire TV the sender draws the
page itself and sends it as a picture (`/show/picture`); `/show/pdf` is kept
for Android devices that have the engine.

## Limits

The key is checked before any body is read. Bodies are capped per request:
128 bytes for pairing, 8 KB for a web or YouTube address or the resting page, 1 MB of text, 20 MB
for a picture or PDF. At most 32 headers (16 KB), four requests at once, and
30 seconds per request; more gets an error, and the app keeps answering.

## Pairing

The key is set once. Over ADB, with a fresh one-time code (32 hex characters):

    am start-foreground-service -n com.flynnos.tv/.ListenService --es pair <code>

opens pairing for two minutes. Fire OS 6 (Android 7.1) has no
`start-foreground-service`: there use `am startservice` with the same rest. Then `POST /pair` with the code and a new
64-character hex key on two lines. A wrong code, a closed window and a
malformed body all get the same answer. The key itself never passes through
ADB. The listener is exported only behind the `DUMP` permission, which the
system and ADB's shell hold and store apps cannot get: Fire OS refuses ADB
for a service that is not exported at all.

On Fire OS the app may start itself from the background only with
`appops set com.flynnos.tv SYSTEM_ALERT_WINDOW allow`, given over ADB.

## Signing

ARCADE signs only an APK whose workflow run built `main` or the head
of this pull request's own branch, checked by commit sha, never one from a
fork.

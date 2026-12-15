# FlynnOS TV app (trial, FT-755)

A small app for Fire TV devices. It shows what FlynnOS sends it, full screen:
a picture, a PDF page, a text or a web page, and it opens YouTube links in the
YouTube app. It listens on port 8765 of the home network and answers only
requests that carry the screen's key.

Plain Java and the Android SDK's own tools (`build.sh`): no Gradle and no
third-party code. GitHub builds an unsigned APK (`firetv` workflow); ARCADE,
which keeps the signing key, signs and installs it over ADB.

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

## PDFs on Fire TV

Fire OS ships no PDF engine: its `libpdfium.so` is a stub, so Android's
`PdfRenderer` reports 0 pages for any PDF. On Fire TV the sender draws the
page itself and sends it as a picture (`/show/picture`); `/show/pdf` is kept
for Android devices that have the engine.

## Limits

The key is checked before any body is read. Bodies are capped per request:
128 bytes for pairing, 8 KB for a web or YouTube address, 1 MB of text, 20 MB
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

## Trial limits

- Requests travel as plain HTTP on the home network, so anyone on that network
  who can watch the traffic could read the key and what is shown. The real tool
  needs encryption before it carries private documents.
- Signing: ARCADE signs only an APK whose workflow run built `main` or the head
  of this pull request's own branch, checked by commit sha, never one from a
  fork.

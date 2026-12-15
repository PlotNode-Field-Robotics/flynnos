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

## Pairing

The key is set once: `am start-foreground-service -n com.flynnos.tv/.ListenService --ez pair true`
over ADB opens pairing for two minutes, then `POST /pair` with a new
64-character hex key as the body. The key never passes through ADB.

On Fire OS the app may start itself from the background only with
`appops set com.flynnos.tv SYSTEM_ALERT_WINDOW allow`, given over ADB.

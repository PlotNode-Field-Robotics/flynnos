---
id: home
kind: web-screen
summary: Home: the state of the door and of your sign-in
spec_hash: 0a4f3e20222ecc1c
---

# home

The first screen after sign-in, at `/`. It shows only what is true right now: whether the server answers, whether you are signed in, and which build of the app this is. No sample numbers, nothing that moves unless a real value moved. The rest says plainly that your day appears here when the data routes exist.

## Home Assistant tiles

At the top of Home sits a row of small tiles, one per `[[ha_read.tile]]` in the daemon's config. Each lists a few named facts (battery percent, solar watts, generator state and the like) that ARCADE reads from Home Assistant and the Portal draws itself. Only the entities you listed ever appear, and only as outside data (a note under the row says so).

- Nothing is set up: one quiet line, "No Home Assistant tiles are set up."
- Fresh: a green edge and the real value with its unit.
- Home Assistant is down or silent: the tile goes grey, keeps the last value, says "Old. Last heard 10 min ago", and a line above explains.
- Home Assistant says unavailable or unknown, or nothing has arrived yet: the tile says Unavailable, Unknown or "No value yet". Never a made-up number.
- The Portal cannot reach ARCADE: every tile is grey and the line says how long ago the last values were true, with a **Try again** button (44 px, touch first).

The row asks ARCADE (`GET /api/v1/tiles`, signed in only) every 10 seconds while Home is on screen. It never writes anything and has no controls other than Try again.

Why: a dashboard that shows made-up data is worse than an empty one (RL-16). The tiles are the glance version of the Home Assistant data, in the Portal's own look and under its sign-in (F-073).

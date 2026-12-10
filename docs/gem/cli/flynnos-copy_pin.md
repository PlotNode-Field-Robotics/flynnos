---
id: flynnos-copy pin
kind: cli
summary: flynnos-copy pin DIR [--name NAME]... -- DOOR...
spec_hash: 0b6169bfc710c573
---

# flynnos-copy pin

`flynnos-copy pin` puts the current listed procedures (every one with a `flynnos-catalogue` line, F-074), or exactly the ones named with `--name`) into a worker's clone, so a headless worker (`claude -p`, the Agent SDK, a CI job) can use them: those get no skills from an MCP server. It reads each procedure through the normal door (`get @skill`, `get @skill/<name>`, every file by `resources/read`), checks every file the way the server does (UTF-8 text, no hidden characters, sha256 and size, `SKILL.md` against the Agent Skills format and the name) and works the manifest digest out again. Only when all of that passes does it write:

- `DIR/.claude/skills/<name>/...`: the files, where Claude Code finds project skills;
- `DIR/.claude/skills/flynnos-pin.json` (format `procedure-pin/1`): each procedure's name, version, `PRC-n`, digest, focus and manifest.

```sh
flynnos-copy pin ~/work/clone -- ssh arcade-runner                      # every listed procedure
flynnos-copy pin ~/work/clone --name work-ticket -- ssh arcade-runner   # just one
flynnos-copy pin-verify ~/work/clone -- ssh arcade-runner               # check before the worker starts
```

It prints `{"pinned":[{name,version,digest}]}`. Exit 0 done, 1 refused (a file failed a check, a procedure is not served, or the door failed: nothing new is written), 2 usage. A folder is replaced only when the last pin wrote it and it still holds exactly what that pin wrote; any other folder of the same name is refused, never overwritten, and no link is followed. Without `--name` the pin is the whole set (a folder the last pin wrote that is not pinned now is removed); with `--name` the other pinned procedures are kept. After writing it checks the copy against the server through the same door.

Why: every Claude follows the same current procedure wherever it runs (F-061.1), and a worker loads it from disk at a known digest (orientation Stage 4).

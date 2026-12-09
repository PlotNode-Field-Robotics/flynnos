---
id: flynnosd owner show
kind: cli
summary: flynnosd owner show ID
spec_hash: fab151450ae416a9
---

# flynnosd owner show

Prints one procedure as you would confirm it, read straight from the service on this box: its state, name, version, who proposed it, what work the brief names it for, every file with its size and hash, the front-matter keys of its `SKILL.md`, the text of every file, and its digest.

```
sudo flynnosd owner show PRC-3
sudo flynnosd owner show PRC-3 references/steps.md
sudo flynnosd owner confirm PRC-3 sha256:<the digest it printed>
```

Lines starting `!!!` need your eye before you confirm:

- `allowed-tools` is set (the skill asks to run tools without asking);
- hidden characters (zero-width, bidi, tag, private-use, control, or a carriage return that is not before a newline) are in the text: each is printed as `<U+XXXX>`. Do not confirm such a procedure;
- a file cannot be shown (not UTF-8 text, over 1 MiB, or missing), with its size and hash: it is refused when served, so do not confirm;
- the `SKILL.md` fails the check, or names another procedure;
- the record's digest is not its own.

All the text is shown up to 1 MiB. A file past that says `NOT SHOWN` with the command that prints it alone; read it before you confirm. With a path, that file is printed with `SKILL.md`, and the others are listed.

The proof is the same as `owner confirm`: being root on this box, until FLYNN KEY (Touch ID) exists. It only reads. Never reachable over MCP or HTTP.

Why: the digest you confirm is the one you read, so an agent cannot get a yes for something other than what you saw (F-061.1).

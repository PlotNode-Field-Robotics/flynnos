---
id: flynnosd.device[].arcade.max_lines
kind: config-key
summary: flynnosd config key `device[].arcade.max_lines`
spec_hash: fa65534b8aa726ff
---

# flynnosd.device[].arcade.max_lines

`[device.arcade] max_lines` is the most journal lines one `arcade.logs.tail` call returns. A call that asks for more gets this many and `capped: true`.

```toml
max_lines = 200
```

1 to 500, default 200. Whatever the count, the text is also cut to about 7000 characters (the oldest lines go first) and every line to 400 characters, so one call can never flood a chat.

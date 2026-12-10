# Decision round: reference

Rests on: RL-1, RL-2, RL-6, RL-18, RL-19, F-057.3.

## One question, as asked

> **3. Keep a spare copy of the records on a second disk?**
> In plain words: every night we make a spare copy. Yes = it also goes on a second disk. No = one disk only: cheaper, riskier.
> My recommendation (a suggestion): **yes**, because one disk failing would lose the spare too.
> Reviewer A: yes, same reason. Reviewer B: no, cost. Reviewer C: yes, but weekly.

The names and numbers above are made up for the example.

## One decision record, as written

| Field | Content |
|---|---|
| `title` | short, plain |
| `question` | the yes/no as asked |
| `words` | his exact reply, character for character |
| `words_label` | `relayed` when an agent writes it; `owner` and `owner_confirmed` are only Flynn's to write (RC-012), his confirmation upgrades it |
| `reading` | what you took it to mean, one or two lines |
| `options` | the options and who favoured each |
| `outcome` | what will now be done |
| `decided_at` | the date |
| link | `supersedes` the older decision, if any; whether one is superseded is worked out from links |

A decision keeps its number (`F-058`); `F-58` finds the same one.

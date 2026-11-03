# Survival player and lockstep ticks

`crates/acacia-survival` plays Bedrock survival by rules, from a fresh spawn to the ender dragon,
on BDS instances that tick in lockstep with it: the server runs a tick only when the bot asks, and
the bot runs its next only once the server's is done, so a session runs as fast as the CPU allows
(about 1500 ticks a second against 20 in real time).

## Lockstep

The bot side is `BotConfig::lockstep` (or `ACACIA_LOCKSTEP=1`), in `crates/acacia-bot/src/lockstep.rs`.
The server side is a BDS with LeviLamina and its `lockstep` plugin, which speaks this protocol on
the `lockstep:v1` script-message channel:

| message | way | meaning |
| --- | --- | --- |
| `hello 1` | C→S | opt in |
| `hello 1 <tps> <gate>` | S→C | the answer |
| `start <k>` | C→S | the bot ran its tick k: run the server's |
| `ended <k> <level> <auth>` | S→C | done; every packet of the tick came before |
| `gate 0\|1` | S→C | real time / gated again |

A server that never answers leaves the bot on its own clock; one that stops answering for 5 s has
it tick in real time until an `ended` comes back. A gated tick also waits (3 s at most) for what
the game would have had time for: unanswered sub-chunk requests, missing columns around the player
and path searches in flight. Game time (`Bot::now`) runs 50 ms a tick while gated, so
`wait_ticks`, action timeouts, human pauses and window settling count ticks.

The plugin should send immediately while gated (its `lockstep status` line says `immediate sends`):
without that RakNet holds each tick's packets ~10 ms and lockstep runs near 100 ticks a second.

`cargo run --release -p acacia-survival --example lockstep` checks it against a fresh instance: one
server tick a bot tick, faster than real time, a 200-block walk with no corrections, the gate off
and on.

## Running

```
ACACIA_LOCKSTEP_BDS=<a BDS folder with the lockstep plugin>
ACACIA_SURVIVAL_WORK=target/survival        # default; the template copy and the instances
cargo run --release -p acacia-survival -- run --stages fresh,iron,nether,dragon --parallel 4
```

| option | default | |
| --- | --- | --- |
| `--stages a,b` | `fresh` | one session each, see below |
| `--seed random\|<n>` | random | the world seed (`n`, `n+1`, ... with `--repeat`) |
| `--until <milestone>` | the stage's | stop once reached |
| `--ticks N` | 400000 | the game ticks a session may take |
| `--difficulty` | `normal` | |
| `--parallel K` | 4 | sessions at the same time |
| `--repeat N` | 1 | each stage N times |

Each session gets its own instance folder (`instances/<stage>-<seed>.<time>/`): the server
(`server.log`) and the run (`run/survival.log`, `run/reports/*.json`, `run/memory.json`,
`run/result.json`). The run ends with a table of stage, seed, outcome, deaths and the tick each
milestone was reached at; the exit code is 0 only if every session reached its milestone.

## Milestones and stages

`wood → stone → food → bed → iron → diamonds → nether → eyes → end`. Each is a row of phases (early,
mid, end), each with a done check (the bag, the storage, worn armor, what the run remembers), its work
and the stock it leaves; the planner gets items from the storage, the bag, mining, the furnace, the
server's recipes or hunting, and plans again after every step.

| milestone | early | mid | end |
| --- | --- | --- | --- |
| `wood` | 10 logs | 3 wooden pickaxes and axes, a table, 32 logs | home founded, the living room built, 2 stacks of logs in its chest |
| `stone` | stone tools, a furnace | the storage room, 2 to 4 stacks of stone and of logs in it, spare pickaxes | the house lit, its door, table and furnace |
| `food` | 40 food points | a wheat field (optional: once there is water) | |
| `bed` | a bed, at home once the house stands (optional) | | |
| `iron` | iron tools, armor, shield, bucket | a spare pickaxe, shears, ingots and coal | |
| `diamonds` | diamond pickaxe and sword | obsidian, diamonds and lapis for the table | the enchanting room: its table, 15 bookshelves, the gear enchanted |

A phase reached stays reached, and what it stocks is kept between its low and high marks: under the low
mark it is gathered up to the high one before the next work. An optional phase never holds progress
up; one that is lost (the bed) is had again.

The home base is a house of three rooms in a row near the spawn (living, storage with eight double
chests by kind, enchanting), a wheat field south of it. The bag's surplus is put away there; after a
death the player respawns in its bed and takes what the storage keeps (the best tools, armor, food,
blocks) before going on, so a death or a broken tool costs a walk home, not the milestones again.

A stage starts part way, with the kit the milestones before it would have left (given by commands:
the player is an operator) and those milestones counted as reached:

| stage | starts with | plays until |
| --- | --- | --- |
| `fresh` | nothing | `iron` |
| `stone` | wooden tools, logs | `iron` |
| `iron` | stone tools, 5 stacks of logs, coal, food, a bed; a base with storage | `diamonds` |
| `diamonds` | iron gear, 5 stacks of iron, coal, food, a bed; a base with storage | `diamonds` |
| `nether` | diamond tools, iron armor, bow, food, blocks, obsidian, flint and steel; a full base | `nether` |
| `eyes` | as `nether`, plus 8 blaze rods and 16 pearls | `eyes` |
| `dragon` | as `nether`, in the End | `end` |
| `full` | nothing | `end` |

## Reading a log

Lines are `[<stage>-<seed>] t<tick> ...`:

- `milestone X: start (...)`, `milestone X reached (<ticks>, <wall>) stock: ...`, `milestone X failed (n): <code>: ...`
- `died at x y z (dimension): <server's cause>; back to the spot, picked up N items` or `; drops left: <why>`
- `night: sheltering ...` / `night: asleep in a bed ...` / `morning: ...`
- `reflex hostiles (fight zombie)`, `reflex drowning (swim up)` (repeats within 200 ticks are counted, not written)
- `status <dimension> x y z hp food xp | <what it is doing> | <ticks/s> (bot .. ms, server .. ms a tick)` every 1200 ticks
- `stall: no progress in N ticks; doing ...` (no item count rose for 6000 ticks, then twice as long each time), `step_repeat: ... failed N times in a row`, `failed: milestone X failed 5 times`: each with a JSON report in `reports/` (position, health, the bag, the last errors, the memory)

`RUST_LOG=acacia_survival=debug` adds the skills' details (refused placements and the like).

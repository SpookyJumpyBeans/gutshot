<div align="center">
  <img src="assets/logo.svg" alt="Gutshot logo: a spade with a hole shot through its centre" width="160">
  <h1>Gutshot</h1>
  <p>
    <a href="https://github.com/SpookyJumpyBeans/gutshot/actions/workflows/ci.yml"><img alt="Build status" src="https://img.shields.io/github/actions/workflow/status/SpookyJumpyBeans/gutshot/ci.yml?branch=main&style=for-the-badge&label=build&color=4de3ff&labelColor=0b1a2b&logo=githubactions&logoColor=4de3ff"></a>
    <img alt="Rust stable" src="https://img.shields.io/badge/rust-stable-ffd166?style=for-the-badge&logo=rust&logoColor=ffd166&labelColor=0b1a2b">
    <img alt="Compiles to WebAssembly" src="https://img.shields.io/badge/target-WebAssembly-9ce8cb?style=for-the-badge&logo=webassembly&logoColor=9ce8cb&labelColor=0b1a2b">
    <a href="https://spookyjumpybeans.github.io/gutshot/"><img alt="Playground" src="https://img.shields.io/badge/playground-live-1bb98e?style=for-the-badge&logo=googlechrome&logoColor=1bb98e&labelColor=0b1a2b"></a>
    <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-9ce8cb?style=for-the-badge&logo=opensourceinitiative&logoColor=9ce8cb&labelColor=0b1a2b"></a>
  </p>
</div>

A small, statically typed language for writing poker bots, compiled to
WebAssembly, with an arena where bots play heads-up No-Limit Hold'em against
each other.

**[Try it in your browser →](https://spookyjumpybeans.github.io/gutshot/)**
Write a bot, watch it compile as you type, and play it against the others.

```gutshot
bot TightAggro {
  fn act(s: State) -> Action {
    let eq = equity(s.hand, s.board)
    match s.street {
      Preflop => if s.hand.is_pair or s.hand.high >= Q { Raise(3bb) } else { Fold }
      _ => if eq > pot_odds(s) + 0.1 { Raise(s.pot / 2) }
           elif eq > pot_odds(s) { Call } else { Fold }
    }
  }
}
```

The full language design is in [SPEC.md](SPEC.md). Two guarantees shape it:
every bot decision terminates (no unbounded loops, no recursion), and nothing
is heap-allocated, so compiled bots are tiny and need no garbage collector.

## Status

| Part | State |
|---|---|
| Poker engine (hand evaluator, betting, showdown) | done |
| Duplicate-deal match runner with confidence intervals | done |
| `arena` CLI | done |
| Lexer and parser with error recovery | done |
| `gutshot` CLI (`check`, `ast`, `build`) | done |
| Type checker | done |
| Reference interpreter | done |
| WebAssembly code generator | done |
| Compiled bots in the arena | done |
| Browser playground | done |
| CFR solver and the `cfr` bot it trained | done |
| Exploitability score for any bot | done |

## Try it

Requires Rust (stable).

```sh
cargo test
cargo run --release -p gutshot-arena -- tight-aggro calling-station --deals 20000
cargo run --release -p gutshot-arena -- round-robin --deals 3000
cargo run --release -p gutshot-arena -- bench
cargo run -p gutshot-lang -- check examples/*.gut
cargo run -p gutshot-lang -- build examples/tight_aggro.gut
cargo run --release -p gutshot-arena -- examples/exploiter.gut maniac
cargo run --release -p gutshot-arena -- round-robin examples/*.gut
cargo run --release -p gutshot-arena -- exploit examples/lag.gut
```

Anywhere the arena takes a bot name it also takes a `.gut` file, compiled on
the fly, or a `.wasm` module from `gutshot build`.

Example output:

```
tight-aggro vs calling-station: 40000 hands (seed 1)
  tight-aggro:   +157.5 ±  10.2 bb/100
  showdowns: 73.2%
  result: tight-aggro wins
```

## Error messages

The parser reports every mistake in a file at once, in source order, with
hints for habits carried over from other languages:

```
error: expected `{` after the condition, found `=`
 --> examples/broken/typos.gut:6:18
  |
6 |     if s.to_call = 0 { Call } else { Fold }
  |                  ^ use `==` to compare

error: unexpected `&&`
  --> examples/broken/typos.gut:10:17
   |
10 |     s.pot > 100 && s.stack > 100
   |                 ^^ use `and`

error: `else if` is written `elif` in Gutshot
  --> examples/broken/typos.gut:14:27
   |
14 |     if s.pot > 0 { Call } else if s.pot == 0 { Fold }
   |                           ^^^^^^^ use `elif`
```

After an error the parser resumes at the next `fn` or `var`, and the lexer
substitutes the intended keyword for `&&`, `||` and `!`, so one mistake never
produces a cascade of follow-on errors.

A file that parses then goes through the type checker, which also reports
every error at once. It catches mistakes the parser cannot see:

```
error: cannot apply `*` to `Int` and `Float`
 --> examples/broken/types.gut:6:5
  |
6 |     r.opp_raises / hands * 1.5
  |     ^^^^^^^^^^^^^^^^^^^^^^^^^^ `Int` * `Float`
  = note: there are no implicit conversions: convert the `Int` side with `float(...)`

error: unused value of type `Action`
  --> examples/broken/types.gut:10:40
   |
10 |     if equity(s.hand, s.board) > 0.8 { Raise(s.pot) }
   |                                        ^^^^^^^^^^^^ this value is never used
   = note: to leave the function early, write `return` before it

error: `match` does not cover `Turn` or `River`
  --> examples/broken/types.gut:11:5
   |
11 |     match s.street {
   |     ^^^^^^^^^^^^^^ not every case is handled
   = note: add an arm for each, or a `_ =>` arm
```

It also rejects recursion and loops without literal bounds, which is how the
compiler guarantees that every decision terminates. An expression whose type
cannot be worked out is skipped by every later check, so an unknown name gets
one error however often it appears.

## Example bots

Each bot in `examples/` plays a known poker style. These are the average
results of a round robin with the built-in bots
(`arena round-robin examples/*.gut --deals 3000`, seed 1):

| Bot | Style | bb/100 |
|---|---|---|
| `trapper` | Slow-plays strong hands, then moves all in on the river | +526 |
| `value_bettor` | Bets big with good hands and never bluffs | +325 |
| `profiler` | Tracks how often the opponent folds and raises, and adjusts | +242 |
| `lag` | Loose-aggressive: raises most buttons and bets most flops | +214 |
| `exploiter` | Tightens up against aggressive opponents | +172 |
| `push_fold` | All in before the flop with pairs, aces and suited connectors | +120 |
| `cfr` (built in) | Near-equilibrium strategy from the [solver](#solver) | +119 |
| `balanced` | Game-theory style: bluffs sized to the bet, mixed calls | +88 |
| `tight_aggro` | Strong starting hands only; a port of the Rust `tight-aggro` | -76 |

`cfr` is mid-table, yet it is the only bot that beats every other one. An
equilibrium strategy is built not to lose to anybody; `trapper` leads the
average by winning far more from the weakest bots.

## Solver

`crates/solver` computes the `cfr` bot's strategy by playing against itself,
using Monte Carlo counterfactual regret minimisation, the family of
algorithms behind the strongest poker programs. It has no dependencies.

**Checked where the answer is known.** Kuhn and Leduc poker are small enough
to measure the error exactly, and they run through the same code as hold'em.
After a million iterations (`solve check`):

| Game | Value to first player | Known value | Exploitability |
|---|---|---|---|
| Kuhn | -0.0556 | -1/18 = -0.0556 | 0.0009 chips a hand |
| Leduc | -0.0866 | -0.0856 | 0.0125 chips a hand |

**Hold'em, simplified.** The real game is far too big to solve, so hands are
grouped into buckets (169 before the flop, 75 on the flop and turn by current
and final strength, 40 on the river) and bets are limited to a third of the
pot, three quarters of the pot and all in. That leaves 5,868 decision points
and 736,245 strategy entries, stored in 368 KB. Training takes about six
minutes on ten threads:

```sh
cargo run --release -p gutshot-solver -- check
cargo run --release -p gutshot-solver -- holdem --threads 10
```

**How good is it?** An opponent trained specifically to beat it wins 2.4
bb/100 inside the simplified game, against 1,148 bb/100 for an untrained
strategy. That is a lower bound, and it says nothing about the full game,
where opponents may bet any amount. There the bot treats an unknown size as
one of the nearest sizes it knows. Head to head over 20,000 hands each
(`arena cfr <bot> --deals 10000`), it beats every bot here:

| Opponent | bb/100 | Opponent | bb/100 |
|---|---|---|---|
| `calling-station` | +169 ± 20 | `balanced` | +90 ± 24 |
| `random` | +144 ± 21 | `exploiter` | +75 ± 22 |
| `lag` | +132 ± 25 | `tight_aggro` | +56 ± 26 |
| `profiler` | +130 ± 24 | `value_bettor` | +54 ± 21 |
| `trapper` | +119 ± 22 | `push_fold` | +48 ± 16 |
| `maniac` | +95 ± 47 | | |

Its known weak spot is an opponent who keeps making minimum bets, a size it
never trained on: it wins only 14 ± 13 bb/100 against one.

## How beatable is a bot?

Winning a round robin only shows that a bot beats those opponents. `arena
exploit` asks a harder question: how much would it lose to someone who had
studied it? It treats the bot as a black box and

1. **scouts** it over tens of thousands of hands, recording what it does with
   which cards,
2. **counters** it, using the solver to build the best reply to that record,
   and repeats both steps so that bots which adapt are caught adapting, and
3. **scores** it by what the best counter wins on fresh hands of the real
   game.

| Bot | Loses at least (bb/100) | Round robin |
|---|---|---|
| `cfr` | 1 ± 5 | +119 |
| `exploiter` | 606 ± 13 | +172 |
| `tight_aggro` | 655 ± 16 | -76 |
| `value_bettor` | 829 ± 15 | +325 |
| `trapper` | 1,018 ± 16 | +526 |
| `lag` | 1,096 ± 19 | +214 |
| `balanced` | 1,100 ± 17 | +88 |
| `push_fold` | 1,125 ± 25 | +120 |
| `profiler` | 1,138 ± 18 | +242 |
| `random` | 1,355 ± 22 | -470 |
| `maniac` | 1,529 ± 21 | -761 |
| `calling-station` | 2,537 ± 20 | -437 |

The two rankings disagree. `trapper` wins the round robin, yet loses heavily
to an opponent who knows its habits. For scale, folding every hand loses 75.

Each score is a lower bound: that counter really won that much, but a better
one may exist. In particular, counters only use the solver's bet sizes, so
they cannot find a weakness to other sizes, such as the one `cfr` has to
minimum bets.

The playground has the same test behind "How beatable is it?". It uses a
smaller budget that suits a browser tab, and gives exactly the numbers
`arena exploit --quick` does. Most of its scores come out lower than the full
ones above, by up to a third.

## Playground

The [playground](https://spookyjumpybeans.github.io/gutshot/) runs entirely
in the browser: write a bot, and every edit is compiled to WebAssembly as you
type, with errors underlined in the editor. Play it against the built-in bots
and the examples, or against all of them at once, and step through the first
hands of each match.

It is rebuilt and deployed to GitHub Pages on every push to `main`. To run
it locally:

```sh
sh scripts/build-playground.sh
python3 -m http.server -d target/playground 8000   # then open localhost:8000
```

How it fits together:

- `crates/web` builds the compiler and the poker engine into one Wasm module
  (about 770 KB, half of it the solver's strategy) with a plain C-style interface, so the page needs no
  generated glue code.
- Each bot you compile becomes its own small Wasm module. The engine calls it
  through two imports, and the bot's `equity` and `random` imports call back
  into the engine, so results match the `arena` command exactly for the same
  seed.
- Matches run in a Web Worker, so the page stays responsive. Compiled bots
  play about 7,000 hands per second in the browser; most of that time is the
  Monte Carlo equity estimate.

## Compiling to WebAssembly

`gutshot build` turns a bot into a small WebAssembly module: the examples
compile to between 680 bytes and 1.1 KB. The interface is in [SPEC.md §7](SPEC.md).

- **No linear memory.** Every Gutshot value fits in one Wasm number: a hand
  is two card bytes packed into an `i32`, a board is up to five 6-bit cards
  and a length packed into an `i64`, and an action is an `i64` with the raise
  amount in the high bits. Game state lives in globals.
- **Cannot trap.** Division by zero gives 0, `MIN / -1` wraps, and `int()`
  saturates, so a compiled bot never crashes mid-match.
- **Two imports**, `equity` and `random`, so the host controls all randomness
  and matches stay reproducible from a seed.

The compiler is tested against a tree-walking reference interpreter: the two
must return identical actions on thousands of random game states, for the
examples, for feature-heavy test bots and for 400 randomly generated
expressions full of edge cases (zero divisors, `MIN`, `-0.0`). Compiled
`tight_aggro.gut` also wins or loses exactly the same chips, hand for hand,
as the hand-written Rust `tight-aggro` bot it ports.

## How matches are scored

Poker results are noisy, so the arena uses **duplicate dealing**: every deck
is played twice, once with each bot on the button, so each bot receives the
same cards its opponent had. Card luck largely cancels. Two identical bots
score exactly 0, and results are reported in big blinds per 100 hands with a
95% confidence interval.

## Engine notes

- Cards are `u8`s (`rank * 4 + suit`); hands are scored into a single `u32`
  so showdowns are integer comparisons. The evaluator is checked against the
  known category counts for all 2,598,960 five-card hands.
- Throughput is about 2 million hands per second on one core for simple bots.
- Bots cannot make illegal moves: every action is normalised to the nearest
  legal one (a fold facing no bet becomes a check, raises are clamped to the
  legal range).
- The engine and compiler have no dependencies, so both compile unchanged to
  WebAssembly for the playground. Only the arena pulls in a Wasm runtime
  ([wasmi](https://github.com/wasmi-labs/wasmi)) to run compiled bots.

## Layout

```
crates/poker   engine: cards, evaluator, equity, game, reference bots, matches
crates/arena   command-line match runner; runs compiled bots on wasmi
crates/lang    lexer, parser, type checker, interpreter, Wasm code generator,
               diagnostics and the `gutshot` CLI
crates/solver  CFR solver, the trained strategy and the `cfr` bot
crates/web     compiler and engine built for the browser
web            playground page (HTML, CSS, JavaScript)
scripts        playground build script
examples       example bots (`broken/` holds deliberate mistakes)
assets         logo
SPEC.md        language specification
```

## License

MIT

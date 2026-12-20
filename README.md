<div align="center">
  <img src="assets/logo.svg" alt="Gutshot logo: a spade with a hole shot through its centre" width="160">
  <h1>Gutshot</h1>
  <p>
    <a href="https://github.com/SpookyJumpyBeans/gutshot/actions/workflows/ci.yml"><img alt="Build status" src="https://img.shields.io/github/actions/workflow/status/SpookyJumpyBeans/gutshot/ci.yml?branch=main&style=for-the-badge&label=build&color=4de3ff&labelColor=0b1a2b&logo=githubactions&logoColor=4de3ff"></a>
    <img alt="Rust stable" src="https://img.shields.io/badge/rust-stable-ffd166?style=for-the-badge&logo=rust&logoColor=ffd166&labelColor=0b1a2b">
    <img alt="Compiles to WebAssembly" src="https://img.shields.io/badge/target-WebAssembly-9ce8cb?style=for-the-badge&logo=webassembly&logoColor=9ce8cb&labelColor=0b1a2b">
    <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-9ce8cb?style=for-the-badge&logo=opensourceinitiative&logoColor=9ce8cb&labelColor=0b1a2b"></a>
  </p>
</div>

A small, statically typed language for writing poker bots, compiled to
WebAssembly, with an arena where bots play heads-up No-Limit Hold'em against
each other.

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
| `gutshot` CLI (`check`, `ast`) | done |
| Type checker | done |
| WebAssembly code generator | next |
| Browser playground | planned |
| CFR-solved reference bot and exploitability score | planned |

## Try it

Requires Rust (stable).

```sh
cargo test
cargo run --release -p gutshot-arena -- tight-aggro calling-station --deals 20000
cargo run --release -p gutshot-arena -- round-robin --deals 3000
cargo run --release -p gutshot-arena -- bench
cargo run -p gutshot-lang -- check examples/*.gut
```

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
- No dependencies, so the engine compiles unchanged to WebAssembly for the
  playground.

## Layout

```
crates/poker   engine: cards, evaluator, equity, game, reference bots, matches
crates/arena   command-line match runner
crates/lang    lexer, parser, type checker, diagnostics and the `gutshot` CLI
examples       example bots (`broken/` holds deliberate mistakes)
assets         logo
SPEC.md        language specification
```

## License

MIT

# Gutshot Language Specification (v0.1 draft)

Gutshot is a small, statically typed language for writing heads-up No-Limit
Hold'em bots. A Gutshot program compiles to a single WebAssembly module that the
arena loads and calls once per decision. Source files use the `.gut` extension.

## Design goals

1. **Every decision terminates.** No unbounded loops and no recursion, so a bot
   can never hang a tournament. The compiler proves this; the runtime does not
   need a timeout.
2. **No heap.** All values are fixed-size scalars or records. No garbage
   collector, no allocator, tiny Wasm output.
3. **Errors before the first hand.** Type errors, non-exhaustive `match`es and
   bad action arguments are caught at compile time with source-located
   messages.
4. **Poker in the vocabulary.** Chips, big blinds, cards and streets are
   built-in concepts, not library code.

## Example

```gutshot
bot TightAggro {
  // Persists across hands: used for opponent modelling.
  var opp_raises: Int = 0
  var hands: Int = 0

  fn act(s: State) -> Action {
    let eq = equity(s.hand, s.board)
    match s.street {
      Preflop => if s.hand.is_pair or s.hand.high >= Q { Raise(3bb) } else { Fold }
      _ => {
        if eq > pot_odds(s) + 0.1 { Raise(s.pot / 2) }
        elif eq > pot_odds(s) { Call }
        else { Fold }
      }
    }
  }

  fn on_hand_end(r: Result) {
    hands = hands + 1
    opp_raises = opp_raises + r.opp_raises
  }
}
```

## 1. Lexical structure

- Comments: `// to end of line`.
- Identifiers: `[A-Za-z_][A-Za-z0-9_]*`. Identifiers beginning with an
  uppercase letter are reserved for types, enum variants and rank constants.
- Integer literals: `42`. Float literals: `0.25` (a digit is required on both
  sides of the dot).
- Big-blind literals: `3bb`, `2.5bb`. Type `Int`, value is the amount in chips
  (rounded down).
- Rank constants: `Two` … `Ten`, and the short forms `J`, `Q`, `K`, `A`.
  Type `Rank`.
- Keywords: `bot fn let var if elif else match for in and or not true false
  return`.

## 2. Types

| Type     | Values | Wasm repr |
|----------|--------|-----------|
| `Int`    | 64-bit signed integer | `i64` |
| `Float`  | 64-bit IEEE float | `f64` |
| `Bool`   | `true`, `false` | `i32` |
| `Rank`   | `Two`..`A`, ordered | `i32` |
| `Suit`   | `Clubs Diamonds Hearts Spades` | `i32` |
| `Card`   | a single card | `i32` |
| `Street` | `Preflop Flop Turn River` | `i32` |
| `Action` | `Fold`, `Call`, `Raise(Int)` | `i64` (tagged) |
| `Hand`   | the bot's two hole cards (record, read-only) | — |
| `Board`  | 0–5 community cards (read-only) | — |
| `State`  | decision context (record, read-only) | — |
| `Result` | end-of-hand summary (record, read-only) | — |

There are no implicit conversions. `Int` → `Float` uses `float(x)`;
`Float` → `Int` uses `int(x)` (truncation).

### 2.1 Built-in records

`State`
| field | type | meaning |
|---|---|---|
| `hand` | `Hand` | hole cards |
| `board` | `Board` | community cards |
| `street` | `Street` | current street |
| `pot` | `Int` | all chips in the middle, including this street's bets |
| `to_call` | `Int` | chips needed to call (0 = check is free) |
| `stack` | `Int` | my remaining chips |
| `opp_stack` | `Int` | opponent's remaining chips |
| `min_raise` | `Int` | smallest legal raise-to amount |
| `max_raise` | `Int` | largest legal raise-to amount (all-in) |
| `button` | `Bool` | am I on the button (small blind)? |
| `big_blind` | `Int` | size of the big blind in chips |
| `opp_raises` | `Int` | opponent raises so far this hand |

`Hand`: `a: Card`, `b: Card`, `high: Rank`, `low: Rank`, `is_pair: Bool`,
`suited: Bool`, `gap: Int` (rank distance between the cards).

`Board`: `len: Int`, `get(i: Int) -> Card` (index must be a compile-time
constant or loop variable in `0..5`).

`Card`: `rank: Rank`, `suit: Suit`.

`Result`: `won: Int` (chips, negative when lost), `showdown: Bool`,
`opp_raises: Int`, `opp_folded: Bool`.

## 3. Program structure

A program is exactly one `bot Name { ... }` block containing:

- zero or more `var name: Type = constant` declarations (persist for the whole
  match, initialised once);
- exactly one `fn act(s: State) -> Action`;
- optionally `fn on_hand_end(r: Result)`;
- any number of helper functions `fn name(params) -> Type { ... }`.

Helper functions may call other helpers, but the call graph must be acyclic
(recursion is a compile error).

## 4. Statements and expressions

Blocks are expression-oriented: the last expression in a block is its value.

```
let x = expr              // immutable local, type inferred
let x: Type = expr        // with annotation
name = expr               // assignment: only to `var` bot fields
if c { .. } elif c { .. } else { .. }
match e { Pat => expr, ... }
for i in 0..N { .. }      // N must be an integer literal ≤ 1000
return expr
```

- `if` used as a value must have an `else` branch, and all branches must have
  the same type.
- `match` works on `Street`, `Suit`, `Rank`, `Bool` and `Action`. Arms are
  checked for exhaustiveness; `_` matches anything.
- Operators, lowest to highest precedence: `or`; `and`; `not`;
  `== != < <= > >=`; `+ -`; `* / %`; unary `-`; call and field access.
  Arithmetic requires both operands to have the same numeric type. `Rank`
  supports comparison only.
- Integer division by zero yields 0 (defined behaviour, no trap).

## 5. Built-in functions

| function | type | notes |
|---|---|---|
| `equity(h: Hand, b: Board)` | `Float` | Monte Carlo win probability vs a random hand, 0..1 |
| `pot_odds(s: State)` | `Float` | `to_call / (pot + to_call)` |
| `random()` | `Float` | uniform in [0,1), seeded per match |
| `float(x: Int)` / `int(x: Float)` | | conversions |
| `min`, `max`, `abs` | numeric | |

These are imported from the host; the compiler emits Wasm imports for them.

## 6. Action semantics

The engine normalises every action so a bot can never make an illegal move:

- `Fold` when `to_call == 0` becomes a check.
- `Call` when `to_call == 0` is a check; a call larger than the stack is an
  all-in call.
- `Raise(x)` sets this street's total bet to `x` chips. It is clamped to
  `[min_raise, max_raise]`. If the opponent is already all-in, it becomes
  `Call`.

## 7. Compilation target

Each program compiles to a Wasm module exporting:

- `act(...) -> i64` — state fields are passed as parameters; returns a tagged
  action (`0` fold, `1` call, `2 | amount << 2` raise).
- `on_hand_end(...)` — if defined.
- bot `var`s become mutable Wasm globals.

The module has no memory export unless a future version needs one.

## Not in v0.1 (ideas for later)

Arrays, user-defined records and enums, string output for debugging, multiway
pots, user-supplied equity ranges.

//! Compiled Gutshot bots in the arena.
//!
//! A [`GutBot`] runs a compiled `.wasm` module on the `wasmi` engine and
//! adapts it to the engine's [`Bot`] trait: it packs each decision's view
//! into the arguments of SPEC.md §7.3 and decodes the returned action.

use lang::rt;
use poker::cards::Card;
use poker::equity::{equity, DEFAULT_SAMPLES};
use poker::game::{Action, Bot, HandResult, Street, View};
use poker::rng::Rng;
use wasmi::{Caller, Engine, Linker, Module, Store, TypedFunc};

/// What a bot's `equity` and `random` imports run against: the engine's real
/// Monte Carlo equity, driven by the bot's own seeded generator.
pub struct BotHost {
    rng: Rng,
}

impl BotHost {
    fn equity(&mut self, hand: i32, board: i64) -> f64 {
        let hole = [Card(rt::hand_a(hand) as u8), Card(rt::hand_b(hand) as u8)];
        let cards: Vec<Card> = rt::unpack_board(board).into_iter().map(Card).collect();
        equity(hole, &cards, DEFAULT_SAMPLES, &mut self.rng)
    }
}

type ActFn = TypedFunc<(i32, i64, i32, i64, i64, i64, i64, i64, i64, i32, i64, i64), i64>;
type EndFn = TypedFunc<(i64, i32, i64, i32), ()>;

pub struct GutBot {
    name: String,
    store: Store<BotHost>,
    act: ActFn,
    end: Option<EndFn>,
}

impl GutBot {
    /// Compiles Gutshot source. Errors come back rendered, ready to print.
    #[cfg(test)]
    pub fn from_source(name: &str, src: &str, seed: u64, big_blind: u32) -> Result<GutBot, String> {
        let bytes = lang::compile_source(src).map_err(|d| lang::diag::render_all(&d, src, name))?;
        GutBot::from_wasm(name, &bytes, seed, big_blind)
    }

    /// Loads an already compiled module.
    pub fn from_wasm(
        name: &str,
        bytes: &[u8],
        seed: u64,
        big_blind: u32,
    ) -> Result<GutBot, String> {
        let fail = |e: &dyn std::fmt::Display| format!("{name}: {e}");
        let engine = Engine::default();
        let module = Module::new(&engine, bytes).map_err(|e| fail(&e))?;
        let mut store = Store::new(
            &engine,
            BotHost {
                rng: Rng::new(seed),
            },
        );
        let mut linker = Linker::new(&engine);
        linker
            .func_wrap(
                "env",
                "equity",
                |mut c: Caller<'_, BotHost>, h: i32, b: i64| c.data_mut().equity(h, b),
            )
            .map_err(|e| fail(&e))?;
        linker
            .func_wrap("env", "random", |mut c: Caller<'_, BotHost>| {
                c.data_mut().rng.float()
            })
            .map_err(|e| fail(&e))?;
        let inst = linker
            .instantiate_and_start(&mut store, &module)
            .map_err(|e| fail(&e))?;
        inst.get_typed_func::<i64, ()>(&store, "init")
            .map_err(|e| fail(&e))?
            .call(&mut store, big_blind as i64)
            .map_err(|e| fail(&e))?;
        Ok(GutBot {
            name: name.to_string(),
            act: inst.get_typed_func(&store, "act").map_err(|e| fail(&e))?,
            end: inst.get_typed_func(&store, "on_hand_end").ok(),
            store,
        })
    }
}

fn street_index(s: Street) -> i32 {
    match s {
        Street::Preflop => 0,
        Street::Flop => 1,
        Street::Turn => 2,
        Street::River => 3,
    }
}

impl Bot for GutBot {
    fn name(&self) -> &str {
        &self.name
    }

    fn act(&mut self, v: &View) -> Action {
        let board: Vec<u8> = v.board.iter().map(|c| c.0).collect();
        let args = (
            rt::pack_hand(v.hole[0].0, v.hole[1].0),
            rt::pack_board(&board),
            street_index(v.street),
            v.pot as i64,
            v.to_call as i64,
            v.stack as i64,
            v.opp_stack as i64,
            v.min_raise as i64,
            v.max_raise as i64,
            v.button as i32,
            v.big_blind as i64,
            v.opp_raises as i64,
        );
        // Compiled bots cannot trap by construction; folding is the safe
        // answer if the engine ever reports an error anyway.
        let Ok(action) = self.act.call(&mut self.store, args) else {
            return Action::Fold;
        };
        match rt::decode_action(action) {
            rt::Decoded::Fold => Action::Fold,
            rt::Decoded::Call => Action::Call,
            rt::Decoded::Raise(x) => Action::Raise(x.clamp(0, u32::MAX as i64) as u32),
        }
    }

    fn hand_end(&mut self, seat: usize, r: &HandResult) {
        if let Some(end) = &self.end {
            let opp = 1 - seat;
            let args = (
                r.delta[seat],
                r.showdown as i32,
                r.raises[opp] as i64,
                (r.folded == Some(opp)) as i32,
            );
            let _ = end.call(&mut self.store, args);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poker::bots::{CallingStation, Maniac, TightAggro};
    use poker::game::Config;
    use poker::matchup::play_match;

    const TIGHT_AGGRO: &str = include_str!("../../../examples/tight_aggro.gut");

    /// tight_aggro.gut is a port of the Rust `tight-aggro` bot. Compiled and
    /// given the same seed, it must win or lose exactly the same chips in
    /// every hand, which also checks that it asks for equity at the same
    /// moments as the Rust bot.
    #[test]
    fn compiled_tight_aggro_plays_like_the_rust_bot() {
        let cfg = Config::default();
        for (seed, deals) in [(1, 400), (7, 400)] {
            let mut gut =
                GutBot::from_source("tight_aggro", TIGHT_AGGRO, seed, cfg.big_blind).unwrap();
            let mut rust = TightAggro::new(seed);
            let a = play_match(&cfg, &mut gut, &mut CallingStation, deals, 99);
            let b = play_match(&cfg, &mut rust, &mut CallingStation, deals, 99);
            assert_eq!((a.net, a.showdowns), (b.net, b.showdowns));

            let mut gut =
                GutBot::from_source("tight_aggro", TIGHT_AGGRO, seed, cfg.big_blind).unwrap();
            let mut rust = TightAggro::new(seed);
            let a = play_match(&cfg, &mut gut, &mut Maniac, deals, 5);
            let b = play_match(&cfg, &mut rust, &mut Maniac, deals, 5);
            assert_eq!((a.net, a.showdowns), (b.net, b.showdowns));
        }
    }

    #[test]
    fn every_example_plays_a_match() {
        let cfg = Config::default();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|x| x == "gut") {
                let src = std::fs::read_to_string(&path).unwrap();
                let mut bot = GutBot::from_source("x", &src, 3, cfg.big_blind).unwrap();
                let s = play_match(&cfg, &mut bot, &mut Maniac, 50, 3);
                assert_eq!(s.hands(), 100);
            }
        }
    }

    #[test]
    fn compile_errors_are_rendered() {
        let err = GutBot::from_source(
            "bad.gut",
            "bot B { fn act(s: State) -> Action { 1 } }",
            0,
            100,
        )
        .err()
        .unwrap();
        assert!(err.contains("error"), "{err}");
    }
}

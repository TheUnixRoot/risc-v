//! Snake (ejemplo 08) contra un modelo del juego escrito aparte: cada fotograma debe coincidir.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod common;

use common::asm;
use rv32_core::config::{Mode, SimConfig};
use rv32_core::examples::find;
use rv32_core::simulator::{Burst, Simulator, StopReason};
use std::collections::VecDeque;

type Cell = (i32, i32);

const KEYS: &[u8; 6] = b"wsad \n";
const DIRS: [Cell; 4] = [(0, -1), (0, 1), (-1, 0), (1, 0)];
const RIGHT: usize = 3;
const BODY: u32 = 0x20A040;
const HEAD: u32 = 0xC0FF40;
const CURTAIN: u32 = 0x500000;

fn moved(from: Cell, dir: usize) -> Cell {
    (from.0 + DIRS[dir].0, from.1 + DIRS[dir].1)
}

fn inside((x, y): Cell) -> bool {
    (0..16).contains(&x) && (0..16).contains(&y)
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }
}

#[derive(PartialEq, Debug)]
enum Step {
    Alive,
    HitWall,
    BitItself,
    Won,
}

/// El juego según su descripción, más la cola de teclas y el generador del hardware.
struct Model {
    body: VecDeque<Cell>,
    dir: usize,
    fruit: Option<Cell>,
    rng: u32,
    score: u32,
    buttons: u32,
    seen: u32,
    keys: VecDeque<u8>,
}

impl Model {
    fn new() -> Self {
        let mut m = Model {
            body: VecDeque::new(),
            dir: RIGHT,
            fruit: None,
            rng: 0x2545_F491,
            score: 0,
            buttons: 0,
            seen: 0,
            keys: VecDeque::new(),
        };
        m.start();
        m
    }

    fn start(&mut self) {
        self.body = (2..6).map(|x| (x, 8)).collect();
        self.dir = RIGHT;
        self.score = 0;
        self.seen = self.buttons;
        self.place_fruit();
    }

    fn place_fruit(&mut self) {
        loop {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 17;
            self.rng ^= self.rng << 5;
            let at = ((self.rng & 15) as i32, (self.rng >> 4 & 15) as i32);
            if !self.body.contains(&at) {
                self.fruit = Some(at);
                return;
            }
        }
    }

    fn head(&self) -> Cell {
        *self.body.back().unwrap()
    }

    fn push_key(&mut self, key: u8) {
        if self.keys.len() == 16 {
            self.keys.pop_front();
        }
        self.keys.push_back(key);
    }

    fn step(&mut self) -> Step {
        let pressed = self.buttons & !self.seen;
        self.seen = self.buttons;
        let key = self.keys.pop_front();
        let wanted = key
            .and_then(|k| KEYS[..4].iter().position(|c| *c == k))
            .or_else(|| (0..4).find(|bit| pressed >> bit & 1 == 1));
        if let Some(dir) = wanted {
            // Media vuelta: se ignora.
            if dir != self.dir ^ 1 {
                self.dir = dir;
            }
        }
        let next = moved(self.head(), self.dir);
        if !inside(next) {
            return Step::HitWall;
        }
        if Some(next) == self.fruit {
            self.body.push_back(next);
            self.score += 1;
            self.fruit = None;
            if self.body.len() == 256 {
                return Step::Won;
            }
            self.place_fruit();
            return Step::Alive;
        }
        // La cola deja libre su casilla en el mismo paso.
        self.body.pop_front();
        if self.body.contains(&next) {
            return Step::BitItself;
        }
        self.body.push_back(next);
        Step::Alive
    }

    fn draw(&self) -> Vec<u32> {
        let mut screen = vec![0x080C18; 4096];
        let body = self.body.iter().map(|c| (*c, BODY));
        let head = Some((self.head(), HEAD));
        for ((x, y), color) in body.chain(head).chain(self.fruit.map(|f| (f, 0xFF3030))) {
            for i in 0..16 {
                screen[((y * 4 + i / 4) * 64 + x * 4 + i % 4) as usize] = color;
            }
        }
        screen
    }
}

/// El programa y el modelo, con las mismas entradas.
struct Game {
    sim: Simulator,
    model: Model,
}

impl Game {
    /// Con las pausas recortadas para que la prueba sea rápida.
    fn new(config: SimConfig) -> Self {
        let mut src = find("08_snake_64x64").unwrap().source.to_owned();
        for (from, to) in [
            (".eqv PAUSA,      1200000", ".eqv PAUSA, 2500"),
            (".eqv PAUSA_MIN,  500000", ".eqv PAUSA_MIN, 2000"),
            (".eqv ACELERA,    35000", ".eqv ACELERA, 100"),
            ("li   s6, 60000", "li   s6, 3000"),
            ("li   s6, 400000", "li   s6, 6000"),
        ] {
            assert_eq!(src.matches(from).count(), 1, "{from}");
            src = src.replace(from, to);
        }
        Game {
            sim: Simulator::new(asm(&src), config).unwrap(),
            model: Model::new(),
        }
    }

    fn frame(&mut self) -> Vec<u32> {
        frame(&mut self.sim)
    }

    fn set_buttons(&mut self, mask: u32) {
        let pressed = mask & !self.model.buttons;
        self.model.buttons = mask;
        self.sim.with_soc(|soc| soc.set_buttons(mask));
        for (bit, key) in KEYS.iter().enumerate() {
            if pressed >> bit & 1 == 1 {
                self.key(*key);
            }
        }
    }

    fn key(&mut self, key: u8) {
        self.model.push_key(key);
        self.sim.with_soc(|soc| soc.push_key(key));
    }

    /// Espera al siguiente fotograma y lo compara entero con el modelo.
    fn check(&mut self) {
        let screen = self.frame();
        let m = &self.model;
        assert!(screen == m.draw(), "{:?}, puntos {}", m.body, m.score);
        let soc = &self.sim.arch().sys.soc;
        assert_eq!(soc.seven_seg(), m.score);
        assert_eq!(soc.leds(), (1 << m.score.min(16)) - 1);
    }

    /// Cortina y parpadeo; termina al empezar otra partida.
    fn game_over(&mut self, random: &mut Random) {
        for bottom in 0..16 {
            let screen = self.frame();
            for (at, x) in (0..=bottom).flat_map(|y| (0..16).map(move |x| (y, x))) {
                let color = screen[at * 256 + x * 4];
                if self.model.body.contains(&(x as i32, at as i32)) {
                    assert!(matches!(color, BODY | HEAD));
                } else {
                    assert_eq!(color, CURTAIN);
                }
            }
            // Lo pulsado durante la cortina se descarta.
            if random.below(4) == 0 {
                self.set_buttons(random.below(64) as u32);
                self.key(b' ');
            }
        }
        self.model.keys.clear();
        self.model.seen = self.model.buttons;
        for wait in 0.. {
            assert!(self.frame().iter().all(|p| p >> 16 >= 0x50));
            if wait < 3 {
                continue;
            }
            if random.below(2) == 0 {
                self.key(b"wx \n"[random.below(4) as usize]);
            } else {
                self.set_buttons(random.below(64) as u32);
            }
            let m = &mut self.model;
            let key = m.keys.pop_front();
            let pressed = m.buttons & !m.seen;
            m.seen = m.buttons;
            if matches!(key, Some(b' ' | b'\n')) || pressed & 0x30 != 0 {
                m.start();
                return;
            }
        }
    }
}

fn frame(sim: &mut Simulator) -> Vec<u32> {
    let burst = Burst {
        max_cycles: 3_000_000,
        fast: true,
        stop_on_frame_commit: true,
    };
    assert_eq!(sim.run_burst(&burst, || true), StopReason::FrameCommit);
    sim.arch().sys.soc.screen().to_vec()
}

fn single() -> SimConfig {
    SimConfig {
        mode: Mode::Single,
        ..Default::default()
    }
}

/// Partidas con un piloto que persigue la fruta y, de vez en cuando, teclas y botones al azar.
fn random_games(config: SimConfig, games: usize) {
    let mut random = Random(0x1234_5678_9ABC);
    let mut game = Game::new(config);
    // El reloj cruza los 32 bits durante la prueba.
    game.sim
        .with_soc(|soc| soc.write(0x0200_BFF8, 4, 0xFFFF_0000));
    let (mut walls, mut bites, mut eaten) = (0, 0, 0);
    for played in 0..games {
        let noise = [2, 5, 40, 400][played % 4];
        loop {
            game.check();
            if random.below(noise) == 0 {
                if random.below(2) == 0 {
                    game.set_buttons(random.below(64) as u32);
                }
                for _ in 0..random.below(4) {
                    game.key(b"wsadwsad \nx"[random.below(11) as usize]);
                }
            } else if game.model.keys.is_empty() {
                let m = &game.model;
                let (head, fruit, tail) = (m.head(), m.fruit.unwrap(), m.body[0]);
                let best = (0..4)
                    .filter(|d| *d != m.dir ^ 1)
                    .map(|d| (d, moved(head, d)))
                    .filter(|(_, c)| inside(*c) && (*c == tail || !m.body.contains(c)))
                    .min_by_key(|(_, c)| (c.0 - fruit.0).abs() + (c.1 - fruit.1).abs());
                if let Some((dir, _)) = best.filter(|(d, _)| *d != m.dir) {
                    game.key(KEYS[dir]);
                }
            }
            let score = game.model.score;
            let step = game.model.step();
            eaten += game.model.score - score;
            match step {
                Step::Alive => continue,
                Step::HitWall => walls += 1,
                Step::BitItself => bites += 1,
                Step::Won => {}
            }
            break;
        }
        game.game_over(&mut random);
    }
    // La prueba ha pasado por lo que quería comprobar.
    assert!(
        walls >= 3 && bites >= 3 && eaten >= 50,
        "{walls} {bites} {eaten}"
    );
}

#[test]
fn random_games_match_the_model() {
    random_games(single(), 40);
}

#[test]
fn random_games_match_the_model_in_the_pipeline() {
    random_games(SimConfig::default(), 40);
}

/// Recorre el tablero en un ciclo cerrado hasta llenarlo: la partida termina y se puede repetir.
#[test]
fn a_full_board_ends_the_game() {
    let mut game = Game::new(single());
    loop {
        game.check();
        let dir = match game.model.head() {
            (0, 0) => 3,
            (0, _) => 0,
            (15, y) if y % 2 == 0 => 1,
            (_, y) if y % 2 == 0 => 3,
            (1, y) if y < 15 => 1,
            _ => 2,
        };
        if dir != game.model.dir {
            game.key(KEYS[dir]);
        }
        match game.model.step() {
            Step::Alive => {}
            end => {
                assert_eq!(end, Step::Won);
                break;
            }
        }
    }
    game.game_over(&mut Random(7));
    assert_eq!(game.sim.arch().sys.soc.seven_seg(), 252);
    game.check();
}

/// El programa sin recortar: duerme lo anunciado en cada paso y acelera al comer.
#[test]
fn the_pace_follows_the_timer() {
    let src = find("08_snake_64x64").unwrap().source;
    let mut sim = Simulator::new(asm(src), single()).unwrap();
    let mut model = Model::new();
    let mut pause = 1_200_000;
    let mut last = None;
    while model.score < 3 {
        assert!(frame(&mut sim) == model.draw());
        let now = sim.arch().cycle;
        if let Some(before) = last.replace(now) {
            let took = now - before;
            assert!(
                (pause..pause + 5_000).contains(&took),
                "{took} y no {pause}"
            );
        }
        pause = 1_200_000 - 35_000 * u64::from(model.score);
        let (head, fruit) = (model.head(), model.fruit.unwrap());
        let dir = (0..4)
            .filter(|d| *d != model.dir ^ 1 && !model.body.contains(&moved(head, *d)))
            .min_by_key(|d| {
                let c = moved(head, *d);
                (c.0 - fruit.0).abs() + (c.1 - fruit.1).abs()
            })
            .unwrap();
        model.push_key(KEYS[dir]);
        sim.with_soc(|soc| soc.push_key(KEYS[dir]));
        assert_eq!(model.step(), Step::Alive);
    }
}

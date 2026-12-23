//! Historial acotado para depuración hacia atrás.
//!
//! El motor es determinista, así que en lugar de guardar una copia por ciclo se guarda un punto
//! de control cada [`INTERVAL`] ticks y se re-ejecuta desde el más cercano. Retroceder cuesta
//! como mucho `INTERVAL - 1` ticks y la memoria ocupada es 64 veces menor.

use std::collections::VecDeque;

/// Ticks hacia atrás garantizados.
pub const DEPTH: u64 = 2000;
/// Separación entre puntos de control.
pub const INTERVAL: u64 = 64;
/// Puntos de control como máximo. Solo se alcanza con muchísimas entradas externas seguidas;
/// entonces se acorta la historia disponible.
const MAX_POINTS: usize = 128;

#[derive(Clone)]
pub struct History<T> {
    /// `(tick, estado al terminar ese tick)`, en orden creciente.
    points: VecDeque<(u64, T)>,
}

impl<T: Clone> History<T> {
    /// Crea el historial con el estado inicial (tick 0).
    pub fn new(initial: &T) -> Self {
        History {
            points: VecDeque::from([(0, initial.clone())]),
        }
    }

    /// Anota el estado alcanzado en `tick`, si toca punto de control.
    pub fn record(&mut self, tick: u64, state: &T) {
        if tick % INTERVAL != 0 || self.points.back().is_some_and(|(t, _)| *t >= tick) {
            return;
        }
        self.points.push_back((tick, state.clone()));
        self.trim(tick);
    }

    /// Fija el estado de `tick` tras un cambio ajeno a la simulación, que re-ejecutar desde un
    /// punto anterior no reproduciría.
    pub fn mark(&mut self, tick: u64, state: &T) {
        while self.points.back().is_some_and(|(t, _)| *t >= tick) {
            self.points.pop_back();
        }
        self.points.push_back((tick, state.clone()));
        self.trim(tick);
    }

    /// Olvida el pasado: la historia vuelve a empezar en `tick`.
    pub fn restart(&mut self, tick: u64, state: &T) {
        self.points.clear();
        self.points.push_back((tick, state.clone()));
    }

    fn trim(&mut self, tick: u64) {
        // Se conserva un punto en o antes de `tick - DEPTH`.
        while self.points.len() > MAX_POINTS
            || self.points.get(1).is_some_and(|(t, _)| t + DEPTH <= tick)
        {
            self.points.pop_front();
        }
    }

    /// Tick más antiguo al que se puede volver desde `tick`.
    pub fn oldest(&self, tick: u64) -> u64 {
        let first = self.points.front().map_or(tick, |(t, _)| *t);
        first.max(tick.saturating_sub(DEPTH))
    }

    /// Punto de control más cercano en o antes de `target`; descarta los posteriores.
    pub fn rewind(&mut self, target: u64) -> Option<(u64, T)> {
        while self.points.len() > 1 && self.points.back().is_some_and(|(t, _)| *t > target) {
            self.points.pop_back();
        }
        self.points.back().filter(|(t, _)| *t <= target).cloned()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.points.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_promised_depth_with_bounded_memory() {
        let mut h = History::new(&0u64);
        for t in 1..=100_000u64 {
            h.record(t, &t);
            assert!(h.len() <= (DEPTH / INTERVAL) as usize + 3);
        }
        assert_eq!(h.oldest(100_000), 98_000);
        let (t, state) = h.rewind(98_000).expect("dentro del historial");
        assert!(t <= 98_000 && 98_000 - t < INTERVAL && state == t);
        assert!(h.oldest(98_000) <= t);
    }
}

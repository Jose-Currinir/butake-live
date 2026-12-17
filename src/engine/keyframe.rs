//! Cuándo va cada keyframe: compartido por los codificadores de todos los sistemas.

use parking_lot::Mutex;
use std::sync::Arc;

/// Para qué hace falta un keyframe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyframeNeed {
    /// Un destino o una grabación empieza (o se resincroniza): en el siguiente frame.
    Now,
    /// Un destino descartó frames por congestión. Basta el siguiente GOP: un
    /// keyframe forzado lo pagarían en calidad todos los destinos del codificador.
    Recovery,
}

/// Pide un keyframe en la pista indicada (`None`: todas).
pub type KeyframeRequester = Arc<dyn Fn(Option<u8>, KeyframeNeed) + Send + Sync>;

/// Momento del lienzo de un frame. Los GOP se cuentan en ticks del lienzo,
/// así todas las calidades de un lienzo ponen el keyframe en el mismo frame
/// (Twitch Enhanced las corta a la vez para cambiar de calidad).
#[derive(Clone, Copy, Debug)]
pub struct FrameTick {
    /// Tick del lienzo desde que empezó la codificación.
    pub index: u64,
    /// Ticks por segundo del lienzo.
    pub fps: u32,
    /// Un GOP sólo empieza en ticks múltiplos de este valor: los que reciben
    /// todos los codificadores del lienzo (mcm de sus divisores).
    pub align: u64,
}

/// Una petición de recuperación sólo adelanta el keyframe si el siguiente GOP
/// tardaría más que esto (intervalos de keyframe largos).
const RECOVERY_MAX_WAIT_SEC: u64 = 3;
/// Sin GOP previo.
const NO_GOP: u64 = u64::MAX;

/// Cuántas decisiones recuerda el reloj (unos ticks de desfase entre calidades).
const DECIDED_HISTORY: usize = 32;

/// Cuándo va cada keyframe. Las calidades de Twitch Enhanced comparten uno: el
/// primer codificador que pasa por un tick decide por todos. Si no, una
/// petición que llega mientras se codifica un tick (desde el hilo de un
/// destino) caería en ese tick en unas calidades y en el siguiente en otras.
pub struct KeyframeClock(Mutex<ClockState>);

struct ClockState {
    now: bool,
    recovery: bool,
    /// GOP (tick / ticks por GOP) del último keyframe programado.
    last_gop: u64,
    last_key_tick: u64,
    /// Últimos ticks decididos y si llevaban keyframe: cada calidad puede
    /// presentar el mismo tick un poco antes o después (y desordenado respecto
    /// a otra), y todas deben recibir la misma respuesta.
    decided: std::collections::VecDeque<(u64, bool)>,
}

impl KeyframeClock {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(ClockState {
            now: true,
            recovery: false,
            last_gop: NO_GOP,
            last_key_tick: NO_GOP,
            decided: std::collections::VecDeque::with_capacity(DECIDED_HISTORY),
        })))
    }

    pub(super) fn request(&self, need: KeyframeNeed) {
        let mut state = self.0.lock();
        match need {
            KeyframeNeed::Now => state.now = true,
            KeyframeNeed::Recovery => state.recovery = true,
        }
    }

    /// ¿Va un keyframe en este tick? Al empezar cada GOP, cuando se pidió uno
    /// para ya o cuando una recuperación esperaría demasiado al siguiente GOP.
    pub(super) fn decide(&self, tick: FrameTick, keyframe_sec: u32) -> bool {
        let mut state = self.0.lock();
        if let Some(&(_, keyframe)) = state.decided.iter().find(|(index, _)| *index == tick.index) {
            return keyframe;
        }
        // Un tick anterior al último decidido que nadie presentó a tiempo: ya no
        // se decide (cambiaría el GOP de las calidades que van por delante).
        if state.decided.back().is_some_and(|&(last, _)| tick.index < last) {
            return false;
        }
        if !tick.index.is_multiple_of(tick.align.max(1)) {
            return false;
        }
        let fps = u64::from(tick.fps.max(1));
        let gop_ticks = (fps * u64::from(keyframe_sec.clamp(1, 10))).max(1);
        let gop = tick.index / gop_ticks;
        let scheduled = std::mem::replace(&mut state.last_gop, gop) != gop;
        let now = std::mem::take(&mut state.now);
        let recovery = state.recovery && {
            let max_wait = RECOVERY_MAX_WAIT_SEC * fps;
            let until_next = gop_ticks - tick.index % gop_ticks;
            let last = state.last_key_tick;
            until_next > max_wait && (last == NO_GOP || tick.index.saturating_sub(last) >= max_wait)
        };
        let keyframe = scheduled || now || recovery;
        if keyframe {
            state.recovery = false;
            state.last_key_tick = tick.index;
        }
        if state.decided.len() == DECIDED_HISTORY {
            state.decided.pop_front();
        }
        state.decided.push_back((tick.index, keyframe));
        keyframe
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Una calidad lee sus fotogramas uno o dos ticks más tarde que otra (en
    /// Windows, cada una sale de su propio anillo de lectura): las dos ponen
    /// los keyframes en los mismos ticks.
    #[test]
    fn lagging_tracks_get_the_same_keyframes() {
        let clock = KeyframeClock::new();
        let tick = |index| FrameTick { index, fps: 60, align: 2 };
        let mut keys: [Vec<u64>; 2] = [vec![], vec![]];
        for now in 4..600u64 {
            if now == 300 {
                clock.request(KeyframeNeed::Now);
            }
            // La adelantada: el tick de hace uno; la retrasada (a 30 fps): el de hace tres.
            let ahead = now - 1;
            if clock.decide(tick(ahead), 2) {
                keys[0].push(ahead);
            }
            let behind = now - 3;
            if behind.is_multiple_of(2) && behind > 0 && clock.decide(tick(behind), 2) {
                keys[1].push(behind);
            }
        }
        assert!(keys[0].contains(&120) && keys[0].contains(&240), "GOP de 2 s: {:?}", keys[0]);
        // Las aceptadas por la adelantada que la retrasada llegó a presentar.
        let reached: Vec<u64> = keys[0].iter().copied().filter(|&k| k <= 596 && k > 0).collect();
        assert_eq!(keys[1], reached);
    }
}

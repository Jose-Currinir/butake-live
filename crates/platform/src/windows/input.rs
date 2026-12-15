//! Botones extra del ratón como atajos (Windows): un hook de bajo nivel
//! (`WH_MOUSE_LL`) en un hilo propio con su bucle de mensajes. Los botones
//! asignados no llegan a las demás apps, como en macOS. En Windows no hace
//! falta permiso.
//!
//! Números como en macOS: 2 es la rueda, 3 el botón «atrás» (XBUTTON1) y 4
//! el «adelante» (XBUTTON2).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, SetWindowsHookExW, WH_MOUSE_LL,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

/// Primer botón que se puede asignar (la rueda). Los anteriores son los principales.
pub const FIRST_EXTRA_BUTTON: i64 = 2;

pub struct MouseButtonHook {
    buttons: Arc<AtomicU64>,
    learning: Arc<AtomicBool>,
}

struct State {
    buttons: Arc<AtomicU64>,
    learning: Arc<AtomicBool>,
    on_press: Mutex<Box<dyn Fn(i64) + Send>>,
}

impl State {
    fn captures(&self, button: i64) -> bool {
        (FIRST_EXTRA_BUTTON..64).contains(&button)
            && (self.learning.load(Ordering::Relaxed) || self.buttons.load(Ordering::Relaxed) & 1 << button != 0)
    }
}

/// El hook es del proceso: un solo estado para el callback.
static STATE: OnceLock<State> = OnceLock::new();

impl MouseButtonHook {
    pub fn start(on_press: impl Fn(i64) + Send + 'static) -> Self {
        let buttons = Arc::new(AtomicU64::new(0));
        let learning = Arc::new(AtomicBool::new(false));
        let state = State { buttons: buttons.clone(), learning: learning.clone(), on_press: Mutex::new(Box::new(on_press)) };
        if let Err(state) = STATE.set(state) {
            // Ya hay un hook: se le cambia a quién avisa y se comparte su estado.
            let current = STATE.get().expect("estado del hook");
            *current.on_press.lock().unwrap_or_else(|e| e.into_inner()) =
                state.on_press.into_inner().unwrap_or_else(|e| e.into_inner());
            return Self { buttons: current.buttons.clone(), learning: current.learning.clone() };
        }
        let spawned = std::thread::Builder::new().name("butake-live-mouse".into()).spawn(run);
        if let Err(e) = spawned {
            log::warn!("No se pudo crear el hilo del ratón: {e}");
        }
        Self { buttons, learning }
    }

    /// Botones que se capturan. Los principales y los que no caben en la
    /// máscara se ignoran.
    pub fn set_buttons(&self, buttons: impl IntoIterator<Item = i64>) {
        let mask = buttons
            .into_iter()
            .filter(|b| (FIRST_EXTRA_BUTTON..64).contains(b))
            .fold(0u64, |mask, b| mask | 1 << b);
        self.buttons.store(mask, Ordering::Relaxed);
    }

    /// Mientras aprende, cualquier botón extra se captura y se notifica.
    pub fn set_learning(&self, on: bool) {
        self.learning.store(on, Ordering::Relaxed);
    }
}

fn run() {
    // SAFETY: `hook` cumple el contrato de HOOKPROC; un hook de bajo nivel no
    // necesita módulo ni hilo destino. Sus eventos llegan por el bucle de
    // mensajes de este hilo, que vive lo que el proceso.
    let handle = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(hook), std::ptr::null_mut(), 0) };
    if handle.is_null() {
        log::warn!("Botones del ratón: Windows no aceptó el hook");
        return;
    }
    log::info!("Botones del ratón: capturando");
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: `msg` local; sin ventana, recibe los mensajes del hilo.
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {}
}

/// Número de botón (como en macOS) de un mensaje del ratón.
fn button_of(message: u32, data: u32) -> Option<i64> {
    match message {
        WM_MBUTTONDOWN | WM_MBUTTONUP => Some(2),
        WM_XBUTTONDOWN | WM_XBUTTONUP => match data >> 16 {
            1 => Some(3),
            2 => Some(4),
            _ => None,
        },
        _ => None,
    }
}

/// SAFETY: Windows la llama en el hilo de `run` con un `MSLLHOOKSTRUCT` válido
/// en `lparam` cuando `code` es `HC_ACTION`.
unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some(state) = STATE.get()
    {
        // SAFETY: ver el comentario de la función.
        let event = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let message = wparam as u32;
        if event.flags & LLMHF_INJECTED == 0
            && let Some(button) = button_of(message, event.mouseData)
            && state.captures(button)
        {
            if matches!(message, WM_MBUTTONDOWN | WM_XBUTTONDOWN) {
                let on_press = state.on_press.lock().unwrap_or_else(|e| e.into_inner());
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| on_press(button)));
            }
            // Capturado: no llega a las demás apps (ni la pulsación ni la suelta).
            return 1;
        }
    }
    // SAFETY: el resto sigue su camino.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// En Windows los hooks de ratón no necesitan permiso.
pub fn has_permission() -> bool {
    true
}

pub const PERMISSION_SETTINGS_URL: &str = "ms-settings:privacy";

pub fn request_permission() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_buttons_like_macos() {
        assert_eq!(button_of(WM_MBUTTONDOWN, 0), Some(2));
        assert_eq!(button_of(WM_XBUTTONDOWN, 1 << 16), Some(3));
        assert_eq!(button_of(WM_XBUTTONUP, 2 << 16), Some(4));
        assert_eq!(button_of(WM_XBUTTONDOWN, 3 << 16), None);
        assert_eq!(button_of(0x0201, 0), None); // WM_LBUTTONDOWN
    }
}

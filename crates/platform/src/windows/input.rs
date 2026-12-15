//! Botones extra del ratón como atajos (Windows).
//!
//! TODO(windows): un hook de bajo nivel (`SetWindowsHookExW(WH_MOUSE_LL)`) en
//! un hilo con bucle de mensajes, que lea `WM_XBUTTONDOWN` / `WM_MBUTTONDOWN`.
//! En Windows no hace falta permiso de Accesibilidad.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Primer botón que se puede asignar (la rueda). Los anteriores son los principales.
pub const FIRST_EXTRA_BUTTON: i64 = 2;

pub struct MouseButtonHook {
    buttons: Arc<AtomicU64>,
    learning: Arc<AtomicBool>,
}

impl MouseButtonHook {
    pub fn start(on_press: impl Fn(i64) + Send + 'static) -> Self {
        drop(on_press);
        log::info!("Botones extra del ratón: todavía no disponibles en Windows");
        Self { buttons: Arc::new(AtomicU64::new(0)), learning: Arc::new(AtomicBool::new(false)) }
    }

    pub fn set_buttons(&self, buttons: impl IntoIterator<Item = i64>) {
        let mask = buttons
            .into_iter()
            .filter(|b| (FIRST_EXTRA_BUTTON..64).contains(b))
            .fold(0u64, |mask, b| mask | 1 << b);
        self.buttons.store(mask, Ordering::Relaxed);
    }

    pub fn set_learning(&self, on: bool) {
        self.learning.store(on, Ordering::Relaxed);
    }
}

/// En Windows los hooks de ratón no necesitan permiso.
pub fn has_permission() -> bool {
    true
}

pub const PERMISSION_SETTINGS_URL: &str = "ms-settings:privacy";

pub fn request_permission() {}

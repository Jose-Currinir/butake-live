// SPDX-License-Identifier: GPL-3.0-only
// Copyright © 2026 Miguel Ángel Durán (midudev). Additional terms under
// section 7 of the license (attribution, trademarks): see NOTICE.md.
//! Butake Live: alternativa nativa a OBS para macOS y Windows. Todo el código `unsafe` (FFI con
//! los frameworks del sistema) vive en `crates/platform`, tras APIs seguras.
#![forbid(unsafe_code)]
// En Windows, sin consola en las versiones de release (sí en debug, para ver el registro).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// En Windows aún no se usan el recorte de fondo ni algunos módulos sólo de
// macOS: compilan, pero nadie los llama (ver docs/WINDOWS.md).
#![cfg_attr(windows, allow(dead_code))]

#[macro_use]
mod i18n;
mod kick;
mod config;
mod engine;
mod logging;
mod oauth;
mod obs_import;
mod secrets;
mod selftest;
mod twitch;
mod update;
mod youtube;
mod ui;

fn main() {
    // WebKit (fuentes de navegador) usa en este proceso su propio asignador, cuyo
    // hilo de limpieza suspende periódicamente todos los hilos (también los de
    // audio y composición) y gasta ~1,5 puntos de CPU con una página abierta. Con
    // el `malloc` del sistema (`Malloc=1`) no existe ese hilo. Sólo afecta a este
    // proceso (la página se ejecuta en el suyo).
    //
    // La variable tiene que estar en el entorno desde el principio: al abrir la
    // app la pone LaunchServices (`LSEnvironment` del Info.plist). Lanzada de otro
    // modo (`cargo run`, terminal), el proceso se reemplaza a sí mismo con ella
    // (`exec`, mismo PID): cambiar el entorno en marcha no es seguro, porque los
    // frameworks del sistema ya han creado hilos que podrían leerlo a la vez.
    #[cfg(target_os = "macos")]
    if std::env::var_os("Malloc").is_none() {
        relaunch_with_env("Malloc", "1");
    }
    logging::init();
    log::info!(
        "Butake Live {} · {} {} · {}",
        env!("CARGO_PKG_VERSION"),
        platform::system::os_name(),
        platform::system::os_version(),
        platform::system::cpu_name().unwrap_or_default(),
    );
    let args: Vec<String> = std::env::args().collect();
    if flag(&args, update::FINISH_FLAG) {
        let code = update::finish(&args);
        logging::flush();
        std::process::exit(code);
    }
    if flag(&args, "--import-obs") {
        // Windows: la app no tiene consola; el resultado va a la de quien la lanzó.
        #[cfg(windows)]
        platform::process::attach_parent_console();
        std::process::exit(obs_import::cli(&args));
    }
    // Windows: la app no tiene consola; la prueba escribe en la de quien la lanzó.
    #[cfg(windows)]
    if flag(&args, "--selftest") {
        platform::process::attach_parent_console();
        let code = selftest::run(&args);
        logging::flush();
        std::process::exit(code);
    }
    #[cfg(target_os = "macos")]
    if flag(&args, "--selftest") {
        // La prueba corre en un hilo; el principal atiende el run loop como en la app real
        // (AVFoundation lo necesita para entregar muestras).
        std::thread::spawn(move || std::process::exit(selftest::run(&args)));
        // Las fuentes de navegador necesitan NSApplication (sin icono en el Dock).
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(objc2_app_kit::NSApplicationActivationPolicy::Accessory);
        }
        objc2_core_foundation::CFRunLoop::run();
        return;
    }
    // Windows: una sola copia abierta (cámara, puertos de inicio de sesión y
    // config.json son de una). La segunda trae la primera al frente y se cierra.
    #[cfg(windows)]
    let _instance = match platform::process::single_instance(INSTANCE_MUTEX) {
        Some(lock) => lock,
        None => {
            log::info!("Butake Live ya está abierta: se trae al frente");
            platform::process::focus_window(ui::WINDOW_TITLE);
            logging::flush();
            return;
        }
    };
    ui::run();
}

/// Nombre del candado de instancia única (también `AppMutex` del instalador).
#[cfg(windows)]
pub const INSTANCE_MUTEX: &str = "ButakeLive.Instance";

/// ¿Está la opción `name` entre los argumentos?
fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// El valor de la opción `name` (el argumento que la sigue).
fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

#[cfg(target_os = "macos")]
/// Reemplaza el proceso por el mismo ejecutable, con los mismos argumentos y
/// `key=value` en el entorno. Sólo vuelve si no se pudo (y se sigue sin ella).
fn relaunch_with_env(key: &str, value: &str) {
    use std::os::unix::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else { return };
    let mut args = std::env::args_os();
    let arg0 = args.next().unwrap_or_else(|| exe.clone().into_os_string());
    let error = std::process::Command::new(&exe).arg0(arg0).args(args).env(key, value).exec();
    eprintln!("[WARN] No se pudo relanzar con {key}={value}: {error}");
}

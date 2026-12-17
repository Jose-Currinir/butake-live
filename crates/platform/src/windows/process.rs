//! Información y ajustes del proceso en Windows (equivalente a `process.rs`).

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_NORMAL, THREAD_PRIORITY_TIME_CRITICAL,
};

/// Ejecuta `work` en un hilo propio llamado `name`, capturando pánicos. Si no se
/// puede crear el hilo, se ejecuta aquí mismo para no perder el trabajo.
pub fn spawn_detached(name: &str, work: impl FnOnce() + Send + 'static) {
    use std::sync::{Arc, Mutex};
    let clean: String = name.chars().filter(|&c| c != '\0').collect();
    let slot = Arc::new(Mutex::new(Some(work)));
    let inner = slot.clone();
    let spawned = std::thread::Builder::new().name(clean).spawn(move || {
        let work = inner.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(work) = work {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
        }
    });
    if let Err(e) = spawned {
        log::error!("No se pudo crear el hilo {name}: {e}; se ejecuta en el hilo actual");
        let work = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(work) = work {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
        }
    }
}

fn filetime_secs(t: FILETIME) -> f64 {
    ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) as f64 / 1e7
}

/// Segundos de CPU (usuario + núcleo) que lleva consumidos el proceso.
pub fn cpu_time_secs() -> f64 {
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: el pseudo-handle del proceso actual siempre es válido y las cuatro
    // estructuras son locales y escribibles.
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return 0.0;
    }
    filetime_secs(kernel) + filetime_secs(user)
}

/// Clase de prioridad de un hilo (equivalente a la QoS de macOS).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadQos {
    /// Plazos de cada frame o bloque de audio.
    UserInteractive,
    /// Trabajo que alguien espera (decodificar vídeo, enviar a la red).
    UserInitiated,
    /// Trabajo de fondo sin plazo estricto.
    Utility,
}

/// Registra el hilo actual en el planificador multimedia de Windows (MMCSS)
/// con la tarea `task` ("Pro Audio", "Capture", "Playback"…), como hace OBS:
/// así no se corta con el equipo cargado. Dura lo que el hilo.
pub fn register_media_thread(task: &str) -> bool {
    let name: Vec<u16> = task.encode_utf16().chain([0]).collect();
    let mut index = 0u32;
    // SAFETY: nombre terminado en nulo y salida local. El registro se suelta
    // solo al acabar el hilo.
    let handle = unsafe { windows_sys::Win32::System::Threading::AvSetMmThreadCharacteristicsW(name.as_ptr(), &mut index) };
    if handle.is_null() {
        log::debug!("MMCSS no aceptó el hilo ({task})");
        return false;
    }
    true
}

/// Fija la prioridad del hilo actual. Devuelve `false` si el sistema la rechaza.
/// Los hilos con plazo de cada frame o bloque de audio entran además en MMCSS.
pub fn set_thread_qos(qos: ThreadQos) -> bool {
    if qos == ThreadQos::UserInteractive {
        register_media_thread("Pro Audio");
    }
    let priority = match qos {
        ThreadQos::UserInteractive => THREAD_PRIORITY_TIME_CRITICAL,
        ThreadQos::UserInitiated => THREAD_PRIORITY_ABOVE_NORMAL,
        ThreadQos::Utility => THREAD_PRIORITY_NORMAL,
    };
    // SAFETY: el pseudo-handle del hilo actual siempre es válido.
    unsafe { SetThreadPriority(GetCurrentThread(), priority) != 0 }
}

/// Memoria física del proceso (working set), en bytes.
pub fn phys_footprint() -> Option<u64> {
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: pseudo-handle válido; `counters` es local y su tamaño va en `cb`.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) } != 0;
    ok.then_some(counters.WorkingSetSize as u64)
}

/// Si sigue en marcha el proceso `pid`.
pub fn is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: OpenProcess devuelve un handle propio (o nulo) que se cierra aquí;
    // `code` es local.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code) != 0;
        CloseHandle(handle);
        ok && code == STILL_ACTIVE as u32
    }
}

/// Mientras dura, Windows no suspende el equipo ni frena el proceso por
/// ahorro de energía (EcoQoS, núcleos de eficiencia); con `keep_display`,
/// tampoco apaga la pantalla (una pantalla apagada deja la captura en negro).
/// El equivalente de `NSProcessInfo.beginActivity` en macOS.
pub struct Activity {
    request: windows_sys::Win32::Foundation::HANDLE,
    keep_display: bool,
}

// SAFETY: el identificador de la petición es del proceso, no de un hilo.
unsafe impl Send for Activity {}

impl Activity {
    pub fn begin(keep_display: bool) -> Self {
        use windows_sys::Win32::System::Power::{
            PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestExecutionRequired, PowerRequestSystemRequired,
            PowerSetRequest,
        };
        use windows_sys::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT};
        // Puede haber dos a la vez (la nueva antes de soltar la anterior).
        if ACTIVITIES.fetch_add(1, std::sync::atomic::Ordering::AcqRel) == 0 {
            set_throttling(false);
        }
        let mut reason: Vec<u16> = "Butake Live: transmisión o grabación en curso".encode_utf16().chain([0]).collect();
        let mut context = REASON_CONTEXT {
            Version: 0, // POWER_REQUEST_CONTEXT_VERSION
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            ..Default::default()
        };
        context.Reason.SimpleReasonString = reason.as_mut_ptr();
        // SAFETY: la razón vive durante la llamada (Windows la copia); el
        // identificador se cierra en `drop`.
        let request = unsafe { PowerCreateRequest(&context) };
        if !request.is_null() && request != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            // SAFETY: identificador válido recién creado.
            unsafe {
                PowerSetRequest(request, PowerRequestSystemRequired);
                PowerSetRequest(request, PowerRequestExecutionRequired);
                if keep_display {
                    PowerSetRequest(request, PowerRequestDisplayRequired);
                }
            }
        }
        Self { request, keep_display }
    }

    pub fn keeps_display(&self) -> bool {
        self.keep_display
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        if ACTIVITIES.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) == 1 {
            set_throttling(true);
        }
        if !self.request.is_null() && self.request != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            // SAFETY: identificador propio; cerrarlo retira sus peticiones.
            unsafe { CloseHandle(self.request) };
        }
    }
}

static ACTIVITIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// `false`: el proceso va a toda velocidad aunque su ventana no se vea.
/// `true`: Windows decide (lo normal).
fn set_throttling(allowed: bool) {
    use windows_sys::Win32::System::Threading::{
        PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling,
        SetProcessInformation,
    };
    let mask = PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
    // Sin máscara de control, Windows vuelve a decidir por su cuenta.
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: if allowed { 0 } else { mask },
        StateMask: 0,
    };
    // SAFETY: estructura local del tamaño que se declara.
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        );
    }
}

/// ¿Está activado el ahorro de batería de Windows? (Limita la CPU y la GPU.)
pub fn battery_saver() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    // SAFETY: estructura C de enteros: todo ceros es un valor válido.
    let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    // SAFETY: rellena una estructura local.
    (unsafe { GetSystemPowerStatus(&mut status) }) != 0 && status.SystemStatusFlag == 1
}

/// Escribe en la consola desde la que se lanzó la app (cmd, PowerShell), si
/// la hay: la app es de ventana y no tiene consola propia.
pub fn attach_parent_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: sin argumentos que validar; si no hay consola, falla y se ignora.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Candado de instancia única: mientras vive, otra copia de la app lo ve.
pub struct InstanceLock(isize);

// SAFETY: el handle del mutex sólo se cierra al soltarlo.
unsafe impl Send for InstanceLock {}
unsafe impl Sync for InstanceLock {}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: handle propio y válido; se cierra una sola vez.
            unsafe { CloseHandle(self.0 as _) };
        }
    }
}

/// Toma el candado de instancia única `name` (por sesión de usuario). `None`
/// si otra copia de la app ya lo tiene.
pub fn single_instance(name: &str) -> Option<InstanceLock> {
    use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let wide: Vec<u16> = format!("Local\\{name}").encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: nombre terminado en cero, vivo durante la llamada; sin atributos.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
    // SAFETY: sin argumentos; lee el error de la llamada anterior de este hilo.
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if handle.is_null() {
        // Sin mutex (raro): mejor abrir la app que no abrirla.
        return Some(InstanceLock(0));
    }
    let lock = InstanceLock(handle as isize);
    (!existed).then_some(lock)
}

/// Trae al frente la ventana de nivel superior titulada `title` (la de la
/// otra copia de la app). `true` si la encontró.
pub fn focus_window(title: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow};
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: título terminado en cero; sin clase.
    let window = unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) };
    if window.is_null() {
        return false;
    }
    // SAFETY: ventana válida recién encontrada; llamadas sin memoria compartida.
    unsafe {
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
    true
}

/// Avisa con un diálogo de error del sistema: la app no tiene consola, y un
/// fallo al arrancar no se vería en ninguna parte.
pub fn error_dialog(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (title, text) = (wide(title), wide(text));
    // SAFETY: cadenas terminadas en cero, vivas durante la llamada; sin ventana dueña.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
}

//! Captura de pantallas y ventanas con Windows.Graphics.Capture (Windows 10
//! 1903 o posterior), el equivalente de ScreenCaptureKit.
//!
//! Los frames llegan como texturas del dispositivo D3D11 compartido; se copian
//! en la GPU a una imagen propia (`cv::BufferPool`) porque la reserva de
//! Windows recicla las suyas en cuanto se cierra el frame.

use super::cv::{BufferPool, Format, PixelBuffer};
use super::d3d;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, IInspectable, Interface, PWSTR};

// ---------- Ventanas ----------

#[derive(Clone, Debug, PartialEq)]
pub struct WindowEntry {
    /// El `HWND` (en Windows los handles de ventana caben en 32 bits).
    pub id: u32,
    pub title: String,
    /// Nombre del ejecutable sin extensión (`chrome`, `Code`…).
    pub app: String,
    pub width: u32,
    pub height: u32,
}

fn hwnd(id: u32) -> HWND {
    HWND(id as usize as *mut _)
}

fn app_name(pid: u32) -> String {
    // SAFETY: handle propio de OpenProcess que se cierra aquí; el búfer es local
    // y `len` lleva su tamaño.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(process);
        if !ok {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// Ventanas que se pueden capturar: visibles, con título o principales de su
/// app (sin dueño, como las que lista Alt+Tab: el cliente de League of Legends y
/// otras apps CEF no tienen título), que no son de herramientas ni están ocultas por el sistema (apps suspendidas, otros
/// escritorios) y de un tamaño mínimo. Sin las de esta app.
pub fn windows() -> Vec<WindowEntry> {
    unsafe extern "system" fn collect(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` es el Vec de `windows`, vivo durante la enumeración; el
        // resto son consultas de sólo lectura sobre una ventana válida.
        unsafe {
            let list = &mut *(data.0 as *mut Vec<WindowEntry>);
            if !IsWindowVisible(window).as_bool() {
                return BOOL(1);
            }
            // Sin título sólo se admite una ventana principal: las que tienen
            // dueño (diálogos, menús, ventanas auxiliares) no se ofrecen.
            if GetWindowTextLengthW(window) == 0 && GetWindow(window, GW_OWNER).is_ok_and(|owner| !owner.is_invalid()) {
                return BOOL(1);
            }
            if GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
                return BOOL(1);
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
            if cloaked != 0 {
                return BOOL(1);
            }
            let mut rect = RECT::default();
            if GetWindowRect(window, &mut rect).is_err() {
                return BOOL(1);
            }
            let (width, height) = ((rect.right - rect.left).max(0) as u32, (rect.bottom - rect.top).max(0) as u32);
            let mut pid = 0u32;
            GetWindowThreadProcessId(window, Some(&mut pid));
            if width < 120 || height < 80 || pid == std::process::id() {
                return BOOL(1);
            }
            let mut title = [0u16; 512];
            let len = GetWindowTextW(window, &mut title).max(0) as usize;
            list.push(WindowEntry {
                id: window.0 as usize as u32,
                title: String::from_utf16_lossy(&title[..len]),
                app: app_name(pid),
                width,
                height,
            });
            BOOL(1)
        }
    }
    let mut list: Vec<WindowEntry> = Vec::new();
    // SAFETY: el callback sólo usa `list`, que sobrevive a la llamada.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM((&raw mut list) as isize)) };
    list
}

// ---------- Captura ----------

/// Qué se captura.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Pantalla por su id de `cg::active_displays`.
    Display(u32),
    /// Ventana por su `HWND`.
    Window(u32),
}

/// Recibe cada frame nuevo, en un hilo del sistema: tiene que volver enseguida.
pub type FrameSink = Box<dyn Fn(PixelBuffer) + Send + Sync>;

/// Sesión de captura. Se detiene al soltarla.
pub struct ScreenCapture {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    /// La ventana se cerró o la pantalla se desconectó.
    closed: Arc<AtomicBool>,
}

// SAFETY: la reserva se crea con `CreateFreeThreaded` y la sesión y el ítem
// son objetos ágiles de WinRT: se pueden cerrar desde cualquier hilo.
unsafe impl Send for ScreenCapture {}
unsafe impl Sync for ScreenCapture {}

struct State {
    size: SizeInt32,
    buffers: Option<BufferPool>,
    /// Cuándo toca el siguiente frame (rejilla de `fps`).
    due: Option<Instant>,
    /// Llegada del frame anterior y separación típica entre frames del monitor.
    last: Option<Instant>,
    period: Option<Duration>,
}

impl State {
    /// Margen para aceptar un frame antes de su hora: menos de media
    /// separación entre frames, para que entre dos candidatos no haya empate
    /// (a 30 fps en 60 Hz llegan justo a media rejilla).
    fn tolerance(&mut self, now: Instant, interval: Duration) -> Duration {
        if let Some(last) = self.last {
            let gap = now.saturating_duration_since(last).min(interval);
            self.period = Some(match self.period {
                Some(p) if gap >= p => p + (gap - p) / 16,
                _ => gap,
            });
        }
        self.last = Some(now);
        let period = self.period.unwrap_or(interval);
        (interval / 4).min(period * 2 / 5)
    }

    /// La siguiente hora de la rejilla; si se quedó atrás (pantalla quieta),
    /// vuelve a empezar desde ahora.
    fn advance(&mut self, now: Instant, interval: Duration) {
        let next = self.due.map_or(now + interval, |due| due + interval);
        self.due = Some(if next <= now { now + interval } else { next });
    }
}

impl ScreenCapture {
    /// Empieza a capturar `target` a `fps` frames por segundo como mucho.
    /// `cursor` indica si se ve el puntero.
    pub fn start(target: Target, cursor: bool, fps: u32, sink: FrameSink) -> Result<Self, String> {
        super::capture::com_init();
        let item = item_for(target).map_err(|e| format!("{target:?}: {e}"))?;
        Self::start_item(item, cursor, fps, Format::Bgra, &format!("{target:?}"), sink)
    }

    /// Captura un elemento ya creado (una pantalla, una ventana o la capa de
    /// una página web). `image`: formato de las imágenes que salen (`Pbgra`
    /// si el contenido trae transparencia premultiplicada).
    pub(super) fn start_item(
        item: GraphicsCaptureItem,
        cursor: bool,
        fps: u32,
        image: Format,
        label: &str,
        sink: FrameSink,
    ) -> Result<Self, String> {
        let device = d3d::device().ok_or("sin Direct3D 11")?;
        let size = item.Size().map_err(|e| e.to_string())?;
        let format = DirectXPixelFormat::B8G8R8A8UIntNormalized;
        let pool =
            Direct3D11CaptureFramePool::CreateFreeThreaded(&device.winrt, format, 2, size).map_err(|e| e.to_string())?;
        let session = pool.CreateCaptureSession(&item).map_err(|e| e.to_string())?;
        // Las dos existen desde versiones concretas de Windows 10/11: si no, se sigue.
        let _ = session.SetIsCursorCaptureEnabled(cursor);
        if borderless_allowed() {
            let _ = session.SetIsBorderRequired(false);
        }

        let closed = Arc::new(AtomicBool::new(false));
        let on_closed = closed.clone();
        item.Closed(&TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
            on_closed.store(true, Ordering::Relaxed);
            Ok(())
        }))
        .map_err(|e| e.to_string())?;

        let interval = Duration::from_secs_f64(1.0 / f64::from(fps.clamp(1, 240)));
        // Windows 11 24H2 en adelante: el propio Windows no produce más frames
        // de los pedidos. Antes no existe y se descartan aquí.
        let _ = session.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: (interval.as_nanos() / 100) as i64 * 9 / 10 });
        let state = Mutex::new(State { size, buffers: None, due: None, last: None, period: None });
        pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |pool, _| {
            let Ok(pool) = pool.ok() else { return Ok(()) };
            let frame = pool.TryGetNextFrame()?;
            let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            // Se acepta el primer frame que llega cerca de su hora en la rejilla:
            // contar desde el último aceptado perdería frames en monitores de
            // 144 Hz (a 60 fps saldrían unos 48).
            let tolerance = state.tolerance(now, interval);
            if state.due.is_some_and(|due| now + tolerance < due) {
                return frame.Close();
            }
            let content = frame.ContentSize()?;
            if content.Width != state.size.Width || content.Height != state.size.Height {
                // La ventana cambió de tamaño: la reserva de Windows se rehace al
                // nuevo y este frame (aún del tamaño viejo) se descarta.
                state.size = content;
                frame.Close()?;
                return pool.Recreate(&device.winrt, format, 2, content);
            }
            let surface = frame.Surface()?;
            // SAFETY: la superficie de un frame de captura es una textura D3D11
            // del dispositivo compartido, válida hasta cerrar el frame.
            let texture: ID3D11Texture2D = unsafe { surface.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: textura válida; GetDesc sólo rellena `desc`.
            unsafe { texture.GetDesc(&mut desc) };
            let width = (content.Width.max(0) as u32).min(desc.Width);
            let height = (content.Height.max(0) as u32).min(desc.Height);
            if width > 0 && height > 0 {
                if state.buffers.as_ref().is_none_or(|b| b.size() != (width, height)) {
                    state.buffers = Some(BufferPool::new(width, height, image));
                }
                if let Some(image) = state.buffers.as_ref().and_then(BufferPool::get) {
                    image.copy_from(&texture);
                    state.advance(now, interval);
                    drop(state);
                    sink(image);
                }
            }
            frame.Close()
        }))
        .map_err(|e| e.to_string())?;
        session.StartCapture().map_err(|e| e.to_string())?;
        log::info!("Captura abierta: {label} ({}×{})", size.Width, size.Height);
        Ok(Self { session, pool, closed })
    }

    /// ¿Se cerró la ventana o se desconectó la pantalla?
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }
}

impl Drop for ScreenCapture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn item_for(target: Target) -> windows::core::Result<GraphicsCaptureItem> {
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    // SAFETY: handles de una pantalla o ventana que existen ahora (si ya no,
    // la llamada falla y se devuelve el error).
    unsafe {
        match target {
            Target::Display(id) => {
                let handle = super::cg::monitor_handle(id).ok_or_else(|| windows::core::Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG))?;
                interop.CreateForMonitor(HMONITOR(handle))
            }
            Target::Window(id) => interop.CreateForWindow(hwnd(id)),
        }
    }
}

/// Windows 11 sólo quita el borde amarillo de la captura si antes se pidió
/// permiso (a una app sin paquete se le concede sin preguntar). Se pide una
/// vez; en Windows 10 la llamada no existe y se intenta quitar igual.
fn borderless_allowed() -> bool {
    use windows::Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind};
    use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
    static ALLOWED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALLOWED.get_or_init(|| {
        match GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless).and_then(|op| op.join()) {
            Ok(status) => {
                let allowed = status == AppCapabilityAccessStatus::Allowed;
                if !allowed {
                    log::info!("Windows no permite capturar sin borde ({status:?})");
                }
                allowed
            }
            // Windows 10: sin esa API; `SetIsBorderRequired` decide.
            Err(_) => true,
        }
    })
}

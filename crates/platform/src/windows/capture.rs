//! Captura de audio en Windows: micrófonos y audio del sistema con WASAPI.
//! Las pantallas y ventanas están en `screen.rs`, y las cámaras en `camera.rs`.
//!
//! El audio se pide siempre en float de 32 bits, estéreo y a 48 kHz (el
//! formato del mezclador) con `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM`: Windows
//! convierte el formato y la frecuencia del dispositivo, así que no hace falta
//! remuestrear aquí. Cada sesión tiene su hilo, con COM en modo MTA.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, EDataFlow, IAudioCaptureClient,
    IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole, eRender,
};
use windows::Win32::Media::Multimedia::WAVE_FORMAT_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{HSTRING, PWSTR};

/// Frecuencia y canales que entrega la captura (los del mezclador).
pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: u16 = 2;

/// Escala (≤ 1) con la que se captura una pantalla de `pixels` píxeles para
/// un lienzo `canvas`. Igual que en macOS: nunca menos de 4K.
pub fn capture_scale(pixels: (f64, f64), canvas: (f64, f64)) -> f64 {
    let cw = if canvas.0.is_finite() { canvas.0.clamp(3840.0, 16384.0) } else { 3840.0 };
    let ch = if canvas.1.is_finite() { canvas.1.clamp(2160.0, 16384.0) } else { 2160.0 };
    (cw / pixels.0.max(1.0)).min(ch / pixels.1.max(1.0)).min(1.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Authorized,
    NotDetermined,
    Denied,
}

/// Windows pide permiso de cámara y micro por app en Configuración; las apps
/// de escritorio no tienen diálogo propio. Se da por concedido y, si no lo
/// está, la captura falla al abrirse y se avisa.
pub fn permission(_video: bool) -> Permission {
    Permission::Authorized
}

pub fn request_permission(_video: bool, then: impl Fn(bool) + Send + 'static) {
    then(true);
}

// ---------- COM ----------

/// Inicializa COM (MTA) una vez por hilo. Si el hilo ya lo tenía en otro modo,
/// se sigue: WASAPI y Media Foundation funcionan en los dos.
pub(crate) fn com_init() {
    thread_local! {
        // SAFETY: sin reservado; MTA es válido en cualquier hilo. No se llama a
        // CoUninitialize: el apartamento vive lo que el hilo.
        static INIT: () = { let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }; };
    }
    INIT.with(|_| ());
}

/// Copia una cadena de COM y la libera.
///
/// SAFETY: `text` tiene que ser una cadena reservada con `CoTaskMemAlloc` (o
/// nula), terminada en nulo, que nadie más vaya a liberar.
unsafe fn take_string(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: cadena válida terminada en nulo (contrato de la función).
    let value = unsafe { text.to_string() }.unwrap_or_default();
    // SAFETY: memoria de CoTaskMemAlloc que es nuestra (contrato de la función).
    unsafe { CoTaskMemFree(Some(text.0 as *const _)) };
    value
}

fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    com_init();
    // SAFETY: CLSID e interfaz de la API de dispositivos de audio; COM inicializado.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn device_id(device: &IMMDevice) -> String {
    // SAFETY: GetId devuelve una cadena de CoTaskMemAlloc que pasa a ser nuestra.
    unsafe { device.GetId().map(|id| take_string(id)).unwrap_or_default() }
}

fn device_name(device: &IMMDevice) -> String {
    // SAFETY: almacén de propiedades de sólo lectura de un dispositivo válido;
    // PropVariantToStringAlloc devuelve una cadena de CoTaskMemAlloc nuestra.
    unsafe {
        device
            .OpenPropertyStore(STGM_READ)
            .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
            .and_then(|value| PropVariantToStringAlloc(&value))
            .map(|name| take_string(name))
            .unwrap_or_default()
    }
}

// ---------- Dispositivos ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Id del endpoint de WASAPI (`{0.0.1.00000000}.{guid}`): estable entre reinicios.
    pub id: String,
    pub name: String,
}

/// Sólo audio: las cámaras se listan en `camera::cameras`.
fn flow(video: bool) -> Option<EDataFlow> {
    (!video).then_some(eCapture)
}

/// Micrófonos activos (`video = false`; las cámaras, en `camera::cameras`).
pub fn list_devices(video: bool) -> Vec<Device> {
    let Some(flow) = flow(video) else { return Vec::new() };
    let list = || -> windows::core::Result<Vec<Device>> {
        // SAFETY: colección de endpoints activos; los índices van de 0 a GetCount.
        unsafe {
            let collection = enumerator()?.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            let count = collection.GetCount()?;
            let mut out = Vec::with_capacity(count as usize);
            for i in 0..count {
                let device = collection.Item(i)?;
                out.push(Device { id: device_id(&device), name: device_name(&device) });
            }
            Ok(out)
        }
    };
    list().unwrap_or_else(|e| {
        log::warn!("No se pudieron listar los micrófonos: {e}");
        Vec::new()
    })
}

/// Nombre de un dispositivo aunque esté desenchufado (Windows recuerda los
/// endpoints que conoció).
pub fn device_name_by_id(id: &str) -> Option<String> {
    // SAFETY: búsqueda de un endpoint por su id; COM inicializado en `enumerator`.
    let device = enumerator().and_then(|e| unsafe { e.GetDevice(&HSTRING::from(id)) }).ok()?;
    Some(device_name(&device)).filter(|name| !name.is_empty())
}

/// Micrófono predeterminado de Windows (Configuración → Sonido → Entrada).
pub fn default_device(video: bool) -> Option<Device> {
    let flow = flow(video)?;
    default_endpoint(flow).map(|device| Device { id: device_id(&device), name: device_name(&device) })
}

fn default_endpoint(flow: EDataFlow) -> Option<IMMDevice> {
    // SAFETY: consulta del endpoint predeterminado de consola; COM inicializado en `enumerator`.
    enumerator().and_then(|e| unsafe { e.GetDefaultAudioEndpoint(flow, eConsole) }).ok()
}

/// Si el dispositivo `id` sigue conectado (o el predeterminado, con `None`).
pub fn connected_device_id(video: bool, id: Option<&str>) -> Option<String> {
    match id {
        Some(id) => list_devices(video).into_iter().find(|d| d.id == id).map(|d| d.id),
        None => default_device(video).map(|d| d.id),
    }
}

// ---------- Captura de audio ----------

/// Qué se captura.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioSource {
    /// Micrófono por id, o el predeterminado.
    Microphone(Option<String>),
    /// Lo que suena por la salida predeterminada (WASAPI en bucle).
    System,
}

/// Recibe bloques de muestras float intercaladas en estéreo a 48 kHz, y hace
/// cuánto se capturó el primer frame del bloque. Se llama en el hilo de la
/// captura: tiene que volver enseguida.
pub type AudioSink = Box<dyn FnMut(&[f32], Duration) + Send>;

/// Sesión de captura de audio. Se detiene al soltarla.
pub struct AudioCapture {
    source: AudioSource,
    /// Endpoint que se abrió de verdad (el predeterminado de ese momento si no se pidió uno).
    opened: String,
    stop: Arc<AtomicBool>,
    /// El dispositivo dejó de funcionar (desconectado, cambio de formato…).
    failed: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AudioCapture {
    /// Abre la captura y empieza a entregar audio a `sink`. Falla si el
    /// dispositivo no existe o Windows no deja abrirlo (permiso de micrófono
    /// desactivado en Configuración → Privacidad).
    pub fn start(source: AudioSource, sink: AudioSink) -> Result<Self, String> {
        let stop = Arc::new(AtomicBool::new(false));
        let failed = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<String, String>>(1);
        let name = match source {
            AudioSource::Microphone(_) => "butake-live-wasapi-mic",
            AudioSource::System => "butake-live-wasapi-system",
        };
        let (thread_source, thread_stop, thread_failed) = (source.clone(), stop.clone(), failed.clone());
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                crate::process::set_thread_qos(crate::process::ThreadQos::UserInteractive);
                if let Err(e) = run(&thread_source, &thread_stop, &thread_failed, sink, &ready_tx) {
                    // Si ya había avisado de que arrancó, esto es un fallo en marcha.
                    let _ = ready_tx.try_send(Err(e.to_string()));
                    log::warn!("Captura de audio ({thread_source:?}) detenida: {e}");
                    thread_failed.store(true, Ordering::Relaxed);
                }
            })
            .map_err(|e| e.to_string())?;
        let mut capture = Self { source, opened: String::new(), stop, failed, thread: Some(thread) };
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(opened)) => {
                capture.opened = opened;
                Ok(capture)
            }
            Ok(Err(e)) => Err(e),
            Err(_) => Err("el dispositivo de audio no respondió".into()),
        }
    }

    /// Endpoint abierto.
    pub fn device_id(&self) -> &str {
        &self.opened
    }

    /// ¿Hay que reabrirla? Si falló o, siguiendo al predeterminado
    /// (`follow_default`), éste ha cambiado.
    pub fn needs_restart(&self, follow_default: bool) -> bool {
        if self.failed.load(Ordering::Relaxed) {
            return true;
        }
        if !follow_default {
            return false;
        }
        let flow = match &self.source {
            AudioSource::Microphone(Some(_)) => return false,
            AudioSource::Microphone(None) => eCapture,
            AudioSource::System => eRender,
        };
        default_endpoint(flow).is_some_and(|device| device_id(&device) != self.opened)
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Instante QPC actual en unidades de 100 ns (las de `u64QPCPosition`).
fn qpc_now_100ns() -> u64 {
    let (mut count, mut freq) = (0i64, 0i64);
    // SAFETY: las dos variables son locales; en Windows XP+ no fallan.
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut freq);
    }
    if freq <= 0 {
        return 0;
    }
    (count as u128 * 10_000_000 / freq as u128) as u64
}

/// Evento de Win32 que se cierra al soltarlo.
struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: handle propio de CreateEventW, cerrado una sola vez.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn run(
    source: &AudioSource,
    stop: &AtomicBool,
    failed: &AtomicBool,
    mut sink: AudioSink,
    ready: &std::sync::mpsc::SyncSender<Result<String, String>>,
) -> windows::core::Result<()> {
    let enumerator = enumerator()?;
    // SAFETY: llamadas COM sobre objetos válidos de este hilo (MTA). El formato
    // vive hasta que vuelve Initialize; el evento, hasta que se para el cliente.
    unsafe {
        let device = match source {
            AudioSource::Microphone(Some(id)) => enumerator.GetDevice(&HSTRING::from(id.as_str()))?,
            AudioSource::Microphone(None) => enumerator.GetDefaultAudioEndpoint(eCapture, eConsole)?,
            AudioSource::System => enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?,
        };
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let block_align = CHANNELS * 4;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: CHANNELS,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * u32::from(block_align),
            nBlockAlign: block_align,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let mut flags =
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if *source == AudioSource::System {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        // Búfer de 100 ms (en unidades de 100 ns); el periodo lo elige Windows.
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &format, None)?;
        let event = Event(CreateEventW(None, false, false, None)?);
        client.SetEventHandle(event.0)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let _ = ready.try_send(Ok(device_id(&device)));
        log::info!("Captura de audio abierta: {source:?} ({})", device_name(&device));

        let silent = AUDCLNT_BUFFERFLAGS_SILENT.0 as u32;
        let mut zeros: Vec<f32> = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            // Con tiempo límite: en bucle (audio del sistema) el evento no
            // llega mientras no suena nada, y así se mira `stop` a menudo.
            WaitForSingleObject(event.0, 20);
            loop {
                let pending = match capture.GetNextPacketSize() {
                    Ok(n) => n,
                    Err(e) => {
                        // AUDCLNT_E_DEVICE_INVALIDATED: desenchufado o cambio de formato.
                        failed.store(true, Ordering::Relaxed);
                        let _ = client.Stop();
                        return Err(e);
                    }
                };
                if pending == 0 {
                    break;
                }
                let (mut data, mut frames, mut buffer_flags, mut qpc) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                capture.GetBuffer(&mut data, &mut frames, &mut buffer_flags, None, Some(&mut qpc))?;
                let samples = frames as usize * usize::from(CHANNELS);
                let age = Duration::from_nanos(qpc_now_100ns().saturating_sub(qpc).saturating_mul(100));
                if buffer_flags & silent != 0 || data.is_null() {
                    zeros.clear();
                    zeros.resize(samples, 0.0);
                    sink(&zeros, age);
                } else {
                    // SAFETY: WASAPI entrega `frames` frames del formato pedido
                    // (float, `CHANNELS` canales, alineado a 4) válidos hasta ReleaseBuffer.
                    let block = std::slice::from_raw_parts(data.cast::<f32>(), samples);
                    sink(block, age);
                }
                capture.ReleaseBuffer(frames)?;
            }
        }
        let _ = client.Stop();
    }
    Ok(())
}

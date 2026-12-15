//! Dispositivo Direct3D 11 compartido por la captura, el compositor, el
//! codificador y el preview (el papel de Metal + IOSurface en macOS).
//!
//! Se crea uno solo, con soporte BGRA (lo pide Windows.Graphics.Capture) y de
//! vídeo (lo pide Media Foundation), y protegido para varios hilos: así las
//! texturas se pueden crear y copiar desde cualquier hilo.

use std::sync::OnceLock;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Multithread,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1};
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::core::Interface;

pub struct Device {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// El mismo dispositivo para las APIs de WinRT (Windows.Graphics.Capture).
    pub winrt: windows::Graphics::DirectX::Direct3D11::IDirect3DDevice,
    /// Nombre del adaptador, para la barra de estado y el registro.
    pub adapter: String,
    /// Identificador del adaptador (para elegir el codificador de la misma GPU).
    pub luid: u64,
    multithread: Option<ID3D11Multithread>,
}

/// Mientras vive, ningún otro hilo usa el contexto inmediato.
pub struct ContextLock<'a>(Option<&'a ID3D11Multithread>);

impl Drop for ContextLock<'_> {
    fn drop(&mut self) {
        if let Some(multithread) = self.0 {
            // SAFETY: deja la sección que abrió `lock`.
            unsafe { multithread.Leave() };
        }
    }
}

impl Device {
    /// La protección multihilo serializa cada llamada, no una secuencia: quien
    /// fija el estado del contexto y dibuja (varias llamadas) lo hace dentro
    /// de este cerrojo, para que otro hilo no le cambie el destino a medias.
    /// Se puede volver a tomar desde el mismo hilo.
    pub fn lock(&self) -> ContextLock<'_> {
        if let Some(multithread) = &self.multithread {
            // SAFETY: sección crítica del propio dispositivo; se deja en `drop`.
            unsafe { multithread.Enter() };
        }
        ContextLock(self.multithread.as_ref())
    }

    /// El motivo si Windows retiró el dispositivo (el controlador de la GPU se
    /// reinició o se actualizó). Después todo lo que se dibuja con él falla.
    pub fn removed_reason(&self) -> Option<String> {
        // SAFETY: consulta sin efectos sobre un dispositivo válido.
        unsafe { self.device.GetDeviceRemovedReason() }.err().map(|e| e.to_string())
    }
}

// SAFETY: el dispositivo se crea con la protección multihilo activada
// (`ID3D11Multithread::SetMultithreadProtected`), así que el contexto inmediato
// serializa las llamadas de varios hilos; ID3D11Device es libre de hilos.
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

/// Tarjeta gráfica elegida en los ajustes (vacío: la que dé Windows).
static PREFERRED: OnceLock<String> = OnceLock::new();

/// Fija la tarjeta con la que se creará el dispositivo. Sólo cuenta antes de
/// la primera llamada a `device()` (al arrancar); después, al reabrir la app.
pub fn prefer(adapter: &str) {
    let _ = PREFERRED.set(adapter.trim().to_owned());
}

/// Las tarjetas gráficas del equipo (sin el adaptador por software).
pub fn adapters() -> Vec<String> {
    hardware_adapters().into_iter().map(|(name, _)| name).collect()
}

/// Lo que Twitch Enhanced Broadcasting pregunta de cada tarjeta gráfica.
#[derive(Clone, Debug)]
pub struct AdapterInfo {
    pub name: String,
    /// PCI: 0x10de NVIDIA, 0x1002 AMD, 0x8086 Intel.
    pub vendor_id: u32,
    pub device_id: u32,
    pub dedicated_memory: u64,
    pub shared_memory: u64,
    /// La que usa el compositor.
    pub in_use: bool,
}

/// Las tarjetas gráficas (sin las de software), en el orden de Windows.
pub fn adapter_infos() -> Vec<AdapterInfo> {
    let in_use = device().map(|d| d.luid);
    hardware_adapters()
        .into_iter()
        .filter_map(|(name, adapter)| {
            // SAFETY: lectura de la descripción de un adaptador.
            let desc = unsafe { adapter.GetDesc1() }.ok()?;
            let luid = (u64::from(desc.AdapterLuid.HighPart as u32) << 32) | u64::from(desc.AdapterLuid.LowPart);
            Some(AdapterInfo {
                name,
                vendor_id: desc.VendorId,
                device_id: desc.DeviceId,
                dedicated_memory: desc.DedicatedVideoMemory as u64,
                shared_memory: desc.SharedSystemMemory as u64,
                in_use: Some(luid) == in_use,
            })
        })
        .collect()
}

fn hardware_adapters() -> Vec<(String, IDXGIAdapter1)> {
    // SAFETY: fábrica DXGI propia; sólo se leen descripciones.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return Vec::new() };
        let mut out: Vec<(String, IDXGIAdapter1)> = Vec::new();
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(&desc.Description[..len]).trim().to_owned();
            // La misma tarjeta sale una vez por salida en algunos equipos.
            if !name.is_empty() && !out.iter().any(|(n, _)| *n == name) {
                out.push((name, adapter));
            }
        }
        out
    }
}

/// El dispositivo compartido, o `None` si no hay Direct3D 11 (ni WARP).
pub fn device() -> Option<&'static Device> {
    static DEVICE: OnceLock<Option<Device>> = OnceLock::new();
    DEVICE
        .get_or_init(|| match create() {
            Ok(device) => {
                log::info!("Direct3D 11: {}", device.adapter);
                Some(device)
            }
            Err(e) => {
                log::error!("No se pudo crear el dispositivo Direct3D 11: {e}");
                None
            }
        })
        .as_ref()
}

fn create() -> windows::core::Result<Device> {
    // Sin VIDEO_SUPPORT: Media Foundation recibe el NV12 en memoria, y algunos
    // controladores, máquinas virtuales y escritorios remotos lo rechazan.
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
    let mut last = None;
    // La tarjeta elegida en los ajustes, si sigue en el equipo.
    let preferred = PREFERRED.get().filter(|name| !name.is_empty()).and_then(|name| {
        let found = hardware_adapters().into_iter().find(|(n, _)| n == name).and_then(|(_, a)| a.cast::<IDXGIAdapter>().ok());
        if found.is_none() {
            log::warn!("La tarjeta gráfica elegida ({name}) no está: se usa la que da Windows");
        }
        found
    });
    let attempts: Vec<(Option<IDXGIAdapter>, D3D_DRIVER_TYPE)> = preferred
        .map(|a| (Some(a), D3D_DRIVER_TYPE_UNKNOWN))
        .into_iter()
        // Si no, la GPU que da Windows; WARP (CPU) si no hay controlador, para
        // que la app abra igual.
        .chain([(None, D3D_DRIVER_TYPE_HARDWARE), (None, D3D_DRIVER_TYPE_WARP)])
        .collect();
    for (adapter, driver) in attempts {
        let (mut device, mut context) = (None, None);
        // SAFETY: punteros de salida locales; con adaptador explícito el tipo
        // de controlador es UNKNOWN, como pide Direct3D.
        let created = unsafe {
            D3D11CreateDevice(
                adapter.as_ref(),
                driver,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        match (created, device, context) {
            (Ok(()), Some(device), Some(context)) => {
                // SAFETY: interfaces de un dispositivo recién creado.
                unsafe {
                    let multithread = context.cast::<ID3D11Multithread>().ok();
                    if let Some(multithread) = &multithread {
                        let _ = multithread.SetMultithreadProtected(true);
                    }
                    let dxgi: IDXGIDevice = device.cast()?;
                    // Que un juego a pantalla completa no deje sin GPU al
                    // compositor. Los valores altos pueden pedir permisos: si
                    // Windows lo rechaza, se sigue con la prioridad normal.
                    let _ = dxgi.SetGPUThreadPriority(7);
                    let (adapter, luid) = dxgi
                        .GetAdapter()
                        .and_then(|a| a.GetDesc())
                        .map(|d| {
                            let len = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
                            let luid = (u64::from(d.AdapterLuid.HighPart as u32) << 32) | u64::from(d.AdapterLuid.LowPart);
                            (String::from_utf16_lossy(&d.Description[..len]), luid)
                        })
                        .unwrap_or_default();
                    let winrt = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
                    return Ok(Device { device, context, winrt, adapter, luid, multithread });
                }
            }
            (Err(e), ..) => last = Some(e),
            _ => {}
        }
    }
    Err(last.unwrap_or_else(windows::core::Error::empty))
}

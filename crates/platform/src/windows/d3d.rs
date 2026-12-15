//! Dispositivo Direct3D 11 compartido por la captura, el compositor, el
//! codificador y el preview (el papel de Metal + IOSurface en macOS).
//!
//! Se crea uno solo, con soporte BGRA (lo pide Windows.Graphics.Capture) y de
//! vídeo (lo pide Media Foundation), y protegido para varios hilos: así las
//! texturas se pueden crear y copiar desde cualquier hilo.

use std::sync::OnceLock;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Multithread,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::core::Interface;

pub struct Device {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// El mismo dispositivo para las APIs de WinRT (Windows.Graphics.Capture).
    pub winrt: windows::Graphics::DirectX::Direct3D11::IDirect3DDevice,
    /// Nombre del adaptador, para la barra de estado y el registro.
    pub adapter: String,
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
    // GPU primero; WARP (CPU) si no hay controlador, para que la app abra igual.
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let (mut device, mut context) = (None, None);
        // SAFETY: punteros de salida locales; sin adaptador explícito el tipo de
        // controlador elige el dispositivo.
        let created = unsafe {
            D3D11CreateDevice(
                None,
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
                    let adapter = dxgi
                        .GetAdapter()
                        .and_then(|a| a.GetDesc())
                        .map(|d| {
                            let len = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
                            String::from_utf16_lossy(&d.Description[..len])
                        })
                        .unwrap_or_default();
                    let winrt = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
                    return Ok(Device { device, context, winrt, adapter, multithread });
                }
            }
            (Err(e), ..) => last = Some(e),
            _ => {}
        }
    }
    Err(last.unwrap_or_else(windows::core::Error::empty))
}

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
                    if let Ok(multithread) = context.cast::<ID3D11Multithread>() {
                        let _ = multithread.SetMultithreadProtected(true);
                    }
                    let dxgi: IDXGIDevice = device.cast()?;
                    let adapter = dxgi
                        .GetAdapter()
                        .and_then(|a| a.GetDesc())
                        .map(|d| {
                            let len = d.Description.iter().position(|&c| c == 0).unwrap_or(d.Description.len());
                            String::from_utf16_lossy(&d.Description[..len])
                        })
                        .unwrap_or_default();
                    let winrt = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
                    return Ok(Device { device, context, winrt, adapter });
                }
            }
            (Err(e), ..) => last = Some(e),
            _ => {}
        }
    }
    Err(last.unwrap_or_else(windows::core::Error::empty))
}

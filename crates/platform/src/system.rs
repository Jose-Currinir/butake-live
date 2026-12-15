//! Datos del equipo y del sistema operativo: los que se registran al arrancar y
//! los que pide Twitch Enhanced Broadcasting. Misma API en macOS y Windows.

/// Nombre del sistema («macOS», «Windows»).
pub fn os_name() -> &'static str {
    if cfg!(windows) { "Windows" } else { "macOS" }
}

/// Versión del sistema («15.2», «10.0.26100»), vacía si no se sabe.
pub fn os_version() -> String {
    imp::os_version().unwrap_or_default()
}

/// Nombre de la CPU, si se sabe.
pub fn cpu_name() -> Option<String> {
    imp::cpu_name()
}

/// Núcleos físicos y lógicos (al menos 1 cada uno).
pub fn cpu_cores() -> (u64, u64) {
    let (physical, logical) = imp::cpu_cores();
    (physical.max(1), logical.max(1))
}

/// Idiomas preferidos del usuario, del más al menos preferido (`es-CL`, `en-US`…).
pub fn preferred_languages() -> Vec<String> {
    imp::preferred_languages()
}

/// Memoria física total y libre, en bytes (0 si no se sabe).
pub fn memory() -> (u64, u64) {
    imp::memory()
}

#[cfg(target_os = "macos")]
mod imp {
    use crate::process::{sysctl_string, sysctl_u64};

    pub fn os_version() -> Option<String> {
        sysctl_string("kern.osproductversion")
    }

    pub fn cpu_name() -> Option<String> {
        sysctl_string("machdep.cpu.brand_string")
    }

    pub fn cpu_cores() -> (u64, u64) {
        (sysctl_u64("hw.physicalcpu").unwrap_or(1), sysctl_u64("hw.logicalcpu").unwrap_or(1))
    }

    pub fn preferred_languages() -> Vec<String> {
        objc2::rc::autoreleasepool(|_| {
            objc2_foundation::NSLocale::preferredLanguages().iter().map(|l| l.to_string()).collect()
        })
    }

    pub fn memory() -> (u64, u64) {
        let total = sysctl_u64("hw.memsize").unwrap_or(0);
        let free = sysctl_u64("vm.page_free_count").unwrap_or(0).saturating_mul(sysctl_u64("hw.pagesize").unwrap_or(16384));
        (total, free)
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    pub fn os_version() -> Option<String> {
        // TODO(windows): `RtlGetVersion` (ntdll), que no depende del manifiesto.
        None
    }

    pub fn cpu_name() -> Option<String> {
        std::env::var("PROCESSOR_IDENTIFIER").ok()
    }

    pub fn cpu_cores() -> (u64, u64) {
        let logical = std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(1);
        // TODO(windows): GetLogicalProcessorInformationEx para los físicos.
        (logical, logical)
    }

    pub fn preferred_languages() -> Vec<String> {
        use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
        let (mut count, mut len) = (0u32, 0u32);
        // SAFETY: primera llamada sólo para saber el tamaño (búfer nulo).
        if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, std::ptr::null_mut(), &mut len) } == 0 {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: `buf` tiene los `len` u16 que pidió la primera llamada.
        if unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, buf.as_mut_ptr(), &mut len) } == 0 {
            return Vec::new();
        }
        // Lista de cadenas terminadas en nulo, acabada en un nulo doble.
        buf.split(|&c| c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
    }

    pub fn memory() -> (u64, u64) {
        let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..unsafe { std::mem::zeroed() } };
        // SAFETY: `status` es un MEMORYSTATUSEX con `dwLength` puesto, como pide la API.
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return (0, 0);
        }
        (status.ullTotalPhys, status.ullAvailPhys)
    }
}

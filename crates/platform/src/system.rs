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

    /// Un valor del registro de HKLM: texto (`Ok(String)`) o número (`Err(u32)`).
    fn registry(key: &str, value: &str, text: bool) -> Option<Result<String, u32>> {
        use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (key, value) = (wide(key), wide(value));
        if !text {
            let mut number = 0u32;
            let mut size = 4u32;
            // SAFETY: cadenas terminadas en nulo; salida de 4 bytes declarada en `size`.
            let status = unsafe {
                RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(),
                    (&mut number as *mut u32).cast(), &mut size)
            };
            return (status == 0).then_some(Err(number));
        }
        let mut buf = vec![0u16; 256];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: cadenas terminadas en nulo; `buf` tiene los `size` bytes declarados.
        let status = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(),
                buf.as_mut_ptr().cast(), &mut size)
        };
        if status != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(Ok(String::from_utf16_lossy(&buf[..len]).trim().to_owned()))
    }

    fn text(key: &str, value: &str) -> Option<String> {
        registry(key, value, true)?.ok().filter(|s| !s.is_empty())
    }

    /// «Windows 11 Pro 24H2 (26100.2605)». Del registro, que no depende del
    /// manifiesto de la app (GetVersionEx miente sin él). Windows 11 sigue
    /// diciendo «Windows 10» en ProductName: se corrige por el número de build.
    pub fn os_version() -> Option<String> {
        const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let build: u32 = text(KEY, "CurrentBuildNumber")?.parse().ok()?;
        let mut product = text(KEY, "ProductName").unwrap_or_else(|| "Windows".into());
        if build >= 22_000 {
            product = product.replacen("Windows 10", "Windows 11", 1);
        }
        let release = text(KEY, "DisplayVersion").or_else(|| text(KEY, "ReleaseId"));
        let ubr = registry(KEY, "UBR", false).and_then(|v| v.err());
        let mut out = product;
        if let Some(release) = release {
            out.push(' ');
            out.push_str(&release);
        }
        out.push_str(&match ubr {
            Some(ubr) => format!(" ({build}.{ubr})"),
            None => format!(" ({build})"),
        });
        Some(out)
    }

    pub fn cpu_name() -> Option<String> {
        text(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString")
            .or_else(|| std::env::var("PROCESSOR_IDENTIFIER").ok())
    }

    /// (físicos, lógicos).
    pub fn cpu_cores() -> (u64, u64) {
        use windows_sys::Win32::System::SystemInformation::{
            GetLogicalProcessorInformationEx, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
        };
        let logical = std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(1);
        let mut len = 0u32;
        // SAFETY: primera llamada sólo para saber el tamaño (búfer nulo).
        unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, std::ptr::null_mut(), &mut len) };
        if len == 0 {
            return (logical, logical);
        }
        // u64 para que cada registro quede alineado.
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: `buf` tiene al menos `len` bytes, alineados a 8.
        let ok = unsafe {
            GetLogicalProcessorInformationEx(RelationProcessorCore, buf.as_mut_ptr().cast(), &mut len)
        } != 0;
        if !ok {
            return (logical, logical);
        }
        // Registros de tamaño variable: cada uno dice el suyo en `Size`.
        let bytes = buf.as_ptr().cast::<u8>();
        let (mut offset, mut cores) = (0usize, 0u64);
        while offset + 8 <= len as usize {
            // SAFETY: `offset` está dentro de lo que escribió la llamada y la
            // cabecera (Relationship, Size) ocupa 8 bytes.
            let record = unsafe { &*bytes.add(offset).cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>() };
            if record.Size == 0 {
                break;
            }
            if record.Relationship == RelationProcessorCore {
                cores += 1;
            }
            offset += record.Size as usize;
        }
        (if cores == 0 { logical } else { cores.min(logical) }, logical)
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

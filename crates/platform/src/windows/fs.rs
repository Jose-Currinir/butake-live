//! Operaciones con archivos que `std` no ofrece (Windows).

use std::io;
use std::path::Path;

/// Intercambia lo que hay en `a` y en `b` (archivos o carpetas del mismo volumen).
///
/// Windows no tiene un intercambio atómico como `renamex_np(RENAME_SWAP)`: se
/// hace con tres renombrados. Si el proceso muere a mitad, `b` queda junto a
/// `a` con el sufijo `.swap` y se puede recuperar a mano.
pub fn swap(a: &Path, b: &Path) -> io::Result<()> {
    let mut tmp = a.as_os_str().to_owned();
    tmp.push(".swap");
    let tmp = Path::new(&tmp);
    std::fs::rename(a, tmp)?;
    if let Err(e) = std::fs::rename(b, a) {
        let _ = std::fs::rename(tmp, a);
        return Err(e);
    }
    std::fs::rename(tmp, b)
}

/// Bytes libres para el usuario en el volumen de `path`.
pub fn free_space(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut available = 0u64;
    // SAFETY: `wide` es una ruta UTF-16 terminada en nulo que vive hasta que
    // vuelve la llamada; `available` es local y los otros dos se omiten (nulos).
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(available)
}

/// Si el usuario puede escribir en `path`. En una carpeta se prueba a crear un
/// archivo temporal, porque el atributo de solo lectura no dice nada de ellas.
pub fn is_writable(path: &Path) -> bool {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => tempfile_in(path),
        Ok(meta) => !meta.permissions().readonly(),
        Err(_) => false,
    }
}

fn tempfile_in(dir: &Path) -> bool {
    let probe = dir.join(format!(".butake-live-write-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Versión de producto (`X.Y.Z`) de un ejecutable, de su recurso VERSIONINFO.
pub fn file_version(path: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut handle = 0u32;
    // SAFETY: ruta terminada en nulo; salida local.
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: `data` tiene los `size` bytes que pidió la llamada anterior.
    if unsafe { GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let root: [u16; 2] = [u16::from(b'\\'), 0];
    let mut info: *mut std::ffi::c_void = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: bloque leído arriba; la salida apunta dentro de `data`, que vive
    // mientras se lee.
    if unsafe { VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut info, &mut len) } == 0
        || info.is_null()
        || (len as usize) < size_of::<VS_FIXEDFILEINFO>()
    {
        return None;
    }
    // SAFETY: VerQueryValueW devolvió un VS_FIXEDFILEINFO completo dentro de `data`.
    let fixed = unsafe { std::ptr::read_unaligned(info.cast::<VS_FIXEDFILEINFO>()) };
    let (ms, ls) = (fixed.dwProductVersionMS, fixed.dwProductVersionLS);
    Some(format!("{}.{}.{}", ms >> 16, ms & 0xFFFF, ls >> 16))
}

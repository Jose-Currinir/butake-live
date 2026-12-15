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

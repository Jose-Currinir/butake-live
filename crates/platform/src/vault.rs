//! Cifrado de los secretos que la app guarda en disco (tokens OAuth, claves de
//! emisión, secretos de cliente), atado a la cuenta del usuario en este equipo.
//!
//! - **Windows**: DPAPI (`CryptProtectData`), con la clave maestra del usuario
//!   que gestiona Windows. Sólo ese usuario, en este equipo, puede abrirlo.
//! - **macOS**: AES-256-GCM con una clave aleatoria de 256 bits guardada en el
//!   Llavero (elemento genérico de `cl.butake.live`).
//!
//! El formato sellado es opaco: sólo `open` del mismo sistema lo entiende.
//! Cualquier manipulación del contenido hace fallar `open` (ambos esquemas
//! autentican lo cifrado).

/// Etiqueta que se mezcla en el cifrado: un blob de otra app que use el mismo
/// mecanismo no se abre como si fuera de esta, ni al revés.
const CONTEXT: &[u8] = b"cl.butake.live/vault/v1";

/// Nombre del mecanismo, para mostrarlo en la interfaz.
pub fn backend() -> &'static str {
    if cfg!(windows) {
        "Windows DPAPI"
    } else if cfg!(target_os = "macos") {
        "Llavero de macOS · AES-256-GCM"
    } else {
        "sin cifrado del sistema"
    }
}

/// Cifra `plain` para el usuario actual.
pub fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
    imp::seal(plain)
}

/// Descifra lo que dio `seal` para este mismo usuario y equipo.
pub fn open(sealed: &[u8]) -> Result<Vec<u8>, String> {
    imp::open(sealed)
}

#[cfg(windows)]
mod imp {
    use super::CONTEXT;
    use windows_sys::Win32::Foundation::{HLOCAL, LocalFree};
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    fn blob(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB, String> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(data.len()).map_err(|_| "datos demasiado grandes".to_string())?,
            // DPAPI no escribe en los blobs de entrada: el `*mut` es sólo la firma de C.
            pbData: data.as_ptr().cast_mut(),
        })
    }

    /// Copia el blob que reservó DPAPI y lo libera con `LocalFree`, como pide su documentación.
    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        if out.pbData.is_null() {
            return Vec::new();
        }
        // SAFETY: DPAPI devolvió `cbData` bytes válidos en `pbData`, reservados con
        // LocalAlloc; se copian antes de liberarlos y no se vuelven a usar.
        unsafe {
            let data = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as HLOCAL);
            data
        }
    }

    pub fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
        let input = blob(plain)?;
        let entropy = blob(CONTEXT)?;
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: los blobs de entrada apuntan a slices vivos durante la llamada;
        // `out` es un blob válido que DPAPI rellena; sin descripción ni diálogo.
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(format!("CryptProtectData: {}", std::io::Error::last_os_error()));
        }
        Ok(take(out))
    }

    pub fn open(sealed: &[u8]) -> Result<Vec<u8>, String> {
        let input = blob(sealed)?;
        let entropy = blob(CONTEXT)?;
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: como en `seal`; DPAPI no lee más de `cbData` bytes de la entrada.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(format!("CryptUnprotectData: {}", std::io::Error::last_os_error()));
        }
        Ok(take(out))
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::CONTEXT;
    use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
    use ring::rand::{SecureRandom, SystemRandom};
    use security_framework::passwords::{get_generic_password, set_generic_password};

    const SERVICE: &str = "cl.butake.live";
    const ACCOUNT: &str = "vault-key";

    /// La clave del Llavero; la primera vez se crea una aleatoria.
    fn key() -> Result<LessSafeKey, String> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = match get_generic_password(SERVICE, ACCOUNT) {
            Ok(bytes) if bytes.len() == 32 => bytes,
            Ok(_) => return Err("la clave del Llavero no tiene 32 bytes".into()),
            // errSecItemNotFound: todavía no hay clave.
            Err(e) if e.code() == -25300 => {
                let mut fresh = vec![0u8; 32];
                SystemRandom::new().fill(&mut fresh).map_err(|_| "sin aleatoriedad del sistema".to_string())?;
                set_generic_password(SERVICE, ACCOUNT, &fresh).map_err(|e| format!("Llavero: {e}"))?;
                fresh
            }
            Err(e) => return Err(format!("Llavero: {e}")),
        };
        let unbound = UnboundKey::new(&AES_256_GCM, &bytes).map_err(|_| "clave AES no válida".to_string())?;
        Ok(LessSafeKey::new(unbound))
    }

    pub fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
        let key = key()?;
        let mut nonce = [0u8; NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).map_err(|_| "sin aleatoriedad del sistema".to_string())?;
        let mut data = plain.to_vec();
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(CONTEXT), &mut data)
            .map_err(|_| "no se pudo cifrar".to_string())?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&data);
        Ok(out)
    }

    pub fn open(sealed: &[u8]) -> Result<Vec<u8>, String> {
        if sealed.len() < NONCE_LEN {
            return Err("datos cifrados incompletos".into());
        }
        let (nonce, data) = sealed.split_at(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| "nonce no válido".to_string())?;
        let mut data = data.to_vec();
        let plain = key()?
            .open_in_place(nonce, Aad::from(CONTEXT), &mut data)
            .map_err(|_| "no se pudo descifrar (clave distinta o datos alterados)".to_string())?;
        Ok(plain.to_vec())
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn seal(_: &[u8]) -> Result<Vec<u8>, String> {
        Err("cifrado no disponible en este sistema".into())
    }
    pub fn open(_: &[u8]) -> Result<Vec<u8>, String> {
        Err("cifrado no disponible en este sistema".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn round_trip_and_tamper() {
        let secret = b"live_123456789_abcdefghijklmnopqrstuvwxyz";
        let sealed = seal(secret).unwrap();
        assert!(!sealed.windows(secret.len()).any(|w| w == secret), "lo sellado no contiene el texto");
        assert_eq!(open(&sealed).unwrap(), secret);
        let mut broken = sealed.clone();
        let last = broken.len() - 1;
        broken[last] ^= 0x55;
        assert!(open(&broken).is_err(), "un byte cambiado no se abre");
        assert_eq!(open(&seal(b"").unwrap()).unwrap(), b"");
    }
}

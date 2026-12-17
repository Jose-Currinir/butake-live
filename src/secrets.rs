//! Secretos de la configuración, guardados aparte y cifrados.
//!
//! `config.json` guarda escenas, destinos y ajustes, pero **ningún secreto**:
//! claves de emisión, tokens OAuth de Twitch, YouTube y Kick y los secretos de
//! los clientes de Google y Kick van en `secrets.bin`, junto a él, cifrados con
//! [`platform::vault`] (DPAPI en Windows, Llavero + AES-256-GCM en macOS). Sólo
//! el mismo usuario en el mismo equipo puede leerlos.
//!
//! Un `config.json` de una versión anterior, con los secretos en claro, se
//! migra solo al abrirlo: se leen, se guardan cifrados y se reescribe el JSON
//! sin ellos.

use crate::config::Config;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Cabecera de `secrets.bin`: identifica el formato antes de intentar descifrar.
const MAGIC: &[u8; 8] = b"BLVAULT1";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub access: String,
    pub refresh: String,
}

impl Tokens {
    fn is_empty(&self) -> bool {
        self.access.is_empty() && self.refresh.is_empty()
    }
}

/// Todo lo secreto de una `Config`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Secrets {
    /// Clave de emisión de cada destino, por su id.
    pub destination_keys: BTreeMap<u64, String>,
    pub youtube_client_secret: String,
    pub twitch: Option<Tokens>,
    pub youtube: Option<Tokens>,
    pub kick_client_secret: String,
    pub kick: Option<Tokens>,
}

impl Secrets {
    /// Saca los secretos de `cfg` y los deja vacíos en ella.
    pub fn take(cfg: &mut Config) -> Self {
        let destination_keys = cfg
            .destinations
            .iter_mut()
            .filter(|d| !d.key.is_empty())
            .map(|d| (d.id, std::mem::take(&mut d.key)))
            .collect();
        let tokens = |access: &mut String, refresh: &mut String| {
            Some(Tokens { access: std::mem::take(access), refresh: std::mem::take(refresh) }).filter(|t| !t.is_empty())
        };
        Self {
            destination_keys,
            youtube_client_secret: std::mem::take(&mut cfg.youtube_client.secret),
            twitch: cfg.twitch.as_mut().and_then(|a| tokens(&mut a.access_token, &mut a.refresh_token)),
            youtube: cfg.youtube.as_mut().and_then(|a| tokens(&mut a.access_token, &mut a.refresh_token)),
            kick_client_secret: std::mem::take(&mut cfg.kick_client.secret),
            kick: cfg.kick.as_mut().and_then(|a| tokens(&mut a.access_token, &mut a.refresh_token)),
        }
    }

    /// Devuelve los secretos a `cfg`. Lo que ya tenga (un JSON antiguo con los
    /// secretos en claro) no se pisa. Una cuenta que queda sin tokens se quita:
    /// la interfaz la ofrece para volver a conectar en vez de fallar con tokens vacíos.
    pub fn restore(self, cfg: &mut Config) {
        let mut keys = self.destination_keys;
        for dest in &mut cfg.destinations {
            if dest.key.is_empty()
                && let Some(key) = keys.remove(&dest.id)
            {
                dest.key = key;
            }
        }
        if cfg.youtube_client.secret.is_empty() {
            cfg.youtube_client.secret = self.youtube_client_secret;
        }
        let fill = |access: &mut String, refresh: &mut String, tokens: Option<Tokens>| {
            if access.is_empty() && refresh.is_empty()
                && let Some(t) = tokens
            {
                *access = t.access;
                *refresh = t.refresh;
            }
        };
        if let Some(a) = cfg.twitch.as_mut() {
            fill(&mut a.access_token, &mut a.refresh_token, self.twitch);
        }
        if let Some(a) = cfg.youtube.as_mut() {
            fill(&mut a.access_token, &mut a.refresh_token, self.youtube);
        }
        if cfg.kick_client.secret.is_empty() {
            cfg.kick_client.secret = self.kick_client_secret;
        }
        if let Some(a) = cfg.kick.as_mut() {
            fill(&mut a.access_token, &mut a.refresh_token, self.kick);
        }
        if cfg.kick.as_ref().is_some_and(|a| a.access_token.is_empty() && a.refresh_token.is_empty()) {
            log::warn!("La cuenta de Kick no tiene tokens guardados: hay que volver a conectarla");
            cfg.kick = None;
        }
        if cfg.twitch.as_ref().is_some_and(|a| a.access_token.is_empty() && a.refresh_token.is_empty()) {
            log::warn!("La cuenta de Twitch no tiene tokens guardados: hay que volver a conectarla");
            cfg.twitch = None;
        }
        if cfg.youtube.as_ref().is_some_and(|a| a.access_token.is_empty() && a.refresh_token.is_empty()) {
            log::warn!("La cuenta de YouTube no tiene tokens guardados: hay que volver a conectarla");
            cfg.youtube = None;
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Cuántos secretos hay (las pruebas lo comparan con [`count_in`]).
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.destination_keys.len()
            + usize::from(!self.youtube_client_secret.is_empty())
            + usize::from(self.twitch.is_some())
            + usize::from(self.youtube.is_some())
            + usize::from(!self.kick_client_secret.is_empty())
            + usize::from(self.kick.is_some())
    }

}

/// Cuántos secretos de `cfg` se guardarían cifrados (sin copiar la configuración).
pub fn count_in(cfg: &Config) -> usize {
    let tokens = |a: &str, r: &str| usize::from(!a.is_empty() || !r.is_empty());
    cfg.destinations.iter().filter(|d| !d.key.is_empty()).count()
        + usize::from(!cfg.youtube_client.secret.is_empty())
        + cfg.twitch.as_ref().map_or(0, |a| tokens(&a.access_token, &a.refresh_token))
        + cfg.youtube.as_ref().map_or(0, |a| tokens(&a.access_token, &a.refresh_token))
        + usize::from(!cfg.kick_client.secret.is_empty())
        + cfg.kick.as_ref().map_or(0, |a| tokens(&a.access_token, &a.refresh_token))
}

/// `true` si `cfg` lleva algún secreto en claro (un `config.json` antiguo).
pub fn has_plain(cfg: &Config) -> bool {
    !Secrets::take(&mut cfg.clone()).is_empty()
}

/// `secrets.bin`, junto al `config.json` de `config`.
pub fn path_for(config: &Path) -> PathBuf {
    config.with_file_name("secrets.bin")
}

/// Lee y descifra. `Ok(None)` si no hay archivo.
pub fn read(path: &Path) -> Result<Option<Secrets>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("no se pudo abrir {}: {e}", path.display())),
    };
    let sealed = bytes.strip_prefix(MAGIC.as_slice()).ok_or_else(|| "formato desconocido".to_string())?;
    let plain = ::platform::vault::open(sealed)?;
    serde_json::from_slice(&plain).map(Some).map_err(|e| format!("contenido no válido: {e}"))
}

/// Cifra y guarda de forma atómica. Sin secretos, borra el archivo.
pub fn write(path: &Path, secrets: &Secrets) -> std::io::Result<()> {
    use std::io::Write;
    if secrets.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let plain = zeroizing(serde_json::to_vec(secrets).map_err(std::io::Error::other)?);
    let sealed = ::platform::vault::seal(&plain.0).map_err(std::io::Error::other)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("bin.tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp)?;
    file.write_all(MAGIC)?;
    file.write_all(&sealed)?;
    file.sync_all()?;
    drop(file);
    crate::config::replace_file(&tmp, path)
}

/// Aparta un `secrets.bin` que no se pudo descifrar (otro usuario u otro equipo,
/// o dañado) para no perderlo al guardar encima.
pub fn quarantine(path: &Path) {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let backup = path.with_extension(format!("bin.unreadable-{stamp}"));
    match std::fs::rename(path, &backup) {
        Ok(()) => log::error!("Secretos apartados en {}: hay que volver a conectar las cuentas y poner las claves", backup.display()),
        Err(e) => log::error!("No se pudo apartar {}: {e}", path.display()),
    }
}

/// El JSON en claro de los secretos se sobrescribe con ceros al soltarlo
/// (lo mejor posible sin `unsafe`: `black_box` impide quitar la escritura).
struct Zeroizing(Vec<u8>);

fn zeroizing(v: Vec<u8>) -> Zeroizing {
    Zeroizing(v)
}

impl Drop for Zeroizing {
    fn drop(&mut self) {
        for b in self.0.iter_mut() {
            *std::hint::black_box(b) = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{KickAccount, TwitchAccount, YouTubeAccount};

    fn sample() -> Config {
        let mut cfg = Config::default();
        for (i, d) in cfg.destinations.iter_mut().enumerate() {
            d.key = format!("live_key_{i}");
        }
        cfg.youtube_client.id = "id.apps.googleusercontent.com".into();
        cfg.youtube_client.secret = "GOCSPX-secret".into();
        cfg.twitch = Some(TwitchAccount {
            user_id: "1".into(),
            login: "x".into(),
            display_name: "X".into(),
            access_token: "ta".into(),
            refresh_token: "tr".into(),
        });
        cfg.youtube = Some(YouTubeAccount {
            channel_id: "UC".into(),
            title: "C".into(),
            access_token: "ya".into(),
            refresh_token: "yr".into(),
        });
        cfg.kick_client.id = "kick-id".into();
        cfg.kick_client.secret = "kick-secret".into();
        cfg.kick = Some(KickAccount {
            user_id: 7,
            name: "K".into(),
            slug: "k".into(),
            access_token: "ka".into(),
            refresh_token: "kr".into(),
        });
        cfg
    }

    #[test]
    fn take_leaves_no_secret_in_json_and_restore_brings_all_back() {
        let original = sample();
        assert!(has_plain(&original));
        let mut public = original.clone();
        let secrets = Secrets::take(&mut public);
        assert!(!has_plain(&public));
        let json = serde_json::to_string(&public).unwrap();
        for needle in ["live_key_0", "GOCSPX", "\"ta\"", "\"tr\"", "\"ya\"", "\"yr\"", "kick-secret", "\"ka\"", "\"kr\""] {
            assert!(!json.contains(needle), "{needle} no va en config.json");
        }
        assert_eq!(secrets.count(), original.destinations.len() + 5);
        assert_eq!(count_in(&original), secrets.count());
        secrets.restore(&mut public);
        assert_eq!(public, original);
    }

    #[test]
    fn account_without_tokens_is_dropped() {
        let mut cfg = sample();
        Secrets::take(&mut cfg);
        Secrets::default().restore(&mut cfg);
        assert!(cfg.twitch.is_none() && cfg.youtube.is_none() && cfg.kick.is_none());
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn file_round_trip_is_encrypted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.bin");
        let secrets = Secrets::take(&mut sample());
        write(&path, &secrets).unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert!(raw.starts_with(MAGIC));
        assert!(!String::from_utf8_lossy(&raw).contains("live_key_0"));
        assert_eq!(read(&path).unwrap(), Some(secrets));
        write(&path, &Secrets::default()).unwrap();
        assert!(!path.exists(), "sin secretos no queda archivo");
        assert_eq!(read(&path).unwrap(), None);
        std::fs::write(&path, b"BLVAULT1garbage").unwrap();
        assert!(read(&path).is_err());
    }
}

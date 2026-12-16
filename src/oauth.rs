//! Tokens OAuth de una cuenta (Twitch, YouTube o Kick), compartidos entre los
//! hilos de la API y del chat, con renovación de uno en uno; y la vuelta del
//! navegador a un puerto local en los inicios de sesión con redirección
//! (YouTube y Kick).

use crate::i18n::tr;
use crate::twitch::http::query_params;
use anyhow::{Result, bail};
use parking_lot::Mutex;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

struct Session {
    access: String,
    refresh: String,
    /// Aumenta en cada renovación: evita renovar dos veces con el mismo refresh
    /// token (en clientes públicos sólo vale una vez).
    generation: u64,
}

type RefreshCallback = Box<dyn Fn(String, String) + Send + Sync>;

pub struct TokenStore {
    session: Mutex<Session>,
    /// Un solo refresco a la vez (sólo lo toman los hilos de fondo). La petición
    /// va sin el cerrojo de `session`: la interfaz lo toma para leer los tokens
    /// y con la red mal se quedaría congelada lo que tardase.
    refreshing: Mutex<()>,
    /// Avisa nada más rotar los tokens: en Twitch el refresh token anterior deja de valer.
    on_refresh: Mutex<Option<RefreshCallback>>,
}

impl TokenStore {
    pub fn new(access: String, refresh: String) -> Self {
        Self {
            session: Mutex::new(Session { access, refresh, generation: 0 }),
            refreshing: Mutex::new(()),
            on_refresh: Mutex::new(None),
        }
    }

    pub fn set_on_refresh(&self, callback: impl Fn(String, String) + Send + Sync + 'static) {
        *self.on_refresh.lock() = Some(Box::new(callback));
    }

    /// (access, refresh) actuales, para guardarlos en la configuración.
    pub fn tokens(&self) -> (String, String) {
        let s = self.session.lock();
        (s.access.clone(), s.refresh.clone())
    }

    /// Token actual y su generación.
    pub fn access_token(&self) -> (String, u64) {
        let s = self.session.lock();
        (s.access.clone(), s.generation)
    }

    /// Renueva los tokens con `renew` si nadie lo ha hecho desde `generation`.
    /// `renew` recibe el refresh token y devuelve el access token nuevo y el
    /// refresh token nuevo, o `None` para conservar el anterior.
    pub fn refresh(&self, generation: u64, renew: impl FnOnce(&str) -> Result<(String, Option<String>)>) -> Result<()> {
        let _one = self.refreshing.lock();
        let refresh = {
            let s = self.session.lock();
            if s.generation != generation {
                return Ok(());
            }
            s.refresh.clone()
        };
        let (access, refresh) = renew(&refresh)?;
        let (access, refresh) = {
            let mut s = self.session.lock();
            s.access = access;
            if let Some(refresh) = refresh {
                s.refresh = refresh;
            }
            s.generation += 1;
            (s.access.clone(), s.refresh.clone())
        };
        if let Some(cb) = self.on_refresh.lock().as_ref() {
            cb(access, refresh);
        }
        Ok(())
    }
}

// ---------- Vuelta del navegador a 127.0.0.1 ----------

/// Quién autoriza, para los textos de la página que ve el navegador.
pub struct Provider {
    /// El servicio que se conecta («YouTube», «Kick»).
    pub service: &'static str,
    /// Quién muestra la pantalla de permisos («Google», «Kick»).
    pub identity: &'static str,
}

/// Espera en `listener` (no bloqueante) la vuelta del navegador con `state`, o
/// `cancel`, durante 10 minutos como mucho. Devuelve el código de autorización.
pub fn wait_code(listener: &TcpListener, state: &str, provider: &Provider, cancel: &AtomicBool) -> Result<String> {
    let deadline = Instant::now() + Duration::from_secs(10 * 60);
    loop {
        if cancel.load(Ordering::Relaxed) {
            bail!("{}", tr("Cancelado", "Canceled"));
        }
        if Instant::now() > deadline {
            bail!("{}", tr("No se completó el inicio de sesión a tiempo. Vuelve a intentarlo.", "Sign-in was not completed in time. Try again."));
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(code) = handle_redirect(stream, state, provider)? {
                    return Ok(code);
                }
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.into()),
        }
    }
}

const PAGE: &str = "<!doctype html><meta charset=utf-8><title>Butake Live</title>\
<body style=\"font:16px -apple-system,'Segoe UI',sans-serif;background:#0e0f13;color:#e6e8ee;display:grid;place-items:center;height:90vh\">\
<div style=\"text-align:center\"><h2>{title}</h2><p style=\"color:#8b93a7\">{detail}</p></div>";

/// Atiende una petición al puerto local. `Ok(Some(código))` si es la vuelta del proveedor.
fn handle_redirect(mut stream: TcpStream, state: &str, provider: &Provider) -> Result<Option<String>> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let read_deadline = Instant::now() + Duration::from_secs(5);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") && buf.len() < 16 * 1024 {
        if Instant::now() >= read_deadline {
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let request = String::from_utf8_lossy(&buf);
    let request_line = request.lines().next().unwrap_or_default();
    let respond = |stream: &mut TcpStream, status: &str, title: &str, detail: &str| {
        let body = PAGE.replace("{title}", title).replace("{detail}", detail);
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    };
    let mut parts = request_line.split_whitespace();
    if parts.next() != Some("GET") {
        respond(&mut stream, "405 Method Not Allowed", "Butake Live", "");
        return Ok(None);
    }
    let target = parts.next().unwrap_or("/");
    let params = query_params(target);
    let param = |name: &str| params.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let (code, error) = (param("code"), param("error"));
    if code.is_none() && error.is_none() {
        respond(&mut stream, "404 Not Found", "Butake Live", "");
        return Ok(None);
    }
    if param("state").as_deref() != Some(state) {
        // Una pestaña antigua o petición ajena al puerto local no debe abortar el login activo.
        respond(
            &mut stream,
            "400 Bad Request",
            tr("Petición no válida", "Invalid request"),
            tr("Vuelve a Butake Live e inténtalo de nuevo.", "Go back to Butake Live and try again."),
        );
        return Ok(None);
    }
    let service = provider.service;
    if let Some(error) = error {
        respond(
            &mut stream,
            "200 OK",
            &trf!("No se ha conectado {service}", "{service} was not connected"),
            tr("Puedes cerrar esta pestaña.", "You can close this tab."),
        );
        let identity = provider.identity;
        if error == "access_denied" {
            bail!("{}", trf!("Has rechazado el acceso en {identity}.", "You denied access on {identity}."));
        }
        bail!("{}", trf!("{identity} devolvió un error: {error}", "{identity} returned an error: {error}"));
    }
    respond(
        &mut stream,
        "200 OK",
        &trf!("{service} conectado", "{service} connected"),
        tr("Ya puedes cerrar esta pestaña y volver a Butake Live.", "You can now close this tab and go back to Butake Live."),
    );
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn renews_once_per_generation() {
        let store = TokenStore::new("a0".into(), "r0".into());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        store.set_on_refresh(move |access, refresh| log.lock().push((access, refresh)));
        let (_, generation) = store.access_token();
        store.refresh(generation, |refresh| Ok((format!("a1-{refresh}"), Some("r1".into())))).unwrap();
        // Otro hilo con la misma generación ya llega tarde: no se renueva otra vez.
        store.refresh(generation, |_| panic!("ya renovado")).unwrap();
        // Sin refresh token nuevo se conserva el anterior.
        store.refresh(generation + 1, |_| Ok(("a2".into(), None))).unwrap();
        assert_eq!(store.tokens(), ("a2".to_string(), "r1".to_string()));
        assert_eq!(store.access_token().1, generation + 2);
        assert_eq!(*seen.lock(), [("a1-r0".to_string(), "r1".to_string()), ("a2".to_string(), "r1".to_string())]);
        // Si falla, los tokens no cambian ni se avisa.
        assert!(store.refresh(generation + 2, |_| anyhow::bail!("sin red")).is_err());
        assert_eq!(store.access_token(), ("a2".to_string(), generation + 2));
        assert_eq!(seen.lock().len(), 2);
    }
}

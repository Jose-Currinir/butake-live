//! OAuth 2.1 de Kick (código de autorización con PKCE y vuelta a un puerto
//! local fijo) y la parte de la API pública que usa Butake Live. Todo es
//! bloqueante. Referencia: <https://docs.kick.com>.

use crate::i18n::tr;
use crate::oauth::{Provider, TokenStore};
use crate::twitch::http::{self, Body, Response, encode, form};
use crate::youtube::pkce::{Pkce, random_state};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::net::TcpListener;
use std::sync::atomic::AtomicBool;

const AUTH: &str = "https://id.kick.com/oauth";
const API: &str = "https://api.kick.com/public/v1";

/// Kick exige que la URL de vuelta coincida exactamente con la registrada en la
/// app (kick.com/settings/developer): por eso el puerto es fijo.
pub const REDIRECT_PORT: u16 = 47913;
pub const REDIRECT_URI: &str = "http://127.0.0.1:47913/callback";

/// Permisos mínimos: el usuario, el canal y su clave de emisión.
pub const SCOPES: &str = "user:read channel:read streamkey:read";

const KICK: Provider = Provider { service: "Kick", identity: "Kick" };

/// La sesión ya no es válida (revocada o caducada): hay que volver a conectar.
#[derive(Debug)]
pub struct NeedsLogin;

impl std::fmt::Display for NeedsLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(tr(
            "La sesión de Kick ha caducado: vuelve a conectar tu cuenta",
            "Your Kick session has expired: reconnect your account",
        ))
    }
}

impl std::error::Error for NeedsLogin {}

pub fn needs_login(error: &anyhow::Error) -> bool {
    error.downcast_ref::<NeedsLogin>().is_some()
}

#[derive(Clone, Debug, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
}

#[derive(Deserialize)]
struct OAuthError {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
    #[serde(default)]
    message: String,
}

fn oauth_error(resp: &Response) -> String {
    match serde_json::from_slice::<OAuthError>(&resp.body) {
        Ok(e) if !e.error.is_empty() => format!("{} {}", e.error, e.error_description).trim().to_string(),
        Ok(e) if !e.message.is_empty() => e.message,
        _ => resp.error_message(),
    }
}

fn token_request(fields: &[(&str, &str)]) -> Result<Tokens> {
    let resp = http::request("POST", &format!("{AUTH}/token"), &[], Body::Form(form(fields)))?;
    if resp.ok() {
        return resp.json();
    }
    bail!("{}", trf!("Kick rechazó el inicio de sesión ({}): {}", "Kick rejected the sign-in ({}): {}", resp.status, oauth_error(&resp)))
}

/// Inicio de sesión en curso: el navegador vuelve a [`REDIRECT_URI`].
pub struct Authorization {
    listener: TcpListener,
    pkce: Pkce,
    state: String,
    pub url: String,
}

impl Authorization {
    pub fn start(client_id: &str) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", REDIRECT_PORT)).with_context(|| {
            trf!(
                "No se pudo abrir el puerto {} para el inicio de sesión de Kick (¿lo usa otra app?)",
                "Could not open port {} for the Kick sign-in (is another app using it?)",
                REDIRECT_PORT
            )
        })?;
        listener.set_nonblocking(true)?;
        let (pkce, state) = (Pkce::new(), random_state());
        let url = format!(
            "{AUTH}/authorize?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}\
             &code_challenge_method=S256&state={}",
            encode(client_id),
            encode(REDIRECT_URI),
            encode(SCOPES),
            pkce.challenge,
            state
        );
        Ok(Self { listener, pkce, state, url })
    }

    /// Espera la vuelta del navegador (o `cancel`) y canjea el código por tokens.
    pub fn finish(self, client_id: &str, client_secret: &str, cancel: &AtomicBool) -> Result<Tokens> {
        let code = crate::oauth::wait_code(&self.listener, &self.state, &KICK, cancel)?;
        token_request(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("redirect_uri", REDIRECT_URI),
            ("code_verifier", self.pkce.verifier.as_str()),
        ])
    }
}

fn refresh_tokens(client_id: &str, client_secret: &str, refresh_token: &str) -> Result<Tokens> {
    let body = form(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client_id),
        ("client_secret", client_secret),
    ]);
    let resp = http::request("POST", &format!("{AUTH}/token"), &[], Body::Form(body))?;
    match resp.status {
        200..=299 => resp.json(),
        400 | 401 => Err(NeedsLogin.into()),
        status => bail!(
            "{}",
            trf!("No se pudo renovar la sesión de Kick ({status}): {}", "Could not renew the Kick session ({status}): {}", oauth_error(&resp))
        ),
    }
}

/// Revoca el token (al desconectar). Los errores se ignoran: la sesión se borra igual.
pub fn revoke(token: &str, hint: &str) {
    let url = format!("{AUTH}/revoke?token={}&token_hint_type={hint}", encode(token));
    match http::request("POST", &url, &[], Body::None) {
        Ok(resp) if !resp.ok() => log::warn!("Kick no revocó el token ({}): {}", resp.status, oauth_error(&resp)),
        Err(e) => log::warn!("No se pudo revocar el token de Kick: {e:#}"),
        _ => {}
    }
}

/// Comprueba con Kick que el Client ID y el secreto son válidos, pidiendo un
/// token de aplicación (no se guarda ni se usa).
pub fn check_client(client_id: &str, client_secret: &str) -> Result<()> {
    let body = form(&[("grant_type", "client_credentials"), ("client_id", client_id), ("client_secret", client_secret)]);
    let resp = http::request("POST", &format!("{AUTH}/token"), &[], Body::Form(body))?;
    if resp.ok() {
        return Ok(());
    }
    match resp.status {
        400 | 401 | 403 => bail!(
            "{}",
            tr(
                "Kick rechazó el Client ID o el secreto. Cópialos de nuevo desde kick.com/settings/developer.",
                "Kick rejected the Client ID or secret. Copy them again from kick.com/settings/developer.",
            )
        ),
        status => bail!("{}", trf!("Kick respondió {status}: {}", "Kick answered {status}: {}", oauth_error(&resp))),
    }
}

// ---------- API ----------

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct User {
    pub user_id: u64,
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Category {
    pub id: u64,
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Stream {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub is_live: bool,
    #[serde(default)]
    pub viewer_count: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Channel {
    pub broadcaster_user_id: u64,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub stream_title: String,
    #[serde(default)]
    pub category: Option<Category>,
    #[serde(default)]
    pub stream: Option<Stream>,
}

impl Channel {
    /// Servidor RTMP que devuelve Kick, sólo si de verdad es uno (la
    /// documentación no aclara qué es `stream.url`).
    pub fn ingest_server(&self) -> Option<&str> {
        let url = self.stream.as_ref()?.url.trim();
        (url.starts_with("rtmp://") || url.starts_with("rtmps://")).then_some(url)
    }

    pub fn stream_key(&self) -> Option<&str> {
        Some(self.stream.as_ref()?.key.trim()).filter(|k| !k.is_empty())
    }
}

#[derive(Deserialize)]
struct Data<T> {
    data: Vec<T>,
}

/// Cliente compartido entre hilos. Renueva el token al recibir un 401.
pub struct Client {
    pub client_id: String,
    client_secret: String,
    oauth: TokenStore,
}

impl Client {
    pub fn new(client_id: String, client_secret: String, access: String, refresh: String) -> Self {
        Self { client_id, client_secret, oauth: TokenStore::new(access, refresh) }
    }

    pub fn set_on_refresh(&self, callback: impl Fn(String, String) + Send + Sync + 'static) {
        self.oauth.set_on_refresh(callback);
    }

    pub fn tokens(&self) -> (String, String) {
        self.oauth.tokens()
    }

    fn refresh(&self, generation: u64) -> Result<()> {
        self.oauth.refresh(generation, |refresh| {
            if refresh.is_empty() {
                return Err(NeedsLogin.into());
            }
            let tokens = refresh_tokens(&self.client_id, &self.client_secret, refresh)?;
            let refresh = Some(tokens.refresh_token).filter(|r| !r.is_empty());
            Ok((tokens.access_token, refresh))
        })
    }

    fn request(&self, method: &str, path: &str, body: Option<&serde_json::Value>) -> Result<Response> {
        let url = format!("{API}{path}");
        let send = |token: &str| {
            let auth = format!("Bearer {token}");
            http::request(method, &url, &[("Authorization", auth.as_str()), ("Accept", "application/json")], body.map_or(Body::None, Body::Json))
        };
        let (token, generation) = self.oauth.access_token();
        let resp = send(&token)?;
        if resp.status != 401 {
            return Ok(resp);
        }
        self.refresh(generation)?;
        let resp = send(&self.oauth.access_token().0)?;
        if resp.status == 401 {
            return Err(NeedsLogin.into());
        }
        Ok(resp)
    }

    fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self.request("GET", path, None)?;
        if resp.status == 403 {
            bail!(
                "{}",
                tr(
                    "Kick no concede este permiso a la sesión: vuelve a conectar la cuenta.",
                    "Kick doesn't grant this permission to the session: reconnect the account.",
                )
            );
        }
        if !resp.ok() {
            bail!("{}", trf!("Kick respondió {} en {path}: {}", "Kick answered {} on {path}: {}", resp.status, resp.error_message()));
        }
        resp.json()
    }

    /// El usuario de la sesión.
    pub fn user(&self) -> Result<User> {
        self.get::<Data<User>>("/users")?
            .data
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!(tr("Kick no devolvió el usuario", "Kick returned no user")))
    }

    /// El canal de la sesión, con su clave de emisión.
    pub fn channel(&self) -> Result<Channel> {
        self.get::<Data<Channel>>("/channels")?
            .data
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!(tr("Kick no devolvió el canal", "Kick returned no channel")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_channel_with_key() {
        let json = br#"{"data":[{"broadcaster_user_id":123,"slug":"canal","stream_title":"Hola",
            "category":{"id":15,"name":"Just Chatting","thumbnail":""},
            "stream":{"url":"rtmps://fa723fc1b171.global-contribute.live-video.net","key":"sk_us-west-2_abc","is_live":false,"viewer_count":0}}],"message":"OK"}"#;
        let channel = serde_json::from_slice::<Data<Channel>>(json).unwrap().data.remove(0);
        assert_eq!(channel.stream_key(), Some("sk_us-west-2_abc"));
        assert_eq!(channel.ingest_server(), Some("rtmps://fa723fc1b171.global-contribute.live-video.net"));
        assert_eq!(channel.category.as_ref().map(|c| c.id), Some(15));
    }

    #[test]
    fn ignores_non_rtmp_stream_url_and_empty_key() {
        let json = br#"{"broadcaster_user_id":1,"stream":{"url":"https://kick.com/canal","key":""}}"#;
        let channel: Channel = serde_json::from_slice(json).unwrap();
        assert_eq!(channel.ingest_server(), None);
        assert_eq!(channel.stream_key(), None);
        let bare: Channel = serde_json::from_slice(br#"{"broadcaster_user_id":1}"#).unwrap();
        assert_eq!((bare.ingest_server(), bare.stream_key()), (None, None));
    }

    #[test]
    fn authorization_url_has_pkce_and_fixed_redirect() {
        // El puerto fijo puede estar ocupado por otra prueba en paralelo: sólo se comprueba si se abre.
        if let Ok(auth) = Authorization::start("cliente") {
            assert!(auth.url.starts_with("https://id.kick.com/oauth/authorize?"));
            assert!(auth.url.contains("code_challenge_method=S256"));
            assert!(auth.url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A47913%2Fcallback"));
            assert!(auth.url.contains("streamkey%3Aread"));
        }
    }
}

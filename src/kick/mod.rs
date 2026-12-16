//! Integración con Kick: inicio de sesión (OAuth 2.1 con PKCE) y clave de
//! emisión, con la API pública oficial (<https://docs.kick.com>).
//!
//! El chat de Kick sólo se puede leer de forma oficial con webhooks, que
//! necesitan un servidor público: una app de escritorio no los recibe, así que
//! el chat de Kick todavía no está en el panel.

pub mod api;

use crate::config::KickClient;

/// Cliente OAuth con el que se inicia sesión. Kick pide el secreto también en
/// el flujo con PKCE.
#[derive(Clone, Debug, PartialEq)]
pub struct Credentials {
    pub id: String,
    pub secret: String,
}

fn setting(var: &str, built: Option<&str>) -> Option<String> {
    if cfg!(test) {
        return None;
    }
    std::env::var(var)
        .ok()
        .or_else(|| built.map(str::to_string))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// El cliente fijado al compilar (`BUTAKE_LIVE_KICK_CLIENT_ID` y
/// `BUTAKE_LIVE_KICK_CLIENT_SECRET`, en el entorno o en `.env.local`) o al ejecutar.
pub fn built_in() -> Option<Credentials> {
    Some(Credentials {
        id: setting("BUTAKE_LIVE_KICK_CLIENT_ID", option_env!("BUTAKE_LIVE_KICK_CLIENT_ID"))?,
        secret: setting("BUTAKE_LIVE_KICK_CLIENT_SECRET", option_env!("BUTAKE_LIVE_KICK_CLIENT_SECRET"))?,
    })
}

/// El cliente integrado o, si no hay, el pegado en Ajustes → Cuentas. ID y
/// secreto salen del mismo sitio.
pub fn credentials(saved: &KickClient) -> Option<Credentials> {
    built_in().or_else(|| {
        let value = |v: &str| Some(v.trim().to_string()).filter(|v| !v.is_empty());
        Some(Credentials { id: value(&saved.id)?, secret: value(&saved.secret)? })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_client_needs_id_and_secret() {
        let client = |id: &str, secret: &str| KickClient { id: id.into(), secret: secret.into() };
        assert_eq!(credentials(&client("id", "")), None);
        assert_eq!(credentials(&client("", "s")), None);
        assert_eq!(credentials(&client(" id ", " s ")), Some(Credentials { id: "id".into(), secret: "s".into() }));
    }
}

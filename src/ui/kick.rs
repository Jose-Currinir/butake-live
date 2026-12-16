//! Kick en la interfaz: la sesión (entidad `Kick`) y el bloque «Conectar con
//! Kick» de Ajustes. Al conectar, la clave de emisión del destino de Kick se
//! rellena sola y se vuelve a comprobar en cada arranque.

use super::accounts::{self, on_click};
use super::main_view::MainView;
use super::{AppIcon, lucide, palette};
use crate::config::{Destination, KickAccount, Platform};
use crate::i18n::tr;
use crate::kick::{self, api};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Petición a Kick en su propio hilo, que espera su resultado.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> anyhow::Result<T> {
    accounts::blocking_named("kick-api", f).await
}

#[derive(Clone, Debug, PartialEq)]
pub enum Login {
    Idle,
    /// Esperando a que el usuario autorice en el navegador.
    Waiting { url: String },
    /// Autorizado: leyendo el canal y la clave de emisión.
    Finishing,
    Failed(String),
}

/// Usuario y canal de la sesión.
#[derive(Clone, Debug, PartialEq)]
pub struct KickUser {
    pub user_id: u64,
    pub name: String,
    pub slug: String,
}

pub struct Kick {
    main: WeakEntity<MainView>,
    window: Option<AnyWindowHandle>,
    client: Option<Arc<api::Client>>,
    pub user: Option<KickUser>,
    /// Cambia al conectar o desconectar: descarta lo que llegue de sesiones anteriores.
    session: u64,
    pub login: Login,
    login_attempt: u64,
    cancel: Option<Arc<AtomicBool>>,
    pub expired: bool,
}

impl Kick {
    pub fn new(main: WeakEntity<MainView>) -> Self {
        Self {
            main,
            window: None,
            client: None,
            user: None,
            session: 0,
            login: Login::Idle,
            login_attempt: 0,
            cancel: None,
            expired: false,
        }
    }

    /// Cliente OAuth con el que se inicia sesión: el integrado o el de Ajustes → Cuentas.
    pub fn credentials(&self, cx: &App) -> Option<kick::Credentials> {
        kick::credentials(&self.main.upgrade()?.read(cx).config.kick_client)
    }

    /// Cliente de la API de la sesión abierta (para comprobarla desde Ajustes).
    pub fn api_client(&self) -> Option<Arc<api::Client>> {
        self.client.clone()
    }

    /// Al abrir la ventana: retoma la sesión guardada, si la hay.
    pub fn start(&mut self, account: Option<KickAccount>, window: AnyWindowHandle, cx: &mut Context<Self>) {
        self.window = Some(window);
        let Some(account) = account else { return };
        let user = KickUser { user_id: account.user_id, name: account.name, slug: account.slug };
        let Some(credentials) = self.credentials(cx) else {
            // Sin cliente no se puede usar la sesión guardada: se ofrece volver a conectar.
            self.user = Some(user);
            self.expired = true;
            cx.notify();
            return;
        };
        let client = Arc::new(api::Client::new(credentials.id, credentials.secret, account.access_token, account.refresh_token));
        self.begin_session(client, user, cx);
        self.refresh_key(cx);
    }

    fn begin_session(&mut self, client: Arc<api::Client>, user: KickUser, cx: &mut Context<Self>) {
        self.session += 1;
        let session = self.session;
        client.set_on_refresh(accounts::store_refreshes(cx, move |this| this.session == session, Self::store_tokens));
        self.client = Some(client);
        self.user = Some(user);
        self.expired = false;
        cx.notify();
    }

    /// Al arrancar se comprueba que la clave de emisión sigue siendo la misma.
    fn refresh_key(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else { return };
        let (call, session) = (blocking(move || client.channel()), self.session);
        accounts::spawn_guarded(cx, call, move |this| this.session == session, |this, result, cx| match result {
            Ok(channel) => {
                this.sync_tokens(cx);
                this.update_main(cx, |m| apply_channel(m, &channel, false));
            }
            Err(e) => this.api_error(e, cx),
        });
    }

    // ----- inicio de sesión -----

    pub fn begin_login(&mut self, cx: &mut Context<Self>) {
        let Some(kick::Credentials { id: client_id, secret: client_secret }) = self.credentials(cx) else {
            self.login = Login::Failed(
                tr("Falta el cliente de Kick: pégalo en Ajustes → Cuentas y seguridad.", "Kick client missing: paste it in Settings → Accounts & security.").into(),
            );
            cx.notify();
            return;
        };
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        let auth = match api::Authorization::start(&client_id) {
            Ok(auth) => auth,
            Err(e) => {
                self.login = Login::Failed(format!("{e:#}"));
                cx.notify();
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.login_attempt += 1;
        let attempt = self.login_attempt;
        self.login = Login::Waiting { url: auth.url.clone() };
        cx.open_url(&auth.url);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (id, secret, flag) = (client_id.clone(), client_secret.clone(), cancel.clone());
            let tokens = match blocking(move || auth.finish(&id, &secret, &flag)).await {
                Ok(tokens) => tokens,
                Err(e) => {
                    this.update(cx, |this, cx| {
                        if this.login_attempt == attempt {
                            this.login = Login::Failed(format!("{e:#}"));
                            cx.notify();
                        }
                    })
                    .ok();
                    return;
                }
            };
            let still_active = this
                .update(cx, |this, cx| {
                    let active = this.login_attempt == attempt;
                    if active {
                        this.login = Login::Finishing;
                        cx.notify();
                    }
                    active
                })
                .unwrap_or(false);
            if !still_active {
                return;
            }
            let client = Arc::new(api::Client::new(client_id, client_secret, tokens.access_token, tokens.refresh_token));
            let c = client.clone();
            let result = blocking(move || Ok((c.user()?, c.channel()?))).await;
            this.update(cx, |this, cx| {
                if this.login_attempt != attempt {
                    return;
                }
                match result {
                    Ok((user, channel)) => this.finish_login(client, user, channel, cx),
                    Err(e) => {
                        // Los tokens recién emitidos no se usarán: se revocan.
                        let (access, refresh) = client.tokens();
                        revoke_in_background(access, refresh);
                        this.login = Login::Failed(format!("{e:#}"));
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn cancel_login(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.login_attempt += 1;
        self.login = Login::Idle;
        cx.notify();
    }

    fn finish_login(&mut self, client: Arc<api::Client>, user: api::User, channel: api::Channel, cx: &mut Context<Self>) {
        let (access_token, refresh_token) = client.tokens();
        let account = KickAccount {
            user_id: user.user_id,
            name: user.name.clone(),
            slug: channel.slug.clone(),
            access_token,
            refresh_token,
        };
        self.login = Login::Idle;
        self.cancel = None;
        let key_ok = channel.stream_key().is_some();
        self.update_main(cx, |m| {
            m.config.kick = Some(account);
            apply_channel(m, &channel, true);
            true
        });
        let name = user.name.clone();
        self.begin_session(client, KickUser { user_id: user.user_id, name: user.name, slug: channel.slug }, cx);
        let notification = if key_ok {
            Notification::success(trf!(
                "Conectado como {name}. La clave de emisión de Kick ya está configurada.",
                "Connected as {name}. The Kick stream key is set up."
            ))
        } else {
            Notification::warning(trf!(
                "Conectado como {name}, pero Kick no devolvió la clave de emisión: pégala a mano.",
                "Connected as {name}, but Kick returned no stream key: paste it manually."
            ))
        };
        self.toast(notification.title("Kick"), cx);
    }

    /// Cierra la sesión y revoca sus tokens. La clave se queda en el destino:
    /// se puede seguir emitiendo.
    pub fn logout(&mut self, cx: &mut Context<Self>) {
        self.session += 1;
        self.login_attempt += 1;
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.login = Login::Idle;
        if let Some(client) = self.client.take() {
            let (access, refresh) = client.tokens();
            revoke_in_background(access, refresh);
        }
        self.user = None;
        self.expired = false;
        self.update_main(cx, |m| m.config.kick.take().is_some());
        cx.notify();
    }

    // ----- utilidades -----

    fn sync_tokens(&self, cx: &mut App) {
        let Some(client) = &self.client else { return };
        let (access, refresh) = client.tokens();
        self.store_tokens(cx, access, refresh);
    }

    fn store_tokens(&self, cx: &mut App, access: String, refresh: String) {
        self.update_main(cx, |m| m.config.kick.as_mut().is_some_and(|acc| acc.store_tokens(access, refresh)));
    }

    fn api_error(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.sync_tokens(cx);
        if api::needs_login(&error) {
            if !self.expired {
                self.expired = true;
                self.toast(Notification::warning(api::NeedsLogin.to_string()).title("Kick"), cx);
            }
        } else {
            log::warn!("Kick: {error:#}");
        }
        cx.notify();
    }

    fn toast(&self, notification: Notification, cx: &mut App) {
        let Some(window) = self.window else { return };
        if window.update(cx, |_, window, cx| window.push_notification(notification, cx)).is_err() {
            log::warn!("No se pudo mostrar el aviso de Kick");
        }
    }

    fn update_main(&self, cx: &mut App, f: impl FnOnce(&mut MainView) -> bool) {
        if let Some(main) = self.main.upgrade() {
            main.update(cx, |m, cx| {
                if f(m) {
                    m.settings_changed(cx);
                }
            });
        }
    }
}

/// Revoca los tokens en un hilo aparte: revocar el refresh token anula la sesión.
fn revoke_in_background(access: String, refresh: String) {
    ::platform::process::spawn_detached("kick-revoke", move || {
        if !refresh.is_empty() {
            api::revoke(&refresh, "refresh_token");
        }
        if !access.is_empty() {
            api::revoke(&access, "access_token");
        }
    });
}

/// Pone la clave (y el servidor, si Kick lo da) en el destino principal de
/// Kick, creándolo si no existe. `enable` lo activa (al conectar la cuenta).
/// Devuelve si cambió algo.
fn apply_channel(m: &mut MainView, channel: &api::Channel, enable: bool) -> bool {
    let Some(key) = channel.stream_key() else { return false };
    let primary = m.config.primary_destination(Platform::Kick).map(|d| d.id);
    let ix = match m.config.destinations.iter().position(|d| Some(d.id) == primary) {
        Some(ix) => ix,
        None => {
            m.config.destinations.push(Destination::new(Platform::Kick));
            m.config.destinations.len() - 1
        }
    };
    let dest = &mut m.config.destinations[ix];
    let server = channel.ingest_server().map(str::to_string).unwrap_or_else(|| {
        if dest.server.trim().is_empty() { Platform::Kick.default_server().to_string() } else { dest.server.clone() }
    });
    let changed = dest.key != key || dest.server != server || (enable && !dest.enabled);
    dest.key = key.to_string();
    dest.server = server;
    if enable {
        dest.enabled = true;
    }
    changed
}

// =====================================================================
// Ajustes → Cuentas: bloque «Conectar con Kick»
// =====================================================================

pub fn settings_block(kick: &Entity<Kick>, cx: &App) -> AnyElement {
    let k = kick.read(cx);
    let muted = cx.theme().muted_foreground;
    if k.credentials(cx).is_none() {
        return h_flex()
            .gap_3()
            .child(
                Button::new("kick-developer")
                    .outline()
                    .small()
                    .icon(lucide("external-link"))
                    .label(tr("Abrir Kick Developer", "Open Kick Developer"))
                    .on_click(|_, _, cx| cx.open_url("https://kick.com/settings/developer")),
            )
            .child(div().flex_1().min_w_0().text_xs().text_color(muted).child(trf!(
                "Crea una app en kick.com/settings/developer con la URL de redirección {} y pega arriba su Client ID y su secreto.",
                "Create an app at kick.com/settings/developer with redirect URL {} and paste its Client ID and secret above.",
                api::REDIRECT_URI
            )))
            .into_any_element();
    }
    let relogging = k.expired && k.login != Login::Idle;
    if let Some(user) = k.user.as_ref().filter(|_| !relogging) {
        let (color, title, detail) = if k.expired {
            (
                palette::warn(),
                trf!("La sesión de {} ha caducado", "{}'s session has expired", user.name),
                tr("Vuelve a conectar para que la clave de emisión se mantenga al día.", "Reconnect to keep the stream key up to date.").to_string(),
            )
        } else {
            let channel = if user.slug.is_empty() { String::new() } else { format!("kick.com/{} · ", user.slug) };
            (
                palette::ok(),
                trf!("Conectado como {}", "Connected as {}", user.name),
                format!("{channel}{}", tr("La clave de emisión se obtiene de tu cuenta.", "The stream key comes from your account.")),
            )
        };
        return accounts::account_row(color, title, detail, cx)
            .when(k.expired, |el| {
                el.child(Button::new("kick-relogin").primary().small().label(tr("Volver a conectar", "Reconnect")).on_click(on_click(kick, Kick::begin_login)))
            })
            .child(Button::new("kick-logout").ghost().small().label(tr("Desconectar", "Disconnect")).on_click(on_click(kick, Kick::logout)))
            .into_any_element();
    }
    match &k.login {
        Login::Idle | Login::Failed(_) => accounts::connect_prompt(
            Button::new("kick-login")
                .primary()
                .small()
                .icon(AppIcon::LogIn.icon())
                .label(tr("Conectar con Kick", "Connect to Kick"))
                .on_click(on_click(kick, Kick::begin_login)),
            div().flex_1().text_xs().text_color(muted).child(tr(
                "Configura la clave de emisión de Kick sola. O pégala a mano en Ajustes → Emisión.",
                "Sets up the Kick stream key for you. Or paste it manually in Settings → Stream.",
            )),
            match &k.login {
                Login::Failed(error) => Some(error.clone()),
                _ => None,
            },
        ),
        Login::Waiting { url } => {
            let url = url.clone();
            accounts::waiting_box(tr("Autoriza Butake Live con tu cuenta de Kick en el navegador.", "Authorize Butake Live with your Kick account in the browser."), cx)
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("kick-open").outline().small().icon(lucide("external-link")).label(tr("Abrir de nuevo", "Open again")).on_click(
                                move |_, _, cx| cx.open_url(&url),
                            ),
                        )
                        .child(div().flex_1())
                        .child(Button::new("kick-cancel").ghost().small().label(tr("Cancelar", "Cancel")).on_click(on_click(kick, Kick::cancel_login))),
                )
                .into_any_element()
        }
        Login::Finishing => accounts::finishing_box(cx).into_any_element(),
    }
}

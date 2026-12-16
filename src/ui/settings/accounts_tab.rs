//! Ajustes → Cuentas y seguridad: credenciales de Twitch y YouTube (configurar,
//! comprobar que funcionan y darlas de baja) y el almacén cifrado de secretos.

use super::*;
use crate::config::{KickClient, TwitchClient};

/// Lo que se puede comprobar desde esta sección.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Check {
    TwitchClient,
    YouTubeClient,
    TwitchAccount,
    YouTubeAccount,
    KickClient,
    KickAccount,
}

/// Resultado de la última comprobación.
#[derive(Clone, Debug)]
pub(super) enum CheckState {
    Running,
    Passed(SharedString),
    Failed(SharedString),
}

impl SettingsView {
    /// Crea el campo del Client ID de Twitch y lo enlaza con la configuración.
    pub(super) fn twitch_client_input(
        saved: &TwitchClient,
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let state = cx.new(|cx| InputState::new(window, cx).default_value(saved.id.clone()).placeholder("Client ID (dev.twitch.tv)"));
        subs.push(cx.subscribe(&state, |this: &mut Self, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                let value = state.read(cx).value().trim().to_string();
                this.checks.remove(&Check::TwitchClient);
                this.main.update(cx, |m, cx| {
                    if m.config.twitch_client.id != value {
                        m.config.twitch_client.id = value;
                        m.settings_changed(cx);
                    }
                });
            }
        }));
        state
    }

    /// Crea los campos del cliente de Kick (Client ID y secreto) y los enlaza con la configuración.
    pub(super) fn kick_client_inputs(
        saved: &KickClient,
        subs: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Entity<InputState>; 2] {
        let set_id: fn(&mut KickClient, String) = |c, v| c.id = v;
        let set_secret: fn(&mut KickClient, String) = |c, v| c.secret = v;
        [
            (saved.id.clone(), "Client ID (kick.com/settings/developer)", false, set_id),
            (saved.secret.clone(), tr("Secreto del cliente", "Client secret"), true, set_secret),
        ]
        .map(|(value, placeholder, masked, set)| {
            let state = cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(placeholder).masked(masked));
            subs.push(cx.subscribe(&state, move |this: &mut Self, state, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let value = state.read(cx).value().trim().to_string();
                    this.checks.remove(&Check::KickClient);
                    this.main.update(cx, |m, cx| {
                        set(&mut m.config.kick_client, value);
                        m.settings_changed(cx);
                    });
                }
            }));
            state
        })
    }

    /// Lanza una comprobación en segundo plano y anota su resultado.
    fn run_check(&mut self, check: Check, cx: &mut Context<Self>) {
        if matches!(self.checks.get(&check), Some(CheckState::Running)) {
            return;
        }
        let (twitch_client, youtube_client, kick_client, twitch, youtube, kick) = {
            let m = self.main.read(cx);
            (
                m.config.twitch_client.clone(),
                m.config.youtube_client.clone(),
                m.config.kick_client.clone(),
                m.twitch.clone(),
                m.youtube.clone(),
                m.kick.clone(),
            )
        };
        let job: Box<dyn FnOnce() -> anyhow::Result<String> + Send> = match check {
            Check::TwitchClient => {
                let Some(id) = crate::twitch::client_id(&twitch_client) else {
                    return self.fail(check, tr("Pega antes el Client ID.", "Paste the Client ID first."), cx);
                };
                Box::new(move || {
                    crate::twitch::api::check_client(&id)?;
                    Ok(tr("Twitch acepta este Client ID.", "Twitch accepts this Client ID.").to_string())
                })
            }
            Check::YouTubeClient => {
                let Some(creds) = crate::youtube::credentials(&youtube_client) else {
                    return self.fail(check, tr("Pega antes el Client ID.", "Paste the Client ID first."), cx);
                };
                Box::new(move || {
                    crate::youtube::api::check_client(&creds.id, creds.secret.as_deref())?;
                    Ok(tr("Google acepta este cliente OAuth.", "Google accepts this OAuth client.").to_string())
                })
            }
            Check::TwitchAccount => {
                let Some(client) = twitch.read(cx).api_client() else {
                    return self.fail(check, tr("No hay ninguna sesión de Twitch abierta.", "No Twitch session is open."), cx);
                };
                Box::new(move || {
                    let scopes = client.validate()?;
                    let missing = crate::twitch::api::missing_scopes(&scopes);
                    let user = client.user()?;
                    Ok(if missing.is_empty() {
                        trf!(
                            "Sesión válida: {} con todos los permisos.",
                            "Valid session: {} with every permission.",
                            user.display_name
                        )
                    } else {
                        trf!(
                            "Sesión válida ({}), pero faltan permisos: {}. Vuelve a conectar para concederlos.",
                            "Valid session ({}), but permissions are missing: {}. Reconnect to grant them.",
                            user.display_name,
                            missing.join(", ")
                        )
                    })
                })
            }
            Check::KickClient => {
                let Some(creds) = crate::kick::credentials(&kick_client) else {
                    return self.fail(check, tr("Pega antes el Client ID y el secreto.", "Paste the Client ID and secret first."), cx);
                };
                Box::new(move || {
                    crate::kick::api::check_client(&creds.id, &creds.secret)?;
                    Ok(tr("Kick acepta este Client ID y su secreto.", "Kick accepts this Client ID and its secret.").to_string())
                })
            }
            Check::KickAccount => {
                let Some(client) = kick.read(cx).api_client() else {
                    return self.fail(check, tr("No hay ninguna sesión de Kick abierta.", "No Kick session is open."), cx);
                };
                Box::new(move || {
                    let user = client.user()?;
                    let channel = client.channel()?;
                    Ok(if channel.stream_key().is_some() {
                        trf!("Sesión válida: {}, con acceso a la clave de emisión.", "Valid session: {}, with access to the stream key.", user.name)
                    } else {
                        trf!(
                            "Sesión válida ({}), pero Kick no devuelve la clave de emisión: vuelve a conectar.",
                            "Valid session ({}), but Kick returns no stream key: reconnect.",
                            user.name
                        )
                    })
                })
            }
            Check::YouTubeAccount => {
                let Some(client) = youtube.read(cx).api_client() else {
                    return self.fail(check, tr("No hay ninguna sesión de YouTube abierta.", "No YouTube session is open."), cx);
                };
                Box::new(move || {
                    let channel = client.channel()?;
                    Ok(trf!("Sesión válida: canal «{}».", "Valid session: channel “{}”.", channel.title))
                })
            }
        };
        self.checks.insert(check, CheckState::Running);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = crate::ui::accounts::blocking_named("credentials-check", job).await;
            this.update(cx, |this, cx| {
                let state = match result {
                    Ok(message) => CheckState::Passed(message.into()),
                    Err(e) => CheckState::Failed(format!("{e:#}").into()),
                };
                log::info!("Comprobación {check:?}: {state:?}");
                this.checks.insert(check, state);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn fail(&mut self, check: Check, message: &'static str, cx: &mut Context<Self>) {
        self.checks.insert(check, CheckState::Failed(message.into()));
        cx.notify();
    }

    /// Quita el Client ID de Twitch guardado (y cierra la sesión que dependía de él).
    fn remove_twitch_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let twitch = self.main.read(cx).twitch.clone();
        if twitch.read(cx).user.is_some() {
            twitch.update(cx, |t, cx| t.logout(cx));
        }
        self.twitch_client.update(cx, |s, cx| s.set_value("", window, cx));
        self.main.update(cx, |m, cx| {
            m.config.twitch_client = TwitchClient::default();
            m.settings_changed(cx);
        });
        self.checks.remove(&Check::TwitchClient);
        self.checks.remove(&Check::TwitchAccount);
        cx.notify();
    }

    /// Quita el cliente OAuth de Google guardado (y cierra la sesión de YouTube).
    fn remove_youtube_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let youtube = self.main.read(cx).youtube.clone();
        if youtube.read(cx).channel.is_some() {
            youtube.update(cx, |y, cx| y.logout(cx));
        }
        for input in &self.youtube_client {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.main.update(cx, |m, cx| {
            m.config.youtube_client = YouTubeClient::default();
            m.settings_changed(cx);
        });
        self.checks.remove(&Check::YouTubeClient);
        self.checks.remove(&Check::YouTubeAccount);
        cx.notify();
    }

    /// Quita el cliente de Kick guardado (y cierra la sesión de Kick).
    fn remove_kick_client(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kick = self.main.read(cx).kick.clone();
        if kick.read(cx).user.is_some() {
            kick.update(cx, |k, cx| k.logout(cx));
        }
        for input in &self.kick_client {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.main.update(cx, |m, cx| {
            m.config.kick_client = KickClient::default();
            m.settings_changed(cx);
        });
        self.checks.remove(&Check::KickClient);
        self.checks.remove(&Check::KickAccount);
        cx.notify();
    }

    /// Cierra y revoca las sesiones, borra los clientes OAuth y las claves de
    /// emisión: no queda ningún secreto en el equipo.
    fn wipe_credentials(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_wipe = false;
        self.remove_twitch_client(window, cx);
        self.remove_youtube_client(window, cx);
        self.remove_kick_client(window, cx);
        self.main.update(cx, |m, cx| {
            // Por si la sesión estaba caducada (sin cliente que revocar) o
            // venía del cliente integrado.
            m.config.twitch = None;
            m.config.youtube = None;
            m.config.kick = None;
            for dest in &mut m.config.destinations {
                dest.key.clear();
            }
            m.settings_changed(cx);
        });
        for dest in &self.dests {
            dest.key.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.checks.clear();
        log::info!("Credenciales borradas desde Ajustes");
        cx.notify();
    }

    pub(super) fn accounts_tab(&self, cx: &mut Context<Self>) -> Div {
        let main = self.main.clone();
        let m = main.read(cx);
        let twitch = m.twitch.clone();
        let youtube = m.youtube.clone();
        let twitch_built_in = crate::twitch::built_in().is_some();
        let youtube_built_in = crate::youtube::built_in().is_some();
        let has_twitch_client = !m.config.twitch_client.id.trim().is_empty();
        let has_youtube_client = !m.config.youtube_client.id.trim().is_empty();
        let twitch_connected = twitch.read(cx).user.is_some();
        let youtube_connected = youtube.read(cx).channel.is_some();
        let kick = m.kick.clone();
        let kick_built_in = crate::kick::built_in().is_some();
        let has_kick_client = !m.config.kick_client.id.trim().is_empty() || !m.config.kick_client.secret.trim().is_empty();
        let kick_connected = kick.read(cx).user.is_some();
        let stored = crate::secrets::count_in(&m.config);
        let vault = crate::secrets::path_for(&Config::path());
        let app: &App = cx;

        // ----- Twitch -----
        let twitch_client_row = if twitch_built_in {
            row(
                "Client ID",
                Some(tr("Integrado en esta compilación (BUTAKE_LIVE_TWITCH_CLIENT_ID).", "Built into this build (BUTAKE_LIVE_TWITCH_CLIENT_ID).")),
                self.check_button(Check::TwitchClient, "check-twitch-client", cx),
                app,
            )
        } else {
            row_stacked(
                "Client ID",
                Some(tr(
                    "De una aplicación de dev.twitch.tv/console de tipo «Público», con la URL de redirección http://localhost.",
                    "From a dev.twitch.tv/console application of type “Public”, with redirect URL http://localhost.",
                )),
                h_flex()
                    .gap_2()
                    .child(div().flex_1().debug_selector(|| "twitch-client-id".into()).child(Input::new(&self.twitch_client).small()))
                    .child(self.check_button(Check::TwitchClient, "check-twitch-client", cx))
                    .child(
                        Button::new("remove-twitch-client")
                            .ghost()
                            .small()
                            .label(tr("Quitar", "Remove"))
                            .tooltip(tr("Quitar el Client ID (cierra la sesión de Twitch)", "Remove the Client ID (signs out of Twitch)"))
                            .disabled(!has_twitch_client)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.remove_twitch_client(window, cx))),
                    ),
                app,
            )
        };
        let twitch_account = v_flex()
            .gap_2()
            .px_4()
            .py_3()
            .child(row_label(tr("Cuenta", "Account"), None, app))
            .child(super::super::twitch::settings_block(&twitch, &main, app))
            .when(twitch_connected, |el| {
                el.child(h_flex().gap_2().child(self.check_button(Check::TwitchAccount, "check-twitch-account", cx)))
            })
            .into_any_element();
        let twitch_group = v_flex()
            .gap_2()
            .child(group("Twitch", [twitch_client_row, twitch_account], app))
            .children(self.check_line(Check::TwitchClient, app))
            .children(self.check_line(Check::TwitchAccount, app));

        // ----- YouTube -----
        let [client_id, secret] = &self.youtube_client;
        let youtube_client_row = if youtube_built_in {
            row(
                tr("Cliente OAuth", "OAuth client"),
                Some(tr("Integrado en esta compilación.", "Built into this build.")),
                self.check_button(Check::YouTubeClient, "check-youtube-client", cx),
                app,
            )
        } else {
            row_stacked(
                tr("Cliente OAuth de Google", "Google OAuth client"),
                Some(tr(
                    "Google Cloud → Credenciales → ID de cliente OAuth de tipo «App de escritorio», con la YouTube Data API v3 activada.",
                    "Google Cloud → Credentials → OAuth client ID of type “Desktop app”, with the YouTube Data API v3 enabled.",
                )),
                v_flex()
                    .gap_2()
                    .child(Input::new(client_id).small())
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(secret).small().mask_toggle()))
                            .child(self.check_button(Check::YouTubeClient, "check-youtube-client", cx))
                            .child(
                                Button::new("remove-youtube-client")
                                    .ghost()
                                    .small()
                                    .label(tr("Quitar", "Remove"))
                                    .tooltip(tr("Quitar el cliente (cierra la sesión de YouTube)", "Remove the client (signs out of YouTube)"))
                                    .disabled(!has_youtube_client)
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.remove_youtube_client(window, cx))),
                            ),
                    ),
                app,
            )
        };
        let youtube_account = v_flex()
            .gap_2()
            .px_4()
            .py_3()
            .child(row_label(tr("Cuenta", "Account"), None, app))
            .child(super::super::youtube::settings_block(&youtube, &main, app))
            .when(youtube_connected, |el| {
                el.child(h_flex().gap_2().child(self.check_button(Check::YouTubeAccount, "check-youtube-account", cx)))
            })
            .into_any_element();
        let youtube_group = v_flex()
            .gap_2()
            .child(group("YouTube", [youtube_client_row, youtube_account], app))
            .children(self.check_line(Check::YouTubeClient, app))
            .children(self.check_line(Check::YouTubeAccount, app));

        // ----- Kick -----
        let [kick_id, kick_secret] = &self.kick_client;
        let kick_client_row = if kick_built_in {
            row(
                tr("Cliente OAuth", "OAuth client"),
                Some(tr("Integrado en esta compilación.", "Built into this build.")),
                self.check_button(Check::KickClient, "check-kick-client", cx),
                app,
            )
        } else {
            row_stacked(
                tr("Cliente OAuth de Kick", "Kick OAuth client"),
                Some(tr(
                    "kick.com/settings/developer → Create App, con la URL de redirección http://127.0.0.1:47913/callback.",
                    "kick.com/settings/developer → Create App, with redirect URL http://127.0.0.1:47913/callback.",
                )),
                v_flex()
                    .gap_2()
                    .child(Input::new(kick_id).small())
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(kick_secret).small().mask_toggle()))
                            .child(self.check_button(Check::KickClient, "check-kick-client", cx))
                            .child(
                                Button::new("remove-kick-client")
                                    .ghost()
                                    .small()
                                    .label(tr("Quitar", "Remove"))
                                    .tooltip(tr("Quitar el cliente (cierra la sesión de Kick)", "Remove the client (signs out of Kick)"))
                                    .disabled(!has_kick_client)
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.remove_kick_client(window, cx))),
                            ),
                    ),
                app,
            )
        };
        let kick_account = v_flex()
            .gap_2()
            .px_4()
            .py_3()
            .child(row_label(tr("Cuenta", "Account"), None, app))
            .child(super::super::kick::settings_block(&kick, app))
            .when(kick_connected, |el| {
                el.child(h_flex().gap_2().child(self.check_button(Check::KickAccount, "check-kick-account", cx)))
            })
            .into_any_element();
        let kick_group = v_flex()
            .gap_2()
            .child(group("Kick", [kick_client_row, kick_account], app))
            .children(self.check_line(Check::KickClient, app))
            .children(self.check_line(Check::KickAccount, app));

        // ----- Almacenamiento -----
        let open_dir = {
            let dir = vault.parent().map(std::path::Path::to_path_buf);
            Button::new("open-vault-dir")
                .ghost()
                .small()
                .icon(IconName::FolderOpen)
                .tooltip(if cfg!(windows) { tr("Abrir en el Explorador de archivos", "Open in File Explorer") } else { tr("Abrir en Finder", "Open in Finder") })
                .on_click(move |_, _, cx| {
                    if let Some(dir) = &dir {
                        cx.open_with_system(dir);
                    }
                })
        };
        let storage = row(
            tr("Cifrado", "Encryption"),
            Some(tr(
                "Claves de emisión, tokens y secretos se guardan cifrados, atados a tu usuario en este equipo. config.json no contiene ninguno.",
                "Stream keys, tokens and secrets are stored encrypted, bound to your user on this computer. config.json holds none of them.",
            )),
            h_flex()
                .gap_2()
                .child(tag(::platform::vault::backend(), palette::ok()))
                .child(open_dir),
            app,
        );
        let wipe_label = if self.confirm_wipe {
            tr("Pulsa otra vez para borrarlo todo", "Click again to erase everything")
        } else {
            tr("Borrar todas las credenciales", "Erase all credentials")
        };
        let wipe = row(
            trf!("{stored} secretos guardados", "{stored} secrets stored"),
            Some(tr(
                "Cierra y revoca las sesiones de Twitch, YouTube y Kick, quita los clientes OAuth y borra todas las claves de emisión.",
                "Signs out of and revokes the Twitch, YouTube and Kick sessions, removes the OAuth clients and erases every stream key.",
            )),
            Button::new("wipe-credentials")
                .small()
                .map(|b| if self.confirm_wipe { b.danger() } else { b.outline() })
                .label(wipe_label)
                .disabled(stored == 0 && !twitch_connected && !youtube_connected && !kick_connected)
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    if this.confirm_wipe {
                        this.wipe_credentials(window, cx);
                    } else {
                        this.confirm_wipe = true;
                        cx.notify();
                    }
                })),
            app,
        );

        v_flex()
            .gap_6()
            .child(twitch_group)
            .child(youtube_group)
            .child(kick_group)
            .child(
                v_flex()
                    .gap_2()
                    .child(group(tr("Almacenamiento seguro", "Secure storage"), [storage, wipe], app))
                    .child(footnote(vault.display().to_string(), app)),
            )
    }

    /// Botón «Probar» de una comprobación (gira mientras corre).
    fn check_button(&self, check: Check, id: &'static str, cx: &Context<Self>) -> Button {
        let running = matches!(self.checks.get(&check), Some(CheckState::Running));
        let label = match check {
            Check::TwitchAccount | Check::YouTubeAccount | Check::KickAccount => tr("Verificar sesión", "Verify session"),
            _ => tr("Probar", "Test"),
        };
        Button::new(id)
            .outline()
            .small()
            .label(label)
            .loading(running)
            .disabled(running)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.run_check(check, cx)))
    }

    /// Resultado de la última comprobación, bajo su grupo.
    fn check_line(&self, check: Check, cx: &App) -> Option<Div> {
        let (color, text) = match self.checks.get(&check)? {
            CheckState::Running => (cx.theme().muted_foreground, SharedString::from(tr("Comprobando…", "Checking…"))),
            CheckState::Passed(text) => (palette::ok(), text.clone()),
            CheckState::Failed(text) => (palette::live(), text.clone()),
        };
        Some(
            h_flex()
                .px_1()
                .gap_2()
                .items_start()
                .child(div().mt(px(5.)).flex_none().size(px(6.)).rounded_full().bg(color))
                .child(div().text_xs().text_color(color).child(text)),
        )
    }
}

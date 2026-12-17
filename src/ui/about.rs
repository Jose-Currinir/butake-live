//! Ventana «Acerca de Butake Live»: versión, copyright, licencia y enlaces.
//!
//! Son los avisos legales que pide la GPL-3.0 a una app con interfaz (sección 0,
//! «Appropriate Legal Notices»): el copyright, que no hay garantía, que se puede
//! redistribuir con esa licencia y cómo leerla. Aquí va también la atribución que
//! exigen los términos adicionales de `NOTICE.md` a quien parta de Butake Live.

use crate::i18n::tr;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// Código fuente de este fork (GPL-3.0 §6): `BUTAKE_LIVE_REPO` al compilar.
const REPO: &str = match option_env!("BUTAKE_LIVE_REPO") {
    Some(repo) => repo,
    None => "Jose-Currinir/butake-live",
};
const UPSTREAM: &str = "https://github.com/midudev/midulive";

pub fn open(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    window.open_dialog(cx, |dialog, _, cx| dialog.w(px(460.)).child(body(cx)));
}

fn body(cx: &App) -> Div {
    let theme = cx.theme();
    let link = |id: &'static str, label: &'static str, url: String| {
        Button::new(id).xsmall().ghost().icon(IconName::ExternalLink).label(label).on_click(move |_, _, cx| cx.open_url(&url))
    };
    v_flex()
        .gap_3()
        .items_center()
        .text_center()
        .pb_2()
        .child(
            v_flex()
                .items_center()
                .child(div().text_lg().font_semibold().child("Butake Live"))
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(trf!("Versión {}", "Version {}", env!("CARGO_PKG_VERSION"))),
                ),
        )
        // Atribución obligatoria (NOTICE.md, término 1).
        .child(div().text_sm().child(format!("Based on Midulive by midudev ({UPSTREAM})")))
        .child(div().text_sm().child("Copyright © 2026 Miguel Ángel Durán (midudev)"))
        .child(div().text_xs().text_color(theme.muted_foreground).child(tr(
            "Software libre: puedes redistribuirlo y modificarlo según la GNU General Public License versión 3, \
             con los términos adicionales de atribución y marca de NOTICE.md. Se ofrece SIN NINGUNA GARANTÍA.",
            "Free software: you can redistribute and modify it under the GNU General Public License version 3, \
             with the additional attribution and trademark terms in NOTICE.md. It comes with ABSOLUTELY NO WARRANTY.",
        )))
        .child(
            h_flex()
                .gap_1()
                .flex_wrap()
                .justify_center()
                .child(link("about-source", tr("Código fuente", "Source code"), format!("https://github.com/{REPO}")))
                .child(link("about-license", tr("Licencia", "License"), format!("https://github.com/{REPO}/blob/main/LICENSE")))
                .child(link("about-notice", tr("Términos adicionales", "Additional terms"), format!("https://github.com/{REPO}/blob/main/NOTICE.md")))
                .child(link(
                    "about-third-party",
                    tr("Licencias de terceros", "Third-party licenses"),
                    format!("https://github.com/{REPO}/blob/main/THIRD_PARTY_LICENSES.md"),
                )),
        )
        // Para adjuntar el registro a un informe de error (en Windows está en una carpeta oculta).
        .when_some(crate::logging::path(), |el, log| {
            let log = log.to_path_buf();
            el.child(
                Button::new("about-logs")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Folder)
                    .label(if cfg!(windows) {
                        tr("Mostrar el registro en el Explorador", "Show the log in Explorer")
                    } else {
                        tr("Mostrar el registro en el Finder", "Show the log in Finder")
                    })
                    .on_click(move |_, _, cx| cx.reveal_path(&log)),
            )
        })
}

//! Interfaz GPUI: arranque de la app, tema, recursos y utilidades compartidas.

mod about;
mod accounts;
mod clipboard;
mod dialogs;
mod gpu;
mod history;
mod kick;
mod main_view;
mod measured;
mod meters;
mod settings;
mod chat;
mod live_panel;
mod twitch;
mod update;
mod youtube;
#[cfg(test)]
mod mouse_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod ui_tests;

use crate::config::{Config, Platform};
use crate::i18n::tr;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use std::borrow::Cow;
use std::path::PathBuf;
use std::rc::Rc;

actions!(
    butake_live,
    [
        Quit, ShowAbout, OpenSettings, ToggleStream, ToggleRecord, DeleteSelected, NudgeLeft, NudgeRight, NudgeUp, NudgeDown,
        Scene1, Scene2, Scene3, Scene4, Scene5, Scene6, Scene7, Scene8, Scene9, Undo, Redo, CopyItem, PasteItem,
        ToggleChatPanel, ChatZoomIn, ChatZoomOut, CheckForUpdates
    ]
);

/// Iconos propios (SVG estilo Lucide) que complementan el set incluido en gpui-kit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppIcon {
    Monitor,
    Window,
    Camera,
    Image,
    Type,
    Lock,
    Unlock,
    Volume,
    VolumeOff,
    MicOff,
    Radio,
    Record,
    Pencil,
    Layers,
    Timer,
    Play,
    Pause,
    RotateCcw,
    Film,
    MessageSquare,
    MessagesSquare,
    Send,
    LogIn,
    Wrench,
    BadgeCheck,
    MonitorUp,
    Blend,
    Smartphone,
    Megaphone,
    Gift,
    Users,
    Flame,
    Sparkles,
    Star,
}

impl AppIcon {
    fn path(self) -> &'static str {
        match self {
            AppIcon::Monitor => "butake-live/monitor.svg",
            AppIcon::Window => "butake-live/window.svg",
            AppIcon::Camera => "butake-live/camera.svg",
            AppIcon::Image => "butake-live/image.svg",
            AppIcon::Type => "butake-live/type.svg",
            AppIcon::Lock => "butake-live/lock.svg",
            AppIcon::Unlock => "butake-live/unlock.svg",
            AppIcon::Volume => "butake-live/volume.svg",
            AppIcon::VolumeOff => "butake-live/volume-off.svg",
            AppIcon::MicOff => "butake-live/mic-off.svg",
            AppIcon::Radio => "butake-live/radio.svg",
            AppIcon::Record => "butake-live/record.svg",
            AppIcon::Pencil => "butake-live/pencil.svg",
            AppIcon::Layers => "butake-live/layers.svg",
            AppIcon::Timer => "butake-live/timer.svg",
            AppIcon::Play => "butake-live/play.svg",
            AppIcon::Pause => "butake-live/pause.svg",
            AppIcon::RotateCcw => "butake-live/rotate-ccw.svg",
            AppIcon::Film => "butake-live/film.svg",
            AppIcon::MessageSquare => "butake-live/message-square.svg",
            AppIcon::MessagesSquare => "butake-live/messages-square.svg",
            AppIcon::Send => "butake-live/send.svg",
            AppIcon::LogIn => "butake-live/log-in.svg",
            AppIcon::Wrench => "butake-live/wrench.svg",
            AppIcon::BadgeCheck => "butake-live/badge-check.svg",
            AppIcon::MonitorUp => "butake-live/monitor-up.svg",
            AppIcon::Blend => "butake-live/blend.svg",
            AppIcon::Smartphone => "butake-live/smartphone.svg",
            AppIcon::Megaphone => "butake-live/megaphone.svg",
            AppIcon::Gift => "butake-live/gift.svg",
            AppIcon::Users => "butake-live/users.svg",
            AppIcon::Flame => "butake-live/flame.svg",
            AppIcon::Sparkles => "butake-live/sparkles.svg",
            AppIcon::Star => "butake-live/star.svg",
        }
    }

    pub fn icon(self) -> Icon {
        Icon::default().path(self.path())
    }
}

macro_rules! embedded_icons {
    ($($name:literal),* $(,)?) => {
        &[$((concat!("butake-live/", $name, ".svg"),
            include_bytes!(concat!("../../resources/icons/", $name, ".svg")) as &[u8])),*]
    };
}

const ICONS: &[(&str, &[u8])] = embedded_icons![
    "monitor", "window", "camera", "image", "type", "lock", "unlock", "volume", "volume-off", "mic-off",
    "radio", "record", "pencil", "layers", "timer", "play", "pause", "rotate-ccw",
    "film", "message-square", "messages-square", "send", "log-in", "wrench", "badge-check", "monitor-up", "blend", "smartphone",
    "megaphone", "gift", "users", "flame", "sparkles", "star", "twitch",
];

/// Logos oficiales a color (Simple Icons, CC0). Se pintan con `img()`, que
/// respeta los colores del SVG; `svg()` sólo admite un color.
const PLATFORM_LOGOS: &[(&str, &[u8])] = &[
    ("butake-live/platforms/youtube.svg", include_bytes!("../../resources/platforms/youtube.svg")),
    ("butake-live/platforms/twitch.svg", include_bytes!("../../resources/platforms/twitch.svg")),
    ("butake-live/platforms/kick.svg", include_bytes!("../../resources/platforms/kick.svg")),
    ("butake-live/platforms/instagram.svg", include_bytes!("../../resources/platforms/instagram.svg")),
    ("butake-live/platforms/tiktok.svg", include_bytes!("../../resources/platforms/tiktok.svg")),
    ("butake-live/platforms/x.svg", include_bytes!("../../resources/platforms/x.svg")),
    ("butake-live/platforms/facebook.svg", include_bytes!("../../resources/platforms/facebook.svg")),
];

/// Morado de Twitch.
pub const TWITCH_PURPLE: u32 = 0x9146FF;

/// Título de la ventana principal.
pub const WINDOW_TITLE: &str = "Butake Live";

/// Icono de Lucide incluido en la app (`icons/<name>.svg`).
pub fn lucide(name: &'static str) -> Icon {
    Icon::default().path(SharedString::from(format!("icons/{name}.svg")))
}

/// Logo de Twitch de un solo color (el del texto), como los demás iconos: el
/// contorno con los ojos (el logo a color, como máscara, sale macizo).
pub fn twitch_glyph() -> Icon {
    Icon::default().path("butake-live/twitch.svg")
}

/// Logo de la plataforma a 18 px. RTMP personalizado usa un icono genérico.
pub fn platform_logo(platform: Platform, muted: Hsla) -> AnyElement {
    platform_logo_sized(platform, 18., muted)
}

pub fn platform_logo_sized(platform: Platform, size: f32, muted: Hsla) -> AnyElement {
    let path = match platform {
        Platform::YouTube => "butake-live/platforms/youtube.svg",
        Platform::Twitch => "butake-live/platforms/twitch.svg",
        Platform::Kick => "butake-live/platforms/kick.svg",
        Platform::Instagram => "butake-live/platforms/instagram.svg",
        Platform::TikTok => "butake-live/platforms/tiktok.svg",
        Platform::X => "butake-live/platforms/x.svg",
        Platform::Facebook => "butake-live/platforms/facebook.svg",
        Platform::Custom => {
            return div()
                .flex()
                .flex_none()
                .size(px(size))
                .items_center()
                .justify_center()
                .child(AppIcon::Radio.icon().small().text_color(muted))
                .into_any_element();
        }
    };
    img(path).flex_none().size(px(size)).into_any_element()
}

/// Recursos de gpui-kit más los iconos propios incrustados en el binario.
struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = ICONS.iter().chain(PLATFORM_LOGOS).find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

/// Colores propios que no forman parte del tema de componentes.
pub mod palette {
    use gpui_kit::{Hsla, rgb};

    pub fn live() -> Hsla {
        rgb(0xFF3B4E).into()
    }
    pub fn ok() -> Hsla {
        rgb(0x34D399).into()
    }
    pub fn warn() -> Hsla {
        rgb(0xFBBF24).into()
    }
    pub fn panel() -> Hsla {
        rgb(0x15171C).into()
    }
    #[allow(dead_code)]
    pub fn panel_header() -> Hsla {
        rgb(0x1A1D23).into()
    }
    pub fn row_hover() -> Hsla {
        rgb(0x1F232B).into()
    }
    pub fn row_selected() -> Hsla {
        rgb(0x2A2550).into()
    }
    pub fn stage() -> Hsla {
        rgb(0x08090B).into()
    }
    pub fn accent() -> Hsla {
        rgb(0x7C6CFF).into()
    }
}

fn apply_theme(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        t.background = rgb(0x0E0F13).into();
        t.foreground = rgb(0xE6E8EE).into();
        t.border = rgb(0x24272F).into();
        t.input = rgb(0x2C303A).into();
        t.muted = rgb(0x1C1F26).into();
        t.muted_foreground = rgb(0x8B93A7).into();
        t.primary = palette::accent();
        t.primary_hover = rgb(0x8F81FF).into();
        t.primary_active = rgb(0x6A5AF0).into();
        t.primary_foreground = rgb(0xFFFFFF).into();
        t.ring = palette::accent();
        t.button_primary = palette::accent();
        t.button_primary_hover = rgb(0x8F81FF).into();
        t.button_primary_active = rgb(0x6A5AF0).into();
        t.button_primary_foreground = rgb(0xFFFFFF).into();
        t.button_danger = palette::live();
        t.button_danger_hover = rgb(0xFF5A6A).into();
        t.button_danger_active = rgb(0xE5303F).into();
        t.button_danger_foreground = rgb(0xFFFFFF).into();
        t.secondary = rgb(0x1F232B).into();
        t.secondary_hover = rgb(0x272C36).into();
        t.secondary_active = rgb(0x2E3440).into();
        t.popover = rgb(0x181B21).into();
        t.title_bar = rgb(0x111318).into();
        t.title_bar_border = rgb(0x24272F).into();
        t.danger = palette::live();
        t.danger_hover = rgb(0xFF5A6A).into();
        t.danger_active = rgb(0xE5303F).into();
        t.slider_bar = palette::accent();
        t.radius = px(6.);
        t.radius_lg = px(10.);
        t.font_size = px(13.);
    });
}

/// Atajo escrito para macOS (`cmd-…`) en el sistema actual: en Windows ⌘ es Ctrl.
fn keys(mac: &'static str) -> &'static str {
    #[cfg(windows)]
    if mac.contains("cmd-") {
        // Se llama una vez por atajo al arrancar: la cadena vive lo que la app.
        return Box::leak(mac.replace("cmd-", "ctrl-").into_boxed_str());
    }
    mac
}

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(keys("cmd-q"), Quit, None),
        KeyBinding::new(keys("cmd-,"), OpenSettings, None),
        KeyBinding::new(keys("cmd-shift-s"), ToggleStream, None),
        KeyBinding::new(keys("cmd-shift-r"), ToggleRecord, None),
        KeyBinding::new(keys("cmd-1"), Scene1, None),
        KeyBinding::new(keys("cmd-2"), Scene2, None),
        KeyBinding::new(keys("cmd-3"), Scene3, None),
        KeyBinding::new(keys("cmd-4"), Scene4, None),
        KeyBinding::new(keys("cmd-5"), Scene5, None),
        KeyBinding::new(keys("cmd-6"), Scene6, None),
        KeyBinding::new(keys("cmd-7"), Scene7, None),
        KeyBinding::new(keys("cmd-8"), Scene8, None),
        KeyBinding::new(keys("cmd-9"), Scene9, None),
        // En teclados donde «+» va con mayúsculas, ⌘= también agranda.
        KeyBinding::new(keys("cmd-+"), ChatZoomIn, None),
        KeyBinding::new(keys("cmd-="), ChatZoomIn, None),
        KeyBinding::new(keys("cmd--"), ChatZoomOut, None),
        KeyBinding::new(keys("backspace"), DeleteSelected, Some("ButakeLive")),
        KeyBinding::new(keys("delete"), DeleteSelected, Some("ButakeLive")),
        KeyBinding::new(keys("left"), NudgeLeft, Some("ButakeLive")),
        KeyBinding::new(keys("right"), NudgeRight, Some("ButakeLive")),
        KeyBinding::new(keys("up"), NudgeUp, Some("ButakeLive")),
        KeyBinding::new(keys("down"), NudgeDown, Some("ButakeLive")),
        // En el contexto de la ventana principal: dentro de un campo de texto
        // ganan los atajos propios del campo (deshacer texto, copiar texto).
        KeyBinding::new(keys("cmd-z"), Undo, Some("ButakeLive")),
        KeyBinding::new(keys("cmd-shift-z"), Redo, Some("ButakeLive")),
        KeyBinding::new(keys("cmd-y"), Redo, Some("ButakeLive")),
        KeyBinding::new(keys("cmd-c"), CopyItem, Some("ButakeLive")),
        KeyBinding::new(keys("cmd-v"), PasteItem, Some("ButakeLive")),
    ]);
}

/// Menús de la app, en el idioma actual (se rehacen al cambiarlo).
pub fn set_menus(cx: &mut App) {
    cx.set_menus([
        Menu::new("Butake Live").items([
            MenuItem::action(tr("Acerca de Butake Live", "About Butake Live"), ShowAbout),
            MenuItem::action(tr("Buscar actualizaciones…", "Check for Updates…"), CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action(tr("Ajustes…", "Settings…"), OpenSettings),
            MenuItem::separator(),
            MenuItem::action(tr("Salir de Butake Live", "Quit Butake Live"), Quit),
        ]),
        Menu::new(tr("Edición", "Edit")).items([
            MenuItem::action(tr("Deshacer", "Undo"), Undo),
            MenuItem::action(tr("Rehacer", "Redo"), Redo),
            MenuItem::separator(),
            MenuItem::action(tr("Copiar escena o fuente", "Copy Scene or Source"), CopyItem),
            MenuItem::action(tr("Pegar", "Paste"), PasteItem),
        ]),
        Menu::new(tr("Emisión", "Stream")).items([
            MenuItem::action(tr("Iniciar / detener transmisión", "Start / Stop Streaming"), ToggleStream),
            MenuItem::action(tr("Iniciar / detener grabación", "Start / Stop Recording"), ToggleRecord),
            MenuItem::separator(),
            MenuItem::action(tr("Mostrar / ocultar panel de chat", "Show / Hide Chat Panel"), ToggleChatPanel),
        ]),
    ]);
}

pub fn run() {
    gpui_kit::application().with_assets(AppAssets).with_quit_mode(QuitMode::LastWindowClosed).run(
        |cx: &mut App| {
            gpui_kit::init(cx);
            apply_theme(cx);
            bind_keys(cx);
            // El idioma del sistema antes de cargar: una configuración nueva crea
            // su escena por defecto con el nombre en ese idioma.
            crate::i18n::apply(crate::i18n::Language::System);
            let config = Config::load();
            crate::i18n::apply(config.ui.language);
            set_menus(cx);
            let bounds = Bounds::centered(None, size(px(1320.), px(860.)), cx);
            let opened = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1040.), px(640.))),
                    titlebar: Some(TitlebarOptions {
                        // En macOS no se ve (barra transparente); en Windows lo usan la
                        // barra de tareas, Alt+Tab y la segunda copia para encontrarla.
                        title: Some(WINDOW_TITLE.into()),
                        // gpui-component coloca los semáforos para una barra de 34 px (y = 9);
                        // la nuestra es más alta, así que los bajamos para centrarlos.
                        traffic_light_position: Some(point(px(9.), px(9. + (main_view::TOP_HEIGHT - 34.) / 2.))),
                        ..TitleBar::title_bar_options()
                    }),
                    ..TitleBar::window_options()
                },
                cx,
                |window, cx| cx.new(|cx| main_view::Shell::new(config, window, cx)),
            );
            if let Err(error) = opened {
                let message = trf!("No se pudo abrir la ventana: {error:#}", "Could not open the window: {error:#}");
                log::error!("{message}");
                eprintln!("{message}");
                // Windows: sin consola, un fallo así no se vería; se avisa con el registro.
                #[cfg(windows)]
                ::platform::process::error_dialog(
                    "Butake Live",
                    &match crate::logging::path() {
                        Some(log) => format!("{message}\n\n{}: {}", tr("Registro", "Log"), log.display()),
                        None => message,
                    },
                );
                cx.quit();
                return;
            }
            cx.activate(true);
        },
    );
}

/// Cifras de ancho fijo (OpenType `tnum`): un contador que cambia no mueve lo
/// que tiene al lado.
pub fn tabular_figures() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

/// Texto que ocupa al menos el ancho de `template` (más si no cabe), para que
/// la barra de estado no baile cuando cambian las cifras. Con
/// [`tabular_figures`], basta con que la plantilla tenga tantos dígitos como el
/// valor más largo esperado.
pub fn steady(text: impl Into<SharedString>, template: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .whitespace_nowrap()
        // Sin alto ni pintura: sólo aporta su ancho.
        .child(div().h_0().overflow_hidden().child(template))
        .child(text.into())
}

/// Desplegable para elegir un valor de `options` (texto, valor), con `current`
/// marcado. Deshabilitado no abre menú.
pub fn dropdown<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    options: Vec<(SharedString, T)>,
    current: T,
    disabled: bool,
    on_pick: impl Fn(T, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let label = options.iter().find(|(_, v)| *v == current).map(|(l, _)| l.clone()).unwrap_or_else(|| "—".into());
    let button = Button::new(id).outline().small().label(label).dropdown_caret(true);
    if disabled {
        return button.disabled(true).into_any_element();
    }
    // El menú se rehace cada vez que se abre: sus opciones comparten el callback.
    let on_pick = Rc::new(on_pick);
    button
        .dropdown_menu(move |mut menu, _, _| {
            for (label, value) in options.iter().cloned() {
                let on_pick = on_pick.clone();
                let checked = value == current;
                menu = menu.item(
                    PopupMenuItem::new(label).checked(checked).on_click(move |_, window, cx| on_pick(value.clone(), window, cx)),
                );
            }
            menu
        })
        .into_any_element()
}

/// Pide un archivo (o, con `directory`, una carpeta) con el diálogo de macOS.
/// `None` si se cancela.
pub fn pick_path(cx: &App, directory: bool, prompt: &'static str) -> impl Future<Output = Option<PathBuf>> + use<> {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: !directory,
        directories: directory,
        multiple: false,
        prompt: Some(prompt.into()),
    });
    async move { paths.await.ok()?.ok()??.into_iter().next() }
}

/// "01:02:03"
pub fn format_clock(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
}

pub fn format_bytes(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= 1024.0 * MB { format!("{:.2} GB", b / (1024.0 * MB)) } else { format!("{:.1} MB", b / MB) }
}

pub use crate::config::parse_hex_color;

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn formats() {
        assert_eq!(format_clock(3723), "01:02:03");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }
}

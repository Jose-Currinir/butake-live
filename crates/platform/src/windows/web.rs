//! Páginas web como fuente: WebView2 (el motor de Edge que trae Windows) sin
//! ventana visible. La página se dibuja en una capa de Windows.UI.Composition
//! (con transparencia) y esa capa se captura con Windows.Graphics.Capture,
//! como una pantalla: los fotogramas sólo llegan cuando la página cambia.
//!
//! Todo lo de WebView2 vive en un hilo propio con su bucle de mensajes (lo
//! exige su modelo de hilos); al soltar `WebCapture` el hilo cierra la página.

use super::cv::Format;
use super::screen::{FrameSink, ScreenCapture};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_COLOR, CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2CompositionController,
    ICoreWebView2Controller, ICoreWebView2Controller2, ICoreWebView2Controller3, ICoreWebView2Environment,
    ICoreWebView2Environment3, ICoreWebView2EnvironmentOptions,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoTaskMemPWSTR, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2CompositionControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    ProcessFailedEventHandler,
};
use windows::Graphics::Capture::GraphicsCaptureItem;
use windows::System::DispatcherQueueController;
use windows::UI::Composition::{Compositor, ContainerVisual};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, MSG, PostThreadMessageW, SW_SHOWNOACTIVATE, ShowWindow,
    TranslateMessage, WM_QUIT, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{HSTRING, Interface, w};
use windows_numerics::Vector2;

/// Lo que pide una página: dirección, tamaño, ritmo y guiones que se ejecutan
/// al crear cada documento (el CSS propio de la fuente).
pub struct WebPageSpec {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub scripts: Vec<String>,
    /// Carpeta de datos de WebView2 (caché, cookies).
    pub data_dir: String,
    /// Cómo nombrarla en el registro: el servidor, nunca la dirección entera
    /// (la de un overlay lleva su clave).
    pub label: String,
}

/// Una página abierta. Al soltarla se cierra.
pub struct WebCapture {
    thread_id: Arc<AtomicU32>,
    failed: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl WebCapture {
    /// Abre la página y empieza a entregar sus fotogramas a `sink`. Falla si
    /// WebView2 no está instalado (Windows 10 sin Edge actualizado).
    pub fn start(spec: WebPageSpec, sink: FrameSink) -> Result<Self, String> {
        let thread_id = Arc::new(AtomicU32::new(0));
        let failed = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let (id, crashed) = (thread_id.clone(), failed.clone());
        let thread = std::thread::Builder::new()
            .name("butake-live-web".into())
            .spawn(move || {
                // SAFETY: inicialización COM de este hilo (STA, como pide WebView2).
                let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                // SAFETY: consulta sin efectos.
                id.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
                match Page::open(&spec, sink, crashed) {
                    Ok(page) => {
                        let _ = ready_tx.send(Ok(()));
                        pump();
                        page.close();
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
                if com {
                    // SAFETY: equilibra el CoInitializeEx de este hilo.
                    unsafe { CoUninitialize() };
                }
            })
            .map_err(|e| e.to_string())?;
        let capture = Self { thread_id, failed, thread: Some(thread) };
        // WebView2 arranca su navegador la primera vez: puede tardar.
        match ready_rx.recv_timeout(Duration::from_secs(20)) {
            Ok(Ok(())) => Ok(capture),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("WebView2 no respondió a tiempo".into()),
        }
    }

    /// El proceso de la página murió (se reabre).
    pub fn has_failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

impl Drop for WebCapture {
    fn drop(&mut self) {
        let id = self.thread_id.load(Ordering::Acquire);
        if id != 0 {
            // SAFETY: mensaje al bucle del hilo de la página; si ya acabó, no hace nada.
            let _ = unsafe { PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        }
        // Cerrar WebView2 tarda: el hilo acaba solo, sin esperarlo aquí.
        drop(self.thread.take());
    }
}

/// Bucle de mensajes del hilo hasta `WM_QUIT`.
fn pump() {
    let mut msg = MSG::default();
    // SAFETY: bucle estándar de mensajes del hilo actual.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Todo lo que mantiene viva una página (en su hilo).
struct Page {
    window: HWND,
    _queue: DispatcherQueueController,
    _compositor: Compositor,
    _root: ContainerVisual,
    controller: ICoreWebView2Controller,
    _composition: ICoreWebView2CompositionController,
    capture: ScreenCapture,
}

impl Page {
    fn open(spec: &WebPageSpec, sink: FrameSink, crashed: Arc<AtomicBool>) -> Result<Self, String> {
        fn what(step: &'static str) -> impl Fn(windows::core::Error) -> String {
            move |e| format!("WebView2 ({step}): {e}")
        }
        // Windows.UI.Composition necesita una cola de despacho en este hilo.
        let options = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        };
        // SAFETY: opciones locales válidas; la cola se guarda en `Page`.
        let queue = unsafe { CreateDispatcherQueueController(options) }.map_err(what("cola"))?;
        let compositor = Compositor::new().map_err(what("composición"))?;
        let root = compositor.CreateContainerVisual().map_err(what("capa"))?;
        let (w, h) = (spec.width.clamp(16, 4096), spec.height.clamp(16, 4096));
        root.SetSize(Vector2 { X: w as f32, Y: h as f32 }).map_err(what("tamaño"))?;

        // Ventana dueña de la página, fuera de cualquier pantalla: se "muestra"
        // (sin foco, sin barra de tareas ni Alt+Tab) para que Chromium no la
        // dé por oculta y deje de pintar.
        // SAFETY: clase de sistema "STATIC"; la ventana se destruye en `close`.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("Butake Live web"),
                WS_POPUP,
                -32000,
                -32000,
                w as i32,
                h as i32,
                None,
                None,
                None,
                None,
            )
        }
        .map_err(what("ventana"))?;
        // SAFETY: ventana propia recién creada.
        let _ = unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };

        let environment = environment(&spec.data_dir).map_err(|e| format!("WebView2 no está disponible: {e}"))?;
        let environment: ICoreWebView2Environment3 = environment.cast().map_err(what("versión"))?;
        let (tx, rx) = mpsc::channel();
        CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| {
                // SAFETY: ventana propia y manejador vivo durante la operación.
                unsafe { environment.CreateCoreWebView2CompositionController(window, &handler) }
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |result, controller| {
                result?;
                let _ = tx.send(controller.ok_or_else(windows::core::Error::empty)?);
                Ok(())
            }),
        )
        .map_err(|e| format!("WebView2 (controlador): {e:?}"))?;
        let composition: ICoreWebView2CompositionController =
            rx.recv_timeout(Duration::from_secs(1)).map_err(|_| "WebView2 (controlador): sin respuesta".to_string())?;
        let controller: ICoreWebView2Controller = composition.cast().map_err(what("controlador"))?;

        // SAFETY: llamadas a interfaces válidas de este hilo.
        unsafe {
            composition.SetRootVisualTarget(&root).map_err(what("capa"))?;
            // Píxeles exactos del tamaño de la fuente, sin escala de pantalla.
            if let Ok(scaled) = controller.cast::<ICoreWebView2Controller3>() {
                let _ = scaled.SetShouldDetectMonitorScaleChanges(false);
                let _ = scaled.SetRasterizationScale(1.0);
            }
            // Fondo transparente: lo que la página no pinta deja ver la escena.
            if let Ok(background) = controller.cast::<ICoreWebView2Controller2>() {
                let _ = background.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 });
            }
            controller.SetBounds(RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 }).map_err(what("tamaño"))?;
            controller.SetIsVisible(true).map_err(what("visible"))?;
            let webview = controller.CoreWebView2().map_err(what("página"))?;
            if let Ok(settings) = webview.Settings() {
                let _ = settings.SetAreDefaultContextMenusEnabled(false);
                let _ = settings.SetAreDevToolsEnabled(false);
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetIsZoomControlEnabled(false);
            }
            let mut token = 0i64;
            let on_crash = crashed.clone();
            let _ = webview.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                    log::warn!("El proceso de la página web terminó: se reabrirá");
                    on_crash.store(true, Ordering::Relaxed);
                    Ok(())
                })),
                &mut token,
            );
            for script in &spec.scripts {
                let webview = webview.clone();
                let script = script.clone();
                let _ = AddScriptToExecuteOnDocumentCreatedCompletedHandler::wait_for_async_operation(
                    Box::new(move |handler| {
                        let js = CoTaskMemPWSTR::from(script.as_str());
                        webview
                            .AddScriptToExecuteOnDocumentCreated(*js.as_ref().as_pcwstr(), &handler)
                            .map_err(webview2_com::Error::WindowsError)
                    }),
                    Box::new(|result, _id| result),
                );
            }
            webview.Navigate(&HSTRING::from(spec.url.as_str())).map_err(what("abrir la dirección"))?;
        }

        let item = GraphicsCaptureItem::CreateFromVisual(&root).map_err(what("captura"))?;
        let capture = ScreenCapture::start_item(item, false, spec.fps.clamp(1, 60), Format::Pbgra, &spec.label, sink)?;
        log::info!("Página web abierta: {} ({w}×{h})", spec.label);
        Ok(Self {
            window,
            _queue: queue,
            _compositor: compositor,
            _root: root,
            controller,
            _composition: composition,
            capture,
        })
    }

    fn close(self) {
        drop(self.capture);
        // SAFETY: controlador y ventana de este hilo, que ya no se usan.
        unsafe {
            let _ = self.controller.Close();
            let _ = DestroyWindow(self.window);
        }
    }
}

/// Entorno de WebView2 con su carpeta de datos. Chromium no deja de dibujar
/// por estar "tapada" la página (nunca se ve en pantalla) ni frena sus
/// temporizadores, y los vídeos y sonidos arrancan sin un clic.
fn environment(data_dir: &str) -> webview2_com::Result<ICoreWebView2Environment> {
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: opción de texto antes de crear el entorno.
    unsafe {
        options.set_additional_browser_arguments(
            "--disable-features=CalculateNativeWinOcclusion --disable-background-timer-throttling \
             --disable-renderer-backgrounding --disable-backgrounding-occluded-windows \
             --autoplay-policy=no-user-gesture-required"
                .into(),
        );
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let data_dir = HSTRING::from(data_dir);
    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| {
            // SAFETY: cadenas y opciones vivas durante la llamada.
            unsafe { CreateCoreWebView2EnvironmentWithOptions(None, &data_dir, &options, &handler) }
                .map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |result, environment| {
            result?;
            let _ = tx.send(environment.ok_or_else(windows::core::Error::empty)?);
            Ok(())
        }),
    )?;
    rx.recv_timeout(Duration::from_secs(1)).map_err(|_| webview2_com::Error::TaskCanceled)
}

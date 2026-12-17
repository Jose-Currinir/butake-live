# Butake Live en Windows

Cómo está hecho el port, qué hace, qué no hace todavía y cómo compilarlo y empaquetarlo. Para probarlo en un equipo, sigue [WINDOWS-PRUEBAS.md](WINDOWS-PRUEBAS.md).

> **Estado**: todo lo de abajo compila para Windows y pasa las comprobaciones cruzadas desde macOS. **Todavía no se ha ejecutado en un Windows real.** El flujo de CI (`.github/workflows/windows.yml`) está preparado para compilarlo, pasar las pruebas, arrancar la app, generar el instalador e instalarlo y desinstalarlo en un Windows de GitHub; se ejecuta al subir la rama a GitHub y aún no se ha ejecutado. Lo que solo se ve con una pantalla, una cámara o una emisión de verdad, hay que probarlo a mano.

## Cómo está organizado

El código de la app (`src/`) no sabe en qué sistema corre, salvo en unos pocos `#[cfg]` donde la diferencia se ve (permisos, rutas, atajos). Lo que depende del sistema vive en dos sitios:

- **`crates/platform`**: todo el código `unsafe` y las llamadas al sistema. Cada módulo tiene la misma API en los dos sistemas. En macOS están los archivos de `crates/platform/src/` (frameworks de Apple) y en Windows los de `crates/platform/src/windows/` (`windows` y `windows-sys`). `platform::system` es común (CPU, memoria, idiomas, versión del sistema).
- **`src/engine`**: el motor. Los módulos comunes son iguales en todos los sistemas: `flv`, `rtmp`, `output`, `hub`, `recorder`, `audio`, `voice`, `enhanced`, `governor` (bitrate dinámico), `overlay` (cálculos del chat y las alertas), `gpu`, `sys`, `keyframe`, `stats`, `device_list` y `capture`. Los que tocan GPU, captura y codificador tienen una versión por sistema con la misma API: en macOS `src/engine/*.rs` y en Windows `src/engine/windows/*.rs` (`core`, `devices`, `compositor`, `cards`, `chat_feed`, `alerts`, `media` y `video_encoder`).

La app mantiene `#![forbid(unsafe_code)]`: lo de Windows que necesita `unsafe` va en `crates/platform`, con un comentario `SAFETY` en cada bloque.

## Qué hace en Windows

| Parte | Cómo |
| --- | --- |
| Interfaz | GPUI con su backend de DirectX 11 (`gpui-pre-windows`). Atajos con Ctrl (Ctrl+1…9 para las escenas, Ctrl+Z / Ctrl+Y, Ctrl+,). Windows no tiene barra de menús: el nombre «Butake Live» arriba a la izquierda abre el menú de la app (Acerca de, Buscar actualizaciones, Ajustes, Deshacer, Rehacer, Salir). Las opciones que Windows aún no hace (quitar el fondo, ocultar notificaciones, temperatura de la GPU) no se muestran. |
| Arranque e instalación | Una sola copia abierta: abrirla otra vez trae al frente la que ya estaba. Si la ventana no se puede abrir (controlador antiguo, máquina virtual) o la app se cierra por un error, lo dice en un diálogo con la ruta del registro; «Acerca de» lo muestra en el Explorador. El instalador usa el idioma de Windows y, al desinstalar, borra registro, datos de las páginas web y descargas, y pregunta si borrar también la configuración. |
| Configuración y registros | `%APPDATA%\ButakeLive\config.json` y `%LOCALAPPDATA%\ButakeLive\Logs\butake-live.log`. |
| Micrófono y audio del sistema | WASAPI (micrófono y bucle del sistema) a float estéreo de 48 kHz, con reapertura si se desconecta o cambia el predeterminado, o si el micrófono deja de dar muestras 3 s. Un micrófono desconectado sigue mostrando su nombre. Los hilos de audio entran en MMCSS («Pro Audio»). |
| Pantallas y ventanas | Una ventana se guarda por su identificador (HWND), que cambia al reabrir la app capturada: cada 3 s se comprueba y, si ya no existe, la fuente se vuelve a enlazar sola con la ventana del mismo título o, si hay una sola, con la de la misma app. Windows.Graphics.Capture, sobre un único dispositivo Direct3D 11 compartido. Nombres de monitor por EDID (`DisplayConfigGetDeviceInfo`). Los frames se toman en una rejilla fija de `fps` (en un monitor de 144 Hz, 60 fps son 60 y no unos 48), con un margen menor que media separación entre frames del monitor, para que a 30 fps en 60 Hz el intervalo sea siempre el mismo. En Windows 11 24H2 el propio Windows ya no produce de más (`MinUpdateInterval`). |
| Cámaras | Media Foundation (`IMFSourceReader` a BGRX, con `MF_LOW_LATENCY`). Se elige el formato nativo que mejor encaja con el lienzo: la altura del lienzo (entre 360 y 1080), al menos 24 fps fluidos y, a igualdad, NV12 antes que YUY2 y MJPEG (que se descomprime en la CPU). Si cambian la resolución o los fps del lienzo, las capturas se reabren. Una cámara que nadie mira (ni preview visible ni emisión) se cierra a los 30 s y se reabre al volver; si deja de dar imagen 3 s, se reabre sola. |
| Vídeos locales | Media Foundation: imagen RGB32 por el procesador de vídeo y audio float al mezclador, en bucle o no, con silencio. Los vídeos de móvil con giro en sus metadatos se enderezan y se recortan las filas de relleno del H.264 (1088 en 1080p), en la GPU. Si el vídeo no se ve ni se emite, deja de decodificar la imagen y solo sigue el audio; al volver, salta al punto donde iba. |
| Páginas web | WebView2 (el motor de Edge que trae Windows 10 y 11) sin ventana visible: la página se dibuja en una capa de Windows.UI.Composition con fondo transparente y esa capa se captura con Windows.Graphics.Capture, sólo cuando cambia. CSS propio, tamaño y fps de la fuente, y se reabre sola si su proceso muere. Su sonido (alertas) sale por los altavoces y entra con el audio del escritorio. Caché y cookies en `%LOCALAPPDATA%\ButakeLive\WebView2`. Admite rutas de Windows (`C:\overlays\alertas.html`). |
| Imágenes | WIC (PNG, JPEG, GIF —primer fotograma—, BMP, TIFF, y WebP o HEIF si Windows tiene el códec). |
| Textos, cuenta atrás, chat y alertas de Twitch | Direct2D y DirectWrite a un mapa de bits premultiplicado que se sube como textura. Emojis en color, emotes de Twitch y cifras tabulares. |
| Compositor | Direct3D 11 (`crates/platform/src/windows/render.rs`): textura o color con opacidad, recorte, esquinas redondeadas, círculo, borde y sombra difuminada. Transiciones de fundido y fundido a negro. Las reducciones fuertes (una pantalla 4K en un lienzo de 720p, el lienzo en una calidad menor) promedian varias muestras por píxel en vez de una, para que el texto no tenga escalones ni brille. Las capturas de otras escenas (y las del lienzo vertical) siguen abiertas en directo para cambiar sin espera. |
| Ritmo y rendimiento | Cada fotograma cae en su tick de una rejilla fija (como en macOS), sin acumular retraso: 60 fps son 60 y el intervalo de keyframes es exacto. Los ticks que no se llegan a componer se cuentan como «retrasados» en las estadísticas, y los fps son los medidos. Si la escena no cambió (mismas imágenes y posiciones) no se vuelve a dibujar ni a leer el preview. Con el preview en modo ahorro, también en directo, se actualiza a 30 fps como mucho. Las lecturas de la GPU usan un anillo de tres texturas y nunca esperan a que acabe el fotograma; los búferes NV12 se reutilizan. Textos, cuenta atrás y tarjetas del chat se dibujan en otro hilo. |
| Energía | Mientras se emite o graba, Windows no suspende el equipo ni frena el proceso (EcoQoS), y si se captura una pantalla o ventana tampoco apaga la pantalla. El dispositivo Direct3D pide prioridad alta de GPU para que un juego no deje sin GPU al compositor. |
| Preview | El programa se lee a memoria y se pinta con `paint_image` de GPUI (una copia por fotograma con la escena en movimiento; ninguna con la escena quieta). |
| Codificador de vídeo | H.264 o HEVC con Media Foundation: la GPU (NVENC, AMF, Quick Sync; primero la de la tarjeta con la que se compone) y, si no hay, el de Microsoft por software. HEVC sale por Enhanced RTMP (YouTube) y en MP4 (`hvc1`); si la tarjeta no tiene codificador HEVC, se emite y graba en H.264. La grabación con calidad propia usa calidad constante si el codificador lo admite y puede mirar por delante; el directo, baja latencia. Sin B-frames, baja latencia, GOP fijado antes de los tipos, búfer de un segundo y color BT.709 en el flujo. Al parar una grabación se vacía antes de cerrar el MP4 (no se pierden los últimos fotogramas), en otro hilo para no frenar la interfaz. Si el codificador falla se recrea solo, y tras dos fallos de la GPU sigue por software. |
| Codificador de audio | AAC-LC con el MFT de Microsoft (96 a 192 kbps), con remuestreo a 44,1 kHz para los destinos que lo piden. |
| Emitir y grabar | RTMP a varios destinos (también el lienzo vertical) y MP4, con los módulos comunes. Bitrate dinámico igual que en macOS. Las alertas de Twitch solo van a lo que se emite únicamente a Twitch. |
| Twitch Enhanced Broadcasting | Como en macOS: se piden las calidades a Twitch (con las tarjetas gráficas reales del equipo, de las que Twitch saca qué codificadores pedir: `jim_nvenc`, `h264_texture_amf`, `obs_qsv11_v2`, `obs_x264`, sus versiones HEVC…), se abre un codificador de Media Foundation por calidad y van juntas por una conexión multipista, con Dual Format (vertical) y bitrate dinámico. El compositor escala el lienzo a cada calidad en la GPU al convertirlo a NV12 y salta ticks en las de menos fps; todas ponen el keyframe en el mismo fotograma. Si una calidad pide HEVC y la tarjeta no lo tiene, va en H.264. Si Twitch no da configuración, Twitch emite como cualquier destino. AV1 no se hace. |
| Sistema | Versión de Windows (registro), CPU y núcleos físicos, memoria, uso de CPU del proceso, uso de la GPU (contador «GPU Engine», como el Administrador de tareas) y el adaptador con el que compone. En portátiles con dos tarjetas, Ajustes → Vídeo → «Tarjeta gráfica» elige con cuál componer (se aplica al reabrir). El «Ahorro de batería» de Windows sale en el panel de GPU. Si Windows retira el dispositivo Direct3D (el controlador de la GPU se reinicia o se actualiza), un aviso que no se cierra solo y el panel de GPU piden reabrir la app. |
| Prueba sin interfaz | `butake-live.exe --selftest [--secs N] [--snapshot C:\ruta.png] [rtmp://… clave]` compone, graba un MP4 y, con destino, emite; escribe el resultado en la consola desde la que se lanza. |
| Botones extra del ratón | Hook `WH_MOUSE_LL`: rueda (2), atrás (3) y adelante (4); los botones asignados no llegan a otras apps. No hace falta permiso. |
| Instalador y actualizaciones | Inno Setup, por usuario y sin administrador. La app descarga el instalador nuevo de la release de GitHub, comprueba su SHA-256 y su versión, y lo ejecuta en silencio al cerrarse. |

## Qué no hace todavía

- **Quitar el fondo** de cámaras y vídeos (en macOS lo hace Vision). En Windows no se ofrece la opción; una fuente traída de un Mac con esa opción se ve con su fondo, y la revisión antes de emitir lo dice. Haría falta un modelo de segmentación (Windows ML o DirectML).
- **Preview sin copia**: pintar la textura de Direct3D directamente en GPUI.
- **Codificador y decodificador con texturas**: hoy el NV12 va de la GPU a la memoria y vuelve al codificador de la GPU (unos 180 MB/s a 1080p60), y los vídeos y el MJPEG de las cámaras se decodifican en la CPU. Con `IMFDXGIDeviceManager` (`MFT_MESSAGE_SET_D3D_MANAGER`, `MFCreateDXGISurfaceBuffer` y `MF_SOURCE_READER_D3D_MANAGER`) todo se quedaría en la GPU. Es lo siguiente en rendimiento, pero cambia la ruta crítica del codificador y no se puede comprobar sin un Windows con GPU: va después de las primeras pruebas, con la ruta actual de respaldo.
- **Recuperarse sola de un reinicio del controlador de la GPU** (actualización del controlador, cuelgue de la GPU, conectar o desconectar por Escritorio remoto): hoy lo avisa y hay que reabrir la app. Haría falta un dispositivo Direct3D intercambiable y rehacer compositores, capturas y codificadores con él.
- **Codificador por eventos**: el hilo de un codificador de GPU asíncrono comprueba sus eventos cada milisegundo cuando está ocupado; con `BeginGetEvent` esperaría sin despertarse. Se nota poco, más con varias calidades de Twitch.
- **Alerta de Twitch en otro hilo**: la tarjeta de la alerta se dibuja en el hilo del compositor al aparecer (las del chat ya van aparte); puede costar algún fotograma justo entonces.
- **Pantallas por su identificador fijo**: una pantalla guardada se reconoce por su nombre GDI (`\\.\DISPLAY1`), que puede cambiar al conectar o desconectar monitores; con la ruta del monitor (`monitorDevicePath`) no cambiaría.
- **Audio del sistema en silencio**: la captura de lo que suena no entrega nada mientras no suena nada (como en WASAPI); OBS reproduce silencio para que no haya huecos. Si el audio del sistema se desfasa tras un rato callado, es esto.
- **Apagar Windows en directo**: Windows puede cerrar sesión (o reiniciarse por una actualización) sin avisar mientras se emite; `ShutdownBlockReasonCreate` lo pediría antes.
- **Pantallas HDR**: se capturan en 8 bits SDR y pueden verse lavadas.
- **Firma Authenticode**: el instalador no va firmado, así que SmartScreen avisa la primera vez («Más información» → «Ejecutar de todas formas»). Con un certificado, se firmarían el `.exe` y el instalador con `signtool` antes de publicarlos.
- **Retardo real del AAC de Microsoft**: se supone un paquete (1024 muestras). Si el audio de una grabación queda desfasado unos 20 ms, es esto (`leading_frames` en `crates/platform/src/windows/aac.rs`).

Para ver los puntos pendientes en el código: `git grep -n "TODO(windows)"`.

## Compilar en Windows

1. Instala [Rust](https://rustup.rs) (toolchain `stable-x86_64-pc-windows-msvc`).
2. Instala Visual Studio 2022 Build Tools con la carga de trabajo «Desarrollo para el escritorio con C++» (MSVC, Windows SDK y `rc.exe`, para el icono).
3. Instala NASM, que pide `aws-lc-sys` (TLS): `winget install NASM.NASM`, y añade `C:\Program Files\NASM` al `PATH`.
4. En la carpeta del proyecto:

   ```powershell
   cargo run            # debug, con consola para ver el registro
   cargo run --release  # sin consola
   cargo test --workspace
   ```

El runtime de C va dentro del `.exe` (`.cargo/config.toml`, `+crt-static`): no hace falta el redistribuible de Visual C++ en el equipo donde se instale.

## Empaquetar e instalar

Con [Inno Setup 6](https://jrsoftware.org/isinfo.php) (`winget install JRSoftware.InnoSetup`):

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package-windows.ps1
```

Deja en `dist\` el instalador `ButakeLive-X.Y.Z-windows-x64-setup.exe` y su `.sha256`. El instalador:

- instala en `%LOCALAPPDATA%\Programs\Butake Live` sin pedir permisos de administrador,
- crea la entrada del menú Inicio (y, si se marca, el acceso directo del escritorio),
- cierra la app si está abierta,
- se desinstala desde Configuración → Aplicaciones, conservando la configuración.

Necesita Windows 10 1903 o posterior de 64 bits.

### Actualizaciones

Se activan compilando con `BUTAKE_LIVE_REPO=owner/repo` (el repositorio de GitHub donde publicas las versiones). El CI lo hace solo: al subir una etiqueta `vX.Y.Z`, compila con el repositorio integrado y sube el instalador y su suma a la release de esa versión (la crea `scripts/release.sh`; el CI la espera hasta una hora). Una versión que aún no trae el paquete de Windows no se ofrece (sin error). Cada release tiene que llevar `ButakeLive-X.Y.Z-windows-x64-setup.exe` y `ButakeLive-X.Y.Z-windows-x64-setup.exe.sha256`, tal como los deja el script. La app, instalada con el instalador, avisa de la versión nueva, la descarga, comprueba la suma y la versión del instalador, y al cerrarse lo ejecuta en silencio sobre su carpeta y se vuelve a abrir. Ejecutada con `cargo run` no se actualiza.

## Comprobar Windows desde macOS

Sin un Windows a mano se puede comprobar que el código compila (no enlaza ni ejecuta):

```sh
rustup target add x86_64-pc-windows-msvc
cargo check --target x86_64-pc-windows-msvc --all-targets
```

En macOS faltan dos herramientas de Windows: `llvm-rc`, que compila los recursos (icono, versión y manifiesto de GPUI), y un compilador C con el Windows SDK, que pide `aws-lc-sys`. Para `cargo check` basta con versiones falsas que solo crean archivos vacíos: un `llvm-rc` y un compilador en el `PATH` que creen los archivos de salida, y las variables `CC_x86_64_pc_windows_msvc`, `AR_x86_64_pc_windows_msvc` y `AWS_LC_SYS_NO_ASM=1` (este último solo funciona en debug). Para enlazar o ejecutar hace falta un Windows de verdad o el CI.

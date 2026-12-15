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
| Interfaz | GPUI con su backend de DirectX 11 (`gpui-pre-windows`). Atajos con Ctrl (Ctrl+1…9 para las escenas, Ctrl+Z / Ctrl+Y, Ctrl+,). Windows no tiene barra de menús: el nombre «Butake Live» arriba a la izquierda abre el menú de la app (Acerca de, Buscar actualizaciones, Ajustes, Deshacer, Rehacer, Salir). Las opciones que Windows aún no hace (HEVC, Enhanced Broadcasting, ocultar notificaciones, temperatura de la GPU) no se muestran. |
| Configuración y registros | `%APPDATA%\ButakeLive\config.json` y `%LOCALAPPDATA%\ButakeLive\Logs\butake-live.log`. |
| Micrófono y audio del sistema | WASAPI (micrófono y bucle del sistema) a float estéreo de 48 kHz, con reapertura si se desconecta o cambia el predeterminado. Los hilos de audio entran en MMCSS («Pro Audio»). |
| Pantallas y ventanas | Windows.Graphics.Capture, sobre un único dispositivo Direct3D 11 compartido. Nombres de monitor por EDID (`DisplayConfigGetDeviceInfo`). Los frames se toman en una rejilla fija de `fps` (en un monitor de 144 Hz, 60 fps son 60 y no unos 48), con un margen menor que media separación entre frames del monitor, para que a 30 fps en 60 Hz el intervalo sea siempre el mismo. En Windows 11 24H2 el propio Windows ya no produce de más (`MinUpdateInterval`). |
| Cámaras | Media Foundation (`IMFSourceReader` a BGRX, con `MF_LOW_LATENCY`), hasta 1080p con el mayor número de fps; a igualdad, NV12 antes que YUY2 y MJPEG (que se descomprime en la CPU). |
| Vídeos locales | Media Foundation: imagen RGB32 por el procesador de vídeo y audio float al mezclador, en bucle o no, con silencio. Los vídeos de móvil con giro en sus metadatos se enderezan y se recortan las filas de relleno del H.264 (1088 en 1080p), en la GPU. |
| Imágenes | WIC (PNG, JPEG, GIF —primer fotograma—, BMP, TIFF, y WebP o HEIF si Windows tiene el códec). |
| Textos, cuenta atrás, chat y alertas de Twitch | Direct2D y DirectWrite a un mapa de bits premultiplicado que se sube como textura. Emojis en color, emotes de Twitch y cifras tabulares. |
| Compositor | Direct3D 11 (`crates/platform/src/windows/render.rs`): textura o color con opacidad, recorte, esquinas redondeadas, círculo, borde y sombra difuminada. Transiciones de fundido y fundido a negro. Las capturas de otras escenas siguen abiertas en directo para cambiar sin espera. |
| Ritmo y rendimiento | Cada fotograma cae en su tick de una rejilla fija (como en macOS), sin acumular retraso: 60 fps son 60 y el intervalo de keyframes es exacto. Los ticks que no se llegan a componer se cuentan como «retrasados» en las estadísticas, y los fps son los medidos. Si la escena no cambió (mismas imágenes y posiciones) no se vuelve a dibujar ni a leer el preview. Las lecturas de la GPU usan un anillo de tres texturas y nunca esperan a que acabe el fotograma; los búferes NV12 se reutilizan. Textos, cuenta atrás y tarjetas del chat se dibujan en otro hilo. |
| Energía | Mientras se emite o graba, Windows no suspende el equipo ni frena el proceso (EcoQoS), y si se captura una pantalla o ventana tampoco apaga la pantalla. El dispositivo Direct3D pide prioridad alta de GPU para que un juego no deje sin GPU al compositor. |
| Preview | El programa se lee a memoria y se pinta con `paint_image` de GPUI (una copia por fotograma con la escena en movimiento; ninguna con la escena quieta). |
| Codificador de vídeo | H.264 con Media Foundation: la GPU (NVENC, AMF, Quick Sync) y, si no hay, el de Microsoft por software. Sin B-frames, baja latencia, GOP fijado antes de los tipos, búfer de un segundo y color BT.709 en el flujo. Al parar una grabación se vacía antes de cerrar el MP4 (no se pierden los últimos fotogramas), en otro hilo para no frenar la interfaz. Si el codificador falla se recrea solo, y tras dos fallos de la GPU sigue por software. |
| Codificador de audio | AAC-LC con el MFT de Microsoft (96 a 192 kbps), con remuestreo a 44,1 kHz para los destinos que lo piden. |
| Emitir y grabar | RTMP a varios destinos (también el lienzo vertical) y MP4, con los módulos comunes. Bitrate dinámico igual que en macOS. Las alertas de Twitch solo van a lo que se emite únicamente a Twitch. |
| Sistema | Versión de Windows (registro), CPU y núcleos físicos, memoria, uso de CPU del proceso, uso de la GPU (contador «GPU Engine», como el Administrador de tareas) y el adaptador con el que compone. Si Windows retira el dispositivo Direct3D (el controlador de la GPU se reinicia o se actualiza), el panel de GPU lo avisa y pide reabrir la app. |
| Botones extra del ratón | Hook `WH_MOUSE_LL`: rueda (2), atrás (3) y adelante (4); los botones asignados no llegan a otras apps. No hace falta permiso. |
| Instalador y actualizaciones | Inno Setup, por usuario y sin administrador. La app descarga el instalador nuevo de la release de GitHub, comprueba su SHA-256 y su versión, y lo ejecuta en silencio al cerrarse. |

## Qué no hace todavía

- **Páginas web como fuente** (WebView2). En Windows no se ofrecen al añadir una fuente. Una escena que ya tenga una (importada de OBS o de macOS) la deja vacía, y la revisión antes de emitir lo dice.
- **Quitar el fondo** de cámaras y vídeos (en macOS lo hace Vision). En Windows no se ofrece la opción.
- **Twitch Enhanced Broadcasting**: esos destinos van por RTMP normal.
- **HEVC**: no se ofrece; una configuración traída de un Mac con HEVC pasa a H.264.
- **Preview sin copia**: pintar la textura de Direct3D directamente en GPUI.
- **Codificador y decodificador con texturas**: hoy el NV12 va de la GPU a la memoria y vuelve al codificador de la GPU (unos 180 MB/s a 1080p60), y los vídeos y el MJPEG de las cámaras se decodifican en la CPU. Con `IMFDXGIDeviceManager` (`MFT_MESSAGE_SET_D3D_MANAGER`, `MFCreateDXGISurfaceBuffer` y `MF_SOURCE_READER_D3D_MANAGER`) todo se quedaría en la GPU. Es lo siguiente en rendimiento, pero cambia la ruta crítica del codificador y no se puede comprobar sin un Windows con GPU: va después de las primeras pruebas, con la ruta actual de respaldo.
- **Escalado de calidad**: el compositor escala con filtro bilineal; macOS usa Lanczos y reduce antes las reducciones fuertes. Una pantalla 4K en un lienzo de 1080p puede verse algo menos nítida que en macOS.
- **Elegir la GPU** en portátiles con dos (iGPU y dedicada): hoy se usa la que Windows da por defecto (la primera).
- **Recuperarse sola de un reinicio del controlador de la GPU**: hoy lo avisa y hay que reabrir la app.
- **Vídeos que no se ven**: un vídeo se sigue decodificando aunque la ventana esté oculta y no se emita (macOS deja de decodificar la imagen y solo sigue el audio). Hace falta buscar dentro del archivo al volver, con `IMFSourceReader::SetCurrentPosition`.
- **Ventanas tras reiniciar**: una fuente de ventana se guarda por su identificador (HWND), que cambia al reabrir la app capturada o reiniciar Windows; como en macOS, hay que volver a elegirla.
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

Se activan compilando con `BUTAKE_LIVE_REPO=owner/repo` (el repositorio de GitHub donde publicas las versiones). Cada release tiene que llevar `ButakeLive-X.Y.Z-windows-x64-setup.exe` y `ButakeLive-X.Y.Z-windows-x64-setup.exe.sha256`, tal como los deja el script. La app, instalada con el instalador, avisa de la versión nueva, la descarga, comprueba la suma y la versión del instalador, y al cerrarse lo ejecuta en silencio sobre su carpeta y se vuelve a abrir. Ejecutada con `cargo run` no se actualiza.

## Comprobar Windows desde macOS

Sin un Windows a mano se puede comprobar que el código compila (no enlaza ni ejecuta):

```sh
rustup target add x86_64-pc-windows-msvc
cargo check --target x86_64-pc-windows-msvc --all-targets
```

En macOS faltan dos herramientas de Windows: `llvm-rc`, que compila los recursos (icono, versión y manifiesto de GPUI), y un compilador C con el Windows SDK, que pide `aws-lc-sys`. Para `cargo check` basta con versiones falsas que solo crean archivos vacíos: un `llvm-rc` y un compilador en el `PATH` que creen los archivos de salida, y las variables `CC_x86_64_pc_windows_msvc`, `AR_x86_64_pc_windows_msvc` y `AWS_LC_SYS_NO_ASM=1` (este último solo funciona en debug). Para enlazar o ejecutar hace falta un Windows de verdad o el CI.

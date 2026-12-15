# Butake Live en Windows

Estado del port, cómo compilar y qué falta, en orden.

## Cómo está organizado

El código de la app (`src/`) no sabe en qué sistema corre, salvo en unos pocos `#[cfg]` donde la diferencia se ve (permisos, rutas, atajos). Lo que depende del sistema vive en dos sitios:

- **`crates/platform`**: todo el código `unsafe` y las llamadas al sistema. Cada módulo tiene la misma API en los dos sistemas. En macOS están los archivos de `crates/platform/src/` (frameworks de Apple) y en Windows los de `crates/platform/src/windows/` (Win32 con `windows-sys`). `platform::system` es común (CPU, memoria, idiomas, versión del sistema).
- **`src/engine`**: el motor. Los módulos comunes son iguales en todos los sistemas: `flv`, `rtmp`, `output`, `recorder`, `audio`, `voice`, `enhanced`, `gpu`, `sys`, `keyframe`, `stats`, `device_list` y `capture`. Los que tocan GPU, captura y codificador tienen una versión por sistema con la misma API. En macOS son `src/engine/*.rs` y en Windows `src/engine/windows/*.rs`: `core`, `devices`, `compositor` y `video_encoder`. Las fuentes de navegador, el vídeo y el recorte de fondo (`browser`, `media`, `segment`) aún no existen en Windows.

La app mantiene `#![forbid(unsafe_code)]`: lo nuevo para Windows que necesite `unsafe` va en `crates/platform`, con un comentario `SAFETY` en cada bloque.

## Qué funciona hoy en Windows

- Compila (`cargo check --target x86_64-pc-windows-msvc`). Todavía no se ha ejecutado en un Windows real.
- Interfaz (GPUI tiene backend de Windows: `gpui-pre-windows`), escenas, fuentes, ajustes, importación desde OBS (`%APPDATA%\obs-studio`).
- Cuentas de Twitch y YouTube, chat de los dos y comandos del chat. En Windows el chat de Twitch revisa cada 150 ms si hay mensajes por enviar, porque no hay `UnixStream::pair` para despertarlo antes (ver TODO en `src/twitch/chat.rs`).
- Configuración en `%APPDATA%\ButakeLive\config.json` y registros en `%LOCALAPPDATA%\ButakeLive\Logs\butake-live.log`.
- Lista de pantallas (`EnumDisplayMonitors`), prioridad de hilos, memoria del proceso, espacio libre en disco e idiomas preferidos.
- **Audio** (sin probar en Windows real): lista de micrófonos y el predeterminado, captura del micrófono y del audio del sistema (WASAPI en bucle) hacia el mezclador común, vúmetros, volumen y silencio, filtro de voz, y reapertura si el dispositivo se desconecta o cambia el predeterminado. Se pide a WASAPI float estéreo a 48 kHz con `AUTOCONVERTPCM`, así que Windows convierte el formato del dispositivo. Código en `crates/platform/src/windows/capture.rs` y `src/engine/windows/devices.rs`.
- **Codificador AAC** con el MFT de Media Foundation (`crates/platform/src/windows/aac.rs`): AAC-LC crudo, 96 a 192 kbps (los que admite el de Microsoft) y remuestreo a 44,1 kHz para los destinos que lo piden. Está listo, pero nadie lo usa hasta que exista la emisión (paso 7). Falta medir su retardo real (`leading_frames`, ver TODO).
- **Captura de vídeo** (sin probar en Windows real): pantallas y ventanas con Windows.Graphics.Capture (`crates/platform/src/windows/screen.rs`), lista de ventanas con `EnumWindows`, y cámaras con Media Foundation (`IMFSourceReader` convertido a BGRX, hasta 1080p con el mayor número de fps; `crates/platform/src/windows/camera.rs`). Todo va a texturas de un único dispositivo Direct3D 11 compartido (`d3d.rs`); `platform::cv::PixelBuffer` envuelve una textura. El motor abre y cierra las capturas según la escena, en otro hilo, y reintenta cada 3 s las que fallan. Tampoco hay vídeos ni páginas web como fuente (paso 8), ni capturas en espera para cambiar de escena sin esperar (TODO en `engine/windows/core.rs`).
- Atajos con Ctrl en vez de ⌘.

## Qué falta, en orden

Cada paso deja la app usable y se puede probar por separado.

1. **Probar en Windows real** lo que ya compila: arranque, interfaz, ajustes, cuentas y chat. Arreglar lo que salga.
2. **Pruebas en Windows**: hoy `cargo test` sólo compila en macOS. Las pruebas de UI dependen de `gpui-pre-apple` y algunas del motor usan tipos de CoreVideo. Habría que dejar en Windows las de los módulos comunes (FLV, RTMP, salidas, grabación, mezcla de audio, chat, configuración).
3. ~~**Audio**~~: hecho (micro, audio del sistema, AAC). Queda probarlo en Windows real: que suenen los vúmetros con el micro y con un vídeo de YouTube de fondo, desenchufar y enchufar un micro USB, y cambiar el predeterminado en Configuración.
4. ~~**Captura de vídeo**~~: hecho (pantallas, ventanas y cámaras). Queda probarlo en Windows real; sin compositor, la forma de verlo es el registro («Captura abierta…», «Cámara abierta…») y el aviso de fuentes sin imagen al pulsar «Emitir».
5. ~~**Compositor Direct3D 11 y preview**~~: hecho en parte, sin probar en Windows real. `crates/platform/src/windows/render.rs` dibuja rectángulos con textura o color (opacidad, recorte, esquinas redondeadas, círculo y borde) con shaders HLSL que se compilan al arrancar (`D3DCompile`, incluido en Windows 10/11); `engine/windows/compositor.rs` traduce la escena a esos rectángulos, y un hilo del motor compone cada lienzo a los fps del vídeo mientras la ventana está visible. El preview se lee a la memoria y se pinta con `paint_image` de GPUI: cuesta una copia por frame, pero funciona sin tocar GPUI. Falta: imágenes (WIC), textos y cuenta atrás (DirectWrite), chat y alertas, sombras, transiciones, recorte de fondo, NV12 para el codificador, y pintar la textura sin copia. Lo que sigue es el diseño original del paso:
   **Compositor Direct3D 11** (`engine/windows/compositor.rs`): el equivalente del compositor Metal (capas, recortes, máscaras, bordes, sombras, transiciones), con salida NV12 BT.709 y textos con DirectWrite. Incluye el **preview**: GPUI en Windows dibuja con DirectX 11, así que la textura del programa se puede mostrar sin copiarla (hoy `paint_surface` sólo existe en macOS; ver TODO en `src/ui/main_view.rs`).
6. ~~**Codificador de vídeo**~~: hecho, sin probar en Windows real. `crates/platform/src/windows/h264.rs` busca los MFT H.264 de la GPU (NVENC, AMF, Quick Sync; asíncronos) y, si no hay o fallan, usa el de Microsoft por software. El compositor convierte el programa a NV12 BT.709 en la GPU (`render.rs`, `to_nv12`) y lo pasa por memoria. Baja latencia y sin fotogramas B; la salida Annex B se pasa a AVCC en `src/engine/annexb.rs` (con pruebas). Falta: HEVC, entrada en texturas D3D11 con `IMFDXGIDeviceManager` (sin copia) y medir el uso de CPU y GPU.
7. ~~**Motor**~~: hecho, sin probar en Windows real. `engine/windows/core.rs` emite a varios destinos por RTMP (también el lienzo vertical) y graba en MP4 con los módulos comunes (`hub`, `output`, `rtmp`, `recorder`), como macOS. `Hub` y `AudioFanout` se movieron a `src/engine/hub.rs` para compartirlos. Diferencias con macOS: Twitch Enhanced Broadcasting va como RTMP normal, sin bitrate dinámico y sin recrear el codificador si falla. El `allow(dead_code)` de `src/main.rs` sigue porque esas piezas aún no se usan en Windows.
8. **Extras**: fuentes de navegador con WebView2, vídeo con Media Foundation, recorte de fondo con DirectML o ONNX Runtime, botones extra del ratón (`WH_MOUSE_LL`), uso de GPU por PDH y nombres de monitor con `DisplayConfigGetDeviceInfo`.
9. **Distribución**: instalador firmado (MSIX o Inno Setup), firma Authenticode y actualizaciones propias (`src/update.rs` sólo actualiza en macOS).

Para ver los puntos pendientes en el código: `git grep -n "TODO(windows)"`.

## Compilar en Windows

1. Instala [Rust](https://rustup.rs) (toolchain `stable-x86_64-pc-windows-msvc`).
2. Instala Visual Studio 2022 Build Tools con la carga de trabajo «Desarrollo para el escritorio con C++» (incluye MSVC, el Windows SDK y `rc.exe`, que se usa para incrustar el icono).
3. Clona el repositorio y ejecuta:

   ```powershell
   cargo run            # debug, con consola para ver el registro
   cargo run --release  # sin consola
   ```

Si `aws-lc-sys` (TLS) pide NASM o CMake al compilar, instálalos (`winget install NASM.NASM Kitware.CMake`) y vuelve a compilar.

## Comprobar Windows desde macOS

Sin un Windows a mano, se puede comprobar que el código compila (no enlaza ni ejecuta):

```sh
rustup target add x86_64-pc-windows-msvc
cargo check --target x86_64-pc-windows-msvc
```

En macOS faltan dos herramientas de Windows: `llvm-rc`, que compila los recursos (icono y manifiesto de GPUI), y un compilador C con el Windows SDK, que pide `aws-lc-sys`. Para `cargo check` basta con versiones falsas que sólo crean archivos vacíos: un `llvm-rc` y un compilador en el `PATH` que creen los archivos de salida, y las variables `CC_x86_64_pc_windows_msvc`, `AR_x86_64_pc_windows_msvc` y `AWS_LC_SYS_NO_ASM=1` (este último sólo funciona en debug). Para enlazar o ejecutar hace falta un Windows de verdad (o `cargo-xwin`, que descarga el SDK de Microsoft y obliga a aceptar su licencia).

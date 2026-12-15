<p align="center">
  <img src="docs/icon.png" width="128" height="128" alt="Icono de Butake Live">
</p>

<h1 align="center">Butake Live</h1>

<p align="center">
  <b>Emite en todas partes a la vez. Nativo, en Rust, para macOS y Windows.</b><br>
  Fork de <a href="https://github.com/midudev/midulive">Midulive</a>, de midudev.
</p>

> **Based on Midulive by midudev (https://github.com/midudev/midulive)**

## Qué es

Butake Live es un fork de Midulive, una alternativa nativa a OBS escrita en Rust: varias plataformas a la vez (YouTube, Twitch, Kick, TikTok, Instagram, X, Facebook o cualquier RTMP), lienzo horizontal y vertical a la vez, chat de Twitch y YouTube integrado, grabación MP4 y ajuste del bitrate a la conexión.

El objetivo del fork es **llevarlo a Windows** sin perder lo que funciona en macOS.

## Estado

| | macOS | Windows |
| --- | --- | --- |
| Compila, pruebas y CI | ✅ | ✅ compila; el CI de Windows (pruebas, arranque, instalador) está listo pero aún no se ha ejecutado |
| Interfaz, escenas y ajustes | ✅ | ✅ |
| Cuentas de Twitch/YouTube y chat | ✅ | ✅ |
| Micrófono, audio del sistema y vúmetros | ✅ | ✅ (WASAPI) |
| Pantallas, ventanas y cámaras | ✅ | ✅ (Graphics.Capture y Media Foundation) |
| Imágenes, textos, cuenta atrás, chat y alertas en pantalla | ✅ | ✅ (WIC, Direct2D y DirectWrite) |
| Vídeos locales | ✅ | ✅ (Media Foundation) |
| Compositor, transiciones y preview | ✅ (Metal) | ✅ (Direct3D 11) |
| Codificadores | ✅ (VideoToolbox, AudioToolbox) | ✅ (Media Foundation H.264 y AAC; GPU o software) |
| Emitir, grabar y bitrate dinámico | ✅ | ✅ |
| Instalador y actualizaciones | ✅ | ✅ (Inno Setup, sin firma Authenticode) |
| Páginas web como fuente | ✅ | ❌ (WebView2, pendiente) |
| Quitar el fondo | ✅ (Vision) | ❌ |
| Twitch Enhanced Broadcasting, HEVC | ✅ | ❌ (va por RTMP normal y H.264) |

**Windows todavía no se ha probado en un equipo real**: solo compila y pasa las comprobaciones automáticas. La guía de prueba está en [docs/WINDOWS-PRUEBAS.md](docs/WINDOWS-PRUEBAS.md) y los detalles en [docs/WINDOWS.md](docs/WINDOWS.md).

## Compilar

### macOS

```sh
cargo run --release
```

Requiere macOS 14 o posterior con Apple Silicon. Más detalles en [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

### Windows

Requisitos: [Rust](https://rustup.rs) con la toolchain `x86_64-pc-windows-msvc`, Visual Studio 2022 Build Tools con «Desarrollo para el escritorio con C++» (MSVC y Windows SDK) y NASM. Para el instalador, Inno Setup 6 y `scripts\package-windows.ps1`.

```powershell
cargo run --release
```

Más detalles en [docs/WINDOWS.md](docs/WINDOWS.md).

### Credenciales de Twitch y YouTube

Iniciar sesión con Twitch o YouTube necesita apps OAuth propias. Ponlas en `.env.local` (git lo ignora):

```sh
BUTAKE_LIVE_TWITCH_CLIENT_ID=...
BUTAKE_LIVE_YOUTUBE_CLIENT_ID=...
BUTAKE_LIVE_YOUTUBE_CLIENT_SECRET=...
```

Para las actualizaciones automáticas hay que fijar al compilar `BUTAKE_LIVE_REPO` (`owner/repo` de GitHub donde publicas las versiones); en macOS, además, `BUTAKE_LIVE_TEAM_ID` (equipo de Apple que las firma). Sin ellos la app no busca actualizaciones, así que nunca instala versiones de otro proyecto.

## Cambios respecto a Midulive

Fork de Midulive 0.4.0 (commit `577a8e7`, 14-12-2026), modificado desde el 15-12-2026:

- Nombre, icono e identificador propios (`cl.butake.live`), como exigen [NOTICE.md](NOTICE.md) y [TRADEMARKS.md](TRADEMARKS.md).
- La ventana «Acerca de» muestra la atribución a Midulive.
- El actualizador queda desactivado si no se configura (antes apuntaba a las versiones y al certificado de midudev).
- `crates/platform` es ahora la frontera entre sistemas: mismos módulos en macOS y Windows.
- El motor separa lo común (RTMP, FLV, MP4, mezcla de audio, Enhanced Broadcasting, estadísticas) de lo propio de cada sistema.
- En Windows: micrófono y audio del sistema con WASAPI y AAC con Media Foundation; pantallas y ventanas con Windows.Graphics.Capture, y cámaras y vídeos con Media Foundation, sobre un dispositivo Direct3D 11 compartido; imágenes, textos, chat y alertas con WIC, Direct2D y DirectWrite; compositor Direct3D 11 con sombras, transiciones y preview; codificador H.264 de Media Foundation que se recrea si falla; emisión, grabación y bitrate dinámico con los módulos comunes; botones extra del ratón, uso de GPU y nombres de monitor; instalador de Inno Setup con actualizaciones; atajos con Ctrl, registros en `%LOCALAPPDATA%\ButakeLive\Logs`, icono y versión en el `.exe`, sin ventana de consola en release.

## Licencia

Software libre bajo la [GNU GPL v3](LICENSE), con los [términos adicionales](NOTICE.md) del proyecto original:

- **Atribución**: todo trabajo basado en Midulive tiene que decir *"Based on Midulive by midudev"* en su ventana «Acerca de».
- **Nombre e icono**: los forks usan nombre e icono propios. Ver [TRADEMARKS.md](TRADEMARKS.md).

Copyright © 2026 Miguel Ángel Durán (midudev) por el código original. Las licencias de terceros están en [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md). Los logos de las plataformas son marcas de sus dueños.

## Gracias

A midudev por Midulive, y a [OBS Studio](https://obsproject.com) por más de una década haciendo libre la emisión en directo.

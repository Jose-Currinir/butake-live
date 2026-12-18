# Midulive en Windows

Esta rama integra el [motor de Oscar Garcia](https://github.com/ElegantCatterpillar/midulive/tree/fba2fa9) con la rama de Windows de José Curriñir. Es una propuesta para revisión. No es una distribución oficial.

## Compilar en Windows

En Windows 10 2004 o posterior (x64), instala Rust estable MSVC, Visual Studio Build Tools con desarrollo de escritorio C++, el SDK de Windows, NASM y WebView2. Incluye NASM en el PATH. Desde PowerShell en la raíz del repositorio ejecuta

```powershell
cargo check --locked --all-targets
cargo test --locked -p midulive -p midulive-platform-windows
cargo run --release
```

Las pruebas de captura y audio necesitan una sesión interactiva y dispositivos disponibles. Consulta la [guía de pruebas](WINDOWS-PRUEBAS.md) para comprobar la cámara, una grabación y una emisión real. Los volcados de error pueden contener datos privados. Revisa su contenido antes de compartirlos.

## Motor y pruebas de rendimiento

El código nativo está en `crates/platform/windows`. El compositor usa Direct3D 11 y entrega superficies NV12 a Media Foundation cuando el dispositivo lo permite. El modelo de MediaPipe para quitar el fondo se ejecuta con Windows ML y puede usar la CPU si la GPU no está disponible. Los créditos figuran en [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md).

Para medir el coste del preview, repite la misma escena con y sin `--no-preview`. Usa `--no-record` con un destino RTMP de prueba para aislar el coste de la emisión. Registra GPU, controlador, resolución, fps, CPU y fotogramas perdidos.

## Paquetes

`scripts/package.ps1` compila el ZIP portátil y calcula su SHA-256. Permite firmar el ejecutable mediante `MIDULIVE_SIGN_THUMBPRINT`. Para crear el instalador por usuario, instala Inno Setup 6 y ejecuta `scripts/package-windows.ps1`. La CI comprueba el arranque, la instalación y la desinstalación. No publica versiones.

El actualizador de paquetes ZIP requiere un publicador configurado y una firma válida. El instalador de Inno Setup se actualiza manualmente ejecutando la versión siguiente.

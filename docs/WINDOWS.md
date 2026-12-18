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

Para comparar tres grabaciones sintéticas con el mismo movimiento y tono de prueba ejecuta desde la raíz después de compilar en release

```powershell
./scripts/benchmark-windows.ps1 -Seconds 30
./scripts/benchmark-windows.ps1 -Seconds 30 -FullHD -Av1
```

El primer comando usa H.264 a 720p30. Cada ejecución compara la vista previa del motor, la grabación sin vista previa y la vista previa con conversión a BGRA. Esta última mide la preparación de cada imagen nueva para la interfaz, sin subir texturas a la ventana. La escena mueve una figura diez veces por segundo y mantiene la cadencia de grabación indicada. Cada opción es independiente. `-FullHD` activa 1080p60 y `-Av1` exige un codificador AV1 por hardware. Los JSON de `dist/performance` guardan una muestra por segundo. La tabla omite el primer segundo al promediar CPU y fps. La GPU corresponde al sistema y puede ser nula. La CI comprueba que avanza la codificación, que se escribe el archivo y que la vista previa responde al ajuste. Los tiempos de una máquina virtual no predicen el rendimiento de una GPU física.

## Audio por aplicación y AV1

En Ajustes → Audio activa el sonido del sistema y selecciona una aplicación abierta. El canal captura el árbol del proceso elegido. Para comprobarlo reproduce tonos diferentes en dos aplicaciones, cierra la seleccionada y vuelve a abrirla. Solo debe oírse su tono, con silencio durante el cierre. Vuelve a elegir todo el sistema para recuperar la mezcla. Se necesita [captura por proceso de Windows](https://learn.microsoft.com/en-us/windows/win32/api/audioclientactivationparams/ne-audioclientactivationparams-process_loopback_mode) y acceso al ejecutable.

AV1 requiere un controlador que exponga un codificador AV1 de Media Foundation. Prueba primero una grabación MP4 independiente y comprueba vídeo, audio y búsqueda en un reproductor AV1. Para emitir usa YouTube o un servidor personalizado compatible con Enhanced RTMP y AV1. Si el codificador no abre, elige H.264.

## Paquetes

`scripts/package.ps1` compila el ZIP portátil y calcula su SHA-256. Permite firmar el ejecutable mediante `MIDULIVE_SIGN_THUMBPRINT`. Para crear el instalador por usuario, instala Inno Setup 6 y ejecuta `scripts/package-windows.ps1`. La CI comprueba el arranque, la instalación y la desinstalación. No publica versiones.

El actualizador de paquetes ZIP requiere un publicador configurado y una firma válida. El instalador de Inno Setup se actualiza manualmente ejecutando la versión siguiente.

/// Ajustes que se incrustan al compilar (los leen `option_env!`). No van en el
/// código: cada build usa los suyos, del entorno o de `.env.local` (ignorado por git).
const BUILD_SETTINGS: [&str; 5] =
    ["BUTAKE_LIVE_TWITCH_CLIENT_ID", "BUTAKE_LIVE_YOUTUBE_CLIENT_ID", "BUTAKE_LIVE_YOUTUBE_CLIENT_SECRET", "BUTAKE_LIVE_KICK_CLIENT_ID", "BUTAKE_LIVE_KICK_CLIENT_SECRET"];

fn main() {
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());

    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        // Incrusta Info.plist en el binario para que macOS muestre los diálogos de
        // permisos (cámara, micrófono) también al ejecutar con `cargo run`, sin bundle.
        Ok("macos") => {
            let plist = root.join("resources/Info.plist");
            println!("cargo:rerun-if-changed={}", plist.display());
            println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}", plist.display());
        }
        // Icono y datos de versión del .exe. El manifiesto (DPI, controles
        // comunes) lo incrusta GPUI (feature `windows-manifest`).
        Ok("windows") => {
            // La versión sale de Cargo.toml: se genera el .rc con ella en OUT_DIR.
            let template = root.join("resources/windows/butake-live.rc");
            let icon = root.join("resources/windows/butake-live.ico");
            println!("cargo:rerun-if-changed={}", template.display());
            println!("cargo:rerun-if-changed={}", icon.display());
            let version = std::env::var("CARGO_PKG_VERSION").unwrap();
            let numbers: Vec<&str> = version.split(['.', '-']).take(3).collect();
            let rc = std::fs::read_to_string(&template)
                .expect("butake-live.rc")
                .replace("0,4,0,0", &format!("{},0", numbers.join(",")))
                .replace("\"0.4.0\"", &format!("\"{version}\""));
            // Junto al icono, para que la ruta relativa del .rc lo encuentre.
            let dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
            std::fs::copy(&icon, dir.join("butake-live.ico")).expect("copiar el icono");
            let out = dir.join("butake-live.rc");
            std::fs::write(&out, rc).expect("escribir butake-live.rc");
            embed_resource::compile(&out, embed_resource::NONE).manifest_optional().expect("recursos de Windows");
        }
        _ => {}
    }

    // Lo que ya viene en el entorno manda sobre `.env.local`. Si el archivo no
    // existe no se vigila (Cargo recompilaría siempre): tras crearlo, `touch build.rs`.
    for key in BUILD_SETTINGS {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let env_file = root.join(".env.local");
    let Ok(text) = std::fs::read_to_string(&env_file) else { return };
    println!("cargo:rerun-if-changed={}", env_file.display());
    for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim().trim_matches('"'));
        if BUILD_SETTINGS.contains(&key) && !value.is_empty() && std::env::var_os(key).is_none() {
            println!("cargo:rustc-env={key}={value}");
        }
    }
}

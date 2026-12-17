//! Twitch Enhanced Broadcasting en Windows, como en macOS: la configuración se
//! pide a Twitch en segundo plano, se abre un codificador por calidad y una
//! única conexión multipista. Aquí el compositor escala el lienzo a cada
//! calidad al convertirlo a NV12 (en macOS lo hace VideoToolbox) y salta los
//! ticks de las calidades con menos fps. Si algo falla, Twitch emite como
//! cualquier otro destino.

use super::{Engine, Hub, Session, Target, ix};
use crate::config::{Canvas, Config, Destination, EncoderKind, RateControl};
use crate::engine::enhanced::{self, CanvasInfo, EnhancedState, Interleaver, Plan};
use crate::engine::flv::{self, StreamInfo};
use crate::engine::governor::Governor;
use crate::engine::gpu::EncoderStatus;
use crate::engine::output::{BroadcastOptions, Broadcaster, DestState};
use crate::engine::stats::{DestStats, Stats};
use crate::engine::video_encoder::{KeyframeClock, KeyframeRequester, VideoEncoder, VideoEncoderConfig};
use crate::i18n::tr;
use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Las calidades de Twitch y su conexión.
pub(super) struct Enhanced {
    dest_id: u64,
    /// Con qué se arrancó: para volver a empezar si la conexión no se recupera.
    dest: Destination,
    config: Config,
    tracks: Vec<Track>,
    pub(super) hub: Arc<Hub>,
    /// Lienzos que usa.
    canvases: [Option<(u32, u32)>; 2],
    governor: Option<Mutex<Governor>>,
}

struct Track {
    canvas: Canvas,
    encoder: Arc<VideoEncoder>,
    kind: EncoderKind,
    width: u32,
    height: u32,
    kbps: u32,
    divisor: u32,
}

/// Estado compartido con el hilo que pide la configuración.
#[derive(Default)]
pub(super) struct Shared {
    /// Serializa la instalación (incluido el fallback RTMP) con la parada.
    pub(super) installing: Mutex<()>,
    /// Destino de Twitch que espera su configuración.
    pending: Mutex<Option<u64>>,
    state: Mutex<Option<EnhancedState>>,
    /// Cambia al detener la emisión: invalida las configuraciones en vuelo.
    generation: AtomicU64,
}

impl Enhanced {
    pub(super) fn uses_vertical(&self) -> bool {
        self.canvases[1].is_some()
    }

    /// Lo que el compositor tiene que codificar para Twitch.
    pub(super) fn targets(&self) -> impl Iterator<Item = Target> + '_ {
        self.tracks.iter().map(|t| Target {
            canvas: t.canvas,
            encoder: t.encoder.clone(),
            hub: Some(self.hub.clone()),
            size: (t.width & !1, t.height & !1),
            divisor: t.divisor,
            twitch: true,
        })
    }
}

impl Session {
    /// Para la conexión multipista y suelta sus codificadores.
    pub(super) fn stop_enhanced(&mut self) {
        if let Some(e) = self.enhanced.take() {
            if let Some(b) = e.hub.broadcaster.write().take() {
                b.stop();
            }
            self.audio.remove(&e.hub);
        }
    }
}

impl Shared {
    /// Si `id` seguía esperando su configuración en la emisión `generation`,
    /// deja de esperar y devuelve `true`.
    fn take_pending(&self, id: u64, generation: u64) -> bool {
        let mut pending = self.pending.lock();
        if *pending == Some(id) && self.generation.load(Ordering::Acquire) == generation {
            *pending = None;
            true
        } else {
            false
        }
    }

    /// Al detener la emisión.
    pub(super) fn reset(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        *self.pending.lock() = None;
        *self.state.lock() = None;
    }

    /// Al quitar el destino de la emisión. `true` si estaba esperando.
    fn cancel(&self, id: u64) -> bool {
        let mut pending = self.pending.lock();
        if *pending == Some(id) {
            *pending = None;
            *self.state.lock() = None;
            true
        } else {
            false
        }
    }
}

/// Lienzos que se ofrecen a Twitch: el principal y, con Dual Format, el vertical.
fn canvases(dest: &Destination, config: &Config, fps: u32) -> Vec<CanvasInfo> {
    let video = &config.video;
    let mut canvases = vec![CanvasInfo { canvas: Canvas::Main, width: video.width, height: video.height, fps }];
    if dest.enhanced_vertical && config.vertical.enabled {
        canvases.push(CanvasInfo { canvas: Canvas::Vertical, width: config.vertical.width, height: config.vertical.height, fps });
    }
    canvases
}

impl Engine {
    /// Empieza a emitir a `dest` con Enhanced Broadcasting. La configuración se
    /// pide en otro hilo; mientras, el destino aparece como «conectando».
    pub(super) fn start_enhanced(&self, dest: &Destination, config: &Config) {
        let shared = &self.inner.enhanced;
        *shared.pending.lock() = Some(dest.id);
        *shared.state.lock() = Some(EnhancedState::Preparing);
        let generation = shared.generation.load(Ordering::Acquire);
        let id = dest.id;
        let (engine, dest, config) = (self.clone(), dest.clone(), config.clone());
        let spawned = std::thread::Builder::new().name("butake-live-twitch-enhanced".into()).spawn(move || {
            let offered = canvases(&dest, &config, config.video.fps.max(1));
            let plan = enhanced::request(dest.key.trim(), &offered);
            engine.install_enhanced(&dest, &config, plan, generation);
        });
        if let Err(e) = spawned {
            log::warn!("No se pudo lanzar Enhanced Broadcasting: {e}");
            self.inner.enhanced.cancel(id);
        }
    }

    fn install_enhanced(&self, dest: &Destination, config: &Config, plan: Result<Plan>, generation: u64) {
        let install = self.inner.enhanced.installing.lock();
        // Se detuvo la emisión o se quitó el destino mientras tanto.
        if !self.inner.enhanced.take_pending(dest.id, generation) {
            return;
        }
        let built = plan.and_then(|plan| {
            self.build_enhanced(dest, config, &plan)?;
            Ok(plan)
        });
        let error = match built {
            Ok(plan) => {
                log::info!("Twitch Enhanced Broadcasting: {}", plan.summary());
                *self.inner.enhanced.state.lock() = Some(EnhancedState::Active { summary: plan.summary(), warning: plan.warning });
                if self.inner.enhanced.generation.load(Ordering::Acquire) != generation {
                    // Sin el cerrojo: `remove_destination` vuelve a tomarlo.
                    drop(install);
                    self.remove_destination(dest.id);
                }
                return;
            }
            Err(error) => {
                self.end_idle_pipelines();
                error
            }
        };
        // Sin Enhanced Broadcasting, Twitch emite como cualquier otro destino:
        // con el codificador de su lienzo si cumple los límites de Twitch (H.264
        // y su bitrate máximo) y, si no, con uno propio en H.264 a ese máximo.
        let reason = format!("{error:#}");
        log::warn!("Twitch Enhanced Broadcasting no disponible: {reason}");
        *self.inner.enhanced.state.lock() = Some(EnhancedState::Fallback(reason));
        let out = &config.output;
        let fits = !out.encoder.is_hevc() && config.canvas_bitrate(Canvas::Main) <= dest.platform.max_bitrate_kbps();
        let added = if fits {
            self.add_regular_destination(dest, config)
        } else {
            let plan = fallback_plan(dest, config);
            log::info!("{}: codificador propio de {} kbps (el lienzo supera su máximo o va en HEVC)", dest.name, plan.total_kbps());
            self.build_enhanced(dest, config, &plan).or_else(|e| {
                self.end_idle_pipelines();
                log::warn!("{}: {e:#}; se usa el codificador del lienzo", dest.name);
                self.add_regular_destination(dest, config)
            })
        };
        if let Err(e) = added {
            log::warn!("{}: {e:#}", dest.name);
        }
        // Si la emisión se detuvo justo ahora, no se deja nada en marcha.
        if self.inner.enhanced.generation.load(Ordering::Acquire) != generation {
            drop(install);
            self.remove_destination(dest.id);
        }
    }

    fn build_enhanced(&self, dest: &Destination, config: &Config, plan: &Plan) -> Result<()> {
        let fps = config.video.fps.max(1);
        let out = &config.output;
        let first = plan.tracks.first().context(tr("Twitch no ha devuelto calidades", "Twitch returned no quality levels"))?;
        let first_div = first.divisor.max(1);
        let hub = Arc::new(Hub { interleaver: Some(Mutex::new(Interleaver::new(plan.tracks.len()))), ..Hub::default() });
        let mut tracks = Vec::with_capacity(plan.tracks.len());
        let mut sizes: [Option<(u32, u32)>; 2] = [None, None];
        // Todas las calidades ponen sus keyframes en los mismos frames.
        let keyframes = KeyframeClock::new();
        // Los codificadores se abren fuera de `session.lock()` para no frenar
        // `Engine::stats()` en la interfaz.
        for (track, t) in plan.tracks.iter().enumerate() {
            let divisor = t.divisor.max(1);
            let cfg = VideoEncoderConfig {
                width: t.width,
                height: t.height,
                fps: (fps / divisor).max(1),
                bitrate_kbps: t.kbps,
                keyframe_sec: t.keyint_sec,
                kind: t.kind,
                profile: t.profile,
                rate_control: RateControl::Cbr,
                real_time: true,
                quality: None,
            };
            let sink_hub = hub.clone();
            let encoder = VideoEncoder::new_in_group(
                &cfg,
                track as u8,
                config.canvas_size(t.canvas),
                Box::new(move |pkt| sink_hub.push(&pkt)),
                keyframes.clone(),
            )
            .with_context(|| trf!("No se pudo crear el codificador de {}×{}", "Could not create the {}×{} encoder", t.width, t.height))?;
            sizes[ix(t.canvas)] = Some(config.canvas_size(t.canvas));
            // Puede ser H.264 aunque Twitch pidiera HEVC (la tarjeta no lo tiene):
            // cada paquete multipista lleva el FourCC de su códec.
            let kind = if t.kind.is_hevc() && !encoder.is_hevc() { EncoderKind::H264Hardware } else { t.kind };
            tracks.push(Track { canvas: t.canvas, encoder: Arc::new(encoder), kind, width: t.width, height: t.height, kbps: t.kbps, divisor });
        }
        hub.push(&flv::metadata_packet(&StreamInfo {
            width: first.width,
            height: first.height,
            fps: (fps / first_div).max(1),
            video_kbps: first.kbps,
            audio_kbps: out.audio_bitrate_kbps,
            hevc: tracks.first().is_some_and(|t| t.encoder.is_hevc()),
        }));
        let target = Destination { server: plan.server.clone(), key: plan.key.clone(), ..dest.clone() };
        let options = BroadcastOptions {
            // Sin `fourCcList`: cada paquete multipista lleva el FourCC de su códec.
            hevc: false,
            auto_reconnect: out.auto_reconnect,
            // Unos 35 s de reintentos; después se pide otra configuración a
            // Twitch (su autorización puede haber caducado) y se empieza de nuevo.
            max_reconnect_attempts: Some(out.max_reconnect_attempts.min(6)),
            video_tracks: tracks.len(),
        };
        let vertical = sizes[ix(Canvas::Vertical)];
        let mut guard = self.inner.session.lock();
        let session = self.ensure_session(&mut guard, config)?;
        session.audio.add(&hub);
        let headers = hub.headers.lock().clone();
        let broadcaster =
            Broadcaster::start(self.inner.output_workers.clone(), &[target], options, headers, keyframe_requester(&tracks));
        *hub.broadcaster.write() = Some(broadcaster);
        hub.sync_headers();
        let governor = out.dynamic_bitrate.then(|| Mutex::new(Governor::new(plan.total_kbps(), tracks.len())));
        session.enhanced =
            Some(Enhanced { dest_id: dest.id, dest: dest.clone(), config: config.clone(), tracks, hub, canvases: sizes, governor });
        self.publish_encoding(Some(session));
        drop(guard);
        // Dual Format: el lienzo vertical se compone aunque ningún otro destino lo use.
        if let Some(size) = vertical {
            let changed = {
                let mut current = self.inner.vertical.lock();
                current.replace(size) != Some(size)
            };
            if changed {
                self.sync_captures();
            }
        }
        Ok(())
    }

    /// Si la conexión de Enhanced Broadcasting agotó sus reintentos (la ingesta
    /// de Twitch caída un rato o una autorización caducada), la rehace desde
    /// cero: pide otra configuración a Twitch y vuelve a conectar. Barato.
    pub(super) fn revive_enhanced(&self) {
        let _install = self.inner.enhanced.installing.lock();
        if !self.is_streaming() {
            return;
        }
        let (dest, config) = {
            let mut guard = self.inner.session.lock();
            let Some(session) = guard.as_mut() else { return };
            let Some(e) = session.enhanced.as_ref() else { return };
            if !e.config.output.auto_reconnect {
                return;
            }
            let failed = e.hub.broadcaster.read().as_ref()
                .is_some_and(|b| b.statuses().iter().any(|s| matches!(s.state(), DestState::Failed(_))));
            if !failed {
                return;
            }
            let revived = (e.dest.clone(), e.config.clone());
            session.stop_enhanced();
            // Si no, el compositor seguiría codificando las calidades retiradas.
            self.publish_encoding(Some(session));
            revived
        };
        log::warn!("{}: la conexión no se recuperó; se vuelve a pedir la configuración a Twitch", dest.name);
        self.start_enhanced(&dest, &config);
    }

    /// Quita Twitch con Enhanced Broadcasting si es `id`. `true` si lo era.
    pub(super) fn remove_enhanced(&self, id: u64) -> bool {
        let _install = self.inner.enhanced.installing.lock();
        if self.inner.enhanced.cancel(id) {
            return true;
        }
        let mut guard = self.inner.session.lock();
        let Some(session) = guard.as_mut() else { return false };
        if session.enhanced.as_ref().is_none_or(|e| e.dest_id != id) {
            return false;
        }
        session.stop_enhanced();
        self.publish_encoding(Some(session));
        *self.inner.enhanced.state.lock() = None;
        true
    }

    /// Codificadores, destinos y estado de Enhanced Broadcasting para las estadísticas.
    pub(super) fn enhanced_stats(&self, session: Option<&Session>, stats: &mut Stats) {
        if let Some(e) = session.and_then(|s| s.enhanced.as_ref()) {
            for t in &e.tracks {
                stats.frames_encoded += t.encoder.frames_encoded();
                stats.frames_failed += t.encoder.frames_failed();
                stats.encoders.push(EncoderStatus {
                    canvas: t.canvas,
                    kind: t.kind,
                    hardware: t.encoder.hardware(),
                    detail: Some(format!("Twitch {}×{} · {}", t.width, t.height, t.encoder.name())),
                });
            }
            if let Some(b) = e.hub.broadcaster.read().as_ref() {
                super::add_destinations(stats, b);
            }
        }
        if let Some(id) = *self.inner.enhanced.pending.lock() {
            stats.dests.push(DestStats { id, state: Some(DestState::Connecting), kbps: 0, dropped_frames: 0, total_frames: 0 });
        }
        stats.enhanced = self.inner.enhanced.state.lock().clone();
    }
}

/// Twitch sin Enhanced Broadcasting, con su propio codificador H.264 al
/// bitrate del lienzo principal limitado al máximo de Twitch (una pista: va
/// como RTMP normal).
fn fallback_plan(dest: &Destination, config: &Config) -> Plan {
    let out = &config.output;
    let kind = if out.encoder == EncoderKind::H264Software { EncoderKind::H264Software } else { EncoderKind::H264Hardware };
    Plan {
        server: dest.server.clone(),
        key: dest.key.clone(),
        tracks: vec![enhanced::TrackPlan {
            canvas: Canvas::Main,
            width: config.video.width,
            height: config.video.height,
            kind,
            profile: out.profile,
            kbps: config.canvas_bitrate(Canvas::Main).min(dest.platform.max_bitrate_kbps()),
            keyint_sec: out.keyframe_interval_sec.clamp(1, 10),
            divisor: 1,
        }],
        warning: None,
    }
}

/// Bitrate dinámico de las calidades de Twitch: todas a la vez, en proporción.
pub(super) fn adapt_enhanced(session: &Session, now: Instant) {
    let Some(e) = &session.enhanced else { return };
    let Some(governor) = &e.governor else { return };
    let broadcaster = e.hub.broadcaster.read();
    let Some(broadcaster) = broadcaster.as_ref() else { return };
    let samples = broadcaster.queue_samples();
    let current: u32 = e.tracks.iter().map(|t| t.encoder.bitrate_kbps()).sum();
    if let Some(total) = governor.lock().step(&samples, current, now) {
        // Al menos 100 kbps por pista; el resto se reparte en proporción y se
        // conserva el sobrante de cada redondeo.
        let mut available = total.saturating_sub(100 * e.tracks.len() as u32);
        let mut weight: u64 = e.tracks.iter().map(|t| u64::from(t.kbps.saturating_sub(100))).sum();
        for t in &e.tracks {
            let share = u64::from(t.kbps.saturating_sub(100));
            let extra = (u64::from(available) * share).checked_div(weight).unwrap_or(0) as u32;
            let kbps = 100 + extra;
            if kbps != t.encoder.bitrate_kbps() {
                t.encoder.set_bitrate(kbps);
            }
            available -= extra;
            weight -= share;
        }
        log::info!("Bitrate dinámico (Twitch, {} calidades): {current} → {total} kbps", e.tracks.len());
    }
}

/// Cualquier petición va a todas las calidades: Twitch cambia de calidad en
/// los keyframes y deben caer en el mismo frame en todas.
fn keyframe_requester(tracks: &[Track]) -> KeyframeRequester {
    let encoders: Vec<_> = tracks.iter().map(|t| Arc::downgrade(&t.encoder)).collect();
    Arc::new(move |_track, need| {
        for encoder in encoders.iter().filter_map(std::sync::Weak::upgrade) {
            encoder.request(need);
        }
    })
}

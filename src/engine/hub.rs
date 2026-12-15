//! Reparto de los paquetes codificados de un lienzo a sus destinos y a la
//! grabación, y del audio (codificado una vez) a todos los lienzos. Común a
//! macOS y Windows.

use super::enhanced::Interleaver;
use super::flv::{self, MediaPacket};
use super::output::{Broadcaster, Headers};
use super::recorder::Recorder;
use parking_lot::{Mutex, RwLock};
use std::sync::Arc;
use std::time::Instant;

/// Recibe los paquetes codificados de un lienzo y los reparte a directo y grabación.
#[derive(Default)]
pub(super) struct Hub {
    pub(super) interleaver: Option<Mutex<Interleaver>>,
    pub(super) headers: Mutex<Headers>,
    pub(super) broadcaster: RwLock<Option<Broadcaster>>,
    pub(super) recorder: RwLock<Option<Recorder>>,
}

impl Hub {
    pub(super) fn push(&self, pkt: &MediaPacket) {
        if let Some(interleaver) = &self.interleaver
            && pkt.kind != flv::PacketKind::Script
        {
            // Se conserva el orden también cuando AAC y VideoToolbox llaman desde hilos distintos.
            let mut interleaver = interleaver.lock();
            let late_video = |track| {
                if let Some(output) = self.broadcaster.read().as_ref() {
                    output.late_video(track);
                }
            };
            interleaver.push_with(pkt.clone(), Instant::now(), late_video, |ready| self.forward(&ready));
        } else {
            self.forward(pkt);
        }
    }

    pub(super) fn forward(&self, pkt: &MediaPacket) {
        if pkt.header {
            self.headers.lock().update(pkt);
        }
        if let Some(b) = self.broadcaster.read().as_ref() {
            b.push(pkt);
        }
        if let Some(r) = self.recorder.read().as_ref() {
            r.push(pkt);
        }
    }

    pub(super) fn idle(&self) -> bool {
        self.broadcaster.read().is_none() && self.recorder.read().is_none()
    }

    /// Tras instalar un reparto o una grabación con una copia de las cabeceras:
    /// le pasa las que llegaron entre la copia y la instalación. Sin esto, un
    /// destino o un MP4 podían quedarse sin la del vídeo para siempre.
    pub(super) fn sync_headers(&self) {
        // Copia fuera del cerrojo: `add_regular_destination` toma los dos al revés.
        let headers = self.headers.lock().clone();
        if let Some(b) = self.broadcaster.read().as_ref() {
            b.adopt_headers(&headers);
        }
        if let Some(r) = self.recorder.read().as_ref() {
            // La grabación conserva la primera cabecera de cada tipo e ignora las repetidas.
            for pkt in headers.video.iter().chain(&headers.audio) {
                r.push(pkt);
            }
        }
    }
}

/// Reparte el audio (codificado una vez) a los lienzos que están en marcha.
#[derive(Default)]
pub(super) struct AudioFanout {
    hubs: RwLock<Vec<Arc<Hub>>>,
    /// Cabecera AAC: la necesita cualquier lienzo que arranque más tarde.
    header: Mutex<Option<MediaPacket>>,
}

impl AudioFanout {
    pub(super) fn push(&self, pkt: MediaPacket) {
        if pkt.track != 0 {
            // A otra frecuencia: sólo para los destinos que la piden, nunca para la
            // grabación ni para Enhanced Broadcasting.
            for hub in self.hubs.read().iter().filter(|h| h.interleaver.is_none()) {
                if let Some(b) = hub.broadcaster.read().as_ref() {
                    b.push(&pkt);
                }
            }
            return;
        }
        if pkt.header {
            *self.header.lock() = Some(pkt.clone());
        }
        for hub in self.hubs.read().iter() {
            hub.push(&pkt);
        }
    }

    pub(super) fn add(&self, hub: &Arc<Hub>) {
        let mut hubs = self.hubs.write();
        if let Some(header) = self.header.lock().clone() {
            hub.push(&header);
        }
        hubs.push(hub.clone());
    }

    pub(super) fn remove(&self, hub: &Arc<Hub>) {
        self.hubs.write().retain(|h| !Arc::ptr_eq(h, hub));
    }
}


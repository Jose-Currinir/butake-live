//! Codificador de vídeo en Windows.
//!
//! TODO(windows): H.264/HEVC por hardware con Media Foundation (MFT de
//! NVENC, AMF o Quick Sync según la GPU, `MF_TRANSFORM_ASYNC`), entrada NV12 en
//! texturas D3D11 a través de `IMFDXGIDeviceManager`, sin copias a la CPU.

pub use super::keyframe::{KeyframeNeed, KeyframeRequester};

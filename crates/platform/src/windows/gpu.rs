//! Uso de la GPU en Windows: el contador «GPU Engine(*)\Utilization
//! Percentage» (PDH), el mismo que enseña el Administrador de tareas.

use std::sync::Mutex;
use std::collections::HashMap;
use windows_sys::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
};

struct Query {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    /// La primera lectura sólo sirve de referencia.
    primed: bool,
}

// SAFETY: los handles de PDH se pueden usar desde cualquier hilo; aquí siempre
// bajo el cerrojo de `QUERY`.
unsafe impl Send for Query {}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: consulta abierta por `Query::open`.
        unsafe { PdhCloseQuery(self.query) };
    }
}

impl Query {
    fn open() -> Option<Self> {
        let mut query: PDH_HQUERY = std::ptr::null_mut();
        // SAFETY: salida local; sin fuente de datos (contadores en vivo).
        if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
            return None;
        }
        let path: Vec<u16> = r"\GPU Engine(*)\Utilization Percentage".encode_utf16().chain([0]).collect();
        let mut counter: PDH_HCOUNTER = std::ptr::null_mut();
        // SAFETY: consulta recién abierta y ruta terminada en nulo.
        if unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) } != 0 {
            // SAFETY: consulta abierta arriba.
            unsafe { PdhCloseQuery(query) };
            return None;
        }
        Some(Self { query, counter, primed: false })
    }

    /// Porcentaje del motor más ocupado de la GPU más ocupada desde la lectura anterior.
    fn sample(&mut self) -> Option<f32> {
        // SAFETY: consulta válida.
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        if !std::mem::replace(&mut self.primed, true) {
            return None;
        }
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: primera llamada sólo para saber el tamaño.
        let status = unsafe {
            PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut())
        };
        if status != PDH_MORE_DATA || size == 0 {
            return Some(0.0);
        }
        // Los nombres van detrás de los elementos, en el mismo búfer: se
        // reservan en u64 para que los elementos queden alineados.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: `buf` tiene los `size` bytes pedidos.
        if unsafe { PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) } != 0 {
            return None;
        }
        // Suma por (GPU, tipo de motor) los de todos los procesos.
        let mut engines: HashMap<String, f64> = HashMap::new();
        for i in 0..count as usize {
            // SAFETY: PDH escribió `count` elementos y sus nombres en `buf`.
            let item = unsafe { &*items.add(i) };
            if item.FmtValue.CStatus != 0 || item.szName.is_null() {
                continue;
            }
            // SAFETY: nombre terminado en nulo dentro de `buf`.
            let name = unsafe {
                let len = (0..).take_while(|&k| *item.szName.add(k) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, len))
            };
            // pid_1234_luid_0x0_0xABCD_phys_0_eng_3_engtype_3D → luid_..._eng_3
            let engine = name.find("luid_").map_or(name.as_str(), |at| &name[at..]);
            let engine = engine.split("_engtype_").next().unwrap_or(engine).to_owned();
            // SAFETY: se pidió PDH_FMT_DOUBLE.
            *engines.entry(engine).or_default() += unsafe { item.FmtValue.Anonymous.doubleValue };
        }
        Some(engines.values().copied().fold(0.0, f64::max).clamp(0.0, 100.0) as f32)
    }
}

static QUERY: Mutex<Option<Query>> = Mutex::new(None);

/// Uso de la GPU (0–100) desde la llamada anterior. `None` la primera vez o
/// si Windows no tiene el contador (máquinas virtuales sin GPU).
pub fn utilization() -> Option<f32> {
    let mut query = QUERY.lock().unwrap_or_else(|e| e.into_inner());
    if query.is_none() {
        *query = Query::open();
    }
    query.as_mut()?.sample()
}

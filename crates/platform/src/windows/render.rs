//! Dibujo de capas con Direct3D 11: el núcleo del compositor en Windows.
//!
//! El motor (`engine/windows/compositor.rs`, sin `unsafe`) decide qué capas
//! hay y dónde; aquí sólo se dibujan rectángulos con textura o color, con
//! opacidad, recorte de la imagen, esquinas redondeadas o círculo y borde.
//! Todo sobre el dispositivo compartido (`d3d::device`).

use super::cv::{Format, PixelBuffer};
use super::d3d;
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, D3D_SHADER_MACRO, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD,
    D3D11_BLEND_SRC_ALPHA, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_READ,
    D3D11_CPU_ACCESS_WRITE, D3D11_CULL_NONE, D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_MAP_FLAG_DO_NOT_WAIT,
    D3D11_MAP_READ, D3D11_MAP_WRITE_DISCARD, D3D11_MAPPED_SUBRESOURCE, D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC,
    D3D11_SAMPLER_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DYNAMIC, D3D11_USAGE_STAGING,
    D3D11_VIEWPORT, ID3D11BlendState, ID3D11Buffer, ID3D11PixelShader, ID3D11RasterizerState, ID3D11SamplerState,
    ID3D11RenderTargetView, ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::{PCSTR, s};

const SHADER: &str = r#"
cbuffer Quad : register(b0) {
    float4 dst;      // x0, y0, x1, y1 en coordenadas de dispositivo
    float4 uv;       // u0, v0, u1, v1
    float4 color;    // rgb del color sólido; a = opacidad
    float4 shape;    // semiancho, semialto, radio, borde (px de destino)
    float4 border;   // rgb del borde; a = modo (0 textura, 1 color, 2 textura sin alfa, 3 premultiplicada)
    float4 size;     // ancho y alto del rectángulo (px de destino); z = desenfoque del borde; w = cuartos de vuelta
};
Texture2D tex : register(t0);
SamplerState smp : register(s0);

struct V { float4 pos : SV_Position; float2 uv : TEXCOORD0; float2 local : TEXCOORD1; };

// Reducir mucho con un solo muestreo bilineal deja escalones y brillos (una
// pantalla 4K en un lienzo 1080p, el lienzo en un directo de 720p). Las
// texturas no tienen mipmaps: se promedian varias muestras bilineales que
// cubren lo que abarca un píxel de destino (cada una ya promedia 2×2).
float4 sample_area(float2 uv) {
#ifdef AREA
    float w, h;
    tex.GetDimensions(w, h);
    float2 dx = ddx(uv) * float2(w, h);
    float2 dy = ddy(uv) * float2(w, h);
    // Texels de origen por píxel de destino en cada eje de la imagen (también girada).
    float2 span = float2(max(abs(dx.x), abs(dy.x)), max(abs(dx.y), abs(dy.y)));
    int2 n = clamp((int2)ceil(span * 0.5), int2(1, 1), int2(4, 4));
    if (n.x * n.y > 1) {
        float2 stride = span / (float2)n / float2(w, h);
        float4 sum = float4(0, 0, 0, 0);
        [loop] for (int y = 0; y < n.y; y++) {
            [loop] for (int x = 0; x < n.x; x++) {
                sum += tex.SampleLevel(smp, uv + (float2(x, y) + 0.5 - (float2)n * 0.5) * stride, 0);
            }
        }
        return sum / (float)(n.x * n.y);
    }
#endif
    return tex.SampleLevel(smp, uv, 0);
}

V vs(uint id : SV_VertexID) {
    float2 t = float2(id & 1, id >> 1);
    V o;
    o.pos = float4(lerp(dst.x, dst.z, t.x), lerp(dst.y, dst.w, t.y), 0, 1);
    // Cuartos de vuelta en sentido horario de la imagen (size.w).
    float2 r = t;
    int turns = (int)size.w;
    if (turns == 1) r = float2(t.y, 1 - t.x);
    else if (turns == 2) r = 1 - t;
    else if (turns == 3) r = float2(1 - t.y, t.x);
    o.uv = float2(lerp(uv.x, uv.z, r.x), lerp(uv.y, uv.w, r.y));
    o.local = (t - 0.5) * size.xy;
    return o;
}

float4 ps(V i) : SV_Target {
    // Se muestrea siempre, fuera de cualquier rama (gradientes de la textura).
    float4 sampled = sample_area(i.uv);
    float4 c = float4(color.rgb, 1);
    if (border.a < 0.5) c = sampled;
    else if (border.a > 2.5) c = float4(sampled.a > 0 ? sampled.rgb / sampled.a : 0, sampled.a);
    else if (border.a > 1.5) c = float4(sampled.rgb, 1);
    float a = color.a;
    if (shape.z > 0 || shape.w > 0 || size.z > 0 || shape.x * 2 < size.x - 0.5 || shape.y * 2 < size.y - 0.5) {
        float2 q = abs(i.local) - shape.xy + shape.z;
        float d = length(max(q, 0)) + min(max(q.x, q.y), 0) - shape.z;
        // Sombra: borde difuminado a lo largo de `size.z` píxeles.
        a *= size.z > 0 ? 1 - smoothstep(-size.z, size.z, d) : saturate(0.5 - d);
        if (shape.w > 0 && size.z <= 0) {
            c.rgb = lerp(c.rgb, border.rgb, saturate(d + shape.w + 0.5));
            c.a = max(c.a, saturate(d + shape.w + 0.5));
        }
    }
    return float4(c.rgb, c.a * a);
}

// NV12 BT.709 de rango limitado. El plano UV se dibuja a la mitad de tamaño:
// muestrear con filtro lineal en su centro promedia los 2×2 píxeles de origen.
float luma(float3 c) { return dot(c, float3(0.2126, 0.7152, 0.0722)); }

float ps_y(V i) : SV_Target {
    return 16.0 / 255.0 + luma(sample_area(i.uv).rgb) * 219.0 / 255.0;
}

float2 ps_uv(V i) : SV_Target {
    float3 c = sample_area(i.uv).rgb;
    float y = luma(c);
    return 128.0 / 255.0 + float2((c.b - y) / 1.8556, (c.r - y) / 1.5748) * 224.0 / 255.0;
}
"#;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Constants {
    dst: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    shape: [f32; 4],
    border: [f32; 4],
    size: [f32; 4],
}

/// Qué rellena un rectángulo. Dos imágenes son iguales si son la misma
/// textura: mientras alguien guarde la anterior, su reserva no la reescribe.
#[derive(Clone, PartialEq)]
pub enum Fill {
    Image(PixelBuffer),
    /// 0xRRGGBB.
    Color(u32),
}

/// Un rectángulo que dibujar, en píxeles del destino (origen arriba a la izquierda).
#[derive(Clone, PartialEq)]
pub struct Quad {
    pub fill: Fill,
    pub rect: [f32; 4],
    /// Parte de la imagen que se usa (u0, v0, u1, v1).
    pub uv: [f32; 4],
    pub opacity: f32,
    /// Forma centrada en el rectángulo a la que se recorta (ancho, alto); la
    /// del rectángulo si no se recorta.
    pub shape: (f32, f32),
    pub radius: f32,
    pub border: f32,
    pub border_rgb: u32,
    /// Difumina el borde de la forma tantos píxeles (sombras); 0 = nítido.
    pub blur: f32,
    /// Cuartos de vuelta en sentido horario de la imagen (0 a 3).
    pub turns: u8,
}

impl Quad {
    /// La imagen o el color en `rect`, sin efectos.
    pub fn plain(fill: Fill, rect: [f32; 4], uv: [f32; 4], opacity: f32) -> Self {
        Self { fill, rect, uv, opacity, shape: (rect[2], rect[3]), radius: 0.0, border: 0.0, border_rgb: 0, blur: 0.0, turns: 0 }
    }

    /// Sombra de una forma de `shape` (ancho, alto, radio) cuya caja está en
    /// `rect`: negra, difuminada `blur` píxeles y bajada `blur * 0.45`.
    pub fn shadow(rect: [f32; 4], radius: f32, blur: f32, opacity: f32) -> Self {
        let [x, y, w, h] = rect;
        let blur = blur.max(0.5);
        Self {
            fill: Fill::Color(0),
            rect: [x - blur * 1.5, y - blur * 1.5 + blur * 0.45, w + blur * 3.0, h + blur * 3.0],
            uv: [0.0, 0.0, 1.0, 1.0],
            opacity,
            shape: (w, h),
            radius,
            border: 0.0,
            border_rgb: 0,
            blur,
            turns: 0,
        }
    }
}

fn rgb(value: u32) -> [f32; 3] {
    [(value >> 16) & 0xff, (value >> 8) & 0xff, value & 0xff].map(|c| c as f32 / 255.0)
}

pub struct Renderer {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    constants: ID3D11Buffer,
    blend: ID3D11BlendState,
    raster: ID3D11RasterizerState,
    sampler: ID3D11SamplerState,
    /// Textura de lectura reutilizada para `read` (tamaño y formato).
    staging: Option<(u32, u32, Format, ID3D11Texture2D)>,
    ps_y: ID3D11PixelShader,
    ps_uv: ID3D11PixelShader,
    /// Planos NV12 (destino y lectura) del último tamaño convertido.
    /// Planos NV12 por tamaño (el del lienzo y, con Twitch Enhanced, los de
    /// cada calidad).
    nv12: std::collections::HashMap<(u32, u32), Nv12Planes>,
    /// Lecturas sin esperas, por clave (ver `read_async` y `nv12_async`).
    readbacks: std::collections::HashMap<u32, Readback>,
}

struct Nv12Planes {
    y: (ID3D11Texture2D, ID3D11Texture2D),
    uv: (ID3D11Texture2D, ID3D11Texture2D),
    /// Vistas para dibujar en cada plano (creadas una vez).
    views: [ID3D11RenderTargetView; 2],
}

/// Lectura de la GPU sin esperas: cada llamada copia la imagen a una textura
/// de lectura de un anillo y lee la más antigua que la GPU ya terminó (la de
/// uno o dos ciclos antes). Leer justo después de copiar obligaría a la CPU a
/// esperar a que la GPU acabe todo el fotograma.
struct Readback {
    /// Cada plano: tamaño, formato y bytes por fila al leerlo.
    layout: Vec<(u32, u32, DXGI_FORMAT, usize)>,
    slots: Vec<(Vec<ID3D11Texture2D>, Option<u64>)>,
    next: usize,
    /// Último ciclo en que se usó: si se salta alguno, lo pendiente ya no vale.
    fed: u64,
}

const READBACK_DEPTH: usize = 3;

impl Readback {
    fn new(layout: Vec<(u32, u32, DXGI_FORMAT, usize)>) -> Option<Self> {
        let device = d3d::device()?;
        let mut slots = Vec::with_capacity(READBACK_DEPTH);
        for _ in 0..READBACK_DEPTH {
            let mut textures = Vec::with_capacity(layout.len());
            for &(width, height, format, _) in &layout {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: width,
                    Height: height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut texture = None;
                // SAFETY: descripción válida; salida local.
                unsafe { device.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.ok()?;
                textures.push(texture?);
            }
            slots.push((textures, None));
        }
        Some(Self { layout, slots, next: 0, fed: 0 })
    }

    fn matches(&self, layout: &[(u32, u32, DXGI_FORMAT, usize)]) -> bool {
        self.layout == layout
    }

    /// Copia `sources` (un plano cada una) con la marca `tag` y, si hay una
    /// lectura lista, la deja en `out` y devuelve su marca.
    fn feed(&mut self, sources: &[&ID3D11Texture2D], tag: u64, cycle: u64, out: &mut Vec<u8>) -> Option<u64> {
        let device = d3d::device()?;
        if self.fed + 1 != cycle {
            for slot in &mut self.slots {
                slot.1 = None;
            }
        }
        self.fed = cycle;
        let slot = self.next;
        // Anillo lleno: la más antigua se lee aunque haya que esperar.
        let mut result = if self.slots[slot].1.is_some() { self.read(slot, true, out) } else { None };
        // SAFETY: copias entre texturas del mismo tamaño y formato.
        unsafe {
            for (staging, source) in self.slots[slot].0.iter().zip(sources) {
                device.context.CopyResource(staging, *source);
            }
            // Nada en este contexto presenta: sin Flush, las copias podrían
            // quedarse en la cola y cada lectura sin espera fallaría hasta llenar
            // el anillo (más retraso y esperas con el candado del dispositivo).
            device.context.Flush();
        }
        self.slots[slot].1 = Some(tag);
        self.next = (slot + 1) % READBACK_DEPTH;
        if result.is_none() {
            let oldest = (1..READBACK_DEPTH).map(|k| (slot + k) % READBACK_DEPTH).find(|&i| self.slots[i].1.is_some());
            if let Some(oldest) = oldest {
                result = self.read(oldest, false, out);
            }
        }
        result
    }

    /// Lee lo último que se copió, esperando a la GPU si hace falta, y vacía
    /// el anillo (lo anterior ya no se quiere).
    fn flush(&mut self, out: &mut Vec<u8>) -> Option<u64> {
        let newest = (0..READBACK_DEPTH).filter(|&i| self.slots[i].1.is_some()).max_by_key(|&i| self.slots[i].1)?;
        let result = self.read(newest, true, out);
        for slot in &mut self.slots {
            slot.1 = None;
        }
        result
    }

    /// Lee el hueco `index`. Sin `wait`, si la GPU aún no acabó, no hace nada.
    fn read(&mut self, index: usize, wait: bool, out: &mut Vec<u8>) -> Option<u64> {
        let device = d3d::device()?;
        let ctx = &device.context;
        let flags = if wait { 0 } else { D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32 };
        let total: usize = self.layout.iter().map(|&(_, h, _, row)| h as usize * row).sum();
        out.resize(total, 0);
        let (textures, tag) = &mut self.slots[index];
        let mut offset = 0usize;
        for (texture, &(_, rows, _, row)) in textures.iter().zip(&self.layout) {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            // SAFETY: textura de lectura propia; se lee entre Map y Unmap, fila a
            // fila con su `RowPitch`, dentro de `out` (tamaño puesto arriba).
            unsafe {
                if ctx.Map(texture, 0, D3D11_MAP_READ, flags, Some(&mut mapped)).is_err() {
                    // Todavía dibujando (o error): se intentará en el siguiente ciclo.
                    if wait {
                        *tag = None;
                    }
                    return None;
                }
                let src = mapped.pData.cast::<u8>();
                for y in 0..rows as usize {
                    std::ptr::copy_nonoverlapping(src.add(y * mapped.RowPitch as usize), out.as_mut_ptr().add(offset + y * row), row);
                }
                ctx.Unmap(texture, 0);
            }
            offset += rows as usize * row;
        }
        tag.take()
    }
}

fn plane(width: u32, height: u32, format: DXGI_FORMAT) -> windows::core::Result<(ID3D11Texture2D, ID3D11Texture2D)> {
    let device = d3d::device().ok_or_else(windows::core::Error::empty)?;
    let mut desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    // SAFETY: descripciones válidas; salidas locales.
    unsafe {
        let (mut target, mut staging) = (None, None);
        device.device.CreateTexture2D(&desc, None, Some(&mut target))?;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        device.device.CreateTexture2D(&desc, None, Some(&mut staging))?;
        let missing = windows::core::Error::empty;
        Ok((target.ok_or_else(missing)?, staging.ok_or_else(missing)?))
    }
}

// SAFETY: objetos del dispositivo compartido, con protección multihilo; el
// `Renderer` se usa desde un solo hilo a la vez (`&mut self`).
unsafe impl Send for Renderer {}

/// Compila un sombreador de píxeles con el muestreo de área y, si ese falla
/// (un compilador antiguo), con el bilineal de siempre.
fn compile_ps(entry: PCSTR) -> Result<Vec<u8>, String> {
    compile_with(entry, s!("ps_4_0"), true).or_else(|e| {
        log::warn!("Sombreador con muestreo de área no disponible ({e}): se usa el bilineal");
        compile(entry, s!("ps_4_0"))
    })
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>, String> {
    compile_with(entry, target, false)
}

fn compile_with(entry: PCSTR, target: PCSTR, area: bool) -> Result<Vec<u8>, String> {
    let defines = [
        D3D_SHADER_MACRO { Name: s!("AREA"), Definition: s!("1") },
        D3D_SHADER_MACRO { Name: PCSTR::null(), Definition: PCSTR::null() },
    ];
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: el código fuente vive durante la llamada; los blobs son salidas
    // locales y se leen dentro de su tamaño.
    unsafe {
        let result = D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            s!("butake-live"),
            // La lista acaba en una entrada vacía; sin `AREA`, sólo esa.
            Some(if area { defines.as_ptr() } else { defines[1..].as_ptr() }),
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        );
        let bytes = |blob: &ID3DBlob| std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()).to_vec();
        match (result, code) {
            (Ok(()), Some(code)) => Ok(bytes(&code)),
            (result, _) => Err(errors
                .map(|e| String::from_utf8_lossy(&bytes(&e)).into_owned())
                .unwrap_or_else(|| format!("{result:?}"))),
        }
    }
}

/// Sombreadores compilados: los mismos para todos los `Renderer`.
struct Bytecode {
    vs: Vec<u8>,
    ps: Vec<u8>,
    ps_y: Vec<u8>,
    ps_uv: Vec<u8>,
}

/// Se compilan una vez: `D3DCompile` tarda (cientos de ms) y un vídeo girado o
/// recortado crea un `Renderer` en cada vuelta de su bucle.
fn bytecode() -> Result<&'static Bytecode, String> {
    static CODE: std::sync::OnceLock<Result<Bytecode, String>> = std::sync::OnceLock::new();
    CODE.get_or_init(|| {
        Ok(Bytecode {
            vs: compile(s!("vs"), s!("vs_4_0"))?,
            ps: compile_ps(s!("ps"))?,
            ps_y: compile_ps(s!("ps_y"))?,
            ps_uv: compile_ps(s!("ps_uv"))?,
        })
    })
    .as_ref()
    .map_err(Clone::clone)
}

impl Renderer {
    pub fn new() -> Result<Self, String> {
        let device = d3d::device().ok_or("sin Direct3D 11")?;
        let code = bytecode()?;
        let (vs_code, ps_code, ps_y_code, ps_uv_code) = (code.vs.as_slice(), code.ps.as_slice(), code.ps_y.as_slice(), code.ps_uv.as_slice());
        let create = || -> windows::core::Result<Renderer> {
            // SAFETY: descripciones válidas y salidas locales del dispositivo compartido.
            unsafe {
                let d = &device.device;
                let (mut vs, mut ps) = (None, None);
                d.CreateVertexShader(vs_code, None, Some(&mut vs))?;
                d.CreatePixelShader(ps_code, None, Some(&mut ps))?;
                let (mut ps_y, mut ps_uv) = (None, None);
                d.CreatePixelShader(ps_y_code, None, Some(&mut ps_y))?;
                d.CreatePixelShader(ps_uv_code, None, Some(&mut ps_uv))?;
                let mut constants = None;
                let desc = D3D11_BUFFER_DESC {
                    ByteWidth: std::mem::size_of::<Constants>() as u32,
                    Usage: D3D11_USAGE_DYNAMIC,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                    ..Default::default()
                };
                d.CreateBuffer(&desc, None, Some(&mut constants))?;
                let mut blend_desc = D3D11_BLEND_DESC::default();
                blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                    BlendEnable: true.into(),
                    SrcBlend: D3D11_BLEND_SRC_ALPHA,
                    DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOp: D3D11_BLEND_OP_ADD,
                    SrcBlendAlpha: D3D11_BLEND_ONE,
                    DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                    BlendOpAlpha: D3D11_BLEND_OP_ADD,
                    RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
                };
                let mut blend = None;
                d.CreateBlendState(&blend_desc, Some(&mut blend))?;
                let raster_desc = D3D11_RASTERIZER_DESC {
                    FillMode: D3D11_FILL_SOLID,
                    CullMode: D3D11_CULL_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                };
                let mut raster = None;
                d.CreateRasterizerState(&raster_desc, Some(&mut raster))?;
                let sampler_desc = D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                };
                let mut sampler = None;
                d.CreateSamplerState(&sampler_desc, Some(&mut sampler))?;
                let missing = windows::core::Error::empty;
                Ok(Renderer {
                    vs: vs.ok_or_else(missing)?,
                    ps: ps.ok_or_else(missing)?,
                    constants: constants.ok_or_else(missing)?,
                    blend: blend.ok_or_else(missing)?,
                    raster: raster.ok_or_else(missing)?,
                    sampler: sampler.ok_or_else(missing)?,
                    staging: None,
                    ps_y: ps_y.ok_or_else(missing)?,
                    ps_uv: ps_uv.ok_or_else(missing)?,
                    nv12: std::collections::HashMap::new(),
                    readbacks: std::collections::HashMap::new(),
                })
            }
        };
        create().map_err(|e| e.to_string())
    }

    /// Borra `target` con `background` (0xRRGGBB, opaco) y dibuja `quads` en orden.
    pub fn render(&mut self, target: &PixelBuffer, background: u32, quads: &[Quad]) {
        let Some(device) = d3d::device() else { return };
        let _context = device.lock();
        let (tw, th) = (target.width() as f32, target.height() as f32);
        // SAFETY: todos los objetos son del dispositivo compartido; el búfer de
        // constantes se escribe entre Map y Unmap dentro de su tamaño.
        unsafe {
            let ctx = &device.context;
            let Some(rtv) = target.target_view() else { return };
            let [r, g, b] = rgb(background);
            ctx.ClearRenderTargetView(rtv, &[r, g, b, 1.0]);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.OMSetBlendState(&self.blend, None, u32::MAX);
            ctx.RSSetState(&self.raster);
            ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: tw, Height: th, MaxDepth: 1.0, ..Default::default() }]));
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.VSSetShader(&self.vs, None);
            ctx.PSSetShader(&self.ps, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            for quad in quads {
                let [x, y, w, h] = quad.rect;
                if w < 0.5 || h < 0.5 || quad.opacity <= 0.001 {
                    continue;
                }
                let (mode, color, srv) = match &quad.fill {
                    Fill::Color(c) => (1.0, rgb(*c), None),
                    Fill::Image(image) => {
                        let Some(srv) = image.shader_view().cloned() else { continue };
                        let srv = Some(srv);
                        let mode = match image.format() {
                            Format::Bgra => 0.0,
                            Format::Bgrx => 2.0,
                            Format::Pbgra => 3.0,
                        };
                        (mode, [0.0; 3], srv)
                    }
                };
                let constants = Constants {
                    dst: [x / tw * 2.0 - 1.0, 1.0 - y / th * 2.0, (x + w) / tw * 2.0 - 1.0, 1.0 - (y + h) / th * 2.0],
                    uv: quad.uv,
                    color: [color[0], color[1], color[2], quad.opacity.clamp(0.0, 1.0)],
                    shape: [quad.shape.0 / 2.0, quad.shape.1 / 2.0, quad.radius.min(quad.shape.0.min(quad.shape.1) / 2.0), quad.border],
                    border: { let [r, g, b] = rgb(quad.border_rgb); [r, g, b, mode] },
                    size: [w, h, quad.blur.max(0.0), f32::from(quad.turns % 4)],
                };
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                if ctx.Map(&self.constants, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_err() {
                    continue;
                }
                mapped.pData.cast::<Constants>().write_unaligned(constants);
                ctx.Unmap(&self.constants, 0);
                ctx.PSSetShaderResources(0, Some(&[srv]));
                ctx.Draw(4, 0);
            }
            ctx.PSSetShaderResources(0, Some(&[None]));
            ctx.OMSetRenderTargets(None, None);
        }
    }

    /// Lee `image` a la memoria (`width * 4` bytes por fila, BGRA), reutilizando
    /// la textura de lectura. Espera a que la GPU acabe de dibujarla.
    pub fn read(&mut self, image: &PixelBuffer, out: &mut Vec<u8>) -> bool {
        let Some(device) = d3d::device() else { return false };
        let (w, h, format) = (image.width(), image.height(), image.format());
        if self.staging.as_ref().is_none_or(|(sw, sh, sf, _)| (*sw, *sh, *sf) != (w, h, format)) {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: textura válida; GetDesc sólo rellena `desc`, y la de
            // lectura se crea con el mismo tamaño y formato.
            let created = unsafe {
                image.texture().GetDesc(&mut desc);
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                desc.MiscFlags = 0;
                let mut staging = None;
                device.device.CreateTexture2D(&desc, None, Some(&mut staging)).ok().and(staging)
            };
            let Some(staging) = created else { return false };
            self.staging = Some((w, h, format, staging));
        }
        let Some((.., staging)) = &self.staging else { return false };
        let row = w as usize * 4;
        out.resize(row * h as usize, 0);
        // SAFETY: copia entre texturas del mismo tamaño y formato; se lee entre
        // Map y Unmap fila a fila con el `RowPitch` del controlador.
        unsafe {
            device.context.CopyResource(staging, image.texture());
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if device.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).is_err() {
                return false;
            }
            let src = mapped.pData.cast::<u8>();
            for y in 0..h as usize {
                std::ptr::copy_nonoverlapping(src.add(y * mapped.RowPitch as usize), out.as_mut_ptr().add(y * row), row);
            }
            device.context.Unmap(staging, 0);
        }
        true
    }

    /// Convierte `image` a NV12 (BT.709, rango limitado) en la GPU y lo deja en
    /// `out`: el plano Y (`width * height` bytes) y luego el UV entrelazado
    /// (`width * height / 2`). Ancho y alto tienen que ser pares.
    pub fn to_nv12(&mut self, image: &PixelBuffer, out: &mut Vec<u8>) -> bool {
        let Some((w, h)) = self.convert_nv12(image, (image.width(), image.height())) else { return false };
        let Some(device) = d3d::device() else { return false };
        let Some(planes) = self.nv12.get(&(w, h)) else { return false };
        out.resize(w as usize * h as usize * 3 / 2, 0);
        // SAFETY: cada plano se lee entre Map y Unmap, fila a fila con su
        // `RowPitch`, dentro de `out` (tamaño puesto arriba).
        unsafe {
            let ctx = &device.context;
            let mut offset = 0usize;
            for ((texture, staging), rows, row) in [(&planes.y, h, w as usize), (&planes.uv, h / 2, w as usize)] {
                ctx.CopyResource(staging, texture);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                if ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).is_err() {
                    return false;
                }
                let src = mapped.pData.cast::<u8>();
                for y in 0..rows as usize {
                    std::ptr::copy_nonoverlapping(src.add(y * mapped.RowPitch as usize), out.as_mut_ptr().add(offset + y * row), row);
                }
                ctx.Unmap(staging, 0);
                offset += rows as usize * row;
            }
        }
        true
    }

    /// Como `read`, sin esperar a la GPU: lee la imagen que se le pasó uno o
    /// dos ciclos antes y devuelve su `tag`. `key` separa cada flujo de
    /// lecturas; `cycle` cuenta los ciclos del que llama (de uno en uno).
    pub fn read_async(&mut self, key: u32, image: &PixelBuffer, tag: u64, cycle: u64, out: &mut Vec<u8>) -> Option<u64> {
        let (w, h) = (image.width(), image.height());
        let layout = vec![(w, h, image.format().dxgi_format(), w as usize * 4)];
        let ring = self.ring(key, layout)?;
        ring.feed(&[image.texture()], tag, cycle, out)
    }

    /// Como `to_nv12`, sin esperar a la GPU (ver `read_async`).
    /// `size`: tamaño del NV12; si no es el de la imagen, se escala.
    pub fn nv12_async(
        &mut self,
        key: u32,
        image: &PixelBuffer,
        size: (u32, u32),
        tag: u64,
        cycle: u64,
        out: &mut Vec<u8>,
    ) -> Option<u64> {
        let (w, h) = self.convert_nv12(image, size)?;
        let layout = vec![(w, h, DXGI_FORMAT_R8_UNORM, w as usize), (w / 2, h / 2, DXGI_FORMAT_R8G8_UNORM, w as usize)];
        let (y, uv) = {
            let planes = self.nv12.get(&(w, h))?;
            (planes.y.0.clone(), planes.uv.0.clone())
        };
        let ring = self.ring(key, layout)?;
        ring.feed(&[&y, &uv], tag, cycle, out)
    }

    /// Lo último pendiente de `key`, esperando a la GPU: para que la última
    /// imagen de una escena que se queda quieta no se pierda en el anillo.
    pub fn flush_readback(&mut self, key: u32, out: &mut Vec<u8>) -> Option<u64> {
        self.readbacks.get_mut(&key)?.flush(out)
    }

    /// Suelta las texturas de lectura de `key`.
    pub fn drop_readback(&mut self, key: u32) {
        self.readbacks.remove(&key);
    }

    fn ring(&mut self, key: u32, layout: Vec<(u32, u32, DXGI_FORMAT, usize)>) -> Option<&mut Readback> {
        if self.readbacks.get(&key).is_none_or(|r| !r.matches(&layout)) {
            self.readbacks.insert(key, Readback::new(layout)?);
        }
        self.readbacks.get_mut(&key)
    }

    /// Suelta los planos NV12 (al dejar de codificar).
    pub fn drop_nv12(&mut self) {
        self.nv12.clear();
    }

    /// Convierte `image` a NV12 de `size` en sus planos (en la GPU, sin
    /// leerlo), escalando si hace falta. Devuelve el tamaño (par) convertido.
    fn convert_nv12(&mut self, image: &PixelBuffer, size: (u32, u32)) -> Option<(u32, u32)> {
        let device = d3d::device()?;
        let _context = device.lock();
        let (w, h) = (size.0 & !1, size.1 & !1);
        if w == 0 || h == 0 || image.width() < 2 || image.height() < 2 {
            return None;
        }
        // Mismo tamaño: se descarta la columna o fila impar. Otro: se escala la imagen entera.
        let native = (w, h) == (image.width() & !1, image.height() & !1);
        if !self.nv12.contains_key(&(w, h)) {
            let planes = plane(w, h, DXGI_FORMAT_R8_UNORM).and_then(|y| Ok((y, plane(w / 2, h / 2, DXGI_FORMAT_R8G8_UNORM)?)));
            match planes {
                Ok((y, uv)) => {
                    let view = |texture: &ID3D11Texture2D| {
                        let mut view = None;
                        // SAFETY: textura del dispositivo compartido; salida local.
                        unsafe { device.device.CreateRenderTargetView(texture, None, Some(&mut view)) }.ok().and(view)
                    };
                    let (Some(vy), Some(vuv)) = (view(&y.0), view(&uv.0)) else { return None };
                    self.nv12.insert((w, h), Nv12Planes { y, uv, views: [vy, vuv] });
                }
                Err(_) => return None,
            }
        }
        let planes = self.nv12.get(&(w, h))?;
        let constants = Constants {
            dst: [-1.0, 1.0, 1.0, -1.0],
            uv: if native { [0.0, 0.0, w as f32 / image.width() as f32, h as f32 / image.height() as f32] } else { [0.0, 0.0, 1.0, 1.0] },
            color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        };
        // SAFETY: objetos del dispositivo compartido; el búfer de constantes se
        // escribe entre Map y Unmap.
        unsafe {
            let ctx = &device.context;
            let srv = image.shader_view().cloned()?;
            let srv = Some(srv);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if ctx.Map(&self.constants, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_err() {
                return None;
            }
            mapped.pData.cast::<Constants>().write_unaligned(constants);
            ctx.Unmap(&self.constants, 0);
            ctx.OMSetBlendState(None, None, u32::MAX);
            ctx.RSSetState(&self.raster);
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.VSSetShader(&self.vs, None);
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            for (view, shader, (pw, ph)) in [(&planes.views[0], &self.ps_y, (w, h)), (&planes.views[1], &self.ps_uv, (w / 2, h / 2))] {
                ctx.OMSetRenderTargets(Some(&[Some(view.clone())]), None);
                ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: pw as f32, Height: ph as f32, MaxDepth: 1.0, ..Default::default() }]));
                ctx.PSSetShader(shader, None);
                ctx.PSSetShaderResources(0, Some(std::slice::from_ref(&srv)));
                ctx.Draw(4, 0);
            }
            ctx.PSSetShaderResources(0, Some(&[None]));
            ctx.OMSetRenderTargets(None, None);
        }
        Some((w, h))
    }
}

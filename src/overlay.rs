//! Overlay transparente sobre a janela de outro processo.
//!
//! Direct2D desenha numa swapchain com alpha, e o DirectComposition a entrega
//! direto ao compositor. A janela nao aparece na barra de tarefas nem no Alt+Tab,
//! nunca recebe foco, e o clique passa pra janela de baixo.
//!
//! Os metodos de desenho so anotam comandos; `end` executa tudo de uma vez, com o
//! GIL liberado durante o desenho e a espera do vsync.

use std::collections::HashMap;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyInt, PyList, PyString, PyTuple};

use crate::window::{self, DpiScope, Target};

use windows::core::{w, Interface, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("peekmem_overlay");
/// Quanto tempo insistir em recriar a GPU antes de virar erro.
const GPU_RETRY: Duration = Duration::from_secs(5);
/// Teto do cache de fontes (tamanho animado criaria formatos sem fim).
const MAX_FORMATS: usize = 64;
/// Maior lado de imagem que toda GPU com Direct3D 11 aceita.
const MAX_IMAGE: u32 = 16384;

fn os_err(e: windows::core::Error) -> PyErr {
    PyRuntimeError::new_err(format!("overlay failed: {e}"))
}

enum Cmd {
    Rect { r: D2D_RECT_F, color: u32, thickness: f32, fill: bool },
    Line { a: D2D_POINT_2F, b: D2D_POINT_2F, color: u32, thickness: f32 },
    Circle { e: D2D1_ELLIPSE, color: u32, thickness: f32, fill: bool },
    Image { id: usize, r: D2D_RECT_F, opacity: f32 },
    Text { x: f32, y: f32, text: Vec<u16>, color: u32, outline: Option<u32>, size: f32, font: String },
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

/// Imagem decodificada (BGRA pre-multiplicado), fora da GPU.
struct Picture {
    w: u32,
    h: u32,
    pixels: Vec<u8>,
}

impl Picture {
    /// Decodifica PNG, JPEG, BMP etc. com os codecs do Windows.
    fn load(path: &Path) -> Result<Self> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            // COM pronto sem mudar o modo da thread do usuario.
            let mta = CoIncrementMTAUsage()?;
            let res = Self::decode(PCWSTR(wide.as_ptr()));
            let _ = CoDecrementMTAUsage(mta);
            res
        }
    }

    unsafe fn decode(path: PCWSTR) -> Result<Self> {
        unsafe {
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let frame = wic
                .CreateDecoderFromFilename(path, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?
                .GetFrame(0)?;
            let conv = wic.CreateFormatConverter()?;
            conv.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let (mut w, mut h) = (0, 0);
            conv.GetSize(&mut w, &mut h)?;
            if w > MAX_IMAGE || h > MAX_IMAGE {
                return Err(E_INVALIDARG.into());
            }
            let n = w as usize * h as usize * 4; // no maximo 1 GB
            let mut pixels = Vec::new();
            pixels
                .try_reserve_exact(n)
                .map_err(|_| windows::core::Error::from(E_OUTOFMEMORY))?;
            pixels.resize(n, 0);
            conv.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
            Ok(Self { w, h, pixels })
        }
    }
}

/// Tudo que depende da GPU: pode ser jogado fora e recriado se ela cair.
struct Gpu {
    swap: IDXGISwapChain1,
    ctx: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    size: (i32, i32),
    /// Imagens ja enviadas pra GPU, por id.
    bitmaps: HashMap<usize, ID2D1Bitmap1>,
    // O compositor para de mostrar a janela se estes forem soltos.
    _dcomp: (IDCompositionDevice, IDCompositionTarget, IDCompositionVisual),
}

impl Gpu {
    unsafe fn new(hwnd: HWND) -> Result<Self> {
        unsafe {
            let d3d = create_d3d()?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 1,
                Height: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForComposition(&dxgi, &desc, None)?;
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let ctx = d2d
                .CreateDevice(&dxgi)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            // ClearType precisa de fundo opaco; aqui o fundo e transparente.
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = ctx.CreateSolidColorBrush(&color_f(0xFFFF_FFFF), None)?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = dcomp.CreateVisual()?;
            visual.SetContent(&swap)?;
            target.SetRoot(&visual)?;
            dcomp.Commit()?;
            Ok(Self {
                swap,
                ctx,
                brush,
                size: (0, 0),
                bitmaps: HashMap::new(),
                _dcomp: (dcomp, target, visual),
            })
        }
    }

    unsafe fn resize(&mut self, w: i32, h: i32) -> Result<()> {
        unsafe {
            self.ctx.SetTarget(None);
            self.swap.ResizeBuffers(
                0,
                w as u32,
                h as u32,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
            let surface: IDXGISurface = self.swap.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0, // 1 unidade = 1 pixel
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bmp = self.ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.ctx.SetTarget(&bmp);
        }
        self.size = (w, h);
        Ok(())
    }

    unsafe fn render(
        &mut self,
        cmds: &[Cmd],
        formats: &[IDWriteTextFormat],
        images: &[Picture],
    ) -> Result<()> {
        unsafe {
            for c in cmds {
                if let Cmd::Image { id, .. } = c {
                    self.upload(*id, &images[*id])?;
                }
            }
            self.draw(cmds, formats)
        }
    }

    /// Envia a imagem pra GPU, se ainda nao foi.
    unsafe fn upload(&mut self, id: usize, img: &Picture) -> Result<()> {
        if self.bitmaps.contains_key(&id) {
            return Ok(());
        }
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let bmp = unsafe {
            self.ctx.CreateBitmap(
                D2D_SIZE_U { width: img.w, height: img.h },
                Some(img.pixels.as_ptr().cast()),
                img.w * 4,
                &props,
            )?
        };
        self.bitmaps.insert(id, bmp);
        Ok(())
    }

    /// Desenha e apresenta, esperando o vsync. `formats`: um por texto, na ordem.
    unsafe fn draw(&self, cmds: &[Cmd], formats: &[IDWriteTextFormat]) -> Result<()> {
        let mut formats = formats.iter();
        unsafe {
            let (ctx, brush) = (&self.ctx, &self.brush);
            ctx.BeginDraw();
            ctx.Clear(Some(&D2D1_COLOR_F::default()));
            for c in cmds {
                match c {
                    Cmd::Rect { r, color, thickness, fill } => {
                        brush.SetColor(&color_f(*color));
                        if *fill {
                            ctx.FillRectangle(r, brush);
                        } else {
                            ctx.DrawRectangle(r, brush, *thickness, None);
                        }
                    }
                    Cmd::Circle { e, color, thickness, fill } => {
                        brush.SetColor(&color_f(*color));
                        if *fill {
                            ctx.FillEllipse(e, brush);
                        } else {
                            ctx.DrawEllipse(e, brush, *thickness, None);
                        }
                    }
                    Cmd::Line { a, b, color, thickness } => {
                        brush.SetColor(&color_f(*color));
                        ctx.DrawLine(*a, *b, brush, *thickness, None);
                    }
                    Cmd::Image { id, r, opacity } => ctx.DrawBitmap(
                        &self.bitmaps[id], // enviado por upload() antes
                        Some(r),
                        *opacity,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    ),
                    Cmd::Text { x, y, text, color, outline, .. } => {
                        let format = formats.next().unwrap();
                        let draw_at = |dx: f32, dy: f32| {
                            let (l, t) = (x + dx, y + dy);
                            let area = D2D_RECT_F { left: l, top: t, right: l + 1e5, bottom: t + 1e5 };
                            ctx.DrawText(
                                text,
                                format,
                                &area,
                                brush,
                                D2D1_DRAW_TEXT_OPTIONS_NONE,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        };
                        // Contorno: o texto repetido 1 px para cada lado, por baixo.
                        if let Some(o) = outline {
                            brush.SetColor(&color_f(*o));
                            for (dx, dy) in OUTLINE {
                                draw_at(dx, dy);
                            }
                        }
                        brush.SetColor(&color_f(*color));
                        draw_at(0.0, 0.0);
                    }
                }
            }
            ctx.EndDraw(None, None)?;
            let hr = self.swap.Present(1, DXGI_PRESENT(0));
            if hr == DXGI_STATUS_OCCLUDED {
                std::thread::sleep(Duration::from_millis(16));
            }
            hr.ok()
        }
    }
}

/// A GPU caiu (driver reiniciado, placa trocada)? Entao basta recriar tudo.
fn is_device_lost(e: &windows::core::Error) -> bool {
    [
        D2DERR_RECREATE_TARGET,
        DXGI_ERROR_DEVICE_REMOVED,
        DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DEVICE_HUNG,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    ]
    .contains(&e.code())
}

/// Janela + GPU. Separado do pyclass pra poder ir pra dentro do detach.
struct Inner {
    target: HWND,
    hwnd: HWND,
    tid: u32,
    /// So aparece com o alvo em primeiro plano.
    foreground_only: bool,
    /// (x, y, largura, altura) atual na tela.
    area: (i32, i32, i32, i32),
    visible: bool,
    /// None enquanto a GPU estiver caida.
    gpu: Option<Gpu>,
    /// Primeira falha da GPU desde o ultimo quadro que deu certo.
    lost_since: Option<Instant>,
    dwrite: IDWriteFactory,
    /// Formato de texto por fonte e tamanho (bits do f32).
    formats: HashMap<(String, u32), IDWriteTextFormat>,
    /// Imagens carregadas; o indice e o id usado nos comandos.
    images: Vec<Picture>,
    /// Caminho -> indice em `images`: cada arquivo e decodificado uma vez so.
    paths: HashMap<PathBuf, usize>,
    cmds: Vec<Cmd>,
}

// SAFETY: toda chamada publica confere que esta na thread criadora (`check`), e o
// detach roda o closure nessa mesma thread. Fora dela so acontece o Drop,
// que nao usa a janela diretamente.
unsafe impl Send for Inner {}
// SAFETY: por `&self` so se leem campos simples (tid, area, images), nunca COM nem
// a janela; e o PyO3 nao deixa haver `&mut self` ao mesmo tempo.
unsafe impl Sync for Inner {}

impl Inner {
    fn new(target: HWND, foreground_only: bool) -> Result<Self> {
        let _dpi = DpiScope::enter();
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
            // Falha se a classe ja existe (segundo Overlay): pode ignorar.
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst,
                lpszClassName: CLASS,
                ..Default::default()
            });
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_NOREDIRECTIONBITMAP,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                hinst,
                None,
            )?;
            // Daqui pra frente o Drop destroi a janela se algo falhar.
            let mut me = Self {
                target,
                hwnd,
                tid: GetCurrentThreadId(),
                foreground_only,
                area: (0, 0, 0, 0),
                visible: false,
                gpu: None,
                lost_since: None,
                dwrite,
                formats: HashMap::new(),
                images: Vec::new(),
                paths: HashMap::new(),
                cmds: Vec::new(),
            };
            me.gpu = Some(Gpu::new(hwnd)?);
            me.follow()?;
            Ok(me)
        }
    }

    /// Larga a GPU caida pra ser recriada. Devolve o erro se nao for queda, ou se
    /// ela nao voltou dentro de GPU_RETRY.
    fn gpu_failed(&mut self, e: windows::core::Error) -> Result<()> {
        if !is_device_lost(&e) && self.lost_since.is_none() {
            return Err(e);
        }
        self.gpu = None;
        match self.lost_since.get_or_insert_with(Instant::now).elapsed() {
            t if t > GPU_RETRY => Err(e),
            _ => Ok(()),
        }
    }

    /// GPU viva e do tamanho certo (recria ou redimensiona se precisar).
    unsafe fn prepare_gpu(&mut self, w: i32, h: i32) -> Result<()> {
        if self.gpu.is_none() {
            match unsafe { Gpu::new(self.hwnd) } {
                Ok(g) => self.gpu = Some(g),
                Err(e) => return self.gpu_failed(e),
            }
        }
        if let Some(g) = self.gpu.as_mut().filter(|g| g.size != (w, h)) {
            if let Err(e) = unsafe { g.resize(w, h) } {
                return self.gpu_failed(e);
            }
        }
        Ok(())
    }

    /// Alvo (ou uma janela dele, como um dialogo) em primeiro plano?
    unsafe fn in_foreground(&self) -> bool {
        unsafe {
            let fg = GetForegroundWindow();
            !fg.is_invalid()
                && GetAncestor(fg, GA_ROOTOWNER) == GetAncestor(self.target, GA_ROOTOWNER)
        }
    }

    /// Alinha o overlay com a area cliente do alvo. False se o alvo fechou.
    fn follow(&mut self) -> Result<bool> {
        let _dpi = DpiScope::enter();
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, self.hwnd, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }

            let alive = IsWindow(self.target).as_bool();
            let mut rc = RECT::default();
            let shown = alive
                && IsWindowVisible(self.target).as_bool()
                && !IsIconic(self.target).as_bool()
                && (!self.foreground_only || self.in_foreground())
                && GetClientRect(self.target, &mut rc).is_ok()
                && rc.right > 0
                && rc.bottom > 0;
            if !shown {
                if self.visible {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                    self.visible = false;
                }
                return Ok(alive);
            }

            let mut p = POINT::default();
            let _ = ClientToScreen(self.target, &mut p);
            let area = (p.x, p.y, rc.right, rc.bottom);
            self.prepare_gpu(area.2, area.3)?;
            if area != self.area || !self.visible {
                SetWindowPos(
                    self.hwnd,
                    HWND_TOPMOST,
                    area.0,
                    area.1,
                    area.2,
                    area.3,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                )?;
                self.area = area;
                self.visible = true;
            }
            Ok(true)
        }
    }

    fn format(&mut self, font: &str, size: f32) -> Result<IDWriteTextFormat> {
        let key = (font.to_string(), size.to_bits());
        if let Some(f) = self.formats.get(&key) {
            return Ok(f.clone());
        }
        let wide: Vec<u16> = font.encode_utf16().chain([0]).collect();
        let f = unsafe {
            let f = self.dwrite.CreateTextFormat(
                PCWSTR(wide.as_ptr()),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f
        };
        if self.formats.len() >= MAX_FORMATS {
            self.formats.clear();
        }
        self.formats.insert(key, f.clone());
        Ok(f)
    }

    fn measure(&mut self, text: &str, size: f32, font: &str) -> Result<(f32, f32)> {
        let format = self.format(font, size)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            self.dwrite
                .CreateTextLayout(&wide, &format, 1e5, 1e5)?
                .GetMetrics(&mut m)?;
        }
        Ok((m.widthIncludingTrailingWhitespace, m.height))
    }

    /// Desenha os comandos anotados e apresenta, esperando o vsync.
    fn flush(&mut self) -> Result<()> {
        let cmds = std::mem::take(&mut self.cmds);
        // Formatos antes de desenhar: um erro no meio deixaria o desenho aberto.
        let mut formats = Vec::new();
        for c in &cmds {
            if let Cmd::Text { font, size, .. } = c {
                formats.push(self.format(font, *size)?);
            }
        }
        match &mut self.gpu {
            Some(gpu) if self.visible => match unsafe { gpu.render(&cmds, &formats, &self.images) } {
                Ok(()) => {
                    self.lost_since = None;
                    Ok(())
                }
                Err(e) => self.gpu_failed(e),
            },
            _ => {
                // Sem quadro pra apresentar nao ha vsync: nao queimar CPU.
                std::thread::sleep(Duration::from_millis(16));
                Ok(())
            }
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        unsafe {
            if GetCurrentThreadId() == self.tid {
                let _ = DestroyWindow(self.hwnd);
            } else {
                // So a thread dona pode destruir a janela.
                let _ = PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// GPU, ou WARP (software) se nao houver.
unsafe fn create_d3d() -> Result<ID3D11Device> {
    let make = |driver| unsafe {
        let mut dev = None;
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            None,
        )?;
        dev.ok_or_else(|| windows::core::Error::from(E_FAIL))
    };
    make(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| make(D3D_DRIVER_TYPE_WARP))
}

/// 0xRRGGBBAA -> floats (alpha reto; o Direct2D pre-multiplica).
fn color_f(c: u32) -> D2D1_COLOR_F {
    let ch = |shift: u32| ((c >> shift) & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r: ch(24), g: ch(16), b: ch(8), a: ch(0) }
}

const WHITE: u32 = 0xFFFF_FFFF;
const BLACK: u32 = 0x0000_00FF;

/// Onde o texto e repetido para fazer o contorno.
const OUTLINE: [(f32, f32); 8] =
    [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (-1.0, 0.0), (1.0, 0.0), (-1.0, 1.0), (0.0, 1.0), (1.0, 1.0)];

/// Cores por nome, com os valores do CSS. 0xRRGGBBAA.
const NAMED: [(&str, u32); 15] = [
    ("white", 0xFFFFFFFF),
    ("black", 0x000000FF),
    ("red", 0xFF0000FF),
    ("green", 0x008000FF),
    ("lime", 0x00FF00FF),
    ("blue", 0x0000FFFF),
    ("yellow", 0xFFFF00FF),
    ("cyan", 0x00FFFFFF),
    ("magenta", 0xFF00FFFF),
    ("orange", 0xFFA500FF),
    ("purple", 0x800080FF),
    ("pink", 0xFFC0CBFF),
    ("gray", 0x808080FF),
    ("grey", 0x808080FF),
    ("transparent", 0x00000000),
];

const COLOR_HELP: &str =
    "use 0xRRGGBBAA, a name like \"red\", \"#RRGGBB\", \"#RRGGBBAA\", (r, g, b) or (r, g, b, a)";

/// "red", "#FF0000" ou "#FF000080" -> 0xRRGGBBAA.
fn color_from_text(t: &str) -> Option<u32> {
    let lower = t.trim().to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix('#') {
        let n = u32::from_str_radix(hex, 16).ok().filter(|_| hex.bytes().all(|b| b.is_ascii_hexdigit()))?;
        return match hex.len() {
            6 => Some(n << 8 | 0xFF),
            8 => Some(n),
            _ => None,
        };
    }
    NAMED.iter().find(|(name, _)| *name == lower).map(|(_, c)| *c)
}

/// Cor em qualquer das formas aceitas -> 0xRRGGBBAA. None vira `default`.
fn color(obj: Option<&Bound<'_, PyAny>>, default: u32) -> PyResult<u32> {
    let Some(obj) = obj.filter(|o| !o.is_none()) else {
        return Ok(default);
    };
    let bad = |what: String| PyValueError::new_err(format!("invalid color {what}: {COLOR_HELP}"));
    if obj.is_instance_of::<PyBool>() {
        return Err(bad(obj.to_string()));
    }
    if obj.is_instance_of::<PyInt>() {
        return obj.extract::<u32>().map_err(|_| bad(obj.to_string()));
    }
    if let Ok(t) = obj.cast::<PyString>() {
        let t = t.to_cow()?;
        return color_from_text(&t).ok_or_else(|| bad(format!("{t:?}")));
    }
    if obj.is_instance_of::<PyTuple>() || obj.is_instance_of::<PyList>() {
        let parts: Vec<u8> = obj.extract().map_err(|_| bad(obj.to_string()))?;
        return match parts[..] {
            [r, g, b] => Ok(u32::from_be_bytes([r, g, b, 0xFF])),
            [r, g, b, a] => Ok(u32::from_be_bytes([r, g, b, a])),
            _ => Err(bad(obj.to_string())),
        };
    }
    Err(PyTypeError::new_err(format!("invalid color type {}: {COLOR_HELP}", obj.get_type().name()?)))
}

fn check_text_size(size: f32) -> PyResult<()> {
    if !(size > 0.0 && size.is_finite()) {
        return Err(PyValueError::new_err(format!("invalid text size: {size}")));
    }
    Ok(())
}

/// Uma imagem ja carregada: `ov.load_image("seta.png")`. Serve em qualquer overlay.
#[pyclass(module = "peekmem", frozen)]
pub struct Image {
    path: PathBuf,
    #[pyo3(get)]
    width: u32,
    #[pyo3(get)]
    height: u32,
}

#[pymethods]
impl Image {
    #[getter]
    fn path(&self) -> PathBuf {
        self.path.clone()
    }

    fn __repr__(&self) -> String {
        format!("Image({:?}, {}x{})", self.path.display().to_string(), self.width, self.height)
    }
}

#[pyclass(module = "peekmem")]
pub struct Overlay {
    inner: Inner,
    /// `frame()` comecou um quadro que ainda nao foi desenhado.
    open: bool,
}

impl Overlay {
    fn check(&self) -> PyResult<()> {
        if unsafe { GetCurrentThreadId() } != self.inner.tid {
            return Err(PyRuntimeError::new_err(
                "Overlay must be used from the thread that created it",
            ));
        }
        Ok(())
    }

    fn push(&mut self, c: Cmd) -> PyResult<()> {
        self.check()?;
        self.inner.cmds.push(c);
        Ok(())
    }

    /// Indice da imagem do arquivo, carregando na primeira vez.
    fn picture(&mut self, path: PathBuf) -> PyResult<usize> {
        self.check()?;
        if let Some(&id) = self.inner.paths.get(&path) {
            return Ok(id);
        }
        let pic = Picture::load(&path).map_err(|e| {
            PyRuntimeError::new_err(format!("cannot load image {}: {e}", path.display()))
        })?;
        self.inner.images.push(pic);
        let id = self.inner.images.len() - 1;
        self.inner.paths.insert(path, id);
        Ok(id)
    }
}

#[pymethods]
impl Overlay {
    /// Overlay sobre uma janela: PID, nome do executavel ("game.exe"), titulo da
    /// janela, um `pk.Process`, ou `hwnd` direto. Com `partial`, basta um pedaco do
    /// titulo, desde que so uma janela o tenha.
    #[new]
    #[pyo3(signature = (target = None, foreground_only = true, *, hwnd = None, partial = false))]
    fn new(
        target: Option<Target>,
        foreground_only: bool,
        hwnd: Option<isize>,
        partial: bool,
    ) -> PyResult<Self> {
        let hwnd = match (target, hwnd) {
            (Some(_), Some(_)) => return Err(PyValueError::new_err("give target or hwnd, not both")),
            (Some(t), None) => window::find(t, partial)?,
            (None, Some(h)) => {
                let h = HWND(h as *mut core::ffi::c_void);
                if !unsafe { IsWindow(h) }.as_bool() {
                    return Err(PyRuntimeError::new_err(format!("window {:#x} not found", h.0 as isize)));
                }
                h
            }
            (None, None) => return Err(PyValueError::new_err("give a target or hwnd")),
        };
        Ok(Self { inner: Inner::new(hwnd, foreground_only).map_err(os_err)?, open: false })
    }

    /// `while ov.frame():` mostra o quadro anterior e comeca o proximo. False
    /// quando a janela alvo fechou.
    fn frame(&mut self, py: Python<'_>) -> PyResult<bool> {
        if std::mem::take(&mut self.open) {
            self.end(py)?;
        }
        self.open = self.begin()?;
        Ok(self.open)
    }

    /// Jeito manual: comeca um quadro. False quando a janela alvo fechou.
    fn begin(&mut self) -> PyResult<bool> {
        self.check()?;
        self.open = false;
        self.inner.cmds.clear();
        self.inner.follow().map_err(os_err)
    }

    /// Jeito manual: desenha o quadro de `begin` e espera o vsync.
    fn end(&mut self, py: Python<'_>) -> PyResult<()> {
        self.check()?;
        self.open = false;
        let inner = &mut self.inner;
        py.detach(|| inner.flush()).map_err(os_err)
    }

    /// (largura, altura) da area do alvo, em pixels.
    #[getter]
    fn size(&self) -> (i32, i32) {
        (self.inner.area.2, self.inner.area.3)
    }

    /// Posicao 3D -> pixel do overlay (usa o tamanho dele). None se atras da camera.
    #[pyo3(signature = (matrix, pos, layout = "column"))]
    fn world_to_screen(
        &self,
        matrix: [f64; 16],
        pos: (f64, f64, f64),
        layout: &str,
    ) -> PyResult<Option<(f64, f64)>> {
        let (w, h) = self.size();
        crate::project(matrix, pos, w as f64, h as f64, layout)
    }

    #[pyo3(signature = (x, y, width, height, color = None, thickness = 1.0, fill = false))]
    #[allow(clippy::too_many_arguments)]
    fn rect(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        color: Option<&Bound<'_, PyAny>>,
        thickness: f32,
        fill: bool,
    ) -> PyResult<()> {
        let color = self::color(color, WHITE)?;
        let r = D2D_RECT_F { left: x, top: y, right: x + width, bottom: y + height };
        self.push(Cmd::Rect { r, color, thickness, fill })
    }

    #[pyo3(signature = (x1, y1, x2, y2, color = None, thickness = 1.0))]
    #[allow(clippy::too_many_arguments)]
    fn line(
        &mut self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: Option<&Bound<'_, PyAny>>,
        thickness: f32,
    ) -> PyResult<()> {
        let color = self::color(color, WHITE)?;
        let (a, b) = (D2D_POINT_2F { x: x1, y: y1 }, D2D_POINT_2F { x: x2, y: y2 });
        self.push(Cmd::Line { a, b, color, thickness })
    }

    #[pyo3(signature = (x, y, radius, color = None, thickness = 1.0, fill = false))]
    fn circle(
        &mut self,
        x: f32,
        y: f32,
        radius: f32,
        color: Option<&Bound<'_, PyAny>>,
        thickness: f32,
        fill: bool,
    ) -> PyResult<()> {
        let color = self::color(color, WHITE)?;
        let e = D2D1_ELLIPSE { point: D2D_POINT_2F { x, y }, radiusX: radius, radiusY: radius };
        self.push(Cmd::Circle { e, color, thickness, fill })
    }

    /// (largura, altura) que o texto ocupa, em pixels.
    #[pyo3(signature = (text, size = 14.0, font = "Segoe UI"))]
    fn text_size(&mut self, text: &str, size: f32, font: &str) -> PyResult<(f32, f32)> {
        self.check()?;
        check_text_size(size)?;
        self.inner.measure(text, size, font).map_err(os_err)
    }

    /// Carrega uma imagem (PNG, JPEG, BMP...) antes de usar, e diz o tamanho dela.
    /// Opcional: `image("arquivo.png", ...)` tambem carrega, uma vez so.
    fn load_image(&mut self, path: PathBuf) -> PyResult<Image> {
        let id = self.picture(path.clone())?;
        let pic = &self.inner.images[id];
        Ok(Image { path, width: pic.w, height: pic.h })
    }

    /// `image`: o caminho do arquivo ou o que `load_image` devolveu. Sem `width` e
    /// `height`, usa o tamanho original.
    #[pyo3(signature = (image, x, y, width = None, height = None, opacity = 1.0))]
    #[allow(clippy::too_many_arguments)]
    fn image(
        &mut self,
        image: &Bound<'_, PyAny>,
        x: f32,
        y: f32,
        width: Option<f32>,
        height: Option<f32>,
        opacity: f32,
    ) -> PyResult<()> {
        let path = match image.cast::<Image>() {
            Ok(img) => img.get().path.clone(),
            Err(_) => image.extract::<PathBuf>().map_err(|_| {
                PyTypeError::new_err("image must be a file path or what load_image returned")
            })?,
        };
        let id = self.picture(path)?;
        let pic = &self.inner.images[id];
        let (w, h) = (width.unwrap_or(pic.w as f32), height.unwrap_or(pic.h as f32));
        let r = D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h };
        self.push(Cmd::Image { id, r, opacity: opacity.clamp(0.0, 1.0) })
    }

    /// `align`: "left" (x e a esquerda do texto), "center" ou "right". `outline`:
    /// True para um contorno preto de 1 px, ou a cor dele. Se a fonte nao existir,
    /// o Windows usa uma substituta.
    #[pyo3(signature = (x, y, text, size = 14.0, color = None, font = "Segoe UI", align = "left", outline = None))]
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        x: f32,
        y: f32,
        text: &str,
        size: f32,
        color: Option<&Bound<'_, PyAny>>,
        font: &str,
        align: &str,
        outline: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        self.check()?;
        check_text_size(size)?;
        let color = self::color(color, WHITE)?;
        let outline = match outline {
            Some(o) if o.is_instance_of::<PyBool>() => o.is_truthy()?.then_some(BLACK),
            o => o.filter(|o| !o.is_none()).map(|o| self::color(Some(o), BLACK)).transpose()?,
        };
        let x = match align {
            "left" => x,
            "center" => x - self.inner.measure(text, size, font).map_err(os_err)?.0 / 2.0,
            "right" => x - self.inner.measure(text, size, font).map_err(os_err)?.0,
            _ => {
                return Err(PyValueError::new_err(format!(
                    "unknown align {align:?}: use left, center or right"
                )))
            }
        };
        let text = text.encode_utf16().collect();
        self.push(Cmd::Text { x, y, text, color, outline, size, font: font.to_string() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Precisa de desktop. Rode com:
    //   cargo test --no-default-features -- --ignored
    #[test]
    #[ignore = "precisa de desktop"]
    fn recovers_from_device_loss() {
        unsafe {
            let target = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("peekmem test"),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                64,
                64,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let mut ov = Inner::new(target, false).unwrap();
            ov.images.push(Picture { w: 2, h: 2, pixels: vec![255; 16] });
            let draw_image = |ov: &mut Inner| {
                let r = D2D_RECT_F { left: 0.0, top: 0.0, right: 9.0, bottom: 9.0 };
                ov.cmds.push(Cmd::Image { id: 0, r, opacity: 1.0 });
                ov.flush().unwrap();
            };
            draw_image(&mut ov);
            assert_eq!(ov.gpu.as_ref().unwrap().bitmaps.len(), 1);

            ov.gpu_failed(DXGI_ERROR_DEVICE_REMOVED.into()).unwrap();
            assert!(ov.gpu.is_none());
            ov.flush().unwrap(); // sem GPU: nao quebra
            assert!(ov.follow().unwrap());
            assert_eq!(ov.gpu.as_ref().unwrap().size, (64, 64));
            draw_image(&mut ov); // a imagem volta sozinha
            assert_eq!(ov.gpu.as_ref().unwrap().bitmaps.len(), 1);
            assert!(ov.lost_since.is_none());

            // Outro erro nao e engolido.
            assert!(ov.gpu_failed(E_INVALIDARG.into()).is_err());
            // Queda que nao volta vira erro.
            ov.lost_since = Instant::now().checked_sub(GPU_RETRY * 2);
            assert!(ov.gpu_failed(DXGI_ERROR_DEVICE_REMOVED.into()).is_err());
            drop(ov);
            DestroyWindow(target).unwrap();
        }
    }
}

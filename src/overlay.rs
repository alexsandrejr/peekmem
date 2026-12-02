//! Overlay transparente sobre a janela de outro processo (so Windows).
//!
//! Direct2D desenha numa swapchain com alpha, e o DirectComposition a entrega
//! direto ao compositor. A janela nao aparece na barra de tarefas nem no Alt+Tab,
//! nunca recebe foco, e o clique passa pra janela de baixo.
//!
//! Os metodos de desenho so anotam comandos; `end` executa tudo de uma vez, com o
//! GIL liberado durante o desenho e a espera do vsync.

use std::collections::HashMap;
use std::time::Duration;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;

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
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const CLASS: PCWSTR = w!("peekmem_overlay");

fn os_err(e: windows::core::Error) -> PyErr {
    PyRuntimeError::new_err(format!("overlay failed: {e}"))
}

/// Coordenadas em pixels reais enquanto vive, sem mudar o DPI do resto do script.
struct DpiScope(DPI_AWARENESS_CONTEXT);

impl DpiScope {
    fn enter() -> Self {
        Self(unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        })
    }
}

impl Drop for DpiScope {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

enum Cmd {
    Rect { r: D2D_RECT_F, color: u32, thickness: f32, fill: bool },
    Line { a: D2D_POINT_2F, b: D2D_POINT_2F, color: u32, thickness: f32 },
    Text { x: f32, y: f32, text: Vec<u16>, color: u32, size: f32 },
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

/// Janela + GPU. Separado do pyclass pra poder ir pra dentro do allow_threads.
struct Inner {
    target: HWND,
    hwnd: HWND,
    tid: u32,
    /// (x, y, largura, altura) atual na tela.
    area: (i32, i32, i32, i32),
    visible: bool,
    swap: IDXGISwapChain1,
    ctx: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    dwrite: IDWriteFactory,
    /// Formato de texto por tamanho de fonte (bits do f32).
    formats: HashMap<u32, IDWriteTextFormat>,
    cmds: Vec<Cmd>,
    // O compositor para de mostrar a janela se estes forem soltos.
    _dcomp: (IDCompositionDevice, IDCompositionTarget, IDCompositionVisual),
}

// SAFETY: toda chamada publica confere que esta na thread criadora (`check`), e o
// allow_threads roda o closure nessa mesma thread. Fora dela so acontece o Drop,
// que nao usa a janela diretamente.
unsafe impl Send for Inner {}

impl Inner {
    fn new(target: HWND) -> Result<Self> {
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

            // GPU antes da janela: se falhar aqui nao sobra janela orfa.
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
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;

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
            let attach = || -> Result<_> {
                let t = dcomp.CreateTargetForHwnd(hwnd, true)?;
                let v = dcomp.CreateVisual()?;
                v.SetContent(&swap)?;
                t.SetRoot(&v)?;
                dcomp.Commit()?;
                Ok((t, v))
            };
            let (t, v) = attach().inspect_err(|_| {
                let _ = DestroyWindow(hwnd);
            })?;

            let mut me = Self {
                target,
                hwnd,
                tid: GetCurrentThreadId(),
                area: (0, 0, 0, 0),
                visible: false,
                swap,
                ctx,
                brush,
                dwrite,
                formats: HashMap::new(),
                cmds: Vec::new(),
                _dcomp: (dcomp, t, v),
            };
            me.follow()?;
            Ok(me)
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
            if (area.2, area.3) != (self.area.2, self.area.3) {
                self.resize(area.2 as u32, area.3 as u32)?;
            }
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

    unsafe fn resize(&mut self, w: u32, h: u32) -> Result<()> {
        unsafe {
            self.ctx.SetTarget(None);
            self.swap
                .ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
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
        Ok(())
    }

    fn format(&mut self, size: f32) -> Result<IDWriteTextFormat> {
        if let Some(f) = self.formats.get(&size.to_bits()) {
            return Ok(f.clone());
        }
        let f = unsafe {
            let f = self.dwrite.CreateTextFormat(
                w!("Segoe UI"),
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
        self.formats.insert(size.to_bits(), f.clone());
        Ok(f)
    }

    /// Desenha os comandos anotados e apresenta, esperando o vsync.
    fn flush(&mut self) -> Result<()> {
        let cmds = std::mem::take(&mut self.cmds);
        if !self.visible {
            // Sem quadro pra apresentar nao ha vsync: nao queimar CPU.
            std::thread::sleep(Duration::from_millis(16));
            return Ok(());
        }
        // Formatos antes do BeginDraw: um erro no meio deixaria o desenho aberto.
        let mut formats = Vec::new();
        for c in &cmds {
            if let Cmd::Text { size, .. } = c {
                formats.push(self.format(*size)?);
            }
        }
        let mut formats = formats.iter();
        unsafe {
            let (ctx, brush) = (&self.ctx, &self.brush);
            ctx.BeginDraw();
            ctx.Clear(Some(&D2D1_COLOR_F::default()));
            for c in &cmds {
                match c {
                    Cmd::Rect { r, color, thickness, fill } => {
                        brush.SetColor(&color_f(*color));
                        if *fill {
                            ctx.FillRectangle(r, brush);
                        } else {
                            ctx.DrawRectangle(r, brush, *thickness, None);
                        }
                    }
                    Cmd::Line { a, b, color, thickness } => {
                        brush.SetColor(&color_f(*color));
                        ctx.DrawLine(*a, *b, brush, *thickness, None);
                    }
                    Cmd::Text { x, y, text, color, .. } => {
                        brush.SetColor(&color_f(*color));
                        let area = D2D_RECT_F { left: *x, top: *y, right: x + 1e5, bottom: y + 1e5 };
                        ctx.DrawText(
                            text,
                            formats.next().unwrap(),
                            &area,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_NONE,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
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

#[pyclass(module = "peekmem")]
pub struct Overlay {
    inner: Inner,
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
}

#[pymethods]
impl Overlay {
    /// Overlay sobre a janela com exatamente este titulo.
    #[new]
    fn new(title: &str) -> PyResult<Self> {
        let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
        // O codigo de erro do FindWindowW nao diz nada util aqui.
        let target = unsafe { FindWindowW(PCWSTR::null(), PCWSTR(wide.as_ptr())) }
            .map_err(|_| PyRuntimeError::new_err(format!("window {title:?} not found")))?;
        Ok(Self { inner: Inner::new(target).map_err(os_err)? })
    }

    /// Comeca um quadro. False quando a janela alvo fechou.
    fn begin(&mut self) -> PyResult<bool> {
        self.check()?;
        self.inner.cmds.clear();
        self.inner.follow().map_err(os_err)
    }

    /// Desenha o quadro e espera o vsync.
    fn end(&mut self, py: Python<'_>) -> PyResult<()> {
        self.check()?;
        let inner = &mut self.inner;
        py.allow_threads(|| inner.flush()).map_err(os_err)
    }

    /// (largura, altura) da area do alvo, em pixels.
    #[getter]
    fn size(&self) -> (i32, i32) {
        (self.inner.area.2, self.inner.area.3)
    }

    #[pyo3(signature = (x, y, w, h, color, thickness = 1.0, fill = false))]
    #[allow(clippy::too_many_arguments)]
    fn rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: u32,
        thickness: f32,
        fill: bool,
    ) -> PyResult<()> {
        let r = D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h };
        self.push(Cmd::Rect { r, color, thickness, fill })
    }

    #[pyo3(signature = (x1, y1, x2, y2, color, thickness = 1.0))]
    fn line(
        &mut self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: u32,
        thickness: f32,
    ) -> PyResult<()> {
        let (a, b) = (D2D_POINT_2F { x: x1, y: y1 }, D2D_POINT_2F { x: x2, y: y2 });
        self.push(Cmd::Line { a, b, color, thickness })
    }

    #[pyo3(signature = (x, y, text, size = 14.0, color = 0xFFFF_FFFF))]
    fn text(&mut self, x: f32, y: f32, text: &str, size: f32, color: u32) -> PyResult<()> {
        let text = text.encode_utf16().collect();
        self.push(Cmd::Text { x, y, text, color, size })
    }
}

//! Imagem da area cliente de uma janela, com PrintWindow.
//!
//! O DC e o bitmap ficam guardados entre capturas e so sao refeitos quando o
//! tamanho muda: a captura roda em laco e nao pode vazar objetos de GDI.

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic};

use crate::window::DpiScope;

/// PW_CLIENTONLY | PW_RENDERFULLCONTENT. Sem o segundo, janela desenhada pela placa
/// de video sai preta.
const PW_FLAGS: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(1 | 2);

/// DC de memoria com um DIB de 32 bits, linhas de cima para baixo.
pub struct Canvas {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *const u8,
    w: i32,
    h: i32,
}

// SAFETY: os handles de GDI de um DC de memoria podem ser usados de qualquer thread,
// um por vez; quem guarda o Canvas o protege com um Mutex.
unsafe impl Send for Canvas {}

impl Canvas {
    fn new(w: i32, h: i32) -> PyResult<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(PyRuntimeError::new_err("CreateCompatibleDC failed"));
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // negativa: linhas de cima para baixo
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = match CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) if !bits.is_null() => b,
                _ => {
                    let _ = DeleteDC(dc);
                    return Err(PyRuntimeError::new_err(format!("CreateDIBSection {w}x{h} failed")));
                }
            };
            let old = SelectObject(dc, bmp);
            Ok(Self { dc, bmp, old, bits: bits as *const u8, w, h })
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp);
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Retangulo pedido, ja cortado para caber na area cliente.
pub struct Shot {
    x: usize,
    y: usize,
    pub w: usize,
    pub h: usize,
}

impl Shot {
    pub fn len(&self) -> usize {
        self.w * self.h * 4
    }
}

/// `region` (x, y, largura, altura) cortada para caber em `size`.
fn clip(region: Option<(i32, i32, i32, i32)>, (cw, ch): (i32, i32)) -> PyResult<Shot> {
    let (x, y, w, h) = region.unwrap_or((0, 0, cw, ch));
    if w <= 0 || h <= 0 {
        return Err(PyValueError::new_err(format!("invalid region size: {w}x{h}")));
    }
    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = ((x as i64 + w as i64).min(cw as i64) as i32, (y as i64 + h as i64).min(ch as i64) as i32);
    if x1 <= x0 || y1 <= y0 {
        return Err(PyValueError::new_err(format!(
            "region {:?} is outside the client area ({cw}x{ch})",
            (x, y, w, h)
        )));
    }
    Ok(Shot { x: x0 as usize, y: y0 as usize, w: (x1 - x0) as usize, h: (y1 - y0) as usize })
}

/// Desenha a janela em `canvas` (refeito se o tamanho mudou). None se ela esta
/// minimizada ou sem area cliente: nesse caso o PrintWindow nao desenha nada.
pub fn shoot(
    h: HWND,
    canvas: &mut Option<Canvas>,
    region: Option<(i32, i32, i32, i32)>,
) -> PyResult<Option<Shot>> {
    let _dpi = DpiScope::enter();
    if unsafe { IsIconic(h) }.as_bool() {
        return Ok(None);
    }
    let mut rc = RECT::default();
    if unsafe { GetClientRect(h, &mut rc) }.is_err() {
        return Err(PyRuntimeError::new_err("the target window is closed"));
    }
    let size = (rc.right, rc.bottom);
    if size.0 <= 0 || size.1 <= 0 {
        return Ok(None);
    }
    let shot = clip(region, size)?;
    if canvas.as_ref().is_none_or(|c| (c.w, c.h) != size) {
        *canvas = None; // solta o velho antes de criar o novo
        *canvas = Some(Canvas::new(size.0, size.1)?);
    }
    let c = canvas.as_ref().unwrap();
    unsafe {
        if !PrintWindow(h, c.dc, PW_FLAGS).as_bool() {
            return Err(PyRuntimeError::new_err(format!(
                "PrintWindow failed: {}",
                windows::core::Error::from_win32().message()
            )));
        }
        // o GDI pode adiar a escrita no DIB
        let _ = GdiFlush();
    }
    Ok(Some(shot))
}

/// Copia o retangulo de `shot` (BGRA, de cima para baixo) do canvas para `out`.
pub fn copy(canvas: &Canvas, shot: &Shot, out: &mut [u8]) {
    let stride = canvas.w as usize * 4;
    let row = shot.w * 4;
    // SAFETY: o DIB tem w*h*4 bytes, e shot esta dentro dele (clip).
    let all = unsafe { std::slice::from_raw_parts(canvas.bits, stride * canvas.h as usize) };
    for (i, dst) in out.chunks_exact_mut(row).enumerate() {
        let start = (shot.y + i) * stride + shot.x * 4;
        dst.copy_from_slice(&all[start..start + row]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_region() {
        let s = clip(None, (100, 50)).unwrap();
        assert_eq!((s.x, s.y, s.w, s.h), (0, 0, 100, 50));
        let s = clip(Some((-10, 40, 30, 30)), (100, 50)).unwrap();
        assert_eq!((s.x, s.y, s.w, s.h), (0, 40, 20, 10));
        assert!(clip(Some((100, 0, 5, 5)), (100, 50)).is_err());
        assert!(clip(Some((0, 0, 0, 5)), (100, 50)).is_err());
    }
}

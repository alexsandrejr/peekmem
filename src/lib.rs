//! peekmem - leitura/escrita de memoria de processo externo, rapida.
//!
//! Camadas:
//!   raw.rs      -> FFI do Windows
//!   process.rs  -> classe `Process` exposta ao Python
//!   scan.rs     -> AOB / pattern scan com SIMD
//!   overlay.rs  -> overlay transparente
//!   input.rs    -> teclado e mouse
//!   capture.rs  -> imagem de uma janela
//!   window.rs   -> encontrar janelas
//!   error.rs    -> excecao `peekmem.MemoryAccessError`

mod capture;
mod error;
mod input;
mod overlay;
mod process;
mod raw;
mod scan;
mod structs;
mod window;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// PID de um processo pelo nome do executavel, ou None.
#[pyfunction]
fn pid_by_name(name: &str) -> PyResult<Option<u32>> {
    raw::pid_by_name(name)
}

/// Processos em execucao: lista de (pid, nome do executavel).
#[pyfunction]
fn list_processes() -> PyResult<Vec<(u32, String)>> {
    raw::processes()
}

/// Posicao 3D -> pixel, com a view-projection de 16 floats. None se o ponto estiver
/// atras da camera. `layout`: "column" (x em m[0], m[4], m[8], m[12]) ou "row"
/// (x em m[0], m[1], m[2], m[3]).
#[pyfunction]
#[pyo3(signature = (matrix, pos, width, height, layout = "column"))]
fn world_to_screen(
    matrix: [f64; 16],
    pos: (f64, f64, f64),
    width: f64,
    height: f64,
    layout: &str,
) -> PyResult<Option<(f64, f64)>> {
    project(matrix, pos, width, height, layout)
}

/// O calculo de `world_to_screen`, usado tambem por `Overlay.world_to_screen`.
pub(crate) fn project(
    matrix: [f64; 16],
    pos: (f64, f64, f64),
    width: f64,
    height: f64,
    layout: &str,
) -> PyResult<Option<(f64, f64)>> {
    let (line, step) = match layout {
        "column" => (1, 4),
        "row" => (4, 1),
        _ => return Err(PyValueError::new_err(format!("unknown layout {layout:?}: use column or row"))),
    };
    let clip = |i: usize| {
        let m = |j: usize| matrix[i * line + j * step];
        m(0) * pos.0 + m(1) * pos.1 + m(2) * pos.2 + m(3)
    };
    let w = clip(3);
    let x = (1.0 + clip(0) / w) * width / 2.0;
    let y = (1.0 - clip(1) / w) * height / 2.0;
    Ok((w > 0.001 && x.is_finite() && y.is_finite()).then_some((x, y)))
}

#[pymodule]
fn peekmem(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add_class::<process::Process>()?;
    m.add_class::<overlay::Overlay>()?;
    m.add_class::<overlay::Image>()?;
    m.add_class::<structs::Struct>()?;
    input::register(m)?;
    m.add("MemoryAccessError", m.py().get_type::<error::MemoryAccessError>())?;
    m.add_function(wrap_pyfunction!(pid_by_name, m)?)?;
    m.add_function(wrap_pyfunction!(list_processes, m)?)?;
    m.add_function(wrap_pyfunction!(world_to_screen, m)?)?;
    Ok(())
}

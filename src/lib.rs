//! peekmem - leitura/escrita de memoria de processo externo, rapida.
//!
//! Camadas:
//!   raw.rs      -> FFI por plataforma (Windows / Linux), mesma API nos dois
//!   process.rs  -> classe `Process` exposta ao Python
//!   scan.rs     -> AOB / pattern scan com SIMD
//!   overlay.rs  -> overlay transparente (so Windows)
//!   error.rs    -> excecao `peekmem.MemoryError`

mod error;
#[cfg(windows)]
mod overlay;
mod process;
mod raw;
mod scan;

use pyo3::prelude::*;

/// Fora do Windows o overlay existe so pra dar um erro claro.
#[cfg(not(windows))]
mod overlay {
    use pyo3::{exceptions::PyNotImplementedError, prelude::*};

    #[pyclass(module = "peekmem")]
    pub struct Overlay;

    #[pymethods]
    impl Overlay {
        #[new]
        #[pyo3(signature = (target, foreground_only = true, partial = false))]
        fn new(target: &Bound<'_, PyAny>, foreground_only: bool, partial: bool) -> PyResult<Self> {
            let _ = (target, foreground_only, partial);
            Err(PyNotImplementedError::new_err("Overlay is only available on Windows"))
        }
    }
}

/// PID de um processo pelo nome do executavel, ou None.
#[pyfunction]
fn pid_by_name(name: &str) -> Option<u32> {
    raw::pid_by_name(name)
}

/// Abre um processo pelo nome (atalho pra Process.from_name).
#[pyfunction]
fn open_process(name: &str) -> PyResult<process::Process> {
    process::Process::from_name(name)
}

#[pymodule]
fn peekmem(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    m.add_class::<process::Process>()?;
    m.add_class::<overlay::Overlay>()?;
    m.add("MemoryError", m.py().get_type_bound::<error::MemoryError>())?;
    m.add_function(wrap_pyfunction!(pid_by_name, m)?)?;
    m.add_function(wrap_pyfunction!(open_process, m)?)?;
    Ok(())
}

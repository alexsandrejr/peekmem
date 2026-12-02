//! peekmem - leitura/escrita de memoria de processo externo, rapida.
//!
//! Camadas:
//!   raw.rs      -> FFI do Windows
//!   process.rs  -> classe `Process` exposta ao Python
//!   scan.rs     -> AOB / pattern scan com SIMD
//!   overlay.rs  -> overlay transparente
//!   error.rs    -> excecao `peekmem.MemoryError`

mod error;
mod overlay;
mod process;
mod raw;
mod scan;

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
    m.add("MemoryError", m.py().get_type::<error::MemoryError>())?;
    m.add_function(wrap_pyfunction!(pid_by_name, m)?)?;
    m.add_function(wrap_pyfunction!(list_processes, m)?)?;
    m.add_function(wrap_pyfunction!(open_process, m)?)?;
    Ok(())
}

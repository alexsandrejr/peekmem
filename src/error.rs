use std::ffi::CString;

use pyo3::create_exception;
use pyo3::exceptions::{PyDeprecationWarning, PyException};
use pyo3::prelude::*;

// Excecao propria: `peekmem.MemoryAccessError` (o nome antigo `MemoryError` se
// confundia com o do Python, de quando falta RAM).
// Principio da lib: nunca falhar em silencio. Toda operacao que nao
// completou vira excecao com endereco e motivo.
create_exception!(peekmem, MemoryAccessError, PyException);

/// Helper pra montar mensagem de erro com endereco em hex.
pub fn err_at(op: &str, address: usize) -> pyo3::PyErr {
    MemoryAccessError::new_err(format!(
        "{op} failed at {address:#018x} ({})",
        last_os_error()
    ))
}

/// Transferencia parcial: a syscall nao falhou, mas moveu menos bytes que o
/// pedido (tipico quando a faixa atravessa regiao nao mapeada). Reportar isso
/// como erro do SO daria "Success (os error 0)", que confunde.
pub fn err_partial(op: &str, address: usize, got: usize, want: usize) -> pyo3::PyErr {
    MemoryAccessError::new_err(format!(
        "{op} partial at {address:#018x}: {got} of {want} bytes \
         (a faixa provavelmente atravessa memoria nao mapeada)"
    ))
}

/// Falha de uma chamada do SO que nao envolve endereco.
pub fn err_os(op: &str) -> pyo3::PyErr {
    MemoryAccessError::new_err(format!("{op} failed ({})", last_os_error()))
}

pub fn err_msg(msg: impl Into<String>) -> pyo3::PyErr {
    MemoryAccessError::new_err(msg.into())
}

fn last_os_error() -> String {
    std::io::Error::last_os_error().to_string()
}

/// Aviso de nome antigo. Os nomes antigos saem na 0.9.0.
pub fn deprecated(py: Python<'_>, old: &str, new: &str) -> PyResult<()> {
    let msg = format!("{old} is deprecated, use {new} (the old name goes away in 0.9.0)");
    let msg = CString::new(msg).expect("sem NUL");
    PyErr::warn(py, &py.get_type::<PyDeprecationWarning>(), &msg, 1)
}

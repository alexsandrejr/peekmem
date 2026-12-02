//! A classe `Process` exposta ao Python.
//!
//! Nomenclatura travada em 2026-12-02 (ver peekmem-plano.md):
//!   - verbos  : read_ / write_
//!   - tipos   : sufixo tecnico explicito (f32, i32, u8, ...)
//!   - scan    : aob_scan / aob_scan_all
//!   - idioma  : API e mensagens de erro em ingles
//!
//! Todo metodo tipado e wrapper fino sobre `read_pod` / `write_pod`.

use std::collections::HashMap;
use std::sync::Mutex;

use pyo3::prelude::*;
use pyo3::types::PyBytes;

use crate::error::err_msg;
use crate::raw;
use crate::scan::Pattern;

/// Como `vec![0u8; n]`, mas devolve MemoryError se nao couber: com vec![] um
/// tamanho gigante derrubaria o interpretador Python inteiro.
fn zeroed(n: usize) -> PyResult<Vec<u8>> {
    if n == 0 {
        return Ok(Vec::new());
    }
    let fail = || err_msg(format!("cannot allocate {n} bytes"));
    let layout = std::alloc::Layout::array::<u8>(n).map_err(|_| fail())?;
    // SAFETY: layout tem tamanho > 0; o bloco e zerado e tem exatamente n bytes
    // com o alinhamento de u8, entao o Vec pode assumir a posse. alloc_zeroed em
    // vez de try_reserve + resize: paginas so sao tocadas quando usadas.
    unsafe {
        let p = std::alloc::alloc_zeroed(layout);
        if p.is_null() {
            return Err(fail());
        }
        Ok(Vec::from_raw_parts(p, n, n))
    }
}

/// Junta trechos [inicio, fim) colados (ex: .text e .rdata), senao um match na
/// fronteira entre eles se perderia. Espera a entrada em ordem de endereco.
fn merge_spans(parts: impl Iterator<Item = (usize, usize)>) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (s, e) in parts {
        match out.last_mut() {
            Some(last) if last.1 == s => last.1 = e,
            _ => out.push((s, e)),
        }
    }
    out
}

#[pyclass(module = "peekmem")]
pub struct Process {
    #[pyo3(get)]
    pid: u32,
    handle: raw::Handle,
    /// Cache de base address por modulo: evita reenumerar a cada chamada.
    module_cache: Mutex<HashMap<String, usize>>,
}

impl Process {
    // ---------- nucleo tipado (sem alocacao no heap) ----------

    #[inline]
    fn read_pod<T: Copy>(&self, address: usize) -> PyResult<T> {
        let mut val: T = unsafe { std::mem::zeroed() };
        let n = std::mem::size_of::<T>();
        let buf = unsafe { std::slice::from_raw_parts_mut(&mut val as *mut T as *mut u8, n) };
        raw::read(&self.handle, address, buf)?;
        Ok(val)
    }

    #[inline]
    fn write_pod<T: Copy>(&self, address: usize, value: T) -> PyResult<()> {
        let n = std::mem::size_of::<T>();
        let buf = unsafe { std::slice::from_raw_parts(&value as *const T as *const u8, n) };
        raw::write(&self.handle, address, buf)
    }

    fn module_range(&self, name: &str) -> PyResult<(usize, usize)> {
        raw::module_range(&self.handle, self.pid, name)
            .ok_or_else(|| err_msg(format!("module {name:?} not found in pid {}", self.pid)))
    }

    /// Scan de [start, end) em blocos, pra limitar a memoria usada.
    fn scan_span(&self, pat: &Pattern, start: usize, end: usize) -> PyResult<Option<usize>> {
        const CHUNK: usize = 4 * 1024 * 1024;
        pat.find_chunked(start, end - start, CHUNK, |a, buf| raw::read(&self.handle, a, buf))
    }

    /// Le `size` bytes de cada endereco num buffer so, com o GIL liberado.
    fn read_batch_raw(&self, py: Python<'_>, addrs: &[usize], size: usize) -> PyResult<Vec<u8>> {
        py.allow_threads(|| {
            let too_big = || err_msg(format!("batch too large: {} x {size} bytes", addrs.len()));
            let total = addrs.len().checked_mul(size).ok_or_else(too_big)?;
            let mut buf = zeroed(total)?;
            raw::read_batch(&self.handle, addrs, size, &mut buf)?;
            Ok(buf)
        })
    }
}

#[pymethods]
impl Process {
    /// Abre por PID.
    #[new]
    fn new(pid: u32) -> PyResult<Self> {
        Ok(Self {
            pid,
            handle: raw::open(pid)?,
            module_cache: Mutex::new(HashMap::new()),
        })
    }

    /// Abre por nome do executavel: `Process.from_name("game.exe")`.
    #[staticmethod]
    pub fn from_name(name: &str) -> PyResult<Self> {
        let pid = raw::pid_by_name(name)
            .ok_or_else(|| err_msg(format!("process {name:?} not found")))?;
        Self::new(pid)
    }

    // ------------------------------------------------------ cru ---

    /// Le `size` bytes crus.
    fn read_bytes<'py>(
        &self,
        py: Python<'py>,
        address: usize,
        size: usize,
    ) -> PyResult<Bound<'py, PyBytes>> {
        // PyBytes::new_bound_with escreve direto no buffer do objeto Python:
        // zero copia intermediaria.
        PyBytes::new_bound_with(py, size, |buf| raw::read(&self.handle, address, buf))
    }

    fn write_bytes(&self, address: usize, data: &[u8]) -> PyResult<()> {
        raw::write(&self.handle, address, data)
    }

    // ---------------------------------------------------- batch ---

    /// Le `size` bytes de cada endereco, agrupando syscalls. Resultado na ordem
    /// de `addresses`; se qualquer um falhar, levanta MemoryError.
    fn read_batch<'py>(
        &self,
        py: Python<'py>,
        addresses: Vec<usize>,
        size: usize,
    ) -> PyResult<Vec<Bound<'py, PyBytes>>> {
        let buf = self.read_batch_raw(py, &addresses, size)?;
        Ok((0..addresses.len())
            .map(|i| PyBytes::new_bound(py, &buf[i * size..][..size]))
            .collect())
    }

    /// Como `read_batch`, mas devolve um f32 por endereco.
    fn read_batch_f32(&self, py: Python<'_>, addresses: Vec<usize>) -> PyResult<Vec<f32>> {
        let buf = self.read_batch_raw(py, &addresses, 4)?;
        Ok(buf
            .chunks_exact(4)
            .map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
            .collect())
    }

    // -------------------------------------------- inteiros/floats ---

    fn read_i8(&self, address: usize) -> PyResult<i8> { self.read_pod(address) }
    fn read_u8(&self, address: usize) -> PyResult<u8> { self.read_pod(address) }
    fn read_i16(&self, address: usize) -> PyResult<i16> { self.read_pod(address) }
    fn read_u16(&self, address: usize) -> PyResult<u16> { self.read_pod(address) }
    fn read_i32(&self, address: usize) -> PyResult<i32> { self.read_pod(address) }
    fn read_u32(&self, address: usize) -> PyResult<u32> { self.read_pod(address) }
    fn read_i64(&self, address: usize) -> PyResult<i64> { self.read_pod(address) }
    fn read_u64(&self, address: usize) -> PyResult<u64> { self.read_pod(address) }
    fn read_f32(&self, address: usize) -> PyResult<f32> { self.read_pod(address) }
    fn read_f64(&self, address: usize) -> PyResult<f64> { self.read_pod(address) }
    fn read_bool(&self, address: usize) -> PyResult<bool> {
        Ok(self.read_pod::<u8>(address)? != 0)
    }
    /// Ponteiro do tamanho nativo (8 bytes em x64).
    fn read_ptr(&self, address: usize) -> PyResult<usize> { self.read_pod(address) }

    fn write_i8(&self, address: usize, v: i8) -> PyResult<()> { self.write_pod(address, v) }
    fn write_u8(&self, address: usize, v: u8) -> PyResult<()> { self.write_pod(address, v) }
    fn write_i16(&self, address: usize, v: i16) -> PyResult<()> { self.write_pod(address, v) }
    fn write_u16(&self, address: usize, v: u16) -> PyResult<()> { self.write_pod(address, v) }
    fn write_i32(&self, address: usize, v: i32) -> PyResult<()> { self.write_pod(address, v) }
    fn write_u32(&self, address: usize, v: u32) -> PyResult<()> { self.write_pod(address, v) }
    fn write_i64(&self, address: usize, v: i64) -> PyResult<()> { self.write_pod(address, v) }
    fn write_u64(&self, address: usize, v: u64) -> PyResult<()> { self.write_pod(address, v) }
    fn write_f32(&self, address: usize, v: f32) -> PyResult<()> { self.write_pod(address, v) }
    fn write_f64(&self, address: usize, v: f64) -> PyResult<()> { self.write_pod(address, v) }
    fn write_bool(&self, address: usize, v: bool) -> PyResult<()> {
        self.write_pod(address, v as u8)
    }

    // ------------------------------------------------- compostos ---

    /// Vetor 3D (3 floats contiguos) - 1 syscall so, nao 3.
    fn read_vec3(&self, address: usize) -> PyResult<(f32, f32, f32)> {
        let v: [f32; 3] = self.read_pod(address)?;
        Ok((v[0], v[1], v[2]))
    }

    fn write_vec3(&self, address: usize, v: (f32, f32, f32)) -> PyResult<()> {
        self.write_pod(address, [v.0, v.1, v.2])
    }

    /// Matriz 4x4 de floats (view/projection matrix) - 1 syscall.
    fn read_mat4(&self, address: usize) -> PyResult<Vec<f32>> {
        let m: [f32; 16] = self.read_pod(address)?;
        Ok(m.to_vec())
    }

    /// String terminada em NUL, lendo no maximo `max` bytes.
    #[pyo3(signature = (address, max = 64))]
    fn read_string(&self, address: usize, max: usize) -> PyResult<String> {
        let mut buf = zeroed(max)?;
        raw::read(&self.handle, address, &mut buf)?;
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Ok(String::from_utf8_lossy(&buf[..end]).into_owned())
    }

    /// Resolve cadeia de ponteiros: segue todos os offsets menos o ultimo,
    /// que e somado ao endereco final.
    ///
    ///   addr = base
    ///   para cada offset menos o ultimo: addr = read_ptr(addr + offset)
    ///   retorna addr + ultimo_offset
    fn read_ptr_chain(&self, base: usize, offsets: Vec<usize>) -> PyResult<usize> {
        if offsets.is_empty() {
            return Ok(base);
        }
        let mut addr = base;
        let last = offsets.len() - 1;
        for (i, off) in offsets.iter().enumerate() {
            if i == last {
                return Ok(addr.wrapping_add(*off));
            }
            addr = self.read_pod::<usize>(addr.wrapping_add(*off))?;
            if addr == 0 {
                return Err(err_msg(format!(
                    "null pointer at hop {i} of the chain (base {base:#x})"
                )));
            }
        }
        unreachable!()
    }

    // --------------------------------------------------- modulos ---

    /// Base address de um modulo, com cache.
    fn module_base(&self, name: &str) -> PyResult<usize> {
        if let Some(&cached) = self.module_cache.lock().unwrap().get(name) {
            return Ok(cached);
        }
        let (base, _) = self.module_range(name)?;
        self.module_cache
            .lock()
            .unwrap()
            .insert(name.to_string(), base);
        Ok(base)
    }

    /// Limpa o cache de modulos (apos reload de DLL, por exemplo).
    fn clear_module_cache(&self) {
        self.module_cache.lock().unwrap().clear();
    }

    // --------------------------------------------------- regioes ---

    /// Regioes legiveis do processo: lista de (inicio, tamanho, protecao), com
    /// protecao no formato "rwx" (ex: "r-x"). Guard pages ficam de fora.
    fn regions(&self, py: Python<'_>) -> PyResult<Vec<(usize, usize, String)>> {
        py.allow_threads(|| raw::regions(&self.handle))
    }

    // ------------------------------------------------- AOB scan ---

    /// Primeiro endereco que casa com o padrao, dentro de [start, start+size).
    /// Padrao: "48 8B 05 ?? ?? ?? ??"
    ///
    /// Le a regiao em 1 syscall e escaneia com SIMD, com o GIL liberado.
    fn aob_scan(
        &self,
        py: Python<'_>,
        pattern: &str,
        start: usize,
        size: usize,
    ) -> PyResult<Option<usize>> {
        let pat = Pattern::parse(pattern)?;
        if size < pat.len() {
            return Ok(None);
        }
        py.allow_threads(|| {
            let mut buf = zeroed(size)?;
            raw::read(&self.handle, start, &mut buf)?;
            Ok(pat.find(&buf).map(|off| start + off))
        })
    }

    /// Todos os enderecos que casam.
    fn aob_scan_all(
        &self,
        py: Python<'_>,
        pattern: &str,
        start: usize,
        size: usize,
    ) -> PyResult<Vec<usize>> {
        let pat = Pattern::parse(pattern)?;
        if size < pat.len() {
            return Ok(Vec::new());
        }
        py.allow_threads(|| {
            let mut buf = zeroed(size)?;
            raw::read(&self.handle, start, &mut buf)?;
            Ok(pat.find_all(&buf).into_iter().map(|o| start + o).collect())
        })
    }

    /// Primeiro endereco que casa dentro de um modulo inteiro, pulando as
    /// partes nao legiveis.
    fn aob_scan_module(
        &self,
        py: Python<'_>,
        module: &str,
        pattern: &str,
    ) -> PyResult<Option<usize>> {
        let pat = Pattern::parse(pattern)?;
        py.allow_threads(|| {
            let (base, size) = self.module_range(module)?;
            let parts = raw::regions(&self.handle)?
                .into_iter()
                .map(|(start, len, _)| (start.max(base), (start + len).min(base + size)))
                .filter(|(s, e)| s < e);
            for (s, e) in merge_spans(parts) {
                let hit = self.scan_span(&pat, s, e)?;
                if hit.is_some() {
                    return Ok(hit);
                }
            }
            Ok(None)
        })
    }

    /// Primeiro endereco que casa em toda a memoria legivel do processo, ou so nas
    /// regioes com a protecao `prot` (ex: "rw-" para dados).
    ///
    /// Regioes que o alvo libera durante a busca sao puladas.
    #[pyo3(signature = (pattern, prot = None))]
    fn aob_scan_regions(
        &self,
        py: Python<'_>,
        pattern: &str,
        prot: Option<&str>,
    ) -> PyResult<Option<usize>> {
        let pat = Pattern::parse(pattern)?;
        if let Some(p) = prot.filter(|p| !["r--", "rw-", "r-x", "rwx"].contains(p)) {
            return Err(err_msg(format!("invalid protection: {p:?} (use r--, rw-, r-x or rwx)")));
        }
        py.allow_threads(|| {
            let parts: Vec<(usize, usize)> = raw::regions(&self.handle)?
                .into_iter()
                .filter(|(_, _, p)| prot.is_none_or(|want| want == p.as_str()))
                .map(|(start, len, _)| (start, start + len))
                .collect();
            let mut skipped = false;
            for (s, e) in merge_spans(parts.iter().copied()) {
                let mut hit = self.scan_span(&pat, s, e);
                if hit.is_err() {
                    // Algo sumiu no meio: tenta cada regiao do trecho sozinha.
                    skipped = true;
                    hit = Ok(None);
                    for &(a, b) in parts.iter().filter(|(a, b)| *a >= s && *b <= e) {
                        if let Ok(Some(found)) = self.scan_span(&pat, a, b) {
                            hit = Ok(Some(found));
                            break;
                        }
                    }
                }
                if let Ok(Some(found)) = hit {
                    return Ok(Some(found));
                }
            }
            // Pular regioes e normal, mas se o processo morreu isso e um erro.
            if skipped && raw::regions(&self.handle)?.is_empty() {
                return Err(err_msg(format!("process {} is gone", self.pid)));
            }
            Ok(None)
        })
    }

    fn __repr__(&self) -> String {
        format!("<peekmem.Process pid={}>", self.pid)
    }
}

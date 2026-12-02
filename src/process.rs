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
use pyo3::pybacked::PyBackedBytes;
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

/// Tamanho do bloco dos scans grandes.
const CHUNK: usize = 4 * 1024 * 1024;
/// Teto de resultados dos scans `_all` de modulo e de regioes.
const MAX_MATCHES: usize = 1_000_000;

fn check_prot(prot: Option<&str>) -> PyResult<()> {
    match prot {
        Some(p) if !["r--", "rw-", "r-x", "rwx"].contains(&p) => {
            Err(err_msg(format!("invalid protection: {p:?} (use r--, rw-, r-x or rwx)")))
        }
        _ => Ok(()),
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

/// Bytes -> valores. So para tipos numericos, em que qualquer bit vale.
fn to_values<T: Copy>(buf: &[u8]) -> Vec<T> {
    buf.chunks_exact(std::mem::size_of::<T>())
        // SAFETY: cada pedaco tem size_of::<T>() bytes; a leitura nao exige alinhamento.
        .map(|b| unsafe { (b.as_ptr() as *const T).read_unaligned() })
        .collect()
}

/// Segue todos os offsets menos o ultimo, que so e somado.
fn follow(
    base: usize,
    offsets: &[usize],
    add: impl Fn(usize, usize) -> usize,
    read: impl Fn(usize) -> PyResult<usize>,
) -> PyResult<usize> {
    let Some((last, hops)) = offsets.split_last() else { return Ok(base) };
    let mut addr = base;
    for (i, off) in hops.iter().enumerate() {
        addr = read(add(addr, *off))?;
        if addr == 0 {
            return Err(err_msg(format!("null pointer at hop {i} of the chain (base {base:#x})")));
        }
    }
    Ok(add(addr, *last))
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

    fn read_array<T: Copy + Send>(
        &self,
        py: Python<'_>,
        address: usize,
        count: usize,
    ) -> PyResult<Vec<T>> {
        py.detach(|| {
            let size = count
                .checked_mul(std::mem::size_of::<T>())
                .ok_or_else(|| err_msg(format!("array too large: {count} items")))?;
            let mut buf = zeroed(size)?;
            if size > 0 {
                raw::read(&self.handle, address, &mut buf)?;
            }
            Ok(to_values(&buf))
        })
    }

    fn read_batch_pod<T: Copy>(&self, py: Python<'_>, addrs: &[usize]) -> PyResult<Vec<T>> {
        Ok(to_values(&self.read_batch_raw(py, addrs, std::mem::size_of::<T>())?))
    }

    fn module_range(&self, name: &str) -> PyResult<(usize, usize)> {
        raw::modules(self.pid)?
            .into_iter()
            .find(|(m, ..)| m.eq_ignore_ascii_case(name))
            .map(|(_, base, size)| (base, size))
            .ok_or_else(|| err_msg(format!("module {name:?} not found in pid {}", self.pid)))
    }

    /// Regioes legiveis [inicio, fim) de um modulo.
    fn module_parts(&self, module: &str) -> PyResult<Vec<(usize, usize)>> {
        let (base, size) = self.module_range(module)?;
        Ok(raw::regions(&self.handle)?
            .into_iter()
            .map(|(start, len, _)| (start.max(base), (start + len).min(base + size)))
            .filter(|(s, e)| s < e)
            .collect())
    }

    /// Regioes legiveis [inicio, fim) do processo, filtradas por protecao.
    fn region_parts(&self, prot: Option<&str>) -> PyResult<Vec<(usize, usize)>> {
        Ok(raw::regions(&self.handle)?
            .into_iter()
            .filter(|(_, _, p)| prot.is_none_or(|want| want == p.as_str()))
            .map(|(start, len, _)| (start, start + len))
            .collect())
    }

    /// Pular regioes e normal, mas se o processo morreu isso e um erro.
    fn check_alive(&self, skipped: bool) -> PyResult<()> {
        if skipped && raw::regions(&self.handle)?.is_empty() {
            return Err(err_msg(format!("process {} is gone", self.pid)));
        }
        Ok(())
    }

    /// Todos os matches de [start, end). `full` avisa que o erro foi passar do teto
    /// `room`, e nao falha de leitura.
    fn collect_span(
        &self,
        pat: &Pattern,
        start: usize,
        end: usize,
        room: usize,
        full: &mut bool,
    ) -> PyResult<Vec<usize>> {
        let mut read_failed = false;
        let res = pat.find_all_chunked(start, end - start, CHUNK, room, |a, buf| {
            raw::read(&self.handle, a, buf).inspect_err(|_| read_failed = true)
        });
        *full = res.is_err() && !read_failed;
        res
    }

    /// Scan de [start, end) em blocos, pra limitar a memoria usada.
    fn scan_span(&self, pat: &Pattern, start: usize, end: usize) -> PyResult<Option<usize>> {
        pat.find_chunked(start, end - start, CHUNK, |a, buf| raw::read(&self.handle, a, buf))
    }

    /// Le `size` bytes de cada endereco num buffer so, com o GIL liberado.
    fn read_batch_raw(&self, py: Python<'_>, addrs: &[usize], size: usize) -> PyResult<Vec<u8>> {
        py.detach(|| {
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
        let pid = raw::pid_by_name(name)?
            .ok_or_else(|| err_msg(format!("process {name:?} not found")))?;
        Self::new(pid)
    }

    /// O processo ainda esta aberto?
    #[getter]
    fn is_alive(&self) -> PyResult<bool> {
        raw::is_alive(&self.handle)
    }

    /// False = 32 bits: use `read_ptr32` e `read_ptr_chain32`.
    #[getter]
    fn is_64bit(&self) -> PyResult<bool> {
        raw::is_64bit(&self.handle)
    }

    /// Caminho completo do executavel.
    #[getter]
    fn path(&self) -> PyResult<String> {
        raw::path(&self.handle)
    }

    // ------------------------------------------------------ cru ---

    /// Le `size` bytes crus.
    fn read_bytes<'py>(
        &self,
        py: Python<'py>,
        address: usize,
        size: usize,
    ) -> PyResult<Bound<'py, PyBytes>> {
        // PyBytes::new_with escreve direto no buffer do objeto Python:
        // zero copia intermediaria.
        PyBytes::new_with(py, size, |buf| raw::read(&self.handle, address, buf))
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
            .map(|i| PyBytes::new(py, &buf[i * size..][..size]))
            .collect())
    }

    // Como `read_batch`, mas devolve um numero por endereco.
    fn read_batch_i16(&self, py: Python<'_>, addresses: Vec<usize>) -> PyResult<Vec<i16>> {
        self.read_batch_pod(py, &addresses)
    }
    fn read_batch_u16(&self, py: Python<'_>, addresses: Vec<usize>) -> PyResult<Vec<u16>> {
        self.read_batch_pod(py, &addresses)
    }
    fn read_batch_i32(&self, py: Python<'_>, addresses: Vec<usize>) -> PyResult<Vec<i32>> {
        self.read_batch_pod(py, &addresses)
    }
    fn read_batch_u32(&self, py: Python<'_>, addresses: Vec<usize>) -> PyResult<Vec<u32>> {
        self.read_batch_pod(py, &addresses)
    }
    fn read_batch_i64(&self, py: Python<'_>, addresses: Vec<usize>) -> PyResult<Vec<i64>> {
        self.read_batch_pod(py, &addresses)
    }
    fn read_batch_u64(&self, py: Python<'_>, addresses: Vec<usize>) -> PyResult<Vec<u64>> {
        self.read_batch_pod(py, &addresses)
    }
    fn read_batch_f32(&self, py: Python<'_>, addresses: Vec<usize>) -> PyResult<Vec<f32>> {
        self.read_batch_pod(py, &addresses)
    }
    fn read_batch_f64(&self, py: Python<'_>, addresses: Vec<usize>) -> PyResult<Vec<f64>> {
        self.read_batch_pod(py, &addresses)
    }

    // Lista: `count` numeros seguidos a partir de `address`, em 1 syscall.
    fn read_array_i16(&self, py: Python<'_>, address: usize, count: usize) -> PyResult<Vec<i16>> {
        self.read_array(py, address, count)
    }
    fn read_array_u16(&self, py: Python<'_>, address: usize, count: usize) -> PyResult<Vec<u16>> {
        self.read_array(py, address, count)
    }
    fn read_array_i32(&self, py: Python<'_>, address: usize, count: usize) -> PyResult<Vec<i32>> {
        self.read_array(py, address, count)
    }
    fn read_array_u32(&self, py: Python<'_>, address: usize, count: usize) -> PyResult<Vec<u32>> {
        self.read_array(py, address, count)
    }
    fn read_array_i64(&self, py: Python<'_>, address: usize, count: usize) -> PyResult<Vec<i64>> {
        self.read_array(py, address, count)
    }
    fn read_array_u64(&self, py: Python<'_>, address: usize, count: usize) -> PyResult<Vec<u64>> {
        self.read_array(py, address, count)
    }
    fn read_array_f32(&self, py: Python<'_>, address: usize, count: usize) -> PyResult<Vec<f32>> {
        self.read_array(py, address, count)
    }
    fn read_array_f64(&self, py: Python<'_>, address: usize, count: usize) -> PyResult<Vec<f64>> {
        self.read_array(py, address, count)
    }

    /// Escreve varios `(endereco, bytes)`, na ordem. Itens seguidos e colados viram
    /// uma escrita so. Nao e atomico: se um falhar, os anteriores ja foram escritos.
    fn write_batch(&self, py: Python<'_>, items: Vec<(usize, PyBackedBytes)>) -> PyResult<()> {
        py.detach(|| {
            let mut buf: Vec<u8> = Vec::new();
            let mut i = 0;
            while i < items.len() {
                let (start, first) = &items[i];
                let mut end = start.checked_add(first.len());
                let mut j = i + 1;
                while j < items.len() && end == Some(items[j].0) {
                    end = items[j].0.checked_add(items[j].1.len());
                    j += 1;
                }
                let group = &items[i..j];
                i = j;
                if group.len() > 1 {
                    buf.clear();
                    group.iter().for_each(|(_, d)| buf.extend_from_slice(d));
                    if raw::write(&self.handle, *start, &buf).is_ok() {
                        continue;
                    }
                }
                // Grupo de 1, ou o grupo falhou: um a um, com o endereco exato no erro.
                for (addr, data) in group.iter().filter(|(_, d)| !d.is_empty()) {
                    raw::write(&self.handle, *addr, data)?;
                }
            }
            Ok(())
        })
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
    /// Ponteiro de um processo de 32 bits (4 bytes).
    fn read_ptr32(&self, address: usize) -> PyResult<usize> {
        Ok(self.read_pod::<u32>(address)? as usize)
    }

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

    /// Escreve `text` em UTF-8, com o NUL final se `nul`. Quem chama garante que
    /// cabe no buffer do alvo.
    #[pyo3(signature = (address, text, nul = true))]
    fn write_string(&self, address: usize, text: &str, nul: bool) -> PyResult<()> {
        let mut data = text.as_bytes().to_vec();
        if nul {
            data.push(0);
        }
        raw::write(&self.handle, address, &data)
    }

    /// Texto UTF-16 terminado em NUL, lendo no maximo `max` unidades de 2 bytes.
    #[pyo3(signature = (address, max = 64))]
    fn read_wstring(&self, py: Python<'_>, address: usize, max: usize) -> PyResult<String> {
        let units: Vec<u16> = self.read_array(py, address, max)?;
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        Ok(String::from_utf16_lossy(&units[..end]))
    }

    /// Como `write_string`, em UTF-16.
    #[pyo3(signature = (address, text, nul = true))]
    fn write_wstring(&self, address: usize, text: &str, nul: bool) -> PyResult<()> {
        let units = text.encode_utf16().chain(nul.then_some(0));
        let data: Vec<u8> = units.flat_map(u16::to_le_bytes).collect();
        raw::write(&self.handle, address, &data)
    }

    /// Resolve cadeia de ponteiros: segue todos os offsets menos o ultimo,
    /// que e somado ao endereco final.
    ///
    ///   addr = base
    ///   para cada offset menos o ultimo: addr = read_ptr(addr + offset)
    ///   retorna addr + ultimo_offset
    fn read_ptr_chain(&self, base: usize, offsets: Vec<usize>) -> PyResult<usize> {
        follow(base, &offsets, usize::wrapping_add, |a| self.read_pod(a))
    }

    /// `read_ptr_chain` de um processo de 32 bits: ponteiros de 4 bytes, e a soma
    /// da a volta em 4 GB (um offset negativo e 0xFFFFFFF0, por exemplo).
    fn read_ptr_chain32(&self, base: usize, offsets: Vec<usize>) -> PyResult<usize> {
        let add = |a: usize, b: usize| a.wrapping_add(b) & 0xFFFF_FFFF;
        follow(base, &offsets, add, |a| self.read_ptr32(a))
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

    /// Modulos carregados: lista de (nome, base, tamanho).
    fn list_modules(&self) -> PyResult<Vec<(String, usize, usize)>> {
        raw::modules(self.pid)
    }

    /// Limpa o cache de modulos (apos reload de DLL, por exemplo).
    fn clear_module_cache(&self) {
        self.module_cache.lock().unwrap().clear();
    }

    // --------------------------------------------------- regioes ---

    /// Regioes legiveis do processo: lista de (inicio, tamanho, protecao), com
    /// protecao no formato "rwx" (ex: "r-x"). Guard pages ficam de fora.
    fn regions(&self, py: Python<'_>) -> PyResult<Vec<(usize, usize, String)>> {
        py.detach(|| raw::regions(&self.handle))
    }

    // ------------------------------------- protecao e alocacao ---

    /// Troca a protecao ("rwx", "rw-"...) e devolve a anterior, para restaurar
    /// depois. Vale para as paginas inteiras; a anterior e a da primeira.
    fn protect(&self, address: usize, size: usize, prot: &str) -> PyResult<&'static str> {
        raw::protect(&self.handle, address, size, prot)
    }

    /// Reserva memoria no processo e devolve o endereco.
    #[pyo3(signature = (size, prot = "rw-"))]
    fn alloc(&self, size: usize, prot: &str) -> PyResult<usize> {
        raw::alloc(&self.handle, size, prot)
    }

    /// Libera um bloco devolvido por `alloc`.
    fn free(&self, address: usize) -> PyResult<()> {
        raw::free(&self.handle, address)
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
        py.detach(|| {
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
        py.detach(|| {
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
        py.detach(|| {
            for (s, e) in merge_spans(self.module_parts(module)?.into_iter()) {
                let hit = self.scan_span(&pat, s, e)?;
                if hit.is_some() {
                    return Ok(hit);
                }
            }
            Ok(None)
        })
    }

    /// Todos os enderecos que casam dentro de um modulo.
    fn aob_scan_module_all(
        &self,
        py: Python<'_>,
        module: &str,
        pattern: &str,
    ) -> PyResult<Vec<usize>> {
        let pat = Pattern::parse(pattern)?;
        py.detach(|| {
            let mut out = Vec::new();
            for (s, e) in merge_spans(self.module_parts(module)?.into_iter()) {
                let room = MAX_MATCHES - out.len();
                out.extend(self.collect_span(&pat, s, e, room, &mut false)?);
            }
            Ok(out)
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
        check_prot(prot)?;
        py.detach(|| {
            let parts = self.region_parts(prot)?;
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
            self.check_alive(skipped)?;
            Ok(None)
        })
    }

    /// Todos os enderecos que casam; mesmas regras de `aob_scan_regions`.
    #[pyo3(signature = (pattern, prot = None))]
    fn aob_scan_regions_all(
        &self,
        py: Python<'_>,
        pattern: &str,
        prot: Option<&str>,
    ) -> PyResult<Vec<usize>> {
        let pat = Pattern::parse(pattern)?;
        check_prot(prot)?;
        py.detach(|| {
            let parts = self.region_parts(prot)?;
            let mut out: Vec<usize> = Vec::new();
            let mut skipped = false;
            for (s, e) in merge_spans(parts.iter().copied()) {
                let mut full = false;
                let room = MAX_MATCHES - out.len();
                match self.collect_span(&pat, s, e, room, &mut full) {
                    Ok(hits) => out.extend(hits),
                    Err(err) if full => return Err(err),
                    Err(_) => {
                        // Algo sumiu no meio: tenta cada regiao do trecho sozinha.
                        skipped = true;
                        for &(a, b) in parts.iter().filter(|(a, b)| *a >= s && *b <= e) {
                            let room = MAX_MATCHES - out.len();
                            match self.collect_span(&pat, a, b, room, &mut full) {
                                Ok(hits) => out.extend(hits),
                                Err(err) if full => return Err(err),
                                Err(_) => {}
                            }
                        }
                    }
                }
            }
            self.check_alive(skipped)?;
            Ok(out)
        })
    }

    fn __repr__(&self) -> String {
        format!("<peekmem.Process pid={}>", self.pid)
    }
}

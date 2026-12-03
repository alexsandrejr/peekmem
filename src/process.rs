//! A classe `Process` exposta ao Python.
//!
//! Nomes revistos na 0.8.0 (ver peekmem-plano.md, 5.7):
//!   - verbos  : read_ / write_
//!   - tipos   : como no numpy (int32, uint8, float32, ...), sem abreviar
//!   - scan    : scan / scan_all, com o lugar como parametro
//!   - idioma  : API e mensagens de erro em ingles
//!
//! Os nomes antigos continuam ate a 0.9.0, com DeprecationWarning.
//!
//! Todo metodo tipado e wrapper fino sobre `read_pod` / `write_pod`.

use std::collections::HashMap;
use std::sync::Mutex;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::pybacked::PyBackedBytes;
use pyo3::types::{PyBytes, PyList};

use crate::error::{deprecated, err_msg};
use crate::raw;
use crate::scan::Pattern;

/// Como `vec![0u8; n]`, mas devolve MemoryAccessError se nao couber: com vec![] um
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

/// Tipo de `read_array` e `read_many`.
#[derive(Clone, Copy)]
enum Kind {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
    Pointer,
    Pointer32,
}

impl Kind {
    fn parse(s: &str) -> PyResult<Self> {
        Ok(match s {
            "int8" => Self::I8,
            "uint8" => Self::U8,
            "int16" => Self::I16,
            "uint16" => Self::U16,
            "int32" => Self::I32,
            "uint32" => Self::U32,
            "int64" => Self::I64,
            "uint64" => Self::U64,
            "float32" => Self::F32,
            "float64" => Self::F64,
            "pointer" => Self::Pointer,
            "pointer32" => Self::Pointer32,
            _ => {
                return Err(PyValueError::new_err(format!(
                    "unknown type {s:?}: use int8, uint8, int16, uint16, int32, uint32, \
                     int64, uint64, float32, float64, pointer or pointer32"
                )))
            }
        })
    }

    fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 | Self::Pointer32 => 4,
            Self::I64 | Self::U64 | Self::F64 => 8,
            Self::Pointer => std::mem::size_of::<usize>(),
        }
    }

    /// Bytes -> lista do Python (sempre lista de numeros, nem com uint8 vira bytes).
    fn to_list<'py>(self, py: Python<'py>, buf: &[u8]) -> PyResult<Bound<'py, PyList>> {
        fn list<'py, T: Copy + IntoPyObject<'py>>(
            py: Python<'py>,
            buf: &[u8],
        ) -> PyResult<Bound<'py, PyList>> {
            PyList::new(py, to_values::<T>(buf))
        }
        match self {
            Self::I8 => list::<i8>(py, buf),
            Self::U8 => list::<u8>(py, buf),
            Self::I16 => list::<i16>(py, buf),
            Self::U16 => list::<u16>(py, buf),
            Self::I32 => list::<i32>(py, buf),
            Self::U32 | Self::Pointer32 => list::<u32>(py, buf),
            Self::I64 => list::<i64>(py, buf),
            Self::U64 => list::<u64>(py, buf),
            Self::F32 => list::<f32>(py, buf),
            Self::F64 => list::<f64>(py, buf),
            Self::Pointer => list::<usize>(py, buf),
        }
    }
}

/// Onde `scan` procura.
enum Area<'a> {
    Range(usize, usize),
    Module(&'a str),
    Regions(Option<&'a str>),
}

impl<'a> Area<'a> {
    fn of(
        module: Option<&'a str>,
        start: Option<usize>,
        size: Option<usize>,
        prot: Option<&'a str>,
    ) -> PyResult<Self> {
        let bad = |m: &str| Err(PyValueError::new_err(m.to_string()));
        match (module, start, size, prot) {
            (Some(m), None, None, None) => Ok(Self::Module(m)),
            (None, Some(s), Some(n), None) => Ok(Self::Range(s, n)),
            (None, None, None, p) => Ok(Self::Regions(p)),
            (_, Some(_), None, _) | (_, None, Some(_), _) => bad("give start and size together"),
            _ => bad("give module, start and size, or prot: only one of them"),
        }
    }
}

/// true = UTF-16, false = UTF-8.
fn is_utf16(encoding: &str) -> PyResult<bool> {
    match encoding.to_ascii_lowercase().replace(['-', '_'], "").as_str() {
        "utf8" => Ok(false),
        "utf16" | "utf16le" => Ok(true),
        _ => Err(PyValueError::new_err(format!(
            "unknown encoding {encoding:?}: use \"utf-8\" or \"utf-16\""
        ))),
    }
}

/// O que `Process(...)` aceita.
#[derive(FromPyObject)]
pub enum ProcessTarget {
    Pid(u32),
    Name(String),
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

    fn open(pid: u32) -> PyResult<Self> {
        Ok(Self {
            pid,
            handle: raw::open(pid)?,
            module_cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn open_name(name: &str) -> PyResult<Self> {
        let pid = raw::pid_by_name(name)?
            .ok_or_else(|| err_msg(format!("process {name:?} not found")))?;
        Self::open(pid)
    }

    fn write_items(&self, items: &[(usize, PyBackedBytes)]) -> PyResult<()> {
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
    }

    /// Texto terminado em NUL: `max` bytes em UTF-8, ou `max` pares em UTF-16.
    fn read_text(&self, py: Python<'_>, address: usize, max: usize, utf16: bool) -> PyResult<String> {
        if !utf16 {
            let mut buf = zeroed(max)?;
            raw::read(&self.handle, address, &mut buf)?;
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            return Ok(String::from_utf8_lossy(&buf[..end]).into_owned());
        }
        let size = max
            .checked_mul(2)
            .ok_or_else(|| err_msg(format!("string too large: {max}")))?;
        let buf = py.detach(|| {
            let mut buf = zeroed(size)?;
            raw::read(&self.handle, address, &mut buf)?;
            Ok::<_, PyErr>(buf)
        })?;
        let units: Vec<u16> = to_values(&buf);
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        Ok(String::from_utf16_lossy(&units[..end]))
    }

    fn write_text(&self, address: usize, text: &str, nul: bool, utf16: bool) -> PyResult<()> {
        let data: Vec<u8> = if utf16 {
            text.encode_utf16().chain(nul.then_some(0)).flat_map(u16::to_le_bytes).collect()
        } else {
            text.bytes().chain(nul.then_some(0)).collect()
        };
        raw::write(&self.handle, address, &data)
    }

    // ------------------------------------------------------ scan ---

    /// Le a faixa numa leitura so e escaneia com SIMD, com o GIL liberado.
    fn scan_range(&self, py: Python<'_>, pattern: &str, start: usize, size: usize) -> PyResult<Option<usize>> {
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

    fn scan_range_all(&self, py: Python<'_>, pattern: &str, start: usize, size: usize) -> PyResult<Vec<usize>> {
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

    /// Modulo inteiro, pulando as partes nao legiveis.
    fn scan_module(&self, py: Python<'_>, module: &str, pattern: &str) -> PyResult<Option<usize>> {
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

    fn scan_module_all(&self, py: Python<'_>, module: &str, pattern: &str) -> PyResult<Vec<usize>> {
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

    /// Toda a memoria legivel, ou so a com a protecao `prot`. Regioes que o alvo
    /// libera durante a busca sao puladas.
    fn scan_regions(&self, py: Python<'_>, pattern: &str, prot: Option<&str>) -> PyResult<Option<usize>> {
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

    fn scan_regions_all(&self, py: Python<'_>, pattern: &str, prot: Option<&str>) -> PyResult<Vec<usize>> {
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
}

#[pymethods]
impl Process {
    /// Abre pelo nome do executavel ("game.exe") ou pelo PID.
    #[new]
    fn new(target: ProcessTarget) -> PyResult<Self> {
        match target {
            ProcessTarget::Pid(pid) => Self::open(pid),
            ProcessTarget::Name(name) => Self::open_name(&name),
        }
    }

    /// O processo ainda esta aberto?
    #[getter]
    fn is_alive(&self) -> PyResult<bool> {
        raw::is_alive(&self.handle)
    }

    /// False = 32 bits: use `read_pointer32` e `follow32`.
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

    // -------------------------------------------- inteiros/floats ---

    /// Le 1 byte, inteiro com sinal.
    fn read_int8(&self, address: usize) -> PyResult<i8> {
        self.read_pod(address)
    }
    fn write_int8(&self, address: usize, value: i8) -> PyResult<()> {
        self.write_pod(address, value)
    }

    /// Le 1 byte, sem sinal (Cheat Engine: Byte).
    fn read_uint8(&self, address: usize) -> PyResult<u8> {
        self.read_pod(address)
    }
    fn write_uint8(&self, address: usize, value: u8) -> PyResult<()> {
        self.write_pod(address, value)
    }

    /// Le 2 bytes, com sinal (Cheat Engine: 2 Bytes).
    fn read_int16(&self, address: usize) -> PyResult<i16> {
        self.read_pod(address)
    }
    fn write_int16(&self, address: usize, value: i16) -> PyResult<()> {
        self.write_pod(address, value)
    }

    /// Le 2 bytes, sem sinal.
    fn read_uint16(&self, address: usize) -> PyResult<u16> {
        self.read_pod(address)
    }
    fn write_uint16(&self, address: usize, value: u16) -> PyResult<()> {
        self.write_pod(address, value)
    }

    /// Le 4 bytes, com sinal (Cheat Engine: 4 Bytes).
    fn read_int32(&self, address: usize) -> PyResult<i32> {
        self.read_pod(address)
    }
    fn write_int32(&self, address: usize, value: i32) -> PyResult<()> {
        self.write_pod(address, value)
    }

    /// Le 4 bytes, sem sinal.
    fn read_uint32(&self, address: usize) -> PyResult<u32> {
        self.read_pod(address)
    }
    fn write_uint32(&self, address: usize, value: u32) -> PyResult<()> {
        self.write_pod(address, value)
    }

    /// Le 8 bytes, com sinal (Cheat Engine: 8 Bytes).
    fn read_int64(&self, address: usize) -> PyResult<i64> {
        self.read_pod(address)
    }
    fn write_int64(&self, address: usize, value: i64) -> PyResult<()> {
        self.write_pod(address, value)
    }

    /// Le 8 bytes, sem sinal.
    fn read_uint64(&self, address: usize) -> PyResult<u64> {
        self.read_pod(address)
    }
    fn write_uint64(&self, address: usize, value: u64) -> PyResult<()> {
        self.write_pod(address, value)
    }

    /// Le 4 bytes, numero com virgula (Cheat Engine: Float).
    fn read_float32(&self, address: usize) -> PyResult<f32> {
        self.read_pod(address)
    }
    fn write_float32(&self, address: usize, value: f32) -> PyResult<()> {
        self.write_pod(address, value)
    }

    /// Le 8 bytes, numero com virgula (Cheat Engine: Double).
    fn read_float64(&self, address: usize) -> PyResult<f64> {
        self.read_pod(address)
    }
    fn write_float64(&self, address: usize, value: f64) -> PyResult<()> {
        self.write_pod(address, value)
    }

    fn read_bool(&self, address: usize) -> PyResult<bool> {
        Ok(self.read_pod::<u8>(address)? != 0)
    }
    fn write_bool(&self, address: usize, value: bool) -> PyResult<()> {
        self.write_pod(address, value as u8)
    }

    /// Ponteiro do tamanho nativo (8 bytes em x64).
    fn read_pointer(&self, address: usize) -> PyResult<usize> {
        self.read_pod(address)
    }

    /// Ponteiro de um processo de 32 bits (4 bytes).
    fn read_pointer32(&self, address: usize) -> PyResult<usize> {
        Ok(self.read_pod::<u32>(address)? as usize)
    }

    // ------------------------------------------- listas e varios ---

    /// `count` valores seguidos a partir de `address`, numa leitura so.
    /// `type`: "int32", "float32", "pointer"... (ver `read_many`).
    #[pyo3(signature = (address, r#type, count))]
    fn read_array<'py>(
        &self,
        py: Python<'py>,
        address: usize,
        r#type: &str,
        count: usize,
    ) -> PyResult<Bound<'py, PyList>> {
        let kind = Kind::parse(r#type)?;
        let buf = py.detach(|| {
            let size = count
                .checked_mul(kind.size())
                .ok_or_else(|| err_msg(format!("array too large: {count} items")))?;
            let mut buf = zeroed(size)?;
            if size > 0 {
                raw::read(&self.handle, address, &mut buf)?;
            }
            Ok::<_, PyErr>(buf)
        })?;
        kind.to_list(py, &buf)
    }

    /// Um valor de cada endereco, juntando as leituras. Resultado na ordem de
    /// `addresses`; se qualquer um falhar, levanta MemoryAccessError.
    /// `type`: int8, uint8, int16, uint16, int32, uint32, int64, uint64, float32,
    /// float64, pointer, pointer32, ou "bytes" com `size` (devolve bytes).
    #[pyo3(signature = (addresses, r#type, size = None))]
    fn read_many<'py>(
        &self,
        py: Python<'py>,
        addresses: Vec<usize>,
        r#type: &str,
        size: Option<usize>,
    ) -> PyResult<Bound<'py, PyList>> {
        if r#type == "bytes" {
            let size = size.ok_or_else(|| PyValueError::new_err("type \"bytes\" needs size"))?;
            let buf = self.read_batch_raw(py, &addresses, size)?;
            let items = (0..addresses.len()).map(|i| PyBytes::new(py, &buf[i * size..][..size]));
            return PyList::new(py, items);
        }
        if size.is_some() {
            return Err(PyValueError::new_err("size is only for type \"bytes\""));
        }
        let kind = Kind::parse(r#type)?;
        kind.to_list(py, &self.read_batch_raw(py, &addresses, kind.size())?)
    }

    /// Escreve varios `(endereco, bytes)`, na ordem. Itens seguidos e colados viram
    /// uma escrita so. Nao e atomico: se um falhar, os anteriores ja foram escritos.
    fn write_many(&self, py: Python<'_>, items: Vec<(usize, PyBackedBytes)>) -> PyResult<()> {
        py.detach(|| self.write_items(&items))
    }

    // ------------------------------------------------- compostos ---

    /// Vetor 3D (3 floats seguidos) - 1 leitura so, nao 3.
    fn read_vector3(&self, address: usize) -> PyResult<(f32, f32, f32)> {
        let v: [f32; 3] = self.read_pod(address)?;
        Ok((v[0], v[1], v[2]))
    }

    fn write_vector3(&self, address: usize, value: (f32, f32, f32)) -> PyResult<()> {
        self.write_pod(address, [value.0, value.1, value.2])
    }

    /// Matriz 4x4 de floats (view/projection matrix) - 1 leitura.
    fn read_matrix4(&self, address: usize) -> PyResult<Vec<f32>> {
        let m: [f32; 16] = self.read_pod(address)?;
        Ok(m.to_vec())
    }

    /// Texto terminado em NUL. `encoding`: "utf-8" ou "utf-16". `max_len` conta
    /// bytes em UTF-8 e pares de bytes em UTF-16.
    #[pyo3(signature = (address, max_len = 64, encoding = "utf-8", *, max = None))]
    // `max` (nome antigo) fica fora da assinatura que o help() mostra
    #[pyo3(text_signature = "(self, address, max_len=64, encoding=\"utf-8\")")]
    fn read_string(
        &self,
        py: Python<'_>,
        address: usize,
        max_len: usize,
        encoding: &str,
        max: Option<usize>,
    ) -> PyResult<String> {
        let max_len = match max {
            Some(m) => {
                deprecated(py, "read_string(max=...)", "read_string(max_len=...)")?;
                m
            }
            None => max_len,
        };
        let utf16 = is_utf16(encoding)?;
        self.read_text(py, address, max_len, utf16)
    }

    /// Escreve `text`, com o NUL final se `nul`. Quem chama garante que cabe no
    /// buffer do alvo.
    #[pyo3(signature = (address, text, nul = true, encoding = "utf-8"))]
    fn write_string(&self, address: usize, text: &str, nul: bool, encoding: &str) -> PyResult<()> {
        let utf16 = is_utf16(encoding)?;
        self.write_text(address, text, nul, utf16)
    }

    /// Segue uma cadeia de ponteiros: le um ponteiro em cada offset menos o
    /// ultimo, que so e somado.
    ///
    ///   addr = base
    ///   para cada offset menos o ultimo: addr = read_pointer(addr + offset)
    ///   retorna addr + ultimo_offset
    fn follow(&self, base: usize, offsets: Vec<usize>) -> PyResult<usize> {
        follow(base, &offsets, usize::wrapping_add, |a| self.read_pod(a))
    }

    /// `follow` de um processo de 32 bits: ponteiros de 4 bytes, e a soma da a
    /// volta em 4 GB (um offset negativo e 0xFFFFFFF0, por exemplo).
    fn follow32(&self, base: usize, offsets: Vec<usize>) -> PyResult<usize> {
        let add = |a: usize, b: usize| a.wrapping_add(b) & 0xFFFF_FFFF;
        follow(base, &offsets, add, |a| self.read_pointer32(a))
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
    fn modules(&self) -> PyResult<Vec<(String, usize, usize)>> {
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

    // ------------------------------------------------------ scan ---

    /// Primeiro endereco que casa com o padrao "48 8B 05 ?? ?? ?? ??", ou None.
    /// Onde procura: num modulo (`module`), em [start, start+size), ou, sem
    /// nenhum dos dois, em toda a memoria legivel (so na protecao `prot`, se
    /// der, ex: "rw-" para dados). Partes nao legiveis sao puladas.
    #[pyo3(signature = (pattern, module = None, *, start = None, size = None, prot = None))]
    fn scan(
        &self,
        py: Python<'_>,
        pattern: &str,
        module: Option<&str>,
        start: Option<usize>,
        size: Option<usize>,
        prot: Option<&str>,
    ) -> PyResult<Option<usize>> {
        match Area::of(module, start, size, prot)? {
            Area::Range(s, n) => self.scan_range(py, pattern, s, n),
            Area::Module(m) => self.scan_module(py, m, pattern),
            Area::Regions(p) => self.scan_regions(py, pattern, p),
        }
    }

    /// Todos os enderecos que casam; mesmas regras de `scan`.
    #[pyo3(signature = (pattern, module = None, *, start = None, size = None, prot = None))]
    fn scan_all(
        &self,
        py: Python<'_>,
        pattern: &str,
        module: Option<&str>,
        start: Option<usize>,
        size: Option<usize>,
        prot: Option<&str>,
    ) -> PyResult<Vec<usize>> {
        match Area::of(module, start, size, prot)? {
            Area::Range(s, n) => self.scan_range_all(py, pattern, s, n),
            Area::Module(m) => self.scan_module_all(py, m, pattern),
            Area::Regions(p) => self.scan_regions_all(py, pattern, p),
        }
    }

    fn __repr__(&self) -> String {
        format!("<peekmem.Process pid={}>", self.pid)
    }

    // ------------------------------- nomes antigos (saem na 0.9.0) ---

    #[staticmethod]
    fn from_name(py: Python<'_>, name: &str) -> PyResult<Self> {
        deprecated(py, "Process.from_name()", "Process(name)")?;
        Self::open_name(name)
    }

    fn read_i8(&self, py: Python<'_>, address: usize) -> PyResult<i8> {
        deprecated(py, "Process.read_i8()", "Process.read_int8()")?;
        self.read_pod(address)
    }
    fn write_i8(&self, py: Python<'_>, address: usize, v: i8) -> PyResult<()> {
        deprecated(py, "Process.write_i8()", "Process.write_int8()")?;
        self.write_pod(address, v)
    }
    fn read_u8(&self, py: Python<'_>, address: usize) -> PyResult<u8> {
        deprecated(py, "Process.read_u8()", "Process.read_uint8()")?;
        self.read_pod(address)
    }
    fn write_u8(&self, py: Python<'_>, address: usize, v: u8) -> PyResult<()> {
        deprecated(py, "Process.write_u8()", "Process.write_uint8()")?;
        self.write_pod(address, v)
    }
    fn read_i16(&self, py: Python<'_>, address: usize) -> PyResult<i16> {
        deprecated(py, "Process.read_i16()", "Process.read_int16()")?;
        self.read_pod(address)
    }
    fn write_i16(&self, py: Python<'_>, address: usize, v: i16) -> PyResult<()> {
        deprecated(py, "Process.write_i16()", "Process.write_int16()")?;
        self.write_pod(address, v)
    }
    fn read_u16(&self, py: Python<'_>, address: usize) -> PyResult<u16> {
        deprecated(py, "Process.read_u16()", "Process.read_uint16()")?;
        self.read_pod(address)
    }
    fn write_u16(&self, py: Python<'_>, address: usize, v: u16) -> PyResult<()> {
        deprecated(py, "Process.write_u16()", "Process.write_uint16()")?;
        self.write_pod(address, v)
    }
    fn read_i32(&self, py: Python<'_>, address: usize) -> PyResult<i32> {
        deprecated(py, "Process.read_i32()", "Process.read_int32()")?;
        self.read_pod(address)
    }
    fn write_i32(&self, py: Python<'_>, address: usize, v: i32) -> PyResult<()> {
        deprecated(py, "Process.write_i32()", "Process.write_int32()")?;
        self.write_pod(address, v)
    }
    fn read_u32(&self, py: Python<'_>, address: usize) -> PyResult<u32> {
        deprecated(py, "Process.read_u32()", "Process.read_uint32()")?;
        self.read_pod(address)
    }
    fn write_u32(&self, py: Python<'_>, address: usize, v: u32) -> PyResult<()> {
        deprecated(py, "Process.write_u32()", "Process.write_uint32()")?;
        self.write_pod(address, v)
    }
    fn read_i64(&self, py: Python<'_>, address: usize) -> PyResult<i64> {
        deprecated(py, "Process.read_i64()", "Process.read_int64()")?;
        self.read_pod(address)
    }
    fn write_i64(&self, py: Python<'_>, address: usize, v: i64) -> PyResult<()> {
        deprecated(py, "Process.write_i64()", "Process.write_int64()")?;
        self.write_pod(address, v)
    }
    fn read_u64(&self, py: Python<'_>, address: usize) -> PyResult<u64> {
        deprecated(py, "Process.read_u64()", "Process.read_uint64()")?;
        self.read_pod(address)
    }
    fn write_u64(&self, py: Python<'_>, address: usize, v: u64) -> PyResult<()> {
        deprecated(py, "Process.write_u64()", "Process.write_uint64()")?;
        self.write_pod(address, v)
    }
    fn read_f32(&self, py: Python<'_>, address: usize) -> PyResult<f32> {
        deprecated(py, "Process.read_f32()", "Process.read_float32()")?;
        self.read_pod(address)
    }
    fn write_f32(&self, py: Python<'_>, address: usize, v: f32) -> PyResult<()> {
        deprecated(py, "Process.write_f32()", "Process.write_float32()")?;
        self.write_pod(address, v)
    }
    fn read_f64(&self, py: Python<'_>, address: usize) -> PyResult<f64> {
        deprecated(py, "Process.read_f64()", "Process.read_float64()")?;
        self.read_pod(address)
    }
    fn write_f64(&self, py: Python<'_>, address: usize, v: f64) -> PyResult<()> {
        deprecated(py, "Process.write_f64()", "Process.write_float64()")?;
        self.write_pod(address, v)
    }
    fn read_ptr(&self, py: Python<'_>, address: usize) -> PyResult<usize> {
        deprecated(py, "Process.read_ptr()", "Process.read_pointer()")?;
        self.read_pod(address)
    }
    fn read_ptr32(&self, py: Python<'_>, address: usize) -> PyResult<usize> {
        deprecated(py, "Process.read_ptr32()", "Process.read_pointer32()")?;
        self.read_pointer32(address)
    }
    fn read_array_i16<'py>(&self, py: Python<'py>, address: usize, count: usize) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_array_i16()", "Process.read_array(address, \"int16\", count)")?;
        self.read_array(py, address, "int16", count)
    }
    fn read_array_u16<'py>(&self, py: Python<'py>, address: usize, count: usize) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_array_u16()", "Process.read_array(address, \"uint16\", count)")?;
        self.read_array(py, address, "uint16", count)
    }
    fn read_array_i32<'py>(&self, py: Python<'py>, address: usize, count: usize) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_array_i32()", "Process.read_array(address, \"int32\", count)")?;
        self.read_array(py, address, "int32", count)
    }
    fn read_array_u32<'py>(&self, py: Python<'py>, address: usize, count: usize) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_array_u32()", "Process.read_array(address, \"uint32\", count)")?;
        self.read_array(py, address, "uint32", count)
    }
    fn read_array_i64<'py>(&self, py: Python<'py>, address: usize, count: usize) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_array_i64()", "Process.read_array(address, \"int64\", count)")?;
        self.read_array(py, address, "int64", count)
    }
    fn read_array_u64<'py>(&self, py: Python<'py>, address: usize, count: usize) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_array_u64()", "Process.read_array(address, \"uint64\", count)")?;
        self.read_array(py, address, "uint64", count)
    }
    fn read_array_f32<'py>(&self, py: Python<'py>, address: usize, count: usize) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_array_f32()", "Process.read_array(address, \"float32\", count)")?;
        self.read_array(py, address, "float32", count)
    }
    fn read_array_f64<'py>(&self, py: Python<'py>, address: usize, count: usize) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_array_f64()", "Process.read_array(address, \"float64\", count)")?;
        self.read_array(py, address, "float64", count)
    }
    fn read_batch<'py>(&self, py: Python<'py>, addresses: Vec<usize>, size: usize) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_batch()", "Process.read_many(addresses, \"bytes\", size)")?;
        self.read_many(py, addresses, "bytes", Some(size))
    }
    fn read_batch_i16<'py>(&self, py: Python<'py>, addresses: Vec<usize>) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_batch_i16()", "Process.read_many(addresses, \"int16\")")?;
        self.read_many(py, addresses, "int16", None)
    }
    fn read_batch_u16<'py>(&self, py: Python<'py>, addresses: Vec<usize>) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_batch_u16()", "Process.read_many(addresses, \"uint16\")")?;
        self.read_many(py, addresses, "uint16", None)
    }
    fn read_batch_i32<'py>(&self, py: Python<'py>, addresses: Vec<usize>) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_batch_i32()", "Process.read_many(addresses, \"int32\")")?;
        self.read_many(py, addresses, "int32", None)
    }
    fn read_batch_u32<'py>(&self, py: Python<'py>, addresses: Vec<usize>) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_batch_u32()", "Process.read_many(addresses, \"uint32\")")?;
        self.read_many(py, addresses, "uint32", None)
    }
    fn read_batch_i64<'py>(&self, py: Python<'py>, addresses: Vec<usize>) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_batch_i64()", "Process.read_many(addresses, \"int64\")")?;
        self.read_many(py, addresses, "int64", None)
    }
    fn read_batch_u64<'py>(&self, py: Python<'py>, addresses: Vec<usize>) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_batch_u64()", "Process.read_many(addresses, \"uint64\")")?;
        self.read_many(py, addresses, "uint64", None)
    }
    fn read_batch_f32<'py>(&self, py: Python<'py>, addresses: Vec<usize>) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_batch_f32()", "Process.read_many(addresses, \"float32\")")?;
        self.read_many(py, addresses, "float32", None)
    }
    fn read_batch_f64<'py>(&self, py: Python<'py>, addresses: Vec<usize>) -> PyResult<Bound<'py, PyList>> {
        deprecated(py, "Process.read_batch_f64()", "Process.read_many(addresses, \"float64\")")?;
        self.read_many(py, addresses, "float64", None)
    }
    fn write_batch(&self, py: Python<'_>, items: Vec<(usize, PyBackedBytes)>) -> PyResult<()> {
        deprecated(py, "Process.write_batch()", "Process.write_many()")?;
        py.detach(|| self.write_items(&items))
    }
    fn read_vec3(&self, py: Python<'_>, address: usize) -> PyResult<(f32, f32, f32)> {
        deprecated(py, "Process.read_vec3()", "Process.read_vector3()")?;
        self.read_vector3(address)
    }
    fn write_vec3(&self, py: Python<'_>, address: usize, v: (f32, f32, f32)) -> PyResult<()> {
        deprecated(py, "Process.write_vec3()", "Process.write_vector3()")?;
        self.write_vector3(address, v)
    }
    fn read_mat4(&self, py: Python<'_>, address: usize) -> PyResult<Vec<f32>> {
        deprecated(py, "Process.read_mat4()", "Process.read_matrix4()")?;
        self.read_matrix4(address)
    }

    #[pyo3(signature = (address, max = 64))]
    fn read_wstring(&self, py: Python<'_>, address: usize, max: usize) -> PyResult<String> {
        deprecated(py, "Process.read_wstring()", "Process.read_string(address, encoding=\"utf-16\")")?;
        self.read_text(py, address, max, true)
    }

    #[pyo3(signature = (address, text, nul = true))]
    fn write_wstring(&self, py: Python<'_>, address: usize, text: &str, nul: bool) -> PyResult<()> {
        deprecated(py, "Process.write_wstring()", "Process.write_string(address, text, encoding=\"utf-16\")")?;
        self.write_text(address, text, nul, true)
    }
    fn read_ptr_chain(&self, py: Python<'_>, base: usize, offsets: Vec<usize>) -> PyResult<usize> {
        deprecated(py, "Process.read_ptr_chain()", "Process.follow()")?;
        self.follow(base, offsets)
    }
    fn read_ptr_chain32(&self, py: Python<'_>, base: usize, offsets: Vec<usize>) -> PyResult<usize> {
        deprecated(py, "Process.read_ptr_chain32()", "Process.follow32()")?;
        self.follow32(base, offsets)
    }
    fn list_modules(&self, py: Python<'_>) -> PyResult<Vec<(String, usize, usize)>> {
        deprecated(py, "Process.list_modules()", "Process.modules()")?;
        self.modules()
    }
    fn aob_scan(&self, py: Python<'_>, pattern: &str, start: usize, size: usize) -> PyResult<Option<usize>> {
        deprecated(py, "Process.aob_scan()", "Process.scan(pattern, start=..., size=...)")?;
        self.scan_range(py, pattern, start, size)
    }
    fn aob_scan_all(&self, py: Python<'_>, pattern: &str, start: usize, size: usize) -> PyResult<Vec<usize>> {
        deprecated(py, "Process.aob_scan_all()", "Process.scan_all(pattern, start=..., size=...)")?;
        self.scan_range_all(py, pattern, start, size)
    }
    fn aob_scan_module(&self, py: Python<'_>, module: &str, pattern: &str) -> PyResult<Option<usize>> {
        deprecated(py, "Process.aob_scan_module()", "Process.scan(pattern, module)")?;
        self.scan_module(py, module, pattern)
    }
    fn aob_scan_module_all(&self, py: Python<'_>, module: &str, pattern: &str) -> PyResult<Vec<usize>> {
        deprecated(py, "Process.aob_scan_module_all()", "Process.scan_all(pattern, module)")?;
        self.scan_module_all(py, module, pattern)
    }

    #[pyo3(signature = (pattern, prot = None))]
    fn aob_scan_regions(&self, py: Python<'_>, pattern: &str, prot: Option<&str>) -> PyResult<Option<usize>> {
        deprecated(py, "Process.aob_scan_regions()", "Process.scan(pattern)")?;
        self.scan_regions(py, pattern, prot)
    }

    #[pyo3(signature = (pattern, prot = None))]
    fn aob_scan_regions_all(&self, py: Python<'_>, pattern: &str, prot: Option<&str>) -> PyResult<Vec<usize>> {
        deprecated(py, "Process.aob_scan_regions_all()", "Process.scan_all(pattern)")?;
        self.scan_regions_all(py, pattern, prot)
    }
}

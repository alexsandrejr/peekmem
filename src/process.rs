//! A classe `Process` exposta ao Python.
//!
//! Nomes revistos na 0.8.0 (ver peekmem-plano.md, 5.7):
//!   - verbos  : read_ / write_
//!   - tipos   : como no numpy (int32, uint8, float32, ...), sem abreviar
//!   - scan    : scan / scan_all, com o lugar como parametro
//!   - idioma  : API e mensagens de erro em ingles
//!
//! Os nomes antigos (0.7.0) sairam na 0.9.0.
//!
//! Todo metodo tipado e wrapper fino sobre `read_pod` / `write_pod`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::pybacked::PyBackedBytes;
use pyo3::types::{PyBytes, PyDict, PyList};

use crate::error::err_msg;
use crate::raw;
use crate::scan::Pattern;
use crate::structs::{Reader, Struct};

/// Como `vec![0u8; n]`, mas devolve MemoryAccessError se nao couber: com vec![] um
/// tamanho gigante derrubaria o interpretador Python inteiro.
pub(crate) fn zeroed(n: usize) -> PyResult<Vec<u8>> {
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

    /// "pointer" segue o alvo: 4 bytes num processo de 32 bits.
    fn for_target(self, bits64: bool) -> Self {
        match self {
            Self::Pointer if !bits64 => Self::Pointer32,
            k => k,
        }
    }

    fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 | Self::Pointer32 => 4,
            Self::I64 | Self::U64 | Self::F64 => 8,
            Self::Pointer => 8,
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
            Self::Pointer => list::<u64>(py, buf),
        }
    }

    /// Valores do Python -> bytes, conferindo todos antes (OverflowError se nao cabe).
    fn to_bytes(self, values: &[Bound<'_, PyAny>]) -> PyResult<Vec<u8>> {
        fn bytes<'py, T: Copy + for<'a> FromPyObject<'a, 'py, Error: Into<PyErr>>>(values: &[Bound<'py, PyAny>]) -> PyResult<Vec<u8>> {
            let n = std::mem::size_of::<T>();
            let mut out = Vec::with_capacity(values.len() * n);
            for v in values {
                let x: T = v.extract().map_err(Into::into)?;
                // SAFETY: T e um numero simples, sem padding
                out.extend_from_slice(unsafe { std::slice::from_raw_parts(&x as *const T as *const u8, n) });
            }
            Ok(out)
        }
        match self {
            Self::I8 => bytes::<i8>(values),
            Self::U8 => bytes::<u8>(values),
            Self::I16 => bytes::<i16>(values),
            Self::U16 => bytes::<u16>(values),
            Self::I32 => bytes::<i32>(values),
            Self::U32 | Self::Pointer32 => bytes::<u32>(values),
            Self::I64 => bytes::<i64>(values),
            Self::U64 | Self::Pointer => bytes::<u64>(values),
            Self::F32 => bytes::<f32>(values),
            Self::F64 => bytes::<f64>(values),
        }
    }
}

/// Onde `scan` procura.
enum Area<'a> {
    Range(usize, usize),
    Module(&'a str),
    /// protecao e tipo
    Regions(Option<&'a str>, Option<&'a str>),
}

impl<'a> Area<'a> {
    fn of(
        module: Option<&'a str>,
        start: Option<usize>,
        size: Option<usize>,
        prot: Option<&'a str>,
        kind: Option<&'a str>,
    ) -> PyResult<Self> {
        let bad = |m: &str| Err(PyValueError::new_err(m.to_string()));
        if let Some(k) = kind {
            if !KINDS.contains(&k) {
                return bad(&format!("unknown kind {k:?}: use private, image or mapped"));
            }
        }
        let filter = prot.is_some() || kind.is_some();
        match (module, start, size, filter) {
            (Some(m), None, None, false) => Ok(Self::Module(m)),
            (None, Some(s), Some(n), false) => Ok(Self::Range(s, n)),
            (None, None, None, _) => Ok(Self::Regions(prot, kind)),
            (_, Some(_), None, _) | (_, None, Some(_), _) => bad("give start and size together"),
            _ => bad("give module, start and size, or prot and kind: only one of them"),
        }
    }
}

/// Tipos de regiao de `regions(detail=True)` e do `kind=`.
const KINDS: [&str; 3] = ["private", "image", "mapped"];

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
    /// 64 bits? Perguntado ao Windows uma vez so.
    bits64: OnceLock<bool>,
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
            .map(|(start, len, ..)| (start.max(base), (start + len).min(base + size)))
            .filter(|(s, e)| s < e)
            .collect())
    }

    /// Regioes legiveis [inicio, fim) do processo, filtradas por protecao e tipo.
    fn region_parts(&self, prot: Option<&str>, kind: Option<&str>) -> PyResult<Vec<(usize, usize)>> {
        Ok(raw::regions(&self.handle)?
            .into_iter()
            .filter(|(_, _, p, k)| prot.is_none_or(|want| want == p.as_str()) && kind.is_none_or(|want| want == *k))
            .map(|(start, len, ..)| (start, start + len))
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
            bits64: OnceLock::new(),
        })
    }

    fn bits64(&self) -> PyResult<bool> {
        if let Some(&b) = self.bits64.get() {
            return Ok(b);
        }
        let b = raw::is_64bit(&self.handle)?;
        Ok(*self.bits64.get_or_init(|| b))
    }

    fn reader(&self) -> PyResult<Reader<'_>> {
        Ok(Reader { handle: &self.handle, ptr: if self.bits64()? { 8 } else { 4 } })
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
    fn scan_range(&self, py: Python<'_>, pat: &Pattern, start: usize, size: usize) -> PyResult<Option<usize>> {
        if size < pat.len() {
            return Ok(None);
        }
        py.detach(|| {
            let mut buf = zeroed(size)?;
            raw::read(&self.handle, start, &mut buf)?;
            Ok(pat.find(&buf, start).map(|off| start + off))
        })
    }

    fn scan_range_all(&self, py: Python<'_>, pat: &Pattern, start: usize, size: usize) -> PyResult<Vec<usize>> {
        if size < pat.len() {
            return Ok(Vec::new());
        }
        py.detach(|| {
            let mut buf = zeroed(size)?;
            raw::read(&self.handle, start, &mut buf)?;
            Ok(pat.find_all(&buf, start).into_iter().map(|o| start + o).collect())
        })
    }

    /// Modulo inteiro, pulando as partes nao legiveis.
    fn scan_module(&self, py: Python<'_>, module: &str, pat: &Pattern) -> PyResult<Option<usize>> {
        py.detach(|| {
            for (s, e) in merge_spans(self.module_parts(module)?.into_iter()) {
                let hit = self.scan_span(pat, s, e)?;
                if hit.is_some() {
                    return Ok(hit);
                }
            }
            Ok(None)
        })
    }

    fn scan_module_all(&self, py: Python<'_>, module: &str, pat: &Pattern) -> PyResult<Vec<usize>> {
        py.detach(|| {
            let mut out = Vec::new();
            for (s, e) in merge_spans(self.module_parts(module)?.into_iter()) {
                let room = MAX_MATCHES - out.len();
                out.extend(self.collect_span(pat, s, e, room, &mut false)?);
            }
            Ok(out)
        })
    }

    /// Toda a memoria legivel, ou so a com a protecao `prot`. Regioes que o alvo
    /// libera durante a busca sao puladas.
    fn scan_regions(
        &self,
        py: Python<'_>,
        pat: &Pattern,
        prot: Option<&str>,
        kind: Option<&str>,
    ) -> PyResult<Option<usize>> {
        check_prot(prot)?;
        py.detach(|| {
            let parts = self.region_parts(prot, kind)?;
            let mut skipped = false;
            for (s, e) in merge_spans(parts.iter().copied()) {
                let mut hit = self.scan_span(pat, s, e);
                if hit.is_err() {
                    // Algo sumiu no meio: tenta cada regiao do trecho sozinha.
                    skipped = true;
                    hit = Ok(None);
                    for &(a, b) in parts.iter().filter(|(a, b)| *a >= s && *b <= e) {
                        if let Ok(Some(found)) = self.scan_span(pat, a, b) {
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

    fn scan_regions_all(
        &self,
        py: Python<'_>,
        pat: &Pattern,
        prot: Option<&str>,
        kind: Option<&str>,
    ) -> PyResult<Vec<usize>> {
        check_prot(prot)?;
        py.detach(|| {
            let parts = self.region_parts(prot, kind)?;
            let mut out: Vec<usize> = Vec::new();
            let mut skipped = false;
            for (s, e) in merge_spans(parts.iter().copied()) {
                let mut full = false;
                let room = MAX_MATCHES - out.len();
                match self.collect_span(pat, s, e, room, &mut full) {
                    Ok(hits) => out.extend(hits),
                    Err(err) if full => return Err(err),
                    Err(_) => {
                        // Algo sumiu no meio: tenta cada regiao do trecho sozinha.
                        skipped = true;
                        for &(a, b) in parts.iter().filter(|(a, b)| *a >= s && *b <= e) {
                            let room = MAX_MATCHES - out.len();
                            match self.collect_span(pat, a, b, room, &mut full) {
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

    fn scan_all_in(&self, py: Python<'_>, pat: &Pattern, area: Area<'_>) -> PyResult<Vec<usize>> {
        match area {
            Area::Range(s, n) => self.scan_range_all(py, pat, s, n),
            Area::Module(m) => self.scan_module_all(py, m, pat),
            Area::Regions(p, k) => self.scan_regions_all(py, pat, p, k),
        }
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

    /// False = processo de 32 bits ("pointer", `read_pointer` e `follow` ja usam 4 bytes).
    #[getter]
    fn is_64bit(&self) -> PyResult<bool> {
        self.bits64()
    }

    /// Caminho completo do executavel.
    #[getter]
    fn path(&self) -> PyResult<String> {
        raw::path(&self.handle)
    }

    // ------------------------------------------------- entidades ---

    /// Uma entidade inteira numa leitura: `{campo: valor, ..., "_address": address}`.
    fn read_struct<'py>(&self, py: Python<'py>, address: usize, layout: &Struct) -> PyResult<Bound<'py, PyDict>> {
        self.reader()?.read_struct(py, layout, address)
    }

    /// `std::string` do GCC: ponteiro das letras e tamanho (do tamanho do ponteiro
    /// do alvo). Devolve "" se o tamanho passa de `max_len` caracteres (lixo de um
    /// objeto ja liberado). `encoding`: "utf-8", "latin-1" ou "utf-16".
    #[pyo3(signature = (address, max_len = 256, encoding = "utf-8"))]
    fn read_gcc_string(&self, py: Python<'_>, address: usize, max_len: usize, encoding: &str) -> PyResult<String> {
        self.reader()?.read_gcc_string(py, address, max_len, encoding)
    }

    /// Varias entidades, juntando as leituras. `errors="skip"`: a que falhar vira None.
    #[pyo3(signature = (addresses, layout, errors = "raise"))]
    fn read_structs<'py>(
        &self,
        py: Python<'py>,
        addresses: Vec<usize>,
        layout: &Struct,
        errors: &str,
    ) -> PyResult<Vec<Option<Bound<'py, PyDict>>>> {
        let skip = match errors {
            "raise" => false,
            "skip" => true,
            _ => return Err(PyValueError::new_err(format!("errors must be \"raise\" or \"skip\", got {errors:?}"))),
        };
        self.reader()?.read_structs(py, layout, &addresses, skip)
    }

    /// `count` entidades seguidas (vetor do jogo), a cada `stride` bytes, numa leitura so.
    fn read_struct_array<'py>(
        &self,
        py: Python<'py>,
        address: usize,
        layout: &Struct,
        count: usize,
        stride: usize,
    ) -> PyResult<Vec<Bound<'py, PyDict>>> {
        if stride == 0 {
            return Err(PyValueError::new_err("stride must be above 0"));
        }
        self.reader()?.read_struct_array(py, layout, address, count, stride)
    }

    /// Lista ligada: le o objeto em `first`, segue o ponteiro do campo `next` e
    /// repete. Para no ponteiro 0, ao voltar ao primeiro, em `end` ou em `limit`.
    /// `errors="stop"`: uma leitura que falha encerra a lista sem erro.
    #[pyo3(signature = (first, layout, next, *, limit = 10000, end = None, errors = "raise"))]
    #[allow(clippy::too_many_arguments)]
    fn walk<'py>(
        &self,
        py: Python<'py>,
        first: usize,
        layout: &Struct,
        next: &str,
        limit: usize,
        end: Option<usize>,
        errors: &str,
    ) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let stop = match errors {
            "raise" => false,
            "stop" => true,
            _ => return Err(PyValueError::new_err(format!("errors must be \"raise\" or \"stop\", got {errors:?}"))),
        };
        let i = layout.field_index(next)?;
        if !layout.is_pointer(i) {
            return Err(PyValueError::new_err(format!("field {next:?} must be \"pointer\" or \"pointer32\"")));
        }
        self.reader()?.walk(py, layout, first, i, limit, end, stop)
    }

    /// Escreve so os campos dados: `write_struct(addr, S, vida=100, nome="Ash")`.
    /// Confere todos antes de escrever; campos colados viram uma escrita so.
    #[pyo3(signature = (address, layout, /, **values))]
    fn write_struct(
        &self,
        py: Python<'_>,
        address: usize,
        layout: &Struct,
        values: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<()> {
        match values {
            Some(v) if !v.is_empty() => self.reader()?.write_struct(py, layout, address, v),
            _ => Err(PyValueError::new_err("give the fields to write: write_struct(address, layout, hp=100)")),
        }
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

    /// Ponteiro do tamanho do alvo: 8 bytes num processo de 64 bits, 4 num de 32.
    fn read_pointer(&self, address: usize) -> PyResult<usize> {
        if self.bits64()? {
            Ok(self.read_pod::<u64>(address)? as usize)
        } else {
            self.read_pointer32(address)
        }
    }

    /// Sempre 4 bytes, qualquer que seja o alvo.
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
        let kind = Kind::parse(r#type)?.for_target(self.bits64()?);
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

    /// O par de `read_array`: os valores seguidos a partir de `address`, numa escrita
    /// so. Todos sao conferidos antes (OverflowError se um nao cabe no tipo).
    #[pyo3(signature = (address, r#type, values))]
    fn write_array(
        &self,
        py: Python<'_>,
        address: usize,
        r#type: &str,
        values: Vec<Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let kind = Kind::parse(r#type)?.for_target(self.bits64()?);
        let buf = kind.to_bytes(&values)?;
        if buf.is_empty() {
            return Ok(());
        }
        py.detach(|| raw::write(&self.handle, address, &buf))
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
        let kind = Kind::parse(r#type)?.for_target(self.bits64()?);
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
    #[pyo3(signature = (address, max_len = 64, encoding = "utf-8"))]
    fn read_string(&self, py: Python<'_>, address: usize, max_len: usize, encoding: &str) -> PyResult<String> {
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
    ///
    /// Num processo de 32 bits e o mesmo que `follow32`.
    fn follow(&self, base: usize, offsets: Vec<usize>) -> PyResult<usize> {
        if !self.bits64()? {
            return self.follow32(base, offsets);
        }
        follow(base, &offsets, usize::wrapping_add, |a| Ok(self.read_pod::<u64>(a)? as usize))
    }

    /// Sempre com ponteiros de 4 bytes, e a soma da a volta em 4 GB (um offset
    /// negativo e 0xFFFFFFF0, por exemplo).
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
    /// protecao no formato "rwx" (ex: "r-x"). Guard pages ficam de fora. Com
    /// `detail`, (inicio, tamanho, protecao, tipo), tipo "private", "image" ou "mapped".
    #[pyo3(signature = (detail = false))]
    fn regions(&self, py: Python<'_>, detail: bool) -> PyResult<Py<PyAny>> {
        let all = py.detach(|| raw::regions(&self.handle))?;
        if detail {
            return Ok(all.into_pyobject(py)?.into_any().unbind());
        }
        let short: Vec<_> = all.into_iter().map(|(s, n, p, _)| (s, n, p)).collect();
        Ok(short.into_pyobject(py)?.into_any().unbind())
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
    /// der, ex: "rw-" para dados). Partes nao legiveis sao puladas. `align`: so
    /// enderecos multiplos dele (potencia de 2). `kind`: so regioes desse tipo
    /// ("private", "image" ou "mapped"), como `prot`.
    #[pyo3(signature = (pattern, module = None, *, start = None, size = None, prot = None, align = 1, kind = None))]
    #[allow(clippy::too_many_arguments)]
    fn scan(
        &self,
        py: Python<'_>,
        pattern: &str,
        module: Option<&str>,
        start: Option<usize>,
        size: Option<usize>,
        prot: Option<&str>,
        align: usize,
        kind: Option<&str>,
    ) -> PyResult<Option<usize>> {
        let area = Area::of(module, start, size, prot, kind)?;
        let pat = Pattern::parse(pattern)?.aligned(align)?;
        match area {
            Area::Range(s, n) => self.scan_range(py, &pat, s, n),
            Area::Module(m) => self.scan_module(py, m, &pat),
            Area::Regions(p, k) => self.scan_regions(py, &pat, p, k),
        }
    }

    /// Todos os enderecos que casam; mesmas regras de `scan`.
    #[pyo3(signature = (pattern, module = None, *, start = None, size = None, prot = None, align = 1, kind = None))]
    #[allow(clippy::too_many_arguments)]
    fn scan_all(
        &self,
        py: Python<'_>,
        pattern: &str,
        module: Option<&str>,
        start: Option<usize>,
        size: Option<usize>,
        prot: Option<&str>,
        align: usize,
        kind: Option<&str>,
    ) -> PyResult<Vec<usize>> {
        let area = Area::of(module, start, size, prot, kind)?;
        let pat = Pattern::parse(pattern)?.aligned(align)?;
        self.scan_all_in(py, &pat, area)
    }

    /// Todos os enderecos que guardam `value` no tipo `type` ("int32", "pointer"...),
    /// com as regras de `scan`. "pointer" segue o alvo (4 bytes num de 32 bits).
    /// `align`: sem ele, o tamanho do tipo; `align=1` acha tambem os desalinhados.
    #[pyo3(signature = (value, r#type, module = None, *, start = None, size = None, prot = None, align = None, kind = None))]
    #[allow(clippy::too_many_arguments)]
    fn scan_value(
        &self,
        py: Python<'_>,
        value: Bound<'_, PyAny>,
        r#type: &str,
        module: Option<&str>,
        start: Option<usize>,
        size: Option<usize>,
        prot: Option<&str>,
        align: Option<usize>,
        kind: Option<&str>,
    ) -> PyResult<Vec<usize>> {
        let area = Area::of(module, start, size, prot, kind)?;
        let kind = Kind::parse(r#type)?.for_target(self.bits64()?);
        let pat = Pattern::exact(kind.to_bytes(&[value])?).aligned(align.unwrap_or(kind.size()))?;
        self.scan_all_in(py, &pat, area)
    }

    fn __repr__(&self) -> String {
        format!("<peekmem.Process pid={}>", self.pid)
    }
}

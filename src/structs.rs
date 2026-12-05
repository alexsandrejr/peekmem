//! `pk.Struct`: ler e escrever uma entidade inteira (varios campos, de tipos
//! diferentes) com uma leitura so.
//!
//! A estrutura e descrita uma vez, `{nome: (offset, tipo)}`, e conferida na hora.
//! Cada objeto vem numa leitura, do primeiro ao ultimo campo; os campos sao
//! separados aqui, sem o GIL. Texto que mora em outro lugar (ponteiro,
//! `std::string`) custa uma leitura a mais por campo.
//!
//! Os tipos de texto com ponteiro seguem o alvo: ponteiros de 4 bytes num
//! processo de 32 bits, de 8 num de 64.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyString, PyTuple};

use crate::error::err_msg;
use crate::process::zeroed;
use crate::raw::{self, Handle};

/// Teto padrao de caracteres dos textos que moram fora do objeto.
const DEFAULT_MAX: usize = 256;
const PAGE: usize = 0x1000;

fn bad(msg: impl Into<String>) -> PyErr {
    PyValueError::new_err(msg.into())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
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
    Bool,
    Pointer,
    Pointer32,
    Vector3,
    /// `n` bytes crus.
    Bytes(usize),
    /// Texto dentro do objeto, com espaco para `n` caracteres.
    Text(usize),
    /// Ponteiro para texto terminado em zero; le ate `n` caracteres.
    PointerText(usize),
    /// `std::string` do GCC: ponteiro, tamanho.
    GccText(usize),
    /// `std::string` do MSVC: 16 bytes (letras curtas ou ponteiro), tamanho, capacidade.
    MsvcText(usize),
}

const TYPES: &str = "int8, uint8, int16, uint16, int32, uint32, int64, uint64, float32, float64, bool, \
                     pointer, pointer32, vector3, bytes, string, pointer_string, gcc_string or msvc_string";

impl Ty {
    fn parse(name: &str, n: Option<usize>) -> Result<Self, String> {
        let plain = |t: Ty| match n {
            Some(_) => Err(format!("type {name:?} takes no size")),
            None => Ok(t),
        };
        let sized = |f: fn(usize) -> Ty| match n {
            Some(0) => Err(format!("type {name:?} needs a size above 0")),
            Some(n) => Ok(f(n)),
            None => Err(format!("type {name:?} needs a size: (offset, {name:?}, 16)")),
        };
        let max = |f: fn(usize) -> Ty| match n {
            Some(0) => Err(format!("type {name:?} needs a size above 0")),
            n => Ok(f(n.unwrap_or(DEFAULT_MAX))),
        };
        match name {
            "int8" => plain(Ty::I8),
            "uint8" => plain(Ty::U8),
            "int16" => plain(Ty::I16),
            "uint16" => plain(Ty::U16),
            "int32" => plain(Ty::I32),
            "uint32" => plain(Ty::U32),
            "int64" => plain(Ty::I64),
            "uint64" => plain(Ty::U64),
            "float32" => plain(Ty::F32),
            "float64" => plain(Ty::F64),
            "bool" => plain(Ty::Bool),
            "pointer" => plain(Ty::Pointer),
            "pointer32" => plain(Ty::Pointer32),
            "vector3" => plain(Ty::Vector3),
            "bytes" => sized(Ty::Bytes),
            "string" => sized(Ty::Text),
            "pointer_string" => max(Ty::PointerText),
            "gcc_string" => max(Ty::GccText),
            "msvc_string" => max(Ty::MsvcText),
            _ => Err(format!("unknown type {name:?}: use {TYPES}")),
        }
    }

    /// Bytes que o campo ocupa dentro do objeto. `ptr`: tamanho do ponteiro do
    /// alvo; `cs`: bytes por caractere.
    fn size(self, ptr: usize, cs: usize) -> usize {
        match self {
            Ty::I8 | Ty::U8 | Ty::Bool => 1,
            Ty::I16 | Ty::U16 => 2,
            Ty::I32 | Ty::U32 | Ty::F32 | Ty::Pointer32 => 4,
            Ty::I64 | Ty::U64 | Ty::F64 => 8,
            Ty::Pointer => ptr,
            Ty::Vector3 => 12,
            Ty::Bytes(n) => n,
            Ty::Text(n) => n * cs,
            Ty::PointerText(_) => ptr,
            Ty::GccText(_) => 2 * ptr,
            Ty::MsvcText(_) => 16 + 2 * ptr,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Latin1,
    Utf16,
}

impl Encoding {
    fn parse(s: &str) -> PyResult<Self> {
        match s.to_ascii_lowercase().replace(['-', '_'], "").as_str() {
            "utf8" => Ok(Self::Utf8),
            "latin1" | "iso88591" => Ok(Self::Latin1),
            "utf16" | "utf16le" => Ok(Self::Utf16),
            _ => Err(bad(format!("unknown encoding {s:?}: use \"utf-8\", \"latin-1\" or \"utf-16\""))),
        }
    }

    fn char_size(self) -> usize {
        if self == Self::Utf16 {
            2
        } else {
            1
        }
    }

    /// Bytes -> texto. `nul`: para no primeiro caractere zero.
    fn decode(self, b: &[u8], nul: bool) -> String {
        match self {
            Self::Utf16 => {
                let units = b.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c));
                let units: Vec<u16> = if nul { units.take_while(|&u| u != 0).collect() } else { units.collect() };
                String::from_utf16_lossy(&units)
            }
            _ => {
                let b = if nul { &b[..b.iter().position(|&x| x == 0).unwrap_or(b.len())] } else { b };
                if self == Self::Latin1 {
                    b.iter().map(|&x| x as char).collect()
                } else {
                    String::from_utf8_lossy(b).into_owned()
                }
            }
        }
    }

    fn encode(self, text: &str) -> PyResult<Vec<u8>> {
        Ok(match self {
            Self::Utf8 => text.as_bytes().to_vec(),
            Self::Utf16 => text.encode_utf16().flat_map(u16::to_le_bytes).collect(),
            Self::Latin1 => text
                .chars()
                .map(|c| u8::try_from(c as u32).map_err(|_| bad(format!("{c:?} does not fit in latin-1"))))
                .collect::<PyResult<_>>()?,
        })
    }
}

struct Field {
    /// Chave do dicionario, criada uma vez.
    key: Py<PyString>,
    name: String,
    offset: usize,
    ty: Ty,
}

/// Valor lido, antes de virar objeto do Python (separado sem o GIL).
enum Val {
    I(i64),
    U(u64),
    F(f64),
    B(bool),
    V3(f32, f32, f32),
    Raw(Vec<u8>),
    S(String),
}

fn get<T: Copy>(b: &[u8]) -> T {
    assert!(b.len() >= std::mem::size_of::<T>());
    // SAFETY: o tamanho foi conferido; a leitura nao exige alinhamento.
    unsafe { (b.as_ptr() as *const T).read_unaligned() }
}

fn get_ptr(b: &[u8], ptr: usize) -> usize {
    if ptr == 8 {
        get::<u64>(b) as usize
    } else {
        get::<u32>(b) as usize
    }
}

/// Tamanho de texto lido do alvo, contra o maximo `n`: cortado em `n`, ou None
/// (texto vazio) com `empty` quando passa. Objeto ja liberado tem lixo no tamanho.
fn text_len(size: usize, n: usize, empty: bool) -> Option<usize> {
    match size > n {
        true if empty => None,
        _ => Some(size.min(n)),
    }
}

/// `std::string` do GCC em `b` (ponteiro das letras, tamanho), com as letras lidas do alvo.
fn gcc_text(h: &Handle, b: &[u8], ptr: usize, n: usize, enc: Encoding, empty: bool) -> PyResult<String> {
    let Some(len) = text_len(get_ptr(&b[ptr..], ptr), n, empty) else {
        return Ok(String::new());
    };
    let mut letters = zeroed(len * enc.char_size())?;
    if len > 0 {
        raw::read(h, get_ptr(b, ptr), &mut letters)?;
    }
    Ok(enc.decode(&letters, false))
}

/// Le `len` bytes; se a faixa passa do fim da memoria legivel, le ate o fim da
/// pagina (texto terminado em zero perto do fim de um bloco).
fn read_tolerant(h: &Handle, at: usize, len: usize) -> PyResult<Vec<u8>> {
    let mut buf = zeroed(len)?;
    match raw::read(h, at, &mut buf) {
        Ok(()) => Ok(buf),
        Err(e) => {
            let to_page = PAGE - (at & (PAGE - 1));
            if to_page >= len {
                return Err(e);
            }
            buf.truncate(to_page);
            raw::read(h, at, &mut buf)?;
            Ok(buf)
        }
    }
}

/// O mapa de uma entidade: `{nome: (offset, tipo)}`. Ver `Process.read_struct`.
#[pyclass(module = "peekmem", frozen)]
pub struct Struct {
    fields: Vec<Field>,
    encoding: Encoding,
    /// `oversize="empty"`: texto com tamanho acima do maximo vira "".
    empty_oversize: bool,
    /// Chave "_address", criada uma vez.
    address_key: Py<PyString>,
}

impl Struct {
    /// [inicio, fim) do objeto, relativo ao endereco dele.
    fn span(&self, ptr: usize) -> (usize, usize) {
        let cs = self.encoding.char_size();
        let start = self.fields.iter().map(|f| f.offset).min().unwrap_or(0);
        let end = self.fields.iter().map(|f| f.offset + f.ty.size(ptr, cs)).max().unwrap_or(0);
        (start, end)
    }

    pub fn field_index(&self, name: &str) -> PyResult<usize> {
        self.fields
            .iter()
            .position(|f| f.name == name)
            .ok_or_else(|| bad(format!("this Struct has no field {name:?}")))
    }

    pub fn is_pointer(&self, i: usize) -> bool {
        matches!(self.fields[i].ty, Ty::Pointer | Ty::Pointer32)
    }

    /// Separa os campos de `buf`, que comeca no `start` do objeto. Sem o GIL.
    fn parse(&self, h: &Handle, buf: &[u8], start: usize, ptr: usize) -> PyResult<Vec<Val>> {
        let enc = self.encoding;
        let cs = enc.char_size();
        let mut out = Vec::with_capacity(self.fields.len());
        for f in &self.fields {
            let b = &buf[f.offset - start..][..f.ty.size(ptr, cs)];
            out.push(match f.ty {
                Ty::I8 => Val::I(get::<i8>(b) as i64),
                Ty::U8 => Val::U(get::<u8>(b) as u64),
                Ty::I16 => Val::I(get::<i16>(b) as i64),
                Ty::U16 => Val::U(get::<u16>(b) as u64),
                Ty::I32 => Val::I(get::<i32>(b) as i64),
                Ty::U32 | Ty::Pointer32 => Val::U(get::<u32>(b) as u64),
                Ty::I64 => Val::I(get::<i64>(b)),
                Ty::U64 => Val::U(get::<u64>(b)),
                Ty::Pointer => Val::U(get_ptr(b, ptr) as u64),
                Ty::F32 => Val::F(get::<f32>(b) as f64),
                Ty::F64 => Val::F(get::<f64>(b)),
                Ty::Bool => Val::B(b[0] != 0),
                Ty::Vector3 => Val::V3(get(b), get(&b[4..]), get(&b[8..])),
                Ty::Bytes(_) => Val::Raw(b.to_vec()),
                Ty::Text(_) => Val::S(enc.decode(b, true)),
                Ty::PointerText(n) => match get_ptr(b, ptr) {
                    0 => Val::S(String::new()),
                    p => Val::S(enc.decode(&read_tolerant(h, p, n * cs)?, true)),
                },
                Ty::GccText(n) => Val::S(gcc_text(h, b, ptr, n, enc, self.empty_oversize)?),
                Ty::MsvcText(n) => {
                    let size = get_ptr(&b[16..], ptr);
                    let cap = get_ptr(&b[16 + ptr..], ptr);
                    let Some(len) = text_len(size, n, self.empty_oversize) else {
                        out.push(Val::S(String::new()));
                        continue;
                    };
                    if cap < 16 / cs {
                        // curto: as letras estao nos 16 bytes do proprio objeto
                        Val::S(enc.decode(&b[..(len * cs).min(16)], false))
                    } else {
                        let mut letters = zeroed(len * cs)?;
                        if len > 0 {
                            raw::read(h, get_ptr(b, ptr), &mut letters)?;
                        }
                        Val::S(enc.decode(&letters, false))
                    }
                }
            });
        }
        Ok(out)
    }

    fn to_dict<'py>(&self, py: Python<'py>, address: usize, vals: Vec<Val>) -> PyResult<Bound<'py, PyDict>> {
        let d = PyDict::new(py);
        for (f, v) in self.fields.iter().zip(vals) {
            let k = f.key.bind(py);
            match v {
                Val::I(x) => d.set_item(k, x)?,
                Val::U(x) => d.set_item(k, x)?,
                Val::F(x) => d.set_item(k, x)?,
                Val::B(x) => d.set_item(k, x)?,
                Val::V3(x, y, z) => d.set_item(k, (x, y, z))?,
                Val::Raw(x) => d.set_item(k, PyBytes::new(py, &x))?,
                Val::S(x) => d.set_item(k, x)?,
            }
        }
        d.set_item(self.address_key.bind(py), address)?;
        Ok(d)
    }

    fn start_of(&self, address: usize, start: usize) -> PyResult<usize> {
        address
            .checked_add(start)
            .ok_or_else(|| err_msg(format!("address {address:#x} + offset {start:#x} overflows")))
    }

    /// Um objeto. Sem o GIL.
    fn read_one(&self, h: &Handle, address: usize, ptr: usize) -> PyResult<Vec<Val>> {
        let (start, end) = self.span(ptr);
        let mut buf = zeroed(end - start)?;
        raw::read(h, self.start_of(address, start)?, &mut buf)?;
        self.parse(h, &buf, start, ptr)
    }

    /// Varios objetos, juntando as leituras. `skip`: o que falhar vira None.
    fn read_list(&self, h: &Handle, addrs: &[usize], ptr: usize, skip: bool) -> PyResult<Vec<Option<Vec<Val>>>> {
        let (start, end) = self.span(ptr);
        let size = end - start;
        let starts: PyResult<Vec<usize>> = addrs.iter().map(|&a| self.start_of(a, start)).collect();
        let total = addrs
            .len()
            .checked_mul(size)
            .ok_or_else(|| err_msg(format!("too many objects: {} x {size} bytes", addrs.len())))?;
        let mut buf = zeroed(total)?;
        let batch = starts.and_then(|s| raw::read_batch(h, &s, size, &mut buf));
        match batch {
            Ok(()) => (0..addrs.len())
                .map(|i| match self.parse(h, &buf[i * size..][..size], start, ptr) {
                    Ok(v) => Ok(Some(v)),
                    Err(_) if skip => Ok(None),
                    Err(e) => Err(e),
                })
                .collect(),
            Err(e) if !skip => Err(e),
            // algum falhou: um a um, para saber qual
            Err(_) => Ok(addrs.iter().map(|&a| self.read_one(h, a, ptr).ok()).collect()),
        }
    }

    /// `count` objetos seguidos, a cada `stride` bytes, numa leitura so.
    fn read_array(&self, h: &Handle, address: usize, count: usize, stride: usize, ptr: usize) -> PyResult<Vec<Vec<Val>>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let (start, end) = self.span(ptr);
        let size = end - start;
        let total = (count - 1)
            .checked_mul(stride)
            .and_then(|t| t.checked_add(size))
            .ok_or_else(|| err_msg(format!("array too large: {count} x {stride} bytes")))?;
        let mut buf = zeroed(total)?;
        raw::read(h, self.start_of(address, start)?, &mut buf)?;
        (0..count).map(|i| self.parse(h, &buf[i * stride..][..size], start, ptr)).collect()
    }

    /// Valores do Python -> (offset, bytes), conferidos antes de escrever qualquer um.
    fn encode(&self, values: &Bound<'_, PyDict>, ptr: usize) -> PyResult<Vec<(usize, Vec<u8>)>> {
        let mut out = Vec::new();
        for (k, v) in values.iter() {
            let name: String = k.extract()?;
            let f = &self.fields[self.field_index(&name)?];
            let data = match f.ty {
                Ty::I8 => v.extract::<i8>()?.to_le_bytes().to_vec(),
                Ty::U8 => v.extract::<u8>()?.to_le_bytes().to_vec(),
                Ty::I16 => v.extract::<i16>()?.to_le_bytes().to_vec(),
                Ty::U16 => v.extract::<u16>()?.to_le_bytes().to_vec(),
                Ty::I32 => v.extract::<i32>()?.to_le_bytes().to_vec(),
                Ty::U32 | Ty::Pointer32 => v.extract::<u32>()?.to_le_bytes().to_vec(),
                Ty::I64 => v.extract::<i64>()?.to_le_bytes().to_vec(),
                Ty::U64 => v.extract::<u64>()?.to_le_bytes().to_vec(),
                Ty::Pointer if ptr == 4 => v.extract::<u32>()?.to_le_bytes().to_vec(),
                Ty::Pointer => v.extract::<u64>()?.to_le_bytes().to_vec(),
                Ty::F32 => v.extract::<f32>()?.to_le_bytes().to_vec(),
                Ty::F64 => v.extract::<f64>()?.to_le_bytes().to_vec(),
                Ty::Bool => vec![v.extract::<bool>()? as u8],
                Ty::Vector3 => {
                    let (x, y, z): (f32, f32, f32) = v.extract()?;
                    [x, y, z].iter().flat_map(|c| c.to_le_bytes()).collect()
                }
                Ty::Bytes(n) => {
                    let b: Vec<u8> = v.extract()?;
                    if b.len() != n {
                        return Err(bad(format!("field {name:?} takes exactly {n} bytes, got {}", b.len())));
                    }
                    b
                }
                Ty::Text(n) => {
                    let text: String = v.extract()?;
                    let mut b = self.encoding.encode(&text)?;
                    let cs = self.encoding.char_size();
                    if b.len() / cs >= n {
                        return Err(bad(format!(
                            "field {name:?} holds {} characters and the final zero: {text:?} does not fit",
                            n - 1
                        )));
                    }
                    b.extend(std::iter::repeat_n(0, cs));
                    b
                }
                Ty::PointerText(_) | Ty::GccText(_) | Ty::MsvcText(_) => {
                    return Err(bad(format!(
                        "field {name:?} cannot be written: its text lives elsewhere in memory \
                         (write the letters with write_string at its pointer)"
                    )))
                }
            };
            out.push((f.offset, data));
        }
        out.sort_by_key(|(o, _)| *o);
        Ok(out)
    }
}

#[pymethods]
impl Struct {
    /// `pk.Struct({"vida": (0x10, "int32"), "nome": (0x20, "string", 32)})`.
    /// `encoding`: dos campos de texto, "utf-8", "latin-1" ou "utf-16".
    /// `oversize`: o que fazer quando o tamanho de um "gcc_string" ou "msvc_string"
    /// passa do maximo: "cut" (cortar no maximo) ou "empty" (devolver "").
    #[new]
    #[pyo3(signature = (fields, encoding = "utf-8", oversize = "cut"))]
    fn new(py: Python<'_>, fields: &Bound<'_, PyDict>, encoding: &str, oversize: &str) -> PyResult<Self> {
        let encoding = Encoding::parse(encoding)?;
        let empty_oversize = match oversize {
            "cut" => false,
            "empty" => true,
            _ => return Err(bad(format!("unknown oversize {oversize:?}: use \"cut\" or \"empty\""))),
        };
        let mut out = Vec::new();
        for (k, v) in fields.iter() {
            let name: String = k
                .extract()
                .map_err(|_| bad(format!("field names must be text, got {k}")))?;
            if name == "_address" {
                return Err(bad("\"_address\" is reserved: every result has it"));
            }
            let shape = || bad(format!("field {name:?}: use (offset, \"type\") or (offset, \"type\", size)"));
            let t = v.cast::<PyTuple>().map_err(|_| shape())?;
            if !(2..=3).contains(&t.len()) {
                return Err(shape());
            }
            let offset: usize = t.get_item(0)?.extract().map_err(|_| shape())?;
            let ty_name: String = t.get_item(1)?.extract().map_err(|_| shape())?;
            let n: Option<usize> = match t.len() {
                3 => Some(t.get_item(2)?.extract().map_err(|_| shape())?),
                _ => None,
            };
            let ty = Ty::parse(&ty_name, n).map_err(|e| bad(format!("field {name:?}: {e}")))?;
            // um tamanho absurdo estouraria as contas de onde o objeto acaba
            if offset.checked_add(ty.size(8, 2)).is_none_or(|e| e > 1 << 40) {
                return Err(bad(format!("field {name:?}: offset or size too large")));
            }
            out.push(Field { key: PyString::intern(py, &name).unbind(), name, offset, ty });
        }
        if out.is_empty() {
            return Err(bad("a Struct needs at least one field"));
        }
        Ok(Self { fields: out, encoding, empty_oversize, address_key: PyString::intern(py, "_address").unbind() })
    }

    /// Os nomes dos campos.
    #[getter]
    fn names(&self) -> Vec<String> {
        self.fields.iter().map(|f| f.name.clone()).collect()
    }

    fn __len__(&self) -> usize {
        self.fields.len()
    }

    fn __repr__(&self) -> String {
        format!("<peekmem.Struct {}>", self.names().join(", "))
    }
}

// ------------------------------------------------- usado por `Process` ---

/// Como `Process.read_struct` e companhia leem: o handle e o ponteiro do alvo.
pub struct Reader<'a> {
    pub handle: &'a Handle,
    pub ptr: usize,
}

impl Reader<'_> {
    /// `std::string` do GCC solto; "" se o tamanho passa de `max`.
    pub fn read_gcc_string(&self, py: Python<'_>, address: usize, max: usize, encoding: &str) -> PyResult<String> {
        let enc = Encoding::parse(encoding)?;
        py.detach(|| {
            let mut b = zeroed(2 * self.ptr)?;
            raw::read(self.handle, address, &mut b)?;
            gcc_text(self.handle, &b, self.ptr, max, enc, true)
        })
    }

    pub fn read_struct<'py>(&self, py: Python<'py>, s: &Struct, address: usize) -> PyResult<Bound<'py, PyDict>> {
        let vals = py.detach(|| s.read_one(self.handle, address, self.ptr))?;
        s.to_dict(py, address, vals)
    }

    pub fn read_structs<'py>(
        &self,
        py: Python<'py>,
        s: &Struct,
        addrs: &[usize],
        skip: bool,
    ) -> PyResult<Vec<Option<Bound<'py, PyDict>>>> {
        let all = py.detach(|| s.read_list(self.handle, addrs, self.ptr, skip))?;
        addrs
            .iter()
            .zip(all)
            .map(|(&a, v)| v.map(|v| s.to_dict(py, a, v)).transpose())
            .collect()
    }

    pub fn read_struct_array<'py>(
        &self,
        py: Python<'py>,
        s: &Struct,
        address: usize,
        count: usize,
        stride: usize,
    ) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let all = py.detach(|| s.read_array(self.handle, address, count, stride, self.ptr))?;
        all.into_iter()
            .enumerate()
            .map(|(i, v)| s.to_dict(py, address.wrapping_add(i * stride), v))
            .collect()
    }

    /// Segue a lista ligada. Para no ponteiro 0, de volta ao primeiro, em `end`
    /// ou em `limit` objetos. `stop`: uma leitura que falha encerra a lista.
    #[allow(clippy::too_many_arguments)]
    pub fn walk<'py>(
        &self,
        py: Python<'py>,
        s: &Struct,
        first: usize,
        next: usize,
        limit: usize,
        end: Option<usize>,
        stop: bool,
    ) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let nodes = py.detach(|| {
            let mut out = Vec::new();
            let mut at = first;
            while at != 0 && Some(at) != end && out.len() < limit {
                let vals = match s.read_one(self.handle, at, self.ptr) {
                    Ok(v) => v,
                    Err(_) if stop => break,
                    Err(e) => return Err(e),
                };
                let following = match vals[next] {
                    Val::U(p) => p as usize,
                    _ => 0,
                };
                out.push((at, vals));
                if following == first || following == at {
                    break;
                }
                at = following;
            }
            Ok(out)
        })?;
        nodes.into_iter().map(|(a, v)| s.to_dict(py, a, v)).collect()
    }

    pub fn write_struct(&self, py: Python<'_>, s: &Struct, address: usize, values: &Bound<'_, PyDict>) -> PyResult<()> {
        let items = s.encode(values, self.ptr)?;
        py.detach(|| {
            // campos colados viram uma escrita so
            let mut i = 0;
            while i < items.len() {
                let (offset, mut data) = (items[i].0, items[i].1.clone());
                i += 1;
                while i < items.len() && items[i].0 == offset + data.len() {
                    data.extend_from_slice(&items[i].1);
                    i += 1;
                }
                raw::write(self.handle, s.start_of(address, offset)?, &data)?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(Ty::parse("gcc_string", None).unwrap().size(4, 1), 8);
        assert_eq!(Ty::parse("pointer", None).unwrap().size(4, 1), 4);
        assert_eq!(Ty::parse("pointer", None).unwrap().size(8, 1), 8);
        assert_eq!(Ty::parse("msvc_string", None).unwrap().size(8, 1), 32);
        assert_eq!(Ty::parse("string", Some(10)).unwrap().size(8, 2), 20);
        assert!(Ty::parse("string", None).is_err());
        assert!(Ty::parse("int32", Some(4)).is_err());
        assert!(Ty::parse("int", None).is_err());
    }

    #[test]
    fn decode() {
        assert_eq!(Encoding::Latin1.decode(b"\xe9a\0b", true), "éa");
        assert_eq!(Encoding::Utf8.decode("é".as_bytes(), false), "é");
        assert_eq!(Encoding::Utf16.decode(b"O\0i\0\0\0x\0", true), "Oi");
    }
}

//! AOB / pattern scan.
//!
//! Estrategia de performance:
//!   1. Le a regiao inteira do processo UMA vez (1 syscall, nao N).
//!   2. Acha o primeiro byte nao-curinga do padrao ("ancora") com `memchr`,
//!      que usa SIMD. Isso pula a maior parte do buffer sem comparar nada.
//!   3. So nos candidatos faz a comparacao completa com mascara.
//!
//! O scan e CPU-bound puro, entao quem chama deve rodar dentro de
//! `py.detach(...)` pra liberar o GIL (ver process.rs).

use crate::error::err_msg;
use pyo3::PyResult;

/// Padrao compilado: bytes + mascara de curinga.
pub struct Pattern {
    pub bytes: Vec<u8>,
    pub mask: Vec<bool>, // true = compara, false = curinga (??)
    anchor_idx: usize,   // indice do primeiro byte nao-curinga
    anchor_val: u8,
    align: usize, // so enderecos multiplos disto casam (1 = qualquer um)
}

impl Pattern {
    /// Aceita "48 8B 05 ?? ?? ?? ?? 48 8B 40" (espacos opcionais, `?` ou `??`).
    pub fn parse(pattern: &str) -> PyResult<Self> {
        let mut bytes = Vec::new();
        let mut mask = Vec::new();

        for tok in pattern.split_whitespace() {
            if tok == "?" || tok == "??" {
                bytes.push(0);
                mask.push(false);
            } else {
                let b = u8::from_str_radix(tok, 16)
                    .map_err(|_| err_msg(format!("invalid token in pattern: {tok:?}")))?;
                bytes.push(b);
                mask.push(true);
            }
        }

        if bytes.is_empty() {
            return Err(err_msg("empty pattern"));
        }
        let anchor_idx = mask
            .iter()
            .position(|&m| m)
            .ok_or_else(|| err_msg("pattern contains only wildcards"))?;

        Ok(Self {
            anchor_val: bytes[anchor_idx],
            anchor_idx,
            bytes,
            mask,
            align: 1,
        })
    }

    /// Padrao sem curingas, a partir dos bytes (nao vazio).
    pub fn exact(bytes: Vec<u8>) -> Self {
        Self { anchor_val: bytes[0], anchor_idx: 0, mask: vec![true; bytes.len()], bytes, align: 1 }
    }

    /// So enderecos multiplos de `align` (potencia de 2) casam.
    pub fn aligned(mut self, align: usize) -> PyResult<Self> {
        if !align.is_power_of_two() {
            return Err(pyo3::exceptions::PyValueError::new_err(format!(
                "align must be a power of 2 (1, 2, 4, 8...), not {align}"
            )));
        }
        self.align = align;
        Ok(self)
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    #[inline]
    fn matches_at(&self, hay: &[u8], pos: usize, base: usize) -> bool {
        if base.wrapping_add(pos) & (self.align - 1) != 0 {
            return false;
        }
        // SAFETY de indice garantida pelo chamador (pos + len <= hay.len())
        for i in 0..self.bytes.len() {
            if self.mask[i] && hay[pos + i] != self.bytes[i] {
                return false;
            }
        }
        true
    }

    /// Primeiro offset dentro de `hay` que casa, ou None. `base`: o endereco de
    /// `hay[0]`, para conferir o alinhamento.
    pub fn find(&self, hay: &[u8], base: usize) -> Option<usize> {
        let plen = self.bytes.len();
        if hay.len() < plen {
            return None;
        }
        let last_start = hay.len() - plen;

        // Procura a ancora com SIMD, so a partir de onde ela poderia estar.
        let mut search_from = self.anchor_idx;
        while search_from <= last_start + self.anchor_idx {
            let hit = memchr::memchr(self.anchor_val, &hay[search_from..])?;
            let anchor_pos = search_from + hit;
            if anchor_pos < self.anchor_idx {
                search_from = anchor_pos + 1;
                continue;
            }
            let start = anchor_pos - self.anchor_idx;
            if start > last_start {
                return None;
            }
            if self.matches_at(hay, start, base) {
                return Some(start);
            }
            search_from = anchor_pos + 1;
        }
        None
    }

    /// Le [start, start+size) em blocos de `chunk` bytes e entrega cada um a
    /// `visit(endereco, bytes)`, que devolve true pra parar. Blocos vizinhos se
    /// sobrepoem em `len - 1` bytes: um match partido na fronteira nao se perde, e
    /// nenhum aparece em dois blocos.
    fn each_chunk(
        &self,
        start: usize,
        size: usize,
        chunk: usize,
        mut read: impl FnMut(usize, &mut [u8]) -> PyResult<()>,
        mut visit: impl FnMut(usize, &[u8]) -> PyResult<bool>,
    ) -> PyResult<()> {
        let plen = self.len();
        let chunk = chunk.max(plen);
        let mut buf = vec![0u8; chunk.min(size)];
        let mut off = 0;
        while size - off >= plen {
            let n = chunk.min(size - off);
            read(start + off, &mut buf[..n])?;
            if visit(start + off, &buf[..n])? {
                break;
            }
            off += n - (plen - 1);
        }
        Ok(())
    }

    /// Primeiro endereco que casa em [start, start+size).
    pub fn find_chunked(
        &self,
        start: usize,
        size: usize,
        chunk: usize,
        read: impl FnMut(usize, &mut [u8]) -> PyResult<()>,
    ) -> PyResult<Option<usize>> {
        let mut hit = None;
        self.each_chunk(start, size, chunk, read, |addr, buf| {
            hit = self.find(buf, addr).map(|off| addr + off);
            Ok(hit.is_some())
        })?;
        Ok(hit)
    }

    /// Todos os enderecos que casam em [start, start+size). Mais de `max` e erro:
    /// um padrao generico demais encheria a memoria.
    pub fn find_all_chunked(
        &self,
        start: usize,
        size: usize,
        chunk: usize,
        max: usize,
        read: impl FnMut(usize, &mut [u8]) -> PyResult<()>,
    ) -> PyResult<Vec<usize>> {
        let mut out = Vec::new();
        self.each_chunk(start, size, chunk, read, |addr, buf| {
            out.extend(self.find_all(buf, addr).into_iter().map(|off| addr + off));
            if out.len() > max {
                return Err(err_msg("too many matches: use a more specific pattern"));
            }
            Ok(false)
        })?;
        Ok(out)
    }

    /// Todos os offsets que casam (`base` como em `find`).
    pub fn find_all(&self, hay: &[u8], base: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let plen = self.bytes.len();
        if hay.len() < plen {
            return out;
        }
        let last_start = hay.len() - plen;
        let mut search_from = self.anchor_idx;

        while let Some(hit) = memchr::memchr(self.anchor_val, &hay[search_from..]) {
            let anchor_pos = search_from + hit;
            if anchor_pos >= self.anchor_idx {
                let start = anchor_pos - self.anchor_idx;
                if start > last_start {
                    break;
                }
                if self.matches_at(hay, start, base) {
                    out.push(start);
                }
            }
            search_from = anchor_pos + 1;
            if search_from > last_start + self.anchor_idx {
                break;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_simple_pattern() {
        let hay = [0x00, 0x48, 0x8B, 0x05, 0xDE, 0xAD, 0x90];
        let p = Pattern::parse("48 8B 05 ?? ??").unwrap();
        assert_eq!(p.find(&hay, 0), Some(1));
    }

    #[test]
    fn returns_none_when_absent() {
        let hay = [0x11, 0x22, 0x33];
        let p = Pattern::parse("48 8B").unwrap();
        assert_eq!(p.find(&hay, 0), None);
    }

    #[test]
    fn chunked_finds_match_across_boundary() {
        let hay: Vec<u8> = (0..50).collect();
        let p = Pattern::parse("10 11 ?? 13").unwrap(); // offset 16
        for chunk in 1..=60 {
            for base in [0usize, 1000] {
                let got = p.find_chunked(base, hay.len(), chunk, |a, b| {
                    b.copy_from_slice(&hay[a - base..][..b.len()]);
                    Ok(())
                });
                assert_eq!(got.unwrap(), Some(base + 16), "chunk {chunk}");
            }
        }
    }

    #[test]
    fn find_all_chunked_has_no_gaps_or_duplicates() {
        let hay = b"abaXababaYaba";
        let p = Pattern::parse("61 62 61").unwrap(); // "aba", com sobreposicao
        let want = p.find_all(hay, 0);
        assert_eq!(want, vec![0, 4, 6, 10]);
        for chunk in 1..=20 {
            let read = |a: usize, b: &mut [u8]| {
                b.copy_from_slice(&hay[a..][..b.len()]);
                Ok(())
            };
            assert_eq!(p.find_all_chunked(0, hay.len(), chunk, 9, read).unwrap(), want);
            assert!(p.find_all_chunked(0, hay.len(), chunk, 3, read).is_err());
        }
    }

    #[test]
    fn chunked_absent_and_tiny_range() {
        let p = Pattern::parse("FF FE FD").unwrap();
        for size in 0..20 {
            let got = p.find_chunked(0, size, 5, |_, b| {
                b.fill(0);
                Ok(())
            });
            assert_eq!(got.unwrap(), None);
        }
    }

    #[test]
    fn finds_all_matches() {
        let hay = [0xAA, 0xBB, 0x00, 0xAA, 0xBB];
        let p = Pattern::parse("AA BB").unwrap();
        assert_eq!(p.find_all(&hay, 0), vec![0, 3]);
    }

    #[test]
    fn aligned_matches() {
        let hay = [0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA];
        let p = Pattern::parse("AA").unwrap().aligned(4).unwrap();
        assert_eq!(p.find_all(&hay, 0), vec![0, 4]);
        assert_eq!(p.find_all(&hay, 1), vec![3]); // hay[0] no endereco 1
        assert_eq!(p.find(&hay, 2), Some(2));
        for chunk in 1..=8 {
            let read = |a: usize, b: &mut [u8]| {
                b.copy_from_slice(&hay[a - 1..][..b.len()]);
                Ok(())
            };
            assert_eq!(p.find_all_chunked(1, hay.len(), chunk, 9, read).unwrap(), vec![4]);
        }
        assert!(Pattern::parse("AA").unwrap().aligned(3).is_err());
        assert!(Pattern::parse("AA").unwrap().aligned(0).is_err());
        assert_eq!(Pattern::exact(vec![1, 2]).find(&[0, 1, 2], 0), Some(1));
    }
}

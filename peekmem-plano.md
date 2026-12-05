# peekmem — plano e referência do projeto

> **Nome oficial:** `peekmem` (alias de uso: `pk`) — livre no PyPI e no
> crates.io (verificado em 2026-12-02).
>
> Port parcial e modernizado do [pyMeow](https://github.com/qb-0/pyMeow)
> (Nim → Rust), focado no módulo de memória, exposto ao Python via PyO3.
>
> **Contexto de uso:** as técnicas aqui (ler/escrever memória de processo, AOB
> scan) são systems programming de uso geral — debuggers, trainers de
> single-player, engenharia reversa, estudo. Em multiplayer online viola ToS e
> dá ban. O projeto é tratado como ferramenta de aprendizado/RE.

---

## 1. Escopo

**Portar** (onde está o valor): o módulo de memória.

**Não portar:** o desenho com Raylib. O overlay é próprio, com Direct2D (seção 5.4).

---

## 2. Decisões já fechadas (não reabrir)

### Nomenclatura (revista pelo usuário na 0.8.0, 2026-12-02)

Idioma: **API e mensagens de erro em inglês**; comentários do código Rust em
português. Regra da 0.8.0: nomes por extenso, que se entendem ao bater o olho.

| Decisão | Escolhido | Descartado |
|---|---|---|
| Tipo no nome | `read_int32`, `read_uint8`, `read_float32` (como no numpy) | `read_i32` (abreviado), `read_int`/`read_float` (sem tamanho), aliases duplos |
| Verbos | `read_` / `write_` | `peek_`/`poke_` (menos óbvio p/ quem não conhece) |
| Pattern scan | `scan` / `scan_all`, lugar como parâmetro | 6 métodos `aob_scan*` |
| Vários tipos | `read_array(addr, "int32", n)`, `read_many(addrs, "float32")` | um método por tipo |
| Entrada | `alvo.mouse.click`, `alvo.keyboard.press`; `pk.mouse`/`pk.keyboard` sem alvo | tudo solto em `Input` com prefixo `mouse_`/`key_` |
| Abrir | `pk.Process("x.exe")` ou `pk.Process(pid)` | `from_name`, `open_process` |
| Compostos | `read_vector3`, `read_matrix4` | `read_vec3`, `read_mat4` |

Racional: o tamanho continua no nome (ler com o tamanho errado não dá erro, só um
número sem sentido), mas sem abreviação; `read`/`write` é imediato pra qualquer dev.
Os nomes antigos funcionaram com `DeprecationWarning` na 0.8.0 e saíram na 0.9.0.

### Arquitetura

Camadas, de baixo pra cima. A parte de memória só conversa com o SO por `raw.rs`; overlay
e entrada usam o crate `windows` direto.

| Arquivo | Responsabilidade |
|---|---|
| `src/raw.rs` | FFI do Windows: `open`, `read`, `write`, `pid_by_name`, `module_range`, `read_batch`, `regions` |
| `src/process.rs` | `#[pyclass] Process` + métodos tipados (wrappers finos sobre `read_pod`/`write_pod`) |
| `src/scan.rs` | AOB/pattern scan com SIMD (`Pattern::parse`, `find`, `find_all`) |
| `src/overlay.rs` | `#[pyclass] Overlay` (seção 5.4) |
| `src/input.rs` | `#[pyclass] Input`, `Mouse`, `Keyboard`, `pk.mouse`/`pk.keyboard`, `list_windows` (seções 5.5 e 5.7) |
| `src/window.rs` | encontrar janelas e DPI, usado por `overlay.rs` e `input.rs` |
| `src/error.rs` | exceção `peekmem.MemoryAccessError`, helpers `err_at`/`err_partial`/`err_msg`, `deprecated` |
| `src/lib.rs` | `#[pymodule]`, funções de nível de módulo |
| `peekmem.pyi` | type stubs → autocomplete e type-check no editor |
| `tests/` | teste funcional ponta a ponta contra processo vivo |

APIs usadas por plataforma:

| | API |
|---|---|
| Windows | `OpenProcess`, `ReadProcessMemory`, `WriteProcessMemory`, `VirtualQueryEx`, ToolHelp32 (`windows-sys`) |

---

## 3. API implementada

Lista completa no `CHEATSHEET.md`. Resumo da 0.9.0:

```python
import peekmem as pk

proc = pk.Process("game.exe")            # ou pk.Process(1234)
pk.pid_by_name("game.exe")               # -> int | None

base = proc.module_base("client.dll")    # com cache
proc.clear_module_cache()

# numeros: int8 uint8 int16 uint16 int32 uint32 int64 uint64 float32 float64
proc.read_int32(addr); proc.write_int32(addr, value)
proc.read_bool(addr); proc.read_pointer(addr); proc.read_pointer32(addr)
proc.read_bytes(addr, size); proc.write_bytes(addr, b"...")
proc.read_array(addr, "float32", n)          # n seguidos, 1 syscall
proc.read_many([a1, a2], "float32")          # um de cada endereco
proc.read_many([a1, a2], "bytes", size)      # -> list[bytes]
proc.write_many([(addr, b"..."), ...])       # nao atomico
proc.read_vector3(addr); proc.write_vector3(addr, (x, y, z)); proc.read_matrix4(addr)
proc.read_string(addr, max_len=64, encoding="utf-8")   # ou "utf-16"
proc.write_string(addr, "texto", nul=True, encoding="utf-8")
proc.follow(base, [0x18, 0x40, 0x8]); proc.follow32(base, [..])

# entidades (0.9.0)
S = pk.Struct({"hp": (0x10, "int32"), "name": (0x30, "string", 32), "next": (0, "pointer")})
proc.read_struct(addr, S)                    # -> dict, com "_address"
proc.read_structs([a1, a2], S, errors="skip")  # None no que falhar
proc.read_struct_array(addr, S, count, stride)
proc.walk(first, S, "next", limit=10000, end=None, errors="raise"|"stop")
proc.write_struct(addr, S, hp=100)

# scan: modulo, faixa ou memoria toda (com prot)
proc.scan(pattern, "client.dll"); proc.scan(pattern, start=a, size=n); proc.scan(pattern, prot="rw-")
proc.scan_all(...)                           # -> list[int], ate 1 milhao

proc.modules(); proc.regions(); pk.list_processes()
proc.is_alive / proc.is_64bit / proc.path
proc.protect(addr, size, "rwx"); proc.alloc(size, "rw-"); proc.free(addr)
pk.world_to_screen(matrix4, pos, w, h, "column"|"row")  # -> (x, y) | None

# overlay
for _ in ov.frames(): ov.rect(...)           # ou begin() / end()

# teclado e mouse
jogo = pk.Input("Titulo")
jogo.keyboard.press("f1"); jogo.mouse.click(10, 20)
pk.keyboard.wait("f8"); pk.mouse.position
```

Semântica do `follow`: segue todos os offsets **menos o último**, que é
somado ao endereço final. Levanta erro se encontrar ponteiro nulo no caminho.

Erros **nunca** são silenciosos: toda falha vira `peekmem.MemoryAccessError` com
endereço em hex e causa.

---

## 4. Decisões de performance já no código

| Decisão | Por quê |
|---|---|
| `read_pod<T>` genérico com buffer na stack | zero alocação no heap por leitura |
| `PyBytes::new_with` | escreve direto no buffer do objeto Python, sem cópia intermediária |
| `read_vec3`/`read_mat4` numa leitura | 1 syscall em vez de 3 ou 16 (**medido 2,92x**) |
| AOB scan lê a região inteira de uma vez | 1 syscall em vez de N |
| AOB scan com âncora via `memchr` (SIMD) | pula a maior parte do buffer sem comparar |
| AOB scan dentro de `py.detach` | libera o GIL durante trabalho CPU-bound |
| Cache de `module_base` (`Mutex<HashMap>`) | evita reenumerar módulos a cada chamada |
| `lto = "fat"`, `codegen-units = 1` | otimização entre crates no release |
| `extension-module` como feature opcional | permite `cargo test --no-default-features` sem erro de linker |

---

## 5. Roadmap (em ordem de impacto)

### 5.1 Compilar e testar no Windows — FEITO (2026-12-02)
Compilou sem alteração no FFI e passou 23/23 em `tests/run_test.py`
(rustc 1.99.1 MSVC, Python 3.12.10).

### 5.2 Batch de leitura — FEITO (2026-12-02)
`read_batch(addresses, size) -> list[bytes]` e `read_batch_f32(addresses) ->
list[float]`. Resultado na ordem pedida; se qualquer endereço falhar, levanta
`MemoryError` com o endereço exato.

- **Windows:** ordena e agrupa endereços com buraco de até 4095 bytes
  (`MAX_GAP`), em grupos de até 64 KB (`MAX_SPAN`). `MAX_GAP` tem que ficar
  abaixo de uma página: assim o grupo nunca toca uma página que ninguém pediu.

Medido no Windows (`read_batch_f32` contra loop de `read_f32`):

| Endereços | Ganho |
|---|---|
| 100 seguidos | 23x |
| 100 a cada 64 B | 19x |
| 100 a cada 512 B | 13x |
| 38 a cada 2 KB | 4,0x |
| 13 a cada 6 KB (não agrupa) | 1,5x |
| 1 só | 0,7x (use `read_f32`) |

### 5.3 Enumeração de regiões — FEITO (2026-12-02)
`regions() -> list[(inicio, tamanho, "rwx")]` (só as legíveis, sem guard pages)
e `aob_scan_module(modulo, padrao) -> int | None`.

- `VirtualQueryEx` em loop.
- O scan junta regiões coladas e lê em blocos de 4 MB com sobreposição, então
  um match na fronteira não se perde e a memória usada é limitada.

### 5.4 Overlay — FEITO, 0.2.0 (2026-12-02)
`pk.Overlay(titulo_ou_pid, foreground_only=True, partial=False)`, só Windows, na mesma biblioteca. **Sem raylib**: Direct2D +
DirectComposition (`src/overlay.rs`), com o crate `windows` só no Windows. A
janela fica fora da barra de tarefas e do Alt+Tab, não recebe foco e o clique
atravessa.

API: `begin`, `end`, `size`, `rect`, `line`, `circle`, `text` (com `font`),
`load_image` e `image` (decodificadas pelo WIC; imagens não são descarregadas). Se a GPU
cair, é recriada sozinha; se não voltar em 5 s, vira erro.

Testes: `tests/overlay_test.py` (47 casos, confere pixels na tela) e
`cargo test --no-default-features -- --ignored` (recuperação da GPU, com a queda
simulada). Os dois precisam de desktop; o `overlay_test.py` roda na CI.

Medido no primeiro protótipo, contra raylib 6.2 via `pyray` (100 retângulos, linhas e textos por
quadro, 144 fps com vsync, 2 execuções de 10 s cada; GTX 1650 + UHD Graphics):

| | peekmem | raylib |
|---|---|---|
| CPU por quadro | 1,9–2,6 ms | 7,0–7,8 ms |
| Memória privada | 20 MB | 74 MB |
| Início | 56–63 ms | 185–215 ms |
| Tamanho instalado | 0,29 MB | 5,7 MB |

Limite: não aparece sobre tela cheia exclusiva.

### 5.5 Teclado e mouse — FEITO (2026-12-02), na 0.6.0
`pk.Input(alvo, metodo)` em `src/input.rs`; tabela de métodos no README.

- `attach`: o estado trocado por `SetKeyboardState` só vale **enquanto** as threads
  estão anexadas. Por isso remarca todas as teclas seguradas e fica 20 ms anexado a
  cada mensagem. Alvo que demore mais pode não ver.
- `post`: modificador e tecla saem colados. O `WM_CHAR` gerado pelo alvo segue o estado
  de teclado dele; para maiúsculas use `write`.
- `press` segura 60 ms: com apertar e soltar juntos, alguns jogos ignoram a repetição.
- Um combo segura a trava do `Input`; tecla sozinha não a segura durante o `hold`.
- Nada fica apertado: `with`, `release_all`, descarte do objeto e `atexit`. Não cobre o
  processo morto de fora.
- Com alvo, `send`/`scan`/`cursor` conferem o primeiro plano (teclas) ou a janela sob o
  cursor (cliques) antes de apertar. Soltar nunca é recusado.
- `mode="keys"` desconta o Caps Lock ligado.
- Coordenadas: pixels reais da área cliente; para alvo sem suporte a DPI são convertidas
  para a escala dele (não testado).
- `message` usa `SendMessageTimeout` de 1 s e não gera `WM_CHAR` a partir de teclas.
- Clique por mensagem não funciona em quem lê o cursor real (o Tk, por exemplo).
- `keybd_event`/`mouse_event` ficaram de fora: são o mesmo caminho do `SendInput`.
- Fora de escopo: driver de kernel, toque/caneta, UI Automation, colar pela área de
  transferência.

Teste: `tests/input_test.py` (precisa de desktop; move o cursor e toma o foco).
Sem teste: jogo real, DPI diferente de 100%, vários monitores, botões trocados, alvo
como administrador.

### 5.6 Versão 0.7.0 — FEITO (2026-12-02)
- Sem `u8`/`i8` em array e batch: `read_bytes` e `read_batch(..., 1)` já cobrem.
- `is_alive` usa `GetExitCodeProcess`: quem sai com o código 259 parece vivo. Esperar no
  handle evitaria isso, mas exigiria pedir `SYNCHRONIZE` ao abrir.
- `protect` em guard page desfaz a troca e levanta erro: a guarda não cabe no texto "rwx".
- `read_ptr_chain32` soma em 32 bits, então offset negativo é `0xFFFFFFF0`.
- `Input.hold` só solta o que ele mesmo apertou. `sequence`/`repeat` conferem todos os
  passos antes do primeiro e, no erro, soltam o que deixaram apertado. A trava é por passo:
  outra thread com o mesmo `Input` pode entrar entre eles.
- `wait_key` e `stop` só contam um apertar novo, e pegam toque rápido pelo bit baixo do
  `GetAsyncKeyState`. `stop` é conferido entre repetições, não no meio de um passo.

### 5.7 Nomes revistos, 0.8.0 (2026-12-02)

Pedido do usuário: nomes intuitivos, sem abreviar, sem perder velocidade. Decisões na
seção 2 (Nomenclatura). Detalhes:
- Tudo em Rust, sem camada Python: `Mouse` e `Keyboard` guardam o mesmo `Arc<Shared>`
  do `Input` (sem ciclo de referência). Medido: leitura de `int32` em ~0,5 µs, igual à 0.7.0.
- Nomes antigos chamam o mesmo código depois de `PyErr::warn(DeprecationWarning)`. O aviso
  aponta para a linha de quem chamou, então aparece quando a chamada está no `__main__`.
- `pk.MemoryError` vem por `__getattr__` do módulo (PEP 562), para avisar também.
- `read_string(max=...)` ainda é aceito, mas fica fora da assinatura que o `help()` mostra.
- `mouse.position` é relativo à área cliente do alvo (`pk.mouse.position`, da tela), igual às
  coordenadas de `click`. `mouse.is_pressed`/`wait` e `keyboard.is_pressed`/`wait` leem o
  dispositivo real, com ou sem alvo.
- Passos de `sequence`/`repeat`: `("mouse.click", 10, 20)` ou uma função sem parâmetros. Os
  nomes antigos de passo (`"click"`) avisam e são traduzidos; `("drag", x1, y1, x2, y2)`
  vira `drag((x1, y1), (x2, y2))`. O `method` da sequência não entra nas funções.
- `ov.frames()` devolve o próprio overlay a cada volta; o quadro em que se sai com `break`
  não é desenhado. `begin`/`end` continuam, sem aviso.
- `read_many`/`read_array` sempre devolvem lista (com `uint8` também, não `bytes`).

### 5.8 Entidades: `pk.Struct`, 0.9.0 (2026-12-02)

Pedido do usuário: ler uma lista de entidades (vida, porcentagem, nome...) de forma rápida,
num formato que sirva para vários jogos. Estudado no pxg-bot (PXG, 32 bits): lá as criaturas
ficam num `unordered_map` do GCC, que é percorrido como lista ligada (nó +0 próximo, +8 a
criatura), e os nomes são `std::string` do GCC. Outros jogos usam vetor seguido ou lista de
ponteiros. Decidido com o usuário:
- O mapa é `pk.Struct({nome: (offset, tipo[, tamanho])})`, conferido na criação. O resultado
  é um `dict` com `"_address"` (o usuário escolheu dict).
- Quatro formas de achar as entidades: `read_struct`, `read_structs` (lista de ponteiros,
  `errors="skip"`), `read_struct_array` (vetor) e `walk` (lista ligada, no Rust).
- Texto: `"string"` dentro do objeto (tamanho obrigatório), `"pointer_string"` (`char*`),
  `"gcc_string"` (ponteiro, tamanho) e `"msvc_string"` (16 bytes, tamanho, capacidade; curto
  quando capacidade < 16/bytes por caractere). Com ponteiro, segue o alvo (4 ou 8 bytes):
  `is_64bit` agora fica em cache (`OnceLock`).
- `write_struct` entra na primeira versão (decisão do usuário): confere tudo antes, junta
  campos colados numa escrita. Texto com ponteiro não é escrito (ValueError).
- Fica para depois: campo que é ponteiro para outra `Struct` (entidade dentro de entidade).
- Cada objeto: uma leitura do menor offset ao fim do último campo. `walk` para no 0, ao voltar
  ao primeiro (anel) ou ao próprio nó, em `end` ou em `limit` (padrão 10000).
- Na mesma versão saíram os nomes antigos da 0.7.0 (decisão do usuário).
- Toda alocação com tamanho vindo do usuário ou da memória usa `zeroed` (erro em vez de abortar).
- Medido no próprio processo (7 campos): `read_struct` 1,2 µs, igual a `read_bytes` +
  `struct.unpack` e 3x mais rápido que um read por campo; 200 entidades: `read_structs`
  120 µs contra 254 µs do loop em Python, `walk` 203 µs contra 267 µs. Num processo
  externo cada syscall custa mais, então juntar leituras ganha mais.

### 5.9 Overlay mais fácil, 0.10.0 (2026-12-04)

Pedido do usuário: rever o overlay com a mesma regra da 0.8.0 (nomes amigáveis, uso fácil).
O `for _ in ov.frames()` incomodava. Decidido com o usuário:
- **`while ov.frame():`** no lugar de `frames()`, que saiu (com a classe `Frames`). `frame()`
  mostra o quadro anterior e começa o próximo; `begin`/`end` ficam como jeito manual e
  zeram o estado do `frame()`. O quadro em que se sai com `break` não é mostrado.
- **Alvo igual ao do `Process`:** `Target` (em `window.rs`, vale também para o `Input`)
  aceita o nome do `.exe` e qualquer objeto com `.pid` (`pk.Process`, `subprocess.Popen`).
  Texto terminado em `.exe` é primeiro procurado como processo; com vários processos do mesmo
  nome, vale a maior janela entre todos (launcher + jogo). Se nenhum processo tiver o nome,
  procura como título. O `Overlay` ganhou `hwnd=`, e `partial` passou a ser só por nome, como
  no `Input`.
- **Cores:** `0xRRGGBBAA`, nome do CSS (`"green"` é 0x008000; o verde forte é `"lime"`),
  `"#RRGGBB"`, `"#RRGGBBAA"`, `(r, g, b)` e `(r, g, b, a)`. Sem cor, branco. `True` é
  recusado (é `int` no Python).
- **Imagem pelo caminho:** `image("seta.png", ...)` decodifica na primeira vez e guarda por
  caminho. `load_image` virou opcional e devolve `pk.Image` (`path`, `width`, `height`), que
  serve em qualquer overlay porque leva o caminho, não um índice.
- **Sem abreviar:** `w, h` viraram `width, height` (`rect` e `image`); `rect` ficou (termo de
  todas as bibliotecas de desenho).
- **`text(..., align="center"|"right")`:** mede com o DirectWrite e desloca o `x`.
- **`text(..., outline=True)`:** o texto repetido 1 px nas 8 direções, em preto (ou na cor
  dada), por baixo do texto.
- **`ov.world_to_screen(matrix, pos)`:** a função solta com o `ov.size`.

### 5.10 Ponteiro que segue o alvo, 0.11.0 (2026-12-04)

O teste novo de 32 bits (`tests/struct32_test.py`, job `struct32` na CI: o `target_proc.py`
num Python x86, lido pelo peekmem de 64 bits) mostrou a armadilha: `"pointer"` no `Struct`
lia 8 bytes num alvo de 32 bits (o ponteiro com o campo vizinho colado em cima), enquanto os
textos com ponteiro já seguiam o alvo. Decidido com o usuário: **`"pointer"` segue o alvo**
em todo lugar: `read_pointer`, `follow` (num alvo de 32 bits é o `follow32`, com a soma dando
a volta em 4 GB), `read_array`/`read_many` com `"pointer"` e o `"pointer"` do `Struct`
(leitura e `write_struct`, que recusa valor acima de 32 bits com `OverflowError`).
`"pointer32"`, `read_pointer32` e `follow32` continuam e forçam 4 bytes. Não entrou um
`"pointer64"` (forçar 8 bytes num alvo de 32 bits quase nunca é o que se quer).
O `target_proc.py` agora monta o layout pelo tamanho do ponteiro e informa os offsets.

### 5.11 Pedidos do bot, 0.12.0 (2026-12-05)

O bot (cliente de jogo de 32 bits) ainda tinha um arquivo com `ctypes`. Feito um item por vez,
com a assinatura aprovada pelo usuário antes do seguinte; nada que existia mudou de comportamento.

- **`Input.capture(region=None)`** (`src/capture.rs`): `PrintWindow(PW_CLIENTONLY |
  PW_RENDERFULLCONTENT)` num DIB section de 32 bits, de cima para baixo, guardado no `Input` e
  refeito só quando o tamanho muda. Devolve `(largura, altura, bytearray)` BGRA, que o
  `numpy.frombuffer` aceita sem cópia; `None` se minimizada; pixels reais, como o mouse e o
  `Overlay.size`. Com o DIB section não precisa de `GetDIBits`: 26 ms a 1920×1038 (o bot fazia
  43 ms). Janela da GPU (VS Code, Chrome) não sai preta. 1000 capturas sem crescer o GDI.
- **`Input.client_size`, `is_minimized`, `exists`** (`exists` nunca dá erro).
- **`Process.write_array`**: o par do `read_array`; confere tudo antes (`OverflowError`).
- **`align=` no `scan`/`scan_all`** (padrão 1) e **`scan_value(value, type, ...)`**: o
  alinhamento é conferido no `Pattern`, então os desalinhados não contam para o teto de
  resultados. No `scan_value`, `align` padrão = tamanho do tipo.
- **`regions(detail=True)`** com o tipo (`"private"`, `"image"`, `"mapped"`) e **`kind=`** nas
  buscas pela memória toda, como o `prot`.
- **`Struct(..., oversize="cut" | "empty")`** para `gcc_string` e `msvc_string`, e
  **`Process.read_gcc_string`**, que sempre devolve `""` com tamanho acima do máximo. Ponteiro
  inválido com tamanho dentro do máximo continua `MemoryAccessError`.

---

## 6. Validação funcional (2026-12-02, Linux)

> Histórico: o suporte a Linux foi removido na 0.5.0; a última versão com ele é a 0.3.0.

Build real com maturin + teste ponta a ponta contra processo vivo:
**23/23 passaram** (`tests/run_test.py`). A escrita foi confirmada **do lado do
alvo** — o processo-alvo reporta num arquivo o que ele mesmo vê no próprio
float, não é só releitura pelo peekmem.

### Dois bugs encontrados e corrigidos pelo teste

1. **`module_base` no Linux nunca achava nada.** O parser de `/proc/<pid>/maps`
   usava `let path = line.split_whitespace().nth(5)?;` dentro do loop. Linhas de
   mapeamento anônimo têm só 5 campos, então o `?` retornava da **função
   inteira** na primeira delas, abortando a busca antes de chegar no módulo.
   Corrigido com `let Some(..) else { continue }`.

2. **Mensagem enganosa em transferência parcial.** Quando a syscall move menos
   bytes que o pedido sem setar `errno`, a mensagem saía como
   `"Success (os error 0)"`. Agora existe `err_partial`, que reporta
   `"partial at 0x...: 2174976 of 67108864 bytes"` — e esse número é acionável,
   dá pra usar pra dimensionar o scan.

### Números medidos (release, Linux)

| Operação | Throughput |
|---|---|
| `read_f32` | ~2,55 M ops/s (0,39 µs/op) |
| `read_vec3` | ~2,42 M ops/s |
| `read_bytes(9)` | ~2,46 M ops/s |
| `read_ptr_chain` (3 saltos) | ~1,26 M ops/s |
| `aob_scan` | ~1,33 GB/s (inclui a syscall de leitura) |

`read_vec3` medido **2,92x mais rápido** que 3x `read_f32` — confirma que
agrupar leitura numa syscall é o ganho principal, e é por isso que o batch de
leitura (5.2) é a prioridade.

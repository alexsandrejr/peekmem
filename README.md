# peekmem

Leitura e escrita de memória de processo externo para Python, escrita em Rust.
Port parcial e modernizado do [pyMeow](https://github.com/qb-0/pyMeow) (Nim),
focado no módulo de memória, com um overlay próprio em Direct2D. Só Windows.

> Uso previsto: engenharia reversa, debugging, trainers de single-player e
> estudo de sistemas. Em jogos multiplayer online isso viola ToS e dá ban.

```python
import peekmem as pk

proc = pk.Process.from_name("game.exe")
base = proc.module_base("client.dll")

hp = proc.read_f32(base + 0x10)
proc.write_f32(base + 0x10, 100.0)

pos = proc.read_vec3(base + 0x20)          # 1 syscall para os 3 floats
hps = proc.read_batch_f32([base + 0x10, base + 0x90])  # agrupa syscalls
addr = proc.read_ptr_chain(base, [0x18, 0x40, 0x8])

hit = proc.aob_scan("48 8B 05 ?? ?? ?? ??", base, 0x100000)
hit = proc.aob_scan_module("client.dll", "48 8B 05 ?? ?? ?? ??")  # modulo inteiro
hit = proc.aob_scan_regions("88 77 66 55", "rw-")                 # processo inteiro, so dados
hits = proc.aob_scan_regions_all("88 77 66 55", "rw-")            # todos os matches

proc.write_batch([(base + 0x10, b"\x01\x02"), (base + 0x40, b"\xff")])
proc.write_string(base + 0x80, "novo nome")

pk.list_processes()    # [(pid, nome), ...]
proc.list_modules()    # [(nome, base, tamanho), ...]
```

## Overlay

Desenha por cima de outra janela com Direct2D, sem dependências extras. Não
aparece na barra de tarefas nem no Alt+Tab, não recebe foco, e o clique atravessa.

```python
ov = pk.Overlay("Nome da janela")        # ou pk.Overlay(proc.pid)
icon = ov.load_image("icone.png")        # carregue uma vez, fora do laço

while ov.begin():                        # False quando o alvo fecha
    ov.rect(100, 100, 50, 80, 0xFF0000FF, thickness=2)   # cores em 0xRRGGBBAA
    ov.circle(125, 90, 8, 0xFF0000FF, fill=True)
    ov.line(0, 0, 200, 200, 0x00FF00FF)
    ov.text(100, 185, "HP 100", size=14, font="Consolas")
    ov.image(icon, 160, 100, 32, 32, opacity=0.8)
    ov.end()                             # envia o quadro e espera o vsync
```

`ov.text_size(texto, size, font)` devolve `(largura, altura)`, útil para centralizar.

Só aparece com o alvo em primeiro plano; use `foreground_only=False` para mudar.
Com `partial=True` basta um pedaço do título, desde que só uma janela o tenha.
Não aparece sobre tela cheia exclusiva.

Exemplo completo, com leitura de memória e um alvo incluso:
`python examples/overlay_demo.py`.

## Decisões de performance

| Decisão | Por quê |
|---|---|
| `read_pod<T>` genérico com buffer na stack | zero alocação no heap por leitura |
| `PyBytes::new_with` | escreve direto no buffer do objeto Python, sem cópia intermediária |
| `read_vec3` / `read_mat4` em uma leitura | 1 syscall em vez de 3 ou 16 |
| AOB scan: lê a região inteira de uma vez | 1 syscall em vez de N |
| AOB scan: âncora via `memchr` (SIMD) | pula a maior parte do buffer sem comparar |
| AOB scan dentro de `py.detach` | libera o GIL durante trabalho CPU-bound |
| Cache de `module_base` | evita reenumerar módulos a cada chamada |
| `lto = "fat"`, `codegen-units = 1` | otimização entre crates no release |

Erros nunca são silenciosos: toda leitura/escrita parcial ou inválida levanta
`peekmem.MemoryError` com o endereço em hex e o erro do SO.

> Retomando o projeto? Leia **`COMECE-AQUI.md`** primeiro.

## Estrutura

```
peekmem/
├── Cargo.toml          # crate cdylib + perfil release agressivo
├── pyproject.toml      # build via maturin
├── peekmem.pyi         # type stubs (autocomplete no PyCharm)
├── README.md
├── COMECE-AQUI.md      # estado atual e como continuar
├── peekmem-plano.md    # plano, decisões e roadmap detalhado
├── examples/           # overlay sobre um mini jogo, de ponta a ponta
├── tests/              # teste funcional ponta a ponta (68 casos)
└── src/
    ├── lib.rs          # #[pymodule], funções de nível de módulo
    ├── raw.rs          # FFI do Windows (windows-sys)
    ├── process.rs      # #[pyclass] Process + métodos tipados
    ├── scan.rs         # AOB / pattern scan com SIMD
    └── error.rs        # exceção peekmem.MemoryError
```

## Instalação

```bash
pip install peekmem
```

Wheel pronta para Windows x64 (Python 3.8+). Em Windows de outra arquitetura,
compile do fonte com Rust 1.83+:
`pip install git+https://github.com/alexsandrejr/peekmem`.

## Build

```bash
pip install maturin
maturin develop            # compila e instala no venv atual
maturin develop --release   # com otimizações (use esse para medir perf)
cargo test --no-default-features  # testes do parser/scan de padrão
```

Para publicar:

```bash
maturin build --release     # gera a wheel em target/wheels/
```

## Plataforma

Só Windows, desde a 0.4.0. A 0.3.0 é a última versão com suporte a Linux
(`pip install "peekmem<0.4"`).

API usada: `OpenProcess`, `ReadProcessMemory`, `WriteProcessMemory`,
`VirtualQueryEx`, ToolHelp32.

## Status

**68/68 testes funcionais passando** contra um processo vivo (`tests/`), com Python
3.8, 3.12, 3.13 e 3.14.

Pendências no roadmap (`peekmem-plano.md`):

- [x] validação funcional ponta a ponta
- [x] batch de leitura (agrupa endereços próximos)
- [x] enumeração de regiões para scan em módulo inteiro
- [x] overlay em Direct2D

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

proc.read_array_i32(base + 0x100, 50)      # 50 numeros seguidos, 1 syscall
proc.read_wstring(base + 0x200)            # texto UTF-16
proc.read_ptr_chain32(base, [0x18, 0x8])   # alvo de 32 bits (proc.is_64bit)

old = proc.protect(base, 16, "rwx")        # muda a protecao e devolve a anterior
mem = proc.alloc(4096); proc.free(mem)

# posicao 3D -> pixel do overlay (None = atras da camera)
pk.world_to_screen(proc.read_mat4(base + 0x300), pos, *ov.size)

proc.is_alive, proc.path
pk.list_processes()    # [(pid, nome), ...]
proc.list_modules()    # [(nome, base, tamanho), ...]
```

Todas as funções, com parâmetros e retornos:
[`cheatsheet.txt`](https://github.com/alexsandrejr/peekmem/blob/main/cheatsheet.txt).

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

## Teclado e mouse

Cada janela aceita um tipo de entrada, então o método é sua escolha, por padrão no
`Input` ou em cada chamada:

| Método | Como entrega | Segundo plano | Quando usar |
|---|---|---|---|
| `post` (padrão com alvo) | `PostMessage` na fila da janela | sim | primeira tentativa; não mexe no seu teclado e mouse |
| `message` | `SendMessage`, espera a janela processar | sim | controles comuns; não gera caractere a partir da tecla |
| `attach` | `post` + estado do teclado da thread do alvo | sim | janela que lê Ctrl/Shift por `GetKeyState` |
| `send` (padrão sem alvo) | `SendInput` | não | entrada do Windows inteiro, como teclado e mouse reais |
| `scan` | `SendInput` só com scan code | não | DirectInput e Raw Input |
| `cursor` | `SetCursorPos` para mover, o resto como `send` | não | janela que ignora o movimento do `send` |

```python
inp = pk.Input("Nome da janela")         # ou pk.Input(pid), pk.Input(hwnd=...)

inp.press("f1")
inp.press("ctrl+shift+a", hold=0.06)
inp.press("w", method="scan")            # so esta chamada por outro metodo
inp.write("Olá, 世界")                    # tambem mode="keys", "replace", "settext"
inp.key_down("right"); inp.key_up("right")

inp.click(400, 300)                      # pixels da area cliente da janela
inp.click(400, 300, "right", count=2)
inp.drag(100, 100, 400, 300, duration=0.3)
inp.scroll(-3, 400, 300)
inp.move_rel(50, 0)                      # mouse real, relativo (camera)

with pk.Input("Nome da janela") as inp:  # no fim solta o que ficou apertado
    inp.key_down("shift"); inp.click(10, 10)

with inp.hold("shift"):                  # segura durante o bloco
    inp.click(10, 10)
inp.press("ctrl+a", gap=0.03)            # pausa entre as teclas do combo
inp.drag_path([(0, 0), (50, 80), (200, 90)])
inp.sequence(["f1", 0.5, "ctrl+a", ("click", 10, 20)])
inp.repeat("f1", interval=0.2, stop="f8")

pk.wait_key("f8")                        # espera a tecla real
pk.key_pressed("f2")                     # le o teclado real
pk.list_windows()                        # (hwnd, pid, classe, titulo)
pk.list_windows(inp.hwnd)                # controles dentro da janela
```

- **Teclas:** nomes (`up`, `numpad7`, `numpad_up`, `f24`...), um caractere, scan code
  (`"sc:e048"`) ou código virtual (`0x41`). `up` e `numpad_up` diferem no bit de
  tecla estendida.
- **Destino:** por padrão vai ao controle certo dentro da janela (o que está sob o ponto
  ou com foco). `child=False` manda sempre à janela em si.
- **Trava de segurança:** com alvo, `send`/`scan`/`cursor` recusam a tecla se ele não
  estiver em primeiro plano, e o clique se outra janela estiver por cima. Use
  `inp.activate()`. Sem alvo (`pk.Input()`), vai para quem tiver o foco.
- **Foco:** `inp.fake_focus()` avisa a janela que ela tem o foco, sem mudá-lo.
- **Threads:** use um `Input` só; combos, cliques e arrastos saem inteiros.
- **Qual funciona?** `python examples/input_probe.py "Título"` testa um por um.
- **Limites:** não há driver. O Windows marca a entrada do `SendInput` como injetada, e
  uma janela pode recusá-la. Alvo rodando como administrador exige o script também como
  administrador (o `SendInput` bloqueado não devolve erro).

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
├── cheatsheet.txt      # todas as funções
├── README.md
├── COMECE-AQUI.md      # estado atual e como continuar
├── peekmem-plano.md    # plano, decisões e roadmap detalhado
├── examples/           # overlay sobre um mini jogo, de ponta a ponta
├── tests/              # testes ponta a ponta de memória, overlay e entrada
└── src/
    ├── lib.rs          # #[pymodule], funções de nível de módulo
    ├── raw.rs          # FFI do Windows (windows-sys)
    ├── process.rs      # #[pyclass] Process + métodos tipados
    ├── scan.rs         # AOB / pattern scan com SIMD
    ├── overlay.rs      # overlay em Direct2D
    ├── input.rs        # teclado e mouse
    ├── window.rs       # encontrar janelas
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

Só Windows, desde a 0.5.0. A 0.3.0 é a última versão com suporte a Linux
(`pip install "peekmem<0.5"`).

API usada: `OpenProcess`, `ReadProcessMemory`, `WriteProcessMemory`,
`VirtualQueryEx`, ToolHelp32.

## Status

**127/127 testes funcionais passando** contra um processo vivo (`tests/`); a CI roda em Python
3.8, 3.12, 3.13 e 3.14.

Pendências no roadmap (`peekmem-plano.md`):

- [x] validação funcional ponta a ponta
- [x] batch de leitura (agrupa endereços próximos)
- [x] enumeração de regiões para scan em módulo inteiro
- [x] overlay em Direct2D
- [x] teclado e mouse

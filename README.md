# peekmem

Leitura e escrita de memória de processo externo para Python, escrita em Rust.
Port parcial e modernizado do [pyMeow](https://github.com/qb-0/pyMeow) (Nim),
focado no módulo de memória, com um overlay próprio em Direct2D. Só Windows.

**[Todas as funções, com exemplos](https://github.com/alexsandrejr/peekmem/blob/main/CHEATSHEET.md)**

> Uso previsto: engenharia reversa, debugging, trainers de single-player e
> estudo de sistemas. Em jogos multiplayer online isso viola ToS e dá ban.

```python
import peekmem as pk

proc = pk.Process("game.exe")              # ou pk.Process(pid)
base = proc.module_base("client.dll")

hp = proc.read_float32(base + 0x10)
proc.write_float32(base + 0x10, 100.0)

pos = proc.read_vector3(base + 0x20)       # 1 syscall para os 3 floats
hps = proc.read_many([base + 0x10, base + 0x90], "float32")  # agrupa syscalls
addr = proc.follow(base, [0x18, 0x40, 0x8])  # cadeia de ponteiros

hit = proc.scan("48 8B 05 ?? ?? ?? ??", "client.dll")              # modulo inteiro
hit = proc.scan("48 8B 05 ?? ?? ?? ??", start=base, size=0x100000) # um trecho
hits = proc.scan_all("88 77 66 55", prot="rw-")                     # processo inteiro, so dados

proc.write_many([(base + 0x10, b""), (base + 0x40, b"ÿ")])
proc.write_string(base + 0x80, "novo nome")

proc.read_array(base + 0x100, "int32", 50)       # 50 numeros seguidos, 1 syscall
proc.read_string(base + 0x200, encoding="utf-16")  # texto UTF-16
proc.follow32(base, [0x18, 0x8])                # alvo de 32 bits (proc.is_64bit)

old = proc.protect(base, 16, "rwx")        # muda a protecao e devolve a anterior
mem = proc.alloc(4096); proc.free(mem)

# entidade inteira (varios campos de tipos diferentes) numa leitura so
Mob = pk.Struct({"next": (0x0, "pointer"), "hp": (0x10, "int32"), "name": (0x30, "string", 32)})
mob = proc.read_struct(endereco, Mob)          # {"next": ..., "hp": 35, "name": "...", "_address": ...}
mobs = proc.walk(primeiro, Mob, "next")         # lista ligada; ou read_structs / read_struct_array
proc.write_struct(endereco, Mob, hp=100)        # so os campos dados

# posicao 3D -> pixel, com a matriz da camera
pk.world_to_screen(proc.read_matrix4(base + 0x300), pos, *ov.size)

proc.is_alive, proc.path
pk.list_processes()    # [(pid, nome), ...]
proc.modules()         # [(nome, base, tamanho), ...]
```

## Overlay

Desenha por cima de outra janela com Direct2D, sem dependências extras. Não
aparece na barra de tarefas nem no Alt+Tab, não recebe foco, e o clique atravessa.

```python
ov = pk.Overlay("game.exe")              # ou o título, o PID, ou pk.Overlay(proc)

while ov.frame():                        # para quando o alvo fecha
    ov.rect(100, 100, 50, 80, "red", thickness=2)
    ov.circle(125, 90, 8, (255, 0, 0), fill=True)
    ov.line(0, 0, 200, 200, "#00FF00")
    ov.text(125, 185, "HP 100", align="center", outline=True)
    ov.image("icone.png", 160, 100, 32, 32, opacity=0.8)  # carrega na primeira vez
```

Cores: nome (`"red"`), `"#RRGGBB"`, `(r, g, b)`, `(r, g, b, a)` ou `0xRRGGBBAA`; sem cor, branco.
`ov.world_to_screen(matriz, pos)` leva uma posição 3D do jogo para o overlay.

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
jogo = pk.Input("Nome da janela")        # ou pk.Input(pid), pk.Input(hwnd=...)

jogo.keyboard.press("f1")
jogo.keyboard.press("ctrl+shift+a", hold_time=0.06)
jogo.keyboard.press("w", method="scan")   # so esta chamada por outro metodo
jogo.keyboard.write("Olá, 世界")           # tambem mode="keys", "replace", "settext"
jogo.keyboard.down("right"); jogo.keyboard.up("right")

jogo.mouse.click(400, 300)               # pixels da area cliente da janela
jogo.mouse.click(400, 300, "right", count=2)
jogo.mouse.drag((100, 100), (400, 300), duration=0.3)
jogo.mouse.scroll(-3, 400, 300)
jogo.mouse.move_by(50, 0)                # mouse real, relativo (camera)

with pk.Input("Nome da janela") as jogo: # no fim solta o que ficou apertado
    jogo.keyboard.down("shift"); jogo.mouse.click(10, 10)

with jogo.keyboard.hold("shift"):        # segura durante o bloco
    jogo.mouse.click(10, 10)
jogo.keyboard.press("ctrl+a", gap=0.03)  # pausa entre as teclas do combo
jogo.mouse.drag_path([(0, 0), (50, 80), (200, 90)])
jogo.sequence(["f1", 0.5, "ctrl+a", ("mouse.click", 10, 20)])
jogo.repeat("f1", interval=0.2, stop="f8")

# sem janela: o Windows inteiro, e o teclado e o mouse de verdade
pk.keyboard.wait("f8")                   # espera a tecla real
pk.keyboard.is_pressed("f2")             # le o teclado real
pk.mouse.position                        # (x, y) do cursor na tela
pk.list_windows()                        # (hwnd, pid, classe, titulo)
pk.list_windows(jogo.hwnd)               # controles dentro da janela
```

- **Teclas:** nomes (`up`, `numpad7`, `numpad_up`, `f24`...), um caractere, scan code
  (`"sc:e048"`) ou código virtual (`0x41`). `up` e `numpad_up` diferem no bit de
  tecla estendida.
- **Destino:** por padrão vai ao controle certo dentro da janela (o que está sob o ponto
  ou com foco). `child=False` manda sempre à janela em si.
- **Trava de segurança:** com alvo, `send`/`scan`/`cursor` recusam a tecla se ele não
  estiver em primeiro plano, e o clique se outra janela estiver por cima. Use
  `jogo.focus()`. `pk.mouse` e `pk.keyboard` vão para quem tiver o foco.
- **Foco:** `jogo.fake_focus()` avisa a janela que ela tem o foco, sem mudá-lo.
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
| `read_vector3` / `read_matrix4` em uma leitura | 1 syscall em vez de 3 ou 16 |
| `read_struct`: do primeiro ao último campo numa leitura | 1 syscall por entidade; os campos são separados em Rust, sem o GIL |
| `read_structs` / `walk` no Rust | junta leituras vizinhas e evita uma ida e volta ao Python por objeto |
| AOB scan: lê a região inteira de uma vez | 1 syscall em vez de N |
| AOB scan: âncora via `memchr` (SIMD) | pula a maior parte do buffer sem comparar |
| AOB scan dentro de `py.detach` | libera o GIL durante trabalho CPU-bound |
| Cache de `module_base` | evita reenumerar módulos a cada chamada |
| `lto = "fat"`, `codegen-units = 1` | otimização entre crates no release |

Erros nunca são silenciosos: toda leitura/escrita parcial ou inválida levanta
`peekmem.MemoryAccessError` com o endereço em hex e o erro do SO.

> Retomando o projeto? Leia **`COMECE-AQUI.md`** primeiro.

## Estrutura

```
peekmem/
├── Cargo.toml          # crate cdylib + perfil release agressivo
├── pyproject.toml      # build via maturin
├── peekmem.pyi         # type stubs (autocomplete no PyCharm)
├── CHEATSHEET.md       # todas as funções
├── README.md
├── COMECE-AQUI.md      # estado atual e como continuar
├── peekmem-plano.md    # plano, decisões e roadmap detalhado
├── examples/           # overlay sobre um mini jogo, de ponta a ponta
├── tests/              # testes ponta a ponta de memória, overlay e entrada
└── src/
    ├── lib.rs          # #[pymodule], funções de nível de módulo
    ├── raw.rs          # FFI do Windows (windows-sys)
    ├── process.rs      # #[pyclass] Process + métodos tipados
    ├── structs.rs      # pk.Struct: entidade inteira numa leitura
    ├── scan.rs         # AOB / pattern scan com SIMD
    ├── overlay.rs      # overlay em Direct2D
    ├── input.rs        # teclado e mouse
    ├── window.rs       # encontrar janelas
    └── error.rs        # exceção peekmem.MemoryAccessError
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

**201/201 testes funcionais de memória passando** contra um processo vivo (`tests/`); a CI roda em Python
3.8, 3.12, 3.13 e 3.14.

Pendências no roadmap (`peekmem-plano.md`):

- [x] validação funcional ponta a ponta
- [x] batch de leitura (agrupa endereços próximos)
- [x] enumeração de regiões para scan em módulo inteiro
- [x] overlay em Direct2D
- [x] teclado e mouse

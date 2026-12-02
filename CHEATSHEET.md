# peekmem 0.7.0: todas as funções

| Seção | Para quê |
|---|---|
| [Comece por aqui](#comece-por-aqui) | Um exemplo de cada parte |
| [Funções gerais](#funções-gerais) · `pk.` | Processos, janelas, teclas reais, posição 3D na tela |
| [Memória](#memória) · `proc.` | [Números](#números) · [Texto](#texto) · [Vários de uma vez](#vários-de-uma-vez) · [Ponteiros](#ponteiros) · [Módulos](#módulos-e-regiões) · [Proteção](#proteção-e-memória-nova) · [Procurar bytes](#procurar-um-padrão-de-bytes) |
| [Overlay](#overlay) · `ov.` | Desenhar por cima de uma janela |
| [Teclado e mouse](#teclado-e-mouse) · `inp.` | [Qual método usar](#qual-método-usar) · [Teclado](#teclado) · [Mouse](#mouse) · [Sequências](#sequências-e-repetição) |
| [Nomes das teclas](#nomes-das-teclas) | O que escrever em `key` |
| [Erros](#erros) | O que cada função pode levantar |

**Como ler:** em `rect(x, y, w, h, color, thickness=1.0)`, os parâmetros com `=` são opcionais
e têm esse valor se você omitir. Tempos são em segundos, posições na tela em pixels, e `hwnd` é o
número que o Windows dá a cada janela.

## Comece por aqui

```python
import peekmem as pk

# Memória
proc = pk.Process.from_name("game.exe")
base = proc.module_base("game.exe")
vida = proc.read_f32(base + 0x10)
proc.write_f32(base + 0x10, 100.0)

# Overlay
ov = pk.Overlay("Título da janela")
while ov.begin():
    ov.text(10, 10, "Vida: 100")
    ov.end()

# Teclado e mouse
inp = pk.Input("Título da janela")
inp.press("f1")
inp.click(400, 300)
```

## Funções gerais

| Função | O que faz | Devolve |
|---|---|---|
| `pk.list_processes()` | Programas abertos | `[(pid, nome), ...]` |
| `pk.pid_by_name(name)` | PID de um programa pelo nome | `int`, ou `None` se não estiver aberto |
| `pk.open_process(name)` | Abre um programa pelo nome | `Process` |
| `pk.list_windows(parent=None)` | Janelas visíveis; com `parent` (um `hwnd`), os controles dentro dela | `[(hwnd, pid, classe, título), ...]` |
| `pk.key_pressed(key)` | A tecla real está apertada agora? Aceita combos e botões do mouse | `bool` |
| `pk.wait_key(key, timeout=None)` | Espera você apertar a tecla de verdade | `False` se o tempo acabar |
| `pk.mouse_pos()` | Onde está o cursor na tela | `(x, y)` |
| `pk.__version__` | Versão instalada | `"0.7.0"` |

```python
pk.wait_key("f8")          # o script só continua depois do F8
```

Em `wait_key`, se a tecla já estava apertada, precisa soltar antes.

### Posição 3D na tela

```python
pk.world_to_screen(matrix, pos, width, height, layout="column")
```

Transforma uma posição 3D do jogo em `(x, y)` na tela, para desenhar no overlay. Devolve `None` se
o ponto estiver atrás da câmera.

```python
m = proc.read_mat4(endereco_da_matriz)
ponto = pk.world_to_screen(m, (10.0, 5.0, 2.0), *ov.size)
```

> [!TIP]
> Se os pontos saírem no lugar errado, experimente `layout="row"`. Depende de como o jogo guarda a
> matriz.

## Memória

### Abrir

| Função | O que faz |
|---|---|
| `pk.Process.from_name(name)` | Abre pelo nome: `pk.Process.from_name("game.exe")` |
| `pk.Process(pid)` | Abre pelo PID: `pk.Process(1234)` |
| `proc.pid` | PID do processo aberto |
| `proc.is_alive` | `True` enquanto o programa está aberto |
| `proc.is_64bit` | `False` se for de 32 bits: use `read_ptr32` e `read_ptr_chain32` |
| `proc.path` | Caminho completo do .exe |

### Números

```python
valor = proc.read_i32(endereco)
proc.write_i32(endereco, valor)
```

| Ler | Escrever | Tamanho | O que é |
|---|---|---|---|
| `read_i8(address)` | `write_i8(address, v)` | 1 byte | -128 a 127 |
| `read_u8(address)` | `write_u8(address, v)` | 1 byte | 0 a 255 |
| `read_i16(address)` | `write_i16(address, v)` | 2 bytes | -32.768 a 32.767 |
| `read_u16(address)` | `write_u16(address, v)` | 2 bytes | 0 a 65.535 |
| `read_i32(address)` | `write_i32(address, v)` | 4 bytes | inteiro (`int` em C) |
| `read_u32(address)` | `write_u32(address, v)` | 4 bytes | inteiro sem negativo |
| `read_i64(address)` | `write_i64(address, v)` | 8 bytes | inteiro |
| `read_u64(address)` | `write_u64(address, v)` | 8 bytes | inteiro sem negativo |
| `read_f32(address)` | `write_f32(address, v)` | 4 bytes | decimal (`float` em C) |
| `read_f64(address)` | `write_f64(address, v)` | 8 bytes | decimal (`double` em C) |
| `read_bool(address)` | `write_bool(address, v)` | 1 byte | `True` ou `False` |
| `read_ptr(address)` | use `write_u64` | 8 bytes | endereço, programa de 64 bits |
| `read_ptr32(address)` | use `write_u32` | 4 bytes | endereço, programa de 32 bits |

### Texto

| Função | O que faz |
|---|---|
| `read_string(address, max=64)` | Lê `max` bytes e devolve o texto até o primeiro byte zero (UTF-8) |
| `write_string(address, text, nul=True)` | Escreve em UTF-8; com `nul=True`, põe um zero no fim |
| `read_wstring(address, max=64)` | O mesmo em UTF-16; `max` conta caracteres (um emoji conta como 2) |
| `write_wstring(address, text, nul=True)` | Escreve em UTF-16 |

> [!TIP]
> Se `read_string` devolver só a primeira letra, use `read_wstring`: o texto está em UTF-16, comum em
> programas Windows.

Ao escrever, confira antes se o texto cabe no espaço do programa.

### Posição e matriz

| Função | O que faz |
|---|---|
| `read_vec3(address)` | Lê 3 decimais f32 seguidos, como uma posição: `(x, y, z)` |
| `write_vec3(address, v)` | Escreve os 3: `proc.write_vec3(endereco, (1.0, 2.0, 3.0))` |
| `read_mat4(address)` | Lê 16 decimais f32 seguidos, como a matriz da câmera: `list` |

### Bytes crus

| Função | O que faz |
|---|---|
| `read_bytes(address, size)` | Lê `size` bytes |
| `write_bytes(address, data)` | Escreve: `proc.write_bytes(endereco, b"\x90\x90")` |

### Vários de uma vez

Mais rápido que ler um por um. **array** lê `count` valores seguidos a partir de um endereço;
**batch** lê um valor de cada endereço. Os dois devolvem uma lista.

| Seguidos | Espalhados | Tipo |
|---|---|---|
| `read_array_i16(address, count)` | `read_batch_i16(addresses)` | 2 bytes |
| `read_array_u16(address, count)` | `read_batch_u16(addresses)` | 2 bytes, sem negativo |
| `read_array_i32(address, count)` | `read_batch_i32(addresses)` | 4 bytes |
| `read_array_u32(address, count)` | `read_batch_u32(addresses)` | 4 bytes, sem negativo |
| `read_array_i64(address, count)` | `read_batch_i64(addresses)` | 8 bytes |
| `read_array_u64(address, count)` | `read_batch_u64(addresses)` | 8 bytes, sem negativo |
| `read_array_f32(address, count)` | `read_batch_f32(addresses)` | decimal (`float`) |
| `read_array_f64(address, count)` | `read_batch_f64(addresses)` | decimal (`double`) |

| Função | O que faz |
|---|---|
| `read_batch(addresses, size)` | Lê `size` bytes de cada endereço: `[bytes, bytes, ...]` |
| `write_batch(items)` | Escreve vários pares `(endereço, bytes)` |

```python
proc.read_array_i32(base + 0x100, 50)             # 50 números seguidos
proc.read_batch_f32([base + 0x10, base + 0x90])   # um de cada lugar
proc.write_batch([(base + 0x10, b"\x01"), (base + 0x40, b"\xff")])
```

> [!WARNING]
> Em `write_batch`, se um item falhar, os anteriores já foram escritos.

### Ponteiros

| Função | O que faz |
|---|---|
| `read_ptr_chain(base, offsets)` | Segue uma cadeia de ponteiros e devolve o endereço final |
| `read_ptr_chain32(base, offsets)` | O mesmo para programas de 32 bits |

```python
proc.read_ptr_chain(base, [0x18, 0x40, 0x8])
# a = read_ptr(base + 0x18)
# a = read_ptr(a + 0x40)
# devolve a + 0x8            (o último só é somado)
```

### Módulos e regiões

Módulos são o .exe e as .dll.

| Função | O que faz | Devolve |
|---|---|---|
| `module_base(name)` | Onde o módulo começa; o resultado fica em cache | `int` |
| `clear_module_cache()` | Esquece o cache, se uma DLL foi recarregada | |
| `list_modules()` | Módulos carregados | `[(nome, início, tamanho), ...]` |
| `regions()` | Partes da memória que dá para ler | `[(início, tamanho, proteção), ...]` |

### Proteção e memória nova

Proteção: `r` = ler, `w` = escrever, `x` = executar. Valores: `"r--"` `"rw-"` `"r-x"` `"rwx"` `"--x"`
`"---"` (sem acesso).

| Função | O que faz |
|---|---|
| `protect(address, size, prot)` | Muda a proteção e devolve a anterior; vale para páginas inteiras (4 KB) |
| `alloc(size, prot="rw-")` | Cria memória nova no programa e devolve o endereço |
| `free(address)` | Libera a memória criada com `alloc`; não use em outros endereços |

```python
antes = proc.protect(endereco, 16, "rwx")
proc.write_bytes(endereco, b"\x90\x90")
proc.protect(endereco, 16, antes)
```

### Procurar um padrão de bytes

`pattern` é um texto em hexadecimal, e `??` vale qualquer byte: `"48 8B 05 ?? ?? ?? ??"`

| Onde procurar | Só o primeiro | Todos |
|---|---|---|
| Um trecho, todo legível | `aob_scan(pattern, start, size)` | `aob_scan_all(pattern, start, size)` |
| Um módulo | `aob_scan_module(module, pattern)` | `aob_scan_module_all(module, pattern)` |
| Toda a memória legível | `aob_scan_regions(pattern, prot=None)` | `aob_scan_regions_all(pattern, prot=None)` |

"Só o primeiro" devolve o endereço ou `None`. "Todos" devolve uma lista, vazia se não achar.
`prot` limita a busca: `"rw-"` (dados), `"r-x"` (código), `"r--"` ou `"rwx"`.

```python
proc.aob_scan_module("client.dll", "48 8B 05 ?? ?? ?? ??")
proc.aob_scan_regions_all("88 77 66 55", "rw-")
```

> [!NOTE]
> Nos `_all` de módulo e de toda a memória, mais de 1.000.000 de resultados é erro.

## Overlay

```python
pk.Overlay(target, foreground_only=True, partial=False)
```

| Parâmetro | O que é |
|---|---|
| `target` | Título da janela (`"Meu Jogo"`) ou PID (`1234`) |
| `foreground_only` | `True`: só aparece com a janela em primeiro plano |
| `partial` | `True`: basta um pedaço do título, se só uma janela o tiver |

Use o overlay só na thread que o criou.

### Cada quadro

| Função | O que faz |
|---|---|
| `begin()` | Começa um quadro; devolve `False` quando a janela fechou |
| `end()` | Mostra o quadro e espera o monitor (vsync) |
| `ov.size` | `(largura, altura)` da área da janela |

### Desenhar

Entre `begin()` e `end()`. O ponto `(0, 0)` é o canto de cima, à esquerda, da área da janela.

```python
rect(x, y, w, h, color, thickness=1.0, fill=False)
line(x1, y1, x2, y2, color, thickness=1.0)
circle(x, y, radius, color, thickness=1.0, fill=False)
text(x, y, text, size=14.0, color=0xFFFFFFFF, font="Segoe UI")
image(id, x, y, w=None, h=None, opacity=1.0)

load_image(path)                                # devolve o id usado em image
text_size(text, size=14.0, font="Segoe UI")     # devolve (largura, altura)
```

| Função | O que faz |
|---|---|
| `rect` | Retângulo; `(x, y)` é o canto de cima, à esquerda |
| `line` | Linha de `(x1, y1)` a `(x2, y2)` |
| `circle` | Círculo; `(x, y)` é o centro |
| `text` | Texto |
| `image` | Imagem; sem `w` e `h`, no tamanho original; `opacity` de 0.0 a 1.0 |
| `load_image` | Carrega PNG, JPEG, BMP...; faça uma vez, fora do laço |
| `text_size` | Espaço que o texto ocupa, útil para centralizar |

`thickness` é a espessura da linha, e `fill=True` preenche.

**Cores** são `0xRRGGBBAA` (vermelho, verde, azul, opacidade):

| Cor | Valor | Cor | Valor |
|---|---|---|---|
| Vermelho | `0xFF0000FF` | Branco | `0xFFFFFFFF` |
| Verde | `0x00FF00FF` | Preto | `0x000000FF` |
| Azul | `0x0000FFFF` | Vermelho meio transparente | `0xFF000080` |

## Teclado e mouse

```python
pk.Input(target=None, method=None, *, hwnd=None, partial=False, child=True)
```

| Parâmetro | O que é |
|---|---|
| `target` | Título da janela ou PID |
| `method` | Como enviar ([tabela abaixo](#qual-método-usar)) |
| `hwnd` | A janela direto pelo número, no lugar de `target` |
| `partial` | `True`: basta um pedaço do título, se só uma janela o tiver |
| `child` | `True`: envia ao controle certo dentro da janela; `False`: à janela em si |

Sem `target` e sem `hwnd`, age no Windows inteiro, em quem tiver o foco. `hwnd`, `partial` e `child`
só pelo nome: `pk.Input(hwnd=1234)`.

Com `with`, solta no fim tudo o que ficou apertado:

```python
with pk.Input("Título") as inp:
    inp.key_down("shift")
    inp.click(10, 10)
```

### Qual método usar

| Método | Segundo plano? | Quando usar |
|---|:---:|---|
| `"post"` | sim | Comece por este (padrão com janela alvo) |
| `"message"` | sim | Controles comuns; espera a janela processar |
| `"attach"` | sim | Janela que ignora Ctrl e Shift no `post` |
| `"send"` | não | Como teclado e mouse reais (padrão sem alvo) |
| `"scan"` | não | Jogos (DirectInput e Raw Input) |
| `"cursor"` | não | Quando o movimento do mouse no `send` não funciona |

"Não" quer dizer que a janela precisa estar em primeiro plano: chame `inp.activate()` antes.
O método pode mudar em uma chamada só: `inp.press("w", method="scan")`.

> [!TIP]
> Não sabe qual funciona? `python examples/input_probe.py "Título" f1` testa um por um.

### Janela

| Função | O que faz |
|---|---|
| `inp.hwnd` | Número da janela alvo, ou `None` |
| `inp.is_foreground` | `True` se o alvo está em primeiro plano; precisa de alvo |
| `activate(timeout=1.0)` | Traz a janela para o primeiro plano; dá erro se o Windows não deixar |
| `fake_focus()` | Avisa a janela que ela tem o foco, sem mudar o foco de verdade |

### Teclado

| Função | O que faz |
|---|---|
| `press(key, hold=0.06, method=None, gap=0.0)` | Aperta e solta uma tecla ou combo |
| `key_down(key, method=None)` | Aperta e deixa apertada |
| `key_up(key, method=None)` | Solta |
| `hold(key, method=None)` | Segura durante o bloco `with` e solta no fim, mesmo se der erro |
| `write(text, interval=0.0, mode="char", method=None)` | Digita um texto; `interval` é a pausa entre os caracteres |

```python
inp.press("f1")
inp.press("ctrl+shift+a")

with inp.hold("shift"):
    inp.click(100, 50)
```

Em `press`, `hold` é quanto tempo a tecla fica apertada e `gap` é a pausa entre as teclas do combo.

> [!TIP]
> Se a janela ignorar o Ctrl ou o Shift de um combo, experimente `gap=0.03`.

<details>
<summary>Os modos de <code>write</code></summary>

| `mode` | O que faz |
|---|---|
| `"char"` | Envia o caractere pronto; aceita acentos e emoji |
| `"keys"` | Aperta as teclas do layout do teclado |
| `"replace"` | Insere em um campo de texto comum do Windows |
| `"settext"` | Troca todo o texto do campo |

</details>

### Mouse

`x` e `y` contam a partir do canto de cima, à esquerda, da área da janela (da tela, se não houver
alvo). `button` é `"left"`, `"right"`, `"middle"`, `"x1"` ou `"x2"` (botões laterais).

```python
click(x=None, y=None, button="left", count=1, hold=0.06, interval=0.06, method=None)
mouse_down(x=None, y=None, button="left", method=None)
mouse_up(x=None, y=None, button="left", method=None)
move_to(x, y, duration=0.0, method=None)
move_rel(dx, dy, duration=0.0)
drag(x1, y1, x2, y2, button="left", duration=0.2, hold=0.06, method=None)
drag_path(points, button="left", duration=0.2, hold=0.06, method=None)
scroll(amount, x=None, y=None, horizontal=False, method=None)
```

| Função | O que faz |
|---|---|
| `click` | Clica; `count=2` clica duas vezes, com a pausa `interval`. Sem `x` e `y`, na última posição |
| `mouse_down` | Aperta o botão e deixa apertado |
| `mouse_up` | Solta o botão |
| `move_to` | Move até `(x, y)`; com `duration`, vai aos poucos |
| `move_rel` | Move o mouse real a partir de onde está (câmera de jogo); com `duration`, vai aos poucos |
| `drag` | Segura, arrasta até `(x2, y2)` e solta; `hold` é a espera antes e depois de mover |
| `drag_path` | Arrasta por vários pontos sem soltar; `duration` é o tempo do caminho todo |
| `scroll` | Roda: `3` sobe, `-3` desce. Com `horizontal=True`, positivo vai para a direita |

```python
inp.click(400, 300)
inp.click(400, 300, "right")
inp.drag(100, 100, 400, 300, duration=0.3)
inp.drag_path([(0, 0), (50, 80), (200, 90)], duration=0.5)
```

> [!NOTE]
> Em `move_rel`, a distância pode mudar se a aceleração do mouse do Windows estiver ligada.

### Sequências e repetição

```python
sequence(steps, method=None)
repeat(step, times=None, interval=0.1, stop=None, method=None)     # devolve quantas vezes repetiu
```

| Função | O que faz |
|---|---|
| `sequence` | Faz os passos em ordem; se um falhar, solta o que a sequência apertou |
| `repeat` | Repete um passo ou uma lista de passos; dê `times`, `stop` ou os dois |

| Um passo pode ser | O que faz |
|---|---|
| `"ctrl+a"` | Aperta a tecla ou combo |
| `0.5` | Pausa, em segundos |
| `("click", 10, 20)` | Chama um método deste `Input` com esses parâmetros |

Métodos aceitos: `press` `key_down` `key_up` `write` `click` `mouse_down` `mouse_up` `move_to`
`move_rel` `drag` `drag_path` `scroll`.

```python
inp.sequence(["f1", 0.5, "ctrl+a", ("click", 10, 20)])
inp.repeat("f1", times=10, interval=0.2)
inp.repeat(["f1", 0.5, "f2"], stop="f8")          # até você apertar F8
```

> [!IMPORTANT]
> `stop` é uma tecla real, conferida entre uma repetição e outra. Use uma que os passos não apertem.
> Um número solto é sempre pausa: para um código de tecla, escreva `("press", 0x41)`.

### Soltar tudo

| Função | O que faz |
|---|---|
| `release_all()` | Solta todas as teclas e botões que este `Input` apertou |

## Nomes das teclas

Combos com `+`: `"ctrl+c"`, `"ctrl+shift+a"`, `"alt+f4"`

| Grupo | Nomes |
|---|---|
| Letras e números | `a` `b` `1` `2` e outros caracteres do teclado |
| Função | `f1` a `f24` |
| Ctrl | `ctrl` `control` `lctrl` `rctrl` |
| Shift | `shift` `lshift` `rshift` |
| Alt | `alt` `lalt` `ralt` `altgr` |
| Windows | `win` `lwin` `rwin` `apps` |
| Comuns | `enter` `return` `esc` `escape` `space` `tab` `backspace` |
| Setas | `up` `down` `left` `right` |
| Navegação | `home` `end` `pageup` `pagedown` `insert` `delete` `del` |
| Travas e outras | `capslock` `numlock` `scrolllock` `printscreen` `pause` |
| Numérico | `numpad0` a `numpad9` `numpad_add` `numpad_subtract` `numpad_multiply` `numpad_divide` `numpad_decimal` `numpad_enter` |
| Numérico, NumLock desligado | `numpad_up` `numpad_down` `numpad_left` `numpad_right` `numpad_home` `numpad_end` `numpad_pageup` `numpad_pagedown` `numpad_insert` `numpad_delete` `numpad_clear` |
| Mídia | `volume_mute` `volume_down` `volume_up` `media_play` `media_next` `media_prev` `media_stop` |
| Navegador | `browser_back` `browser_forward` |
| Avançado | código virtual `0x41`, scan code `"sc:1e"` ou `"sc:e048"` |
| Botões do mouse, só em `key_pressed` e `wait_key` | `mouse_left` `mouse_right` `mouse_middle` `mouse_x1` `mouse_x2` |

## Erros

| Erro | Quando |
|---|---|
| `pk.MemoryError` | Processo, memória ou busca: endereço inválido, processo fechado, acesso negado... |
| `RuntimeError` | Overlay e `Input`: janela não encontrada, fechada, fora do primeiro plano... |
| `ValueError` | Overlay, `Input` e `world_to_screen`: valor inválido, como uma tecla que não existe |

`pk.MemoryError` não é o `MemoryError` do Python: use o nome com `pk.`

```python
try:
    vida = proc.read_f32(endereco)
except pk.MemoryError as e:
    print(e)
```

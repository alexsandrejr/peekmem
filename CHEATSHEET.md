# peekmem 0.12.0: todas as funções

| Seção | Para quê |
|---|---|
| [Comece por aqui](#comece-por-aqui) | Um exemplo de cada parte |
| [Funções gerais](#funções-gerais) · `pk.` | Processos, janelas, posição 3D na tela |
| [Memória](#memória) · `proc.` | [Números](#números) · [Texto](#texto) · [Vários de uma vez](#vários-de-uma-vez) · [Entidades](#entidades) · [Ponteiros](#ponteiros) · [Módulos](#módulos-e-regiões) · [Proteção](#proteção-e-memória-nova) · [Procurar bytes](#procurar-um-padrão-de-bytes) |
| [Overlay](#overlay) · `ov.` | Desenhar por cima de uma janela |
| [Teclado e mouse](#teclado-e-mouse) · `jogo.mouse` `jogo.keyboard` | [Qual método usar](#qual-método-usar) · [Mouse](#mouse) · [Teclado](#teclado) · [Sequências](#sequências-e-repetição) |
| [Nomes das teclas](#nomes-das-teclas) | O que escrever em `key` |
| [Erros](#erros) | O que cada função pode levantar |

**Como ler:** em `rect(x, y, w, h, color, thickness=1.0)`, os parâmetros com `=` são opcionais
e têm esse valor se você omitir. Tempos são em segundos, posições na tela em pixels, e `hwnd` é o
número que o Windows dá a cada janela.

## Comece por aqui

```python
import peekmem as pk

# Memória
proc = pk.Process("game.exe")
base = proc.module_base("game.exe")
vida = proc.read_float32(base + 0x10)
proc.write_float32(base + 0x10, 100.0)

# Overlay
ov = pk.Overlay("game.exe")
while ov.frame():
    ov.text(10, 10, "Vida: 100", outline=True)

# Teclado e mouse de uma janela
jogo = pk.Input("Título da janela")
jogo.keyboard.press("f1")
jogo.mouse.click(400, 300)

# Teclado e mouse do Windows inteiro
pk.keyboard.wait("f8")          # espera você apertar F8
pk.mouse.position               # (x, y) do cursor na tela
```

## Funções gerais

| Função | O que faz | Devolve |
|---|---|---|
| `pk.list_processes()` | Programas abertos | `[(pid, nome), ...]` |
| `pk.pid_by_name(name)` | PID de um programa pelo nome | `int`, ou `None` se não estiver aberto |
| `pk.list_windows(parent=None)` | Janelas visíveis; com `parent` (um `hwnd`), os controles dentro dela | `[(hwnd, pid, classe, título), ...]` |
| `pk.mouse` | O mouse do Windows inteiro ([Mouse](#mouse)) | |
| `pk.keyboard` | O teclado do Windows inteiro ([Teclado](#teclado)) | |
| `pk.__version__` | Versão instalada | `"0.12.0"` |

### Posição 3D na tela

```python
pk.world_to_screen(matrix, pos, width, height, layout="column")
```

Transforma uma posição 3D do jogo em `(x, y)` na tela, para desenhar no overlay. Devolve `None` se
o ponto estiver atrás da câmera.

```python
m = proc.read_matrix4(endereco_da_matriz)
ponto = pk.world_to_screen(m, (10.0, 5.0, 2.0), *ov.size)
```

> [!TIP]
> Se os pontos saírem no lugar errado, experimente `layout="row"`. Depende de como o jogo guarda a
> matriz.

## Memória

### Abrir

| Função | O que faz |
|---|---|
| `pk.Process(target)` | Abre pelo nome (`pk.Process("game.exe")`) ou pelo PID (`pk.Process(1234)`) |
| `proc.pid` | PID do processo aberto |
| `proc.is_alive` | `True` enquanto o programa está aberto |
| `proc.is_64bit` | `False` se for de 32 bits (os ponteiros já se ajustam sozinhos) |
| `proc.path` | Caminho completo do .exe |

### Números

```python
valor = proc.read_int32(endereco)
proc.write_int32(endereco, valor)
```

O nome diz o tipo e o tamanho, como no numpy: `int` aceita negativo, `uint` não, `float` tem vírgula,
e o número é o tamanho em bits (divida por 8 para ter os bytes).

| Ler | Escrever | Tamanho | No Cheat Engine | O que é |
|---|---|---|---|---|
| `read_int8(address)` | `write_int8(address, value)` | 1 byte | | -128 a 127 |
| `read_uint8(address)` | `write_uint8(address, value)` | 1 byte | Byte | 0 a 255 |
| `read_int16(address)` | `write_int16(address, value)` | 2 bytes | 2 Bytes | -32.768 a 32.767 |
| `read_uint16(address)` | `write_uint16(address, value)` | 2 bytes | | 0 a 65.535 |
| `read_int32(address)` | `write_int32(address, value)` | 4 bytes | 4 Bytes | inteiro (`int` em C) |
| `read_uint32(address)` | `write_uint32(address, value)` | 4 bytes | | inteiro sem negativo |
| `read_int64(address)` | `write_int64(address, value)` | 8 bytes | 8 Bytes | inteiro |
| `read_uint64(address)` | `write_uint64(address, value)` | 8 bytes | | inteiro sem negativo |
| `read_float32(address)` | `write_float32(address, value)` | 4 bytes | Float | com vírgula (`float` em C) |
| `read_float64(address)` | `write_float64(address, value)` | 8 bytes | Double | com vírgula (`double` em C) |
| `read_bool(address)` | `write_bool(address, value)` | 1 byte | | `True` ou `False` |
| `read_pointer(address)` | `write_uint64` / `write_uint32` | 8 ou 4 bytes | Pointer | endereço; segue o programa: 4 bytes se ele for de 32 bits |
| `read_pointer32(address)` | use `write_uint32` | 4 bytes | Pointer | endereço, sempre 4 bytes |

> [!TIP]
> O mesmo endereço lido com o tipo errado dá um número sem sentido, sem erro: os bytes `FF FF FF FF`
> são `-1` em `read_int32` e `4294967295` em `read_uint32`. Use o tipo que o Cheat Engine mostra.

### Texto

| Função | O que faz |
|---|---|
| `read_string(address, max_len=64, encoding="utf-8")` | Lê e devolve o texto até o primeiro zero |
| `write_string(address, text, nul=True, encoding="utf-8")` | Escreve; com `nul=True`, põe um zero no fim |
| `read_gcc_string(address, max_len=256, encoding="utf-8")` | Lê um `std::string` de jogo feito com GCC/MinGW; `""` se o tamanho passa de `max_len` |

`encoding` é `"utf-8"` ou `"utf-16"` (no `read_gcc_string`, também `"latin-1"`). `max_len` conta bytes em UTF-8 e caracteres em UTF-16 (um emoji
conta como 2).

> [!TIP]
> Se `read_string` devolver só a primeira letra, use `encoding="utf-16"`: o texto está em UTF-16,
> comum em programas Windows.

Ao escrever, confira antes se o texto cabe no espaço do programa.

### Posição e matriz

| Função | O que faz |
|---|---|
| `read_vector3(address)` | Lê 3 `float32` seguidos, como uma posição: `(x, y, z)` |
| `write_vector3(address, value)` | Escreve os 3: `proc.write_vector3(endereco, (1.0, 2.0, 3.0))` |
| `read_matrix4(address)` | Lê 16 `float32` seguidos, como a matriz da câmera: `list` |

### Bytes crus

| Função | O que faz |
|---|---|
| `read_bytes(address, size)` | Lê `size` bytes |
| `write_bytes(address, data)` | Escreve: `proc.write_bytes(endereco, b"\x90\x90")` |

### Vários de uma vez

Mais rápido que ler um por um. Os dois devolvem uma lista.

| Função | O que faz |
|---|---|
| `read_array(address, type, count)` | `count` valores seguidos a partir de um endereço |
| `write_array(address, type, values)` | Escreve os valores seguidos, numa escrita só |
| `read_many(addresses, type, size=None)` | Um valor de cada endereço da lista |
| `write_many(items)` | Escreve vários pares `(endereço, bytes)` |

`type` é o nome do tipo, como nas funções de números: `"int8"` `"uint8"` `"int16"` `"uint16"`
`"int32"` `"uint32"` `"int64"` `"uint64"` `"float32"` `"float64"` `"pointer"` `"pointer32"`.
`"pointer"` segue o programa (8 ou 4 bytes); `"pointer32"` é sempre 4. Em `read_many`, `type="bytes"` com `size` devolve `size` bytes de cada endereço.

```python
proc.read_array(base + 0x100, "int32", 50)               # 50 números seguidos
proc.write_array(base + 0x100, "int32", [-1, 200])        # dois números seguidos
proc.read_many([base + 0x10, base + 0x90], "float32")    # um de cada lugar
proc.read_many([base + 0x10, base + 0x90], "bytes", 16)  # 16 bytes de cada lugar
proc.write_many([(base + 0x10, b"\x01"), (base + 0x40, b"\xff")])
```

> [!WARNING]
> Em `write_many`, se um item falhar, os anteriores já foram escritos.

### Entidades

Uma entidade (monstro, jogador, item) tem vários campos de tipos diferentes. Descreva onde fica
cada um uma vez, com `pk.Struct`, e leia todos numa leitura só. Cada resultado é um dicionário
com os campos e `"_address"`, o endereço do objeto.

```python
Mob = pk.Struct({
    "next":  (0x00, "pointer"),         # (offset, tipo)
    "hp":    (0x10, "int32"),
    "pos":   (0x20, "vector3"),
    "name":  (0x30, "string", 32),      # (offset, tipo, tamanho)
    "title": (0x50, "msvc_string"),
})
mob = proc.read_struct(endereco, Mob)  # {"next": ..., "hp": 35, ..., "_address": endereco}
mob["hp"]
```

| Função | O que faz |
|---|---|
| `pk.Struct(fields, encoding="utf-8", oversize="cut")` | O mapa da entidade. `encoding`: `"utf-8"`, `"latin-1"` ou `"utf-16"`. `Mob.names` lista os campos |
| `read_struct(address, layout)` | Uma entidade |
| `read_structs(addresses, layout, errors="raise")` | Uma de cada endereço (lista de ponteiros). `errors="skip"`: a que falhar vira `None` |
| `read_struct_array(address, layout, count, stride)` | `count` seguidas na memória, uma a cada `stride` bytes |
| `walk(first, layout, next, limit=10000, end=None, errors="raise")` | Lista ligada: lê, segue o campo `next` e repete |
| `write_struct(address, layout, **values)` | Escreve só os campos dados |

Tipos de campo: os de [números](#números) (`"int32"`, `"float32"`...), `"bool"`, `"pointer"`,
`"pointer32"`, `"vector3"`, `("bytes", n)` e quatro de texto. `"pointer"` e os textos com ponteiro
seguem o programa: 4 bytes se ele for de 32 bits, 8 se for de 64.

| Tipo | Onde está o texto | Tamanho |
|---|---|---|
| `"string"` | Dentro do objeto (`char nome[32]`) | Obrigatório: espaço reservado |
| `"pointer_string"` | Num ponteiro (`char*`), até o zero | Opcional: máximo, padrão 256 |
| `"gcc_string"` | `std::string` de jogo feito com GCC/MinGW | Opcional: máximo, padrão 256 |
| `"msvc_string"` | `std::string` de jogo feito com Visual Studio | Opcional: máximo, padrão 256 |

Os tipos de texto com ponteiro se ajustam sozinhos a programas de 32 e 64 bits.

O `gcc_string` e o `msvc_string` guardam o tamanho do texto. Se ele passa do máximo, o padrão
(`oversize="cut"`) corta no máximo; com `oversize="empty"` o campo vem `""`. Use `"empty"` quando
o objeto pode já ter sido liberado: o tamanho vira lixo, e o texto cortado seria lixo também.

```python
# lista de ponteiros: o jogo guarda o endereço de cada mob
mobs = proc.read_structs(proc.read_array(lista, "pointer", 50), Mob, errors="skip")

# vetor: os mobs estão seguidos, 0x200 bytes cada
mobs = proc.read_struct_array(primeiro, Mob, 50, 0x200)

# lista ligada: cada mob aponta para o próximo
mobs = proc.walk(primeiro, Mob, "next")
vivos = [m["name"] for m in mobs if m["hp"] > 0]

proc.write_struct(mob["_address"], Mob, hp=100, pos=(10.0, 0.0, 5.0))
```

`walk` para no ponteiro 0, quando volta ao primeiro (lista em anel), no endereço `end` ou depois
de `limit` objetos. Com `errors="stop"`, um ponteiro inválido encerra a lista sem erro.

> [!NOTE]
> `write_struct` confere todos os campos antes de escrever qualquer um. Ele escreve números,
> `bool`, ponteiros, `vector3`, `bytes` e `"string"` (o texto precisa caber com o zero final).
> Os outros textos moram fora do objeto: escreva as letras com `write_string` no ponteiro.

### Ponteiros

| Função | O que faz |
|---|---|
| `follow(base, offsets)` | Segue uma cadeia de ponteiros e devolve o endereço final (de 4 bytes se o programa for de 32 bits) |
| `follow32(base, offsets)` | O mesmo, sempre com ponteiros de 4 bytes |

```python
proc.follow(base, [0x18, 0x40, 0x8])
# a = read_pointer(base + 0x18)
# a = read_pointer(a + 0x40)
# devolve a + 0x8            (o último só é somado)
```

### Módulos e regiões

Módulos são o .exe e as .dll.

| Função | O que faz | Devolve |
|---|---|---|
| `module_base(name)` | Onde o módulo começa; o resultado fica em cache | `int` |
| `clear_module_cache()` | Esquece o cache, se uma DLL foi recarregada | |
| `modules()` | Módulos carregados | `[(nome, início, tamanho), ...]` |
| `regions()` | Partes da memória que dá para ler | `[(início, tamanho, proteção), ...]` |
| `regions(detail=True)` | O mesmo, com o tipo de cada parte | `[(início, tamanho, proteção, tipo), ...]` |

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

```python
scan(pattern, module=None, *, start=None, size=None, prot=None, align=1)
scan_all(pattern, module=None, *, start=None, size=None, prot=None, align=1)
scan_value(value, type, module=None, *, start=None, size=None, prot=None, align=None)
```

| Função | O que faz |
|---|---|
| `scan` | Devolve o primeiro endereço que casa, ou `None` |
| `scan_all` | Devolve todos, numa lista (vazia se não achar) |
| `scan_value` | Todos os endereços que guardam um número: `scan_value(100, "int32")` |

`pattern` é um texto em hexadecimal, e `??` vale qualquer byte: `"48 8B 05 ?? ?? ?? ??"`. Onde
procura depende do que você passar:

| Você passa | Procura em |
|---|---|
| `module` | Um módulo inteiro: `scan(pattern, "client.dll")` |
| `start` e `size` | Um trecho, todo legível: `scan(pattern, start=endereco, size=4096)` |
| nada | Toda a memória legível; `prot` limita: `"rw-"` (dados), `"r-x"` (código), `"r--"` ou `"rwx"` |

```python
proc.scan("48 8B 05 ?? ?? ?? ??", "client.dll")
proc.scan_all("88 77 66 55", prot="rw-")
proc.scan_all("88 77 66 55", prot="rw-", align=4)   # só endereços múltiplos de 4
proc.scan_value(endereco, "pointer", prot="rw-")     # quem guarda este endereço?
proc.scan_value(endereco, "pointer", prot="rw-", kind="private")  # só no heap
```

`kind` limita a busca na memória toda pelo tipo da região, como o `prot`: `"private"` (heap e
`alloc`), `"image"` (o exe e as dll) ou `"mapped"` (arquivos e memória compartilhada).

`align` (1, 2, 4, 8...) aceita só endereços múltiplos dele; o padrão 1 aceita todos. O
`scan_value` monta o padrão a partir do número, com os tipos do `read_array` (`"pointer"` tem 4
bytes num processo de 32 bits); sem `align`, usa o tamanho do tipo. `align=1` acha também os
desalinhados.

> [!NOTE]
> No `scan_all` de módulo e de toda a memória, mais de 1.000.000 de resultados é erro.

## Overlay

```python
pk.Overlay(target, foreground_only=True, *, hwnd=None, partial=False)
```

| Parâmetro | O que é |
|---|---|
| `target` | Nome do executável (`"game.exe"`), título da janela (`"Meu Jogo"`), PID (`1234`) ou o processo aberto (`proc`) |
| `foreground_only` | `True`: só aparece com a janela em primeiro plano |
| `hwnd` | A janela direto pelo número, no lugar de `target` |
| `partial` | `True`: basta um pedaço do título, se só uma janela o tiver |

Com o nome do executável, vale a maior janela entre os processos com esse nome (launcher e jogo,
por exemplo). Use o overlay só na thread que o criou.

### Cada quadro

```python
ov = pk.Overlay("game.exe")
while ov.frame():
    ov.rect(10, 10, 50, 50, "red")
```

| Função | O que faz |
|---|---|
| `frame()` | Mostra o quadro anterior e começa o próximo. Devolve `False` quando a janela fecha |
| `ov.size` | `(largura, altura)` da área da janela |
| `begin()` / `end()` | O jeito manual: `begin()` começa um quadro e `end()` mostra |

O quadro em que você sai do `while` com `break` não é mostrado.

### Desenhar

Dentro do `while`. O ponto `(0, 0)` é o canto de cima, à esquerda, da área da janela.

```python
rect(x, y, width, height, color="white", thickness=1.0, fill=False)
line(x1, y1, x2, y2, color="white", thickness=1.0)
circle(x, y, radius, color="white", thickness=1.0, fill=False)
text(x, y, text, size=14.0, color="white", font="Segoe UI", align="left", outline=None)
image("arquivo.png", x, y, width=None, height=None, opacity=1.0)

text_size(text, size=14.0, font="Segoe UI")     # devolve (largura, altura)
load_image("arquivo.png")                       # opcional: carrega antes; tem .width e .height
world_to_screen(matrix, pos)                    # posição 3D -> (x, y) no overlay, ou None
```

| Função | O que faz |
|---|---|
| `rect` | Retângulo; `(x, y)` é o canto de cima, à esquerda |
| `line` | Linha de `(x1, y1)` a `(x2, y2)` |
| `circle` | Círculo; `(x, y)` é o centro |
| `text` | Texto. `align="center"`: `x` é o meio do texto; `"right"`: o fim. `outline=True`: contorno preto, legível em qualquer fundo (ou passe a cor do contorno) |
| `image` | Imagem (PNG, JPEG, BMP...). Carrega o arquivo na primeira vez e guarda. Sem `width` e `height`, no tamanho original; `opacity` de 0.0 a 1.0 |
| `load_image` | Carrega antes de desenhar, para saber o tamanho ou pegar erro cedo. Opcional |
| `text_size` | Espaço que o texto ocupa |
| `world_to_screen` | Como [`pk.world_to_screen`](#posição-3d-na-tela), já com o tamanho do overlay |

`thickness` é a espessura da linha, e `fill=True` preenche.

**Cores** podem ser escritas de vários jeitos:

| Jeito | Exemplo |
|---|---|
| Nome | `"red"`, `"lime"`, `"white"` |
| Hexadecimal | `"#FF0000"`, ou `"#FF000080"` com opacidade |
| Tupla | `(255, 0, 0)`, ou `(255, 0, 0, 128)` com opacidade |
| Número | `0xFF0000FF` (`0xRRGGBBAA`) |

Nomes: `white`, `black`, `red`, `green`, `lime`, `blue`, `yellow`, `cyan`, `magenta`, `orange`,
`purple`, `pink`, `gray`, `transparent`. Os valores são os do CSS: `"green"` é verde-escuro, e o
verde forte é `"lime"`. A opacidade vai de 0 (invisível) a 255.

## Teclado e mouse

```python
jogo = pk.Input("Título da janela")
jogo.mouse.click(400, 300)
jogo.keyboard.press("f1")
```

Sem janela, use `pk.mouse` e `pk.keyboard`: agem no Windows inteiro, em quem tiver o foco.

```python
pk.Input(target=None, method=None, *, hwnd=None, partial=False, child=True)
```

| Parâmetro | O que é |
|---|---|
| `target` | Como no [Overlay](#overlay): `"game.exe"`, título, PID ou `proc` |
| `method` | Como enviar ([tabela abaixo](#qual-método-usar)) |
| `hwnd` | A janela direto pelo número, no lugar de `target` |
| `partial` | `True`: basta um pedaço do título, se só uma janela o tiver |
| `child` | `True`: envia ao controle certo dentro da janela; `False`: à janela em si |

`hwnd`, `partial` e `child` só pelo nome: `pk.Input(hwnd=1234)`.

Com `with`, solta no fim tudo o que ficou apertado:

```python
with pk.Input("Título") as jogo:
    jogo.keyboard.down("shift")
    jogo.mouse.click(10, 10)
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

"Não" quer dizer que a janela precisa estar em primeiro plano: chame `jogo.focus()` antes.
O método pode mudar em uma chamada só: `jogo.keyboard.press("w", method="scan")`.

> [!TIP]
> Não sabe qual funciona? `python examples/input_probe.py "Título" f1` testa um por um.

### Janela

| Função | O que faz |
|---|---|
| `jogo.hwnd` | Número da janela alvo, ou `None` |
| `jogo.is_focused` | `True` se o alvo está em primeiro plano; precisa de alvo |
| `jogo.client_size` | `(largura, altura)` da área da janela, em pixels; `(0, 0)` se minimizada |
| `jogo.is_minimized` | `True` se a janela está minimizada |
| `jogo.exists` | `False` se a janela fechou; nunca dá erro |
| `focus(timeout=1.0)` | Traz a janela para o primeiro plano; dá erro se o Windows não deixar |
| `fake_focus()` | Avisa a janela que ela tem o foco, sem mudar o foco de verdade |
| `capture(region=None)` | Imagem da área da janela: `(largura, altura, bytearray)` em BGRA, de cima para baixo; `None` se minimizada |

A captura funciona com a janela atrás de outras e com jogos desenhados pela placa de vídeo.
`region=(x, y, largura, altura)` pega só um pedaço, cortado para caber na janela. Com numpy:

```python
w, h, dados = jogo.capture()
img = numpy.frombuffer(dados, numpy.uint8).reshape(h, w, 4)  # sem cópia
```

### Mouse

`jogo.mouse` (ou `pk.mouse`). `x` e `y` contam a partir do canto de cima, à esquerda, da área da
janela (da tela, em `pk.mouse`). `button` é `"left"`, `"right"`, `"middle"`, `"x1"` ou `"x2"`
(botões laterais).

```python
click(x=None, y=None, button="left", count=1, hold_time=0.06, interval=0.06, method=None)
down(x=None, y=None, button="left", method=None)
up(x=None, y=None, button="left", method=None)
move(x, y, duration=0.0, method=None)
move_by(dx, dy, duration=0.0)
drag(start, end, button="left", duration=0.2, hold_time=0.06, method=None)
drag_path(points, button="left", duration=0.2, hold_time=0.06, method=None)
scroll(amount, x=None, y=None, horizontal=False, method=None)
position
is_pressed(button="left")
wait(button="left", timeout=None)
```

| Função | O que faz |
|---|---|
| `click` | Clica; `count=2` clica duas vezes, com a pausa `interval`. Sem `x` e `y`, na última posição |
| `down` | Aperta o botão e deixa apertado |
| `up` | Solta o botão |
| `move` | Move até `(x, y)`; com `duration`, vai aos poucos |
| `move_by` | Move o mouse real a partir de onde está (câmera de jogo); com `duration`, vai aos poucos |
| `drag` | Segura em `start`, arrasta até `end` e solta; `hold_time` é a espera antes e depois de mover |
| `drag_path` | Arrasta por vários pontos sem soltar; `duration` é o tempo do caminho todo |
| `scroll` | Roda: `3` sobe, `-3` desce. Com `horizontal=True`, positivo vai para a direita |
| `position` | Onde o cursor está, `(x, y)`; sem parênteses: `jogo.mouse.position` |
| `is_pressed` | O botão está apertado de verdade agora? |
| `wait` | Espera você apertar o botão de verdade; devolve `False` se o tempo acabar |

```python
jogo.mouse.click(400, 300)
jogo.mouse.click(400, 300, "right")
jogo.mouse.drag((100, 100), (400, 300), duration=0.3)
jogo.mouse.drag_path([(0, 0), (50, 80), (200, 90)], duration=0.5)
```

> [!NOTE]
> Em `move_by`, a distância pode mudar se a aceleração do mouse do Windows estiver ligada.

### Teclado

`jogo.keyboard` (ou `pk.keyboard`).

```python
press(key, hold_time=0.06, method=None, gap=0.0)
down(key, method=None)
up(key, method=None)
hold(key, method=None)
write(text, interval=0.0, mode="char", method=None)
is_pressed(key)
wait(key, timeout=None)
```

| Função | O que faz |
|---|---|
| `press` | Aperta e solta uma tecla ou combo; `hold_time` é quanto tempo fica apertada, `gap` a pausa entre as teclas do combo |
| `down` | Aperta e deixa apertada |
| `up` | Solta |
| `hold` | Segura durante o bloco `with` e solta no fim, mesmo se der erro |
| `write` | Digita um texto; `interval` é a pausa entre os caracteres |
| `is_pressed` | A tecla (ou o combo inteiro) está apertada de verdade agora? |
| `wait` | Espera você apertar a tecla de verdade; devolve `False` se o tempo acabar. Se ela já estava apertada, precisa soltar antes |

```python
jogo.keyboard.press("f1")
jogo.keyboard.press("ctrl+shift+a")

with jogo.keyboard.hold("shift"):
    jogo.mouse.click(100, 50)

pk.keyboard.wait("f8")          # o script só continua depois do F8
```

`is_pressed` e `wait` leem o teclado de verdade, com ou sem janela alvo.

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
| `("mouse.click", 10, 20)` | Chama o método com esses parâmetros, como `jogo.mouse.click(10, 20)` |
| `lambda: ...` | Chama a função, sem parâmetros |

Nomes aceitos: `keyboard.press` `keyboard.down` `keyboard.up` `keyboard.write` `mouse.click`
`mouse.down` `mouse.up` `mouse.move` `mouse.move_by` `mouse.drag` `mouse.drag_path` `mouse.scroll`.

```python
jogo.sequence(["f1", 0.5, "ctrl+a", ("mouse.click", 10, 20)])
jogo.sequence(["f1", lambda: print("apertei F1")])
jogo.repeat("f1", times=10, interval=0.2)
jogo.repeat(["f1", 0.5, "f2"], stop="f8")          # até você apertar F8
```

> [!IMPORTANT]
> `stop` é uma tecla real, conferida entre uma repetição e outra. Use uma que os passos não apertem.
> Um número solto é sempre pausa: para um código de tecla, escreva `("keyboard.press", 0x41)`.
> O `method` de `sequence` e `repeat` não vale dentro das funções.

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
| Botões do mouse, em `stop` de `repeat` (no resto, use `mouse.is_pressed`) | `mouse_left` `mouse_right` `mouse_middle` `mouse_x1` `mouse_x2` |

## Erros

| Erro | Quando |
|---|---|
| `pk.MemoryAccessError` | Processo, memória ou busca: endereço inválido, processo fechado, acesso negado... |
| `RuntimeError` | Overlay, teclado e mouse: janela não encontrada, fechada, fora do primeiro plano... |
| `ValueError` | Valor inválido, como uma tecla, um tipo ou um encoding que não existe |

```python
try:
    vida = proc.read_float32(endereco)
except pk.MemoryAccessError as e:
    print(e)
```

# Comece aqui — retomando o peekmem no VS Code

Documento de retomada. Leia este primeiro; o detalhamento técnico está em
`peekmem-plano.md`.

---

## Para retomar (05/12/2026)

**Estado:** 0.12.0 publicada no PyPI e na `main` (`222a9f7`). CI toda verde (memória 290 nos
Pythons 3.8, 3.12, 3.13 e 3.14, entrada 148, overlay 76, janela 39, struct32 23); conferida
em venv limpo com a wheel do PyPI: memória 290/290, janela 39/39 (a de entrada não, porque
move o cursor: passou na CI). Árvore limpa, sem branch aberta. Desta vez o commit foi direto
na `main`, sem branch (ver "Como trabalhamos").

**0.12.0, pedidos do bot** (seção 5.11 do plano): o pxg-bot passou a usar o peekmem para
memória, `Input`, `Overlay` e `list_windows`; sobrava um arquivo com `ctypes`. Feito um item
por vez, com a assinatura aprovada pelo usuário antes do seguinte, sem mudar o que existia:
- `Input.capture(region=None)` (`src/capture.rs`): `(largura, altura, bytearray BGRA)`,
  `None` se minimizada; funciona atrás de outras janelas e com janela da GPU; 26 ms a
  1920×1038; não vaza GDI (`tests/window_test.py`, novo).
- `Input.client_size`, `is_minimized`, `exists`.
- `Process.write_array`; `align=` no `scan`/`scan_all`; `scan_value(value, type, ...)`.
- `regions(detail=True)` com o tipo (`"private"`, `"image"`, `"mapped"`) e `kind=` nas buscas.
- `Struct(..., oversize="empty")` e `Process.read_gcc_string`.

**Rodadas anteriores:** 0.11.0, `"pointer"` segue o alvo (4 bytes num processo de 32 bits,
seção 5.10); 0.10.0, overlay mais fácil (`while ov.frame():`, cores por nome, `ov.image`,
seção 5.9); 0.8.0 e 0.9.0, nomes por extenso e `pk.Struct` (seções 5.7 e 5.8).

**Próximos passos (o usuário ainda não escolheu; pergunte antes de começar):**
1. **pxg-bot:** trocar o `ctypes` que sobrou pelas funções da 0.12.0 (`peekmem>=0.12.0`).
   É no outro projeto: só se o usuário pedir.
2. **Campo que aponta para outra `Struct`** (entidade dentro de entidade).
3. **Sem teste ainda:** `capture` de janela sem suporte a DPI num monitor com escala; teclado
   e mouse em jogo real; `world_to_screen` com a matriz de um jogo; overlay com vários
   monitores, DPI misto e queda da GPU.
4. **Detalhe:** o `tests/run_test.py` termina com um `ResourceWarning` de arquivo não fechado.

**Dicas práticas:**
- Para testar sem venv: `maturin build --release -o <pasta>` e depois
  `pip install --force-reinstall <pasta>/*.whl`. O `maturin develop` exige venv.
- O console do Windows é cp1252: rode os testes com `PYTHONIOENCODING=utf-8` ou
  `python -X utf8`. Com `-I`, só o `-X utf8` funciona.
- Contagem esperada: memória 290, entrada 148, overlay 76, janela 39, struct32 23 (só na CI,
  que tem Python de 32 bits; nesta máquina não há). O `run_test.py` testa 32 bits também, com
  o `cmd.exe` do SysWOW64.
- Método novo vai também para o `peekmem.pyi` e o `CHEATSHEET.md` (versão no topo dele também).
- Editar arquivo por heredoc no Bash estraga escapes como `\xee` e `\n`: use um script em
  arquivo (pasta de rascunho) para trocas com barra invertida.

---

## Histórico das versões (02/12/2026)

### Publicado: 0.9.0 (entidades, sem os nomes antigos)

Na `main` (`2cbf07b`, guia em `554259d`) e no PyPI desde 02/12/2026. CI toda verde; wheel
do PyPI em venv limpo: memória 201/201, entrada 148/148 (sem SKIP), overlay 50/50.

Ler e escrever uma entidade inteira (vida, nome, posição...) numa chamada: `pk.Struct`,
`read_struct`, `read_structs`, `read_struct_array`, `walk` (lista ligada) e `write_struct`.
Decisões e medidas na seção 5.8 do plano. Os nomes antigos da 0.7.0 saíram (o usuário
pediu junto).

### Publicado: 0.8.0 (nomes revistos)

Na `main` (`13b19f4`) e no PyPI desde 02/12/2026. O usuário pediu nomes intuitivos, sem
abreviar e sem perder velocidade: `read_int32`/`read_float32` (como no numpy), `read_array`
e `read_many` com o tipo em texto, `scan`/`scan_all`, `follow`, `pk.Process("x.exe")`,
`alvo.mouse.click`/`alvo.keyboard.press`, `pk.mouse`/`pk.keyboard`, `ov.frames()`,
`MemoryAccessError`. Os nomes antigos funcionaram até a 0.8.0, com `DeprecationWarning`.
Decisões na seção 2 e na 5.7 do plano.

CI toda verde (memória nos Pythons 3.8, 3.12, 3.13 e 3.14). Wheel do PyPI em venv limpo nesta
máquina: memória 212/212, entrada 162/162 (sem SKIP), overlay 50/50. Leitura de `int32` em
~0,5 µs, igual à 0.7.0.
Ainda não testado: jogo real e `world_to_screen` com a matriz de um jogo.

### Publicado: 0.7.0 (memória e novas funções de `Input`)

Na `main` (`3b6a4d8`) e no PyPI desde 02/12/2026. Decisões na seção
5.6 do plano. CI toda verde; wheel do PyPI em venv limpo nesta máquina: memória 127/127,
entrada 134/134, overlay 47/47. Não testado: jogo real e `world_to_screen` com a matriz de
um jogo.

Ideias que ficaram para depois: clicar em controle pelo texto, coordenadas em porcentagem,
colar pela área de transferência, gravar e repetir ações.

### Publicado na 0.6.0: teclado e mouse (`pk.Input`)

Na `main` (`22effda`) e no PyPI desde 02/12/2026.

O pedido: funções de mouse e teclado o mais completas e versáteis possível, porque há
janelas que não aceitam certos tipos de entrada. O código em Python do `pxg-bot/controle`
foi só referência, não modelo a seguir.

API e tabela dos seis métodos no `README.md`; decisões na seção 5.5 do plano.

**Testado:** CI da 0.6.0 toda verde (entrada 99/99 no Python 3.12). Wheel do PyPI em venv limpo
nesta máquina: memória 68/68, overlay 46 e entrada 77 sem falhas; o resto foi SKIP porque o
Windows negou o foco.

**App Tk à parte:** as teclas chegaram por `post`, `message`, `attach`, `send` e `scan`; o
Ctrl só valeu com `attach`, `send` e `scan`; o clique no botão só com `send` e `scan`.

**Não testado:** entrada em outros Pythons, jogo real, DPI diferente de 100%, vários monitores,
botões trocados, alvo como administrador, `input_probe.py` com uma janela de verdade (só a listagem rodou).

**Esperado no PXG:** o Shift em segundo plano deve continuar falhando. Pelas medições do
`pxg-bot/controle/README.md` (seção 2b), o jogo lê o teclado físico, e a técnica do
`attach` já falhou lá. Com o jogo em foco, tentar `send` ou `scan`.

**Próximo passo:** usuário roda o `input_probe.py` em uma janela que recusa entrada e diz o que
funcionou:

```powershell
pip install -U peekmem
python examples/input_probe.py   # sem argumentos, lista as janelas
python examples/input_probe.py "Titulo da janela" f1
```

O Python do sistema tinha a 0.1.0 e o venv do `pxg-bot` não tinha o peekmem (02/12/2026).
As wheels 0.1.0 em `target/wheels/` e `dist/` são antigas.

### Já pronto e publicado

**Estado:** núcleo completo e validado ponta a ponta no Windows — 201/201 testes
funcionais contra um processo vivo. Números de batch na seção 5.2 do plano.

**Windows (02/12/2026):** rustc 1.99.1 MSVC, Python 3.12.10, maturin 1.16.0.

**Publicado:** 0.9.0 no PyPI (02/12/2026), https://pypi.org/project/peekmem/.
Código em https://github.com/alexsandrejr/peekmem.

**CI:** `.github/workflows/ci.yml`, a cada push: testes Rust, wheel de Windows, memória em
Python 3.8, 3.12, 3.13 e 3.14, instalação do fonte e overlay (obrigatório). Não publica
nada. O `input_test.py` roda no mesmo job do overlay.

**Batch de leitura: feito** (`read_batch`, `read_batch_f32`).

**Enumeração de regiões: feita** (`regions`, `aob_scan_module`).

**Overlay Direct2D: feito** (seção 5.4 do plano).

**0.3.0:** `aob_scan_regions`, imagens e título parcial no overlay, `examples/`.

**Só Windows (02/12/2026):** o suporte a Linux foi removido na 0.5.0 (a
0.4.0 foi pulada). A 0.3.0 é a última com Linux.

**0.5.0:** `write_batch`, `write_string`, scans
`_all` de módulo e de regiões, `list_processes`, `list_modules` e `text_size`.

**0.6.0:** `pk.Input`, `key_pressed`, `mouse_pos`, `list_windows` e `cheatsheet.txt`.

**0.7.0:** 32 bits, arrays e batch tipado, UTF-16, `protect`/`alloc`/`free`, `world_to_screen`,
`hold`, `drag_path`, `sequence`, `repeat`, `wait_key`.

**Decisões já fechadas** (não precisa reabrir): nome `peekmem`/`pk`, API em
inglês com `read_`/`write_` e nomes por extenso (`read_int32`, `alvo.mouse.click`), revistos
pelo usuário na 0.8.0. Detalhes e racional na seção 2 do `peekmem-plano.md`.

---

## Compilar e testar no Windows (feito, para referência)

### 1. Pré-requisitos no Windows (uma vez só)

| O que | Como |
|---|---|
| Rust | https://rustup.rs — instala o toolchain MSVC |
| MSVC Build Tools | Visual Studio Installer → "Desktop development with C++" (o linker vem daí; sem isso o build falha) |
| Python 3.8+ | já tem, se usa PyCharm/VS Code |
| maturin | `pip install maturin` |

Confere com:
```powershell
rustc --version
cargo --version
maturin --version
```

### 2. Compilar e testar

```powershell
cd caminho/do/peekmem

maturin build --release
pip install --force-reinstall target/wheels/peekmem-<versao>-cp38-abi3-win_amd64.whl

python tests/run_test.py      # memória: 201
python tests/overlay_test.py  # overlay: 50, precisa de desktop
python tests/input_test.py    # entrada: 148, precisa de desktop
```

Resultado esperado do primeiro: `RESULTADO: 201 passaram, 0 falharam`. Os outros dois podem
pular casos (SKIP) se o Windows negar o foco.

### 3. Se der erro

- **Erro de compilação no FFI** (tipos, `HANDLE`, nomes de função): é o risco
  conhecido. Guarda a saída do `cargo build` — é o que precisa pra corrigir.
- **Erro de linker** (`link.exe not found`): faltam os MSVC Build Tools.
- **`OpenProcess failed ... (Access is denied)`**: roda o terminal como
  Administrador, ou escolhe um processo alvo mais permissivo.

---

## Próximos passos

Lista em ordem, no topo, em "Para retomar".

---

## Trabalhando no VS Code

### Extensões
- **rust-analyzer** — essencial
- **Even Better TOML** — para `Cargo.toml`/`pyproject.toml`
- **Python** (Microsoft) — usa o `peekmem.pyi` para autocomplete

Já existe `.vscode/settings.json` no projeto com a configuração necessária.

### Armadilha importante dos testes Rust

`cargo test` **sozinho falha no linker**, e não é bug do seu código: a feature
`extension-module` faz os símbolos do CPython serem resolvidos só quando o
Python carrega o módulo, então o binário de teste não acha. Use sempre:

```powershell
cargo test --no-default-features
```

É por isso que `extension-module` é feature opcional no `Cargo.toml` (o maturin
liga, o teste desliga).

### Comandos do dia a dia

```powershell
cargo check                      # feedback rápido de compilação
cargo clippy                     # lint
cargo test --no-default-features # testes Rust
maturin develop --release        # compila e instala no venv ativo
python tests/run_test.py         # teste funcional ponta a ponta
```

`maturin develop` precisa de um venv ativo. `maturin build` não, e gera a wheel
em `target/wheels/`.

---

## Mapa dos arquivos

```
peekmem/
├── COMECE-AQUI.md      <- este arquivo
├── peekmem-plano.md    <- plano completo, decisões, roadmap detalhado
├── README.md           <- apresentação do projeto (vira o README do GitHub)
├── Cargo.toml          <- deps + perfil release agressivo (LTO fat)
├── pyproject.toml      <- build via maturin
├── peekmem.pyi         <- type stubs (autocomplete no editor)
├── CHEATSHEET.md       <- lista de todas as funções
├── .vscode/settings.json
├── src/
│   ├── lib.rs          <- #[pymodule], funções de módulo
│   ├── raw.rs          <- FFI do Windows (windows-sys)
│   ├── process.rs      <- #[pyclass] Process + métodos tipados
│   ├── structs.rs      <- pk.Struct: entidades (read_struct, walk, write_struct)
│   ├── scan.rs         <- AOB scan com SIMD + testes unitários
│   ├── overlay.rs      <- overlay em Direct2D
│   ├── input.rs        <- teclado e mouse
│   ├── capture.rs      <- imagem de uma janela (Input.capture)
│   ├── window.rs       <- encontrar janelas (overlay e entrada)
│   └── error.rs        <- peekmem.MemoryAccessError e o aviso de nome antigo
├── examples/           <- overlay_demo.py, mini_game.py, input_probe.py
└── tests/
    ├── run_test.py     <- teste funcional (290 casos)
    ├── target_proc.py  <- processo-alvo com valores conhecidos
    ├── overlay_test.py <- overlay: confere pixels na tela (76 casos)
    ├── input_test.py   <- entrada: confere as mensagens recebidas (148 casos)
    ├── window_test.py  <- captura e estado da janela (39 casos)
    ├── struct32_test.py <- pk.Struct contra um alvo de 32 bits (23 casos, só na CI)
    └── README.md
```

**Onde mexer pra cada coisa:**
- novo tipo de leitura → `process.rs` (wrapper de 1 linha sobre `read_pod`)
- nova syscall/API de SO → `raw.rs`
- lógica de scan → `scan.rs`
- novo jeito de mandar tecla ou clique → `input.rs`
- nova mensagem de erro → `error.rs`
- qualquer método novo → espelhar em `peekmem.pyi` e `CHEATSHEET.md`

---

## Publicar

Sem token: o PyPI confia no `.github/workflows/release.yml` (Trusted Publishing,
ambiente `pypi`). Para lançar:

1. Aumente a versão em `Cargo.toml`, `pyproject.toml` e `CHEATSHEET.md`, rode `cargo check` (atualiza
   o `Cargo.lock`) e envie para a `main`.
2. Envie a tag da versão:

```powershell
git tag vX.Y.Z
git push origin vX.Y.Z
```

O workflow confere se a tag bate com a versão, compila, testa e só então publica.
Publica só a wheel de Windows, sem sdist: com sdist, o pip no Linux tentaria compilar
e falharia, em vez de ficar na 0.3.0.

### Como trabalhamos (combinado até aqui)

- Só Windows: não testar nem desenvolver no Linux. O Linux ficou na 0.3.0.
- Cada novidade em uma branch. Commit e push para a `main`, tag e release só com o
  "pode" do usuário.
- Ordem da release: branch → push → esperar **todos** os jobs terminarem → fast-forward da
  `main` → tag → conferir no PyPI com instalação limpa e rodar os testes → **só então**
  atualizar este guia → apagar a branch já incluída na `main`.
- O registro das execuções do GitHub Actions demora a aparecer; confira pelos jobs, e não só
  pelo estado da execução.
- O PyO3 fica na 0.29: a 0.30 largou o Python 3.8.
- Não criar subagentes sem pedido. Commits terminam com a linha `Co-Authored-By` do Claude.
- Identidade do git local ao repositório, com e-mail noreply do GitHub. Nunca usar o e-mail
  pessoal nem pedir token do PyPI.

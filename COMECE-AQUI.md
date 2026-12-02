# Comece aqui — retomando o peekmem no VS Code

Documento de retomada. Leia este primeiro; o detalhamento técnico está em
`peekmem-plano.md`.

---

## Onde paramos (02/12/2026)

**Estado:** núcleo completo e **validado ponta a ponta no Linux e no Windows** —
52/52 testes funcionais passando contra um processo vivo nos dois. Números de
performance no Linux (os de batch, no Windows, estão na seção 5.2): leitura a ~2,5 M ops/s, scan a ~1,33 GB/s.

**Windows (02/12/2026):** rustc 1.99.1 MSVC, Python 3.12.10, maturin 1.16.0. O
FFI compilou sem alteração; 5/5 testes Rust também passam.

**Publicado:** 0.3.0 no PyPI (02/12/2026), https://pypi.org/project/peekmem/.
Código em https://github.com/alexsandrejr/peekmem.

**CI:** `.github/workflows/ci.yml` compila as wheels de Linux e Windows e roda os
testes em Python 3.8, 3.12, 3.13 e 3.14 a cada push. Não publica nada.

**Batch de leitura: feito** (`read_batch`, `read_batch_f32`).

**Enumeração de regiões: feita** (`regions`, `aob_scan_module`).

**Overlay Direct2D: feito** (seção 5.4 do plano).

**0.3.0:** `aob_scan_regions`, imagens e título parcial no overlay, `examples/`.

**O que falta agora:** nada pendente no roadmap.

**Foco só em Windows (02/12/2026):** o desenvolvimento para Linux parou. O que já
existe fica como está; novidades saem só para Windows.

**Decisões já fechadas** (não precisa reabrir): nome `peekmem`/`pk`, API em
inglês com `read_`/`write_` + sufixo de tipo (`read_f32`), scan como
`aob_scan`. Detalhes e racional na seção 2 do `peekmem-plano.md`.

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
pip install --force-reinstall --find-links target/wheels peekmem

python tests/run_test.py
```

O teste é o mesmo nos dois sistemas: ele escolhe o módulo do alvo
(`python.exe` ou `libc.so.6`) e os caminhos sozinho.

Resultado esperado: `RESULTADO: 52 passaram, 0 falharam`.

### 3. Se der erro

- **Erro de compilação no FFI** (tipos, `HANDLE`, nomes de função): é o risco
  conhecido. Guarda a saída do `cargo build` — é o que precisa pra corrigir.
- **Erro de linker** (`link.exe not found`): faltam os MSVC Build Tools.
- **`OpenProcess failed ... (Access is denied)`**: roda o terminal como
  Administrador, ou escolhe um processo alvo mais permissivo.

---

## Próximos passos

Roadmap concluído na 0.3.0. Sem teste ainda: overlay em jogo real, vários
monitores, DPI misto e queda real da GPU.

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
cargo test --no-default-features # testes Rust (parser do scan)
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
├── .vscode/settings.json
├── src/
│   ├── lib.rs          <- #[pymodule], funções de módulo
│   ├── raw.rs          <- FFI: Windows (windows-sys) + Linux (libc)
│   ├── process.rs      <- #[pyclass] Process + métodos tipados
│   ├── scan.rs         <- AOB scan com SIMD + testes unitários
│   └── error.rs        <- peekmem.MemoryError
└── tests/
    ├── run_test.py     <- teste funcional (52 casos)
    ├── target_proc.py  <- processo-alvo com valores conhecidos
    └── README.md
```

**Onde mexer pra cada coisa:**
- novo tipo de leitura → `process.rs` (wrapper de 1 linha sobre `read_pod`)
- nova syscall/API de SO → `raw.rs`, módulo `win` (o `unix` está parado)
- lógica de scan → `scan.rs`
- nova mensagem de erro → `error.rs`
- qualquer método novo → espelhar em `peekmem.pyi`

---

## Publicar

Sem token: o PyPI confia no `.github/workflows/release.yml` (Trusted Publishing,
ambiente `pypi`). Para lançar:

1. Aumente a versão em `Cargo.toml` e `pyproject.toml`, rode `cargo check` (atualiza
   o `Cargo.lock`) e envie para a `main`.
2. Envie a tag da versão:

```powershell
git tag vX.Y.Z
git push origin vX.Y.Z
```

O workflow confere se a tag bate com a versão, compila, testa e só então publica.

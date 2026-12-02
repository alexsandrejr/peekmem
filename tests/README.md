# Testes funcionais

Teste ponta a ponta de verdade: sobe um processo-alvo com valores conhecidos
plantados na memória (via `ctypes`), e valida leitura, escrita, cadeia de
ponteiros, AOB scan, módulo e tratamento de erro contra ele.

A escrita é validada de forma forte: o processo-alvo reporta num arquivo o que
**ele** vê no próprio float, então o teste confirma que a escrita cruzou mesmo
a fronteira de processo.

```bash
maturin build --release
pip install --force-reinstall target/wheels/peekmem-*.whl
python tests/run_test.py
```

Linux: pode exigir `sudo sysctl -w kernel.yama.ptrace_scope=0`.

Resultado esperado: 46 passaram, 0 falharam.

O mesmo teste roda em Linux e Windows sem alteração.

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

Resultado esperado: 290 passaram, 0 falharam.

Os nomes antigos da 0.7.0 saíram na 0.9.0; os testes conferem que não existem mais.

`overlay_test.py`, `input_test.py` e `window_test.py` precisam de desktop. O de entrada move o cursor e
toma o foco por alguns segundos.

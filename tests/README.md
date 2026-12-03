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

Resultado esperado: 212 passaram, 0 falharam.

Os testes usam os nomes da 0.8.0; um nome antigo esquecido vira erro. No fim, cada
nome antigo é chamado uma vez para conferir que ainda funciona e avisa.

`overlay_test.py` e `input_test.py` precisam de desktop. O de entrada move o cursor e
toma o foco por alguns segundos.

import json, os, struct, subprocess, sys, tempfile, time
import peekmem as pk
import warnings
# nenhum aviso de obsoleto deve aparecer
warnings.simplefilter("error", DeprecationWarning)

HERE = os.path.dirname(os.path.abspath(__file__))
TMP = tempfile.gettempdir()
INFO, STATUS = os.path.join(TMP, "pm_info.json"), os.path.join(TMP, "pm_status.txt")
# modulo que com certeza esta carregado no processo-alvo
MODULE = "python.exe"
for f in (INFO, STATUS):
    if os.path.exists(f): os.remove(f)

proc = subprocess.Popen([sys.executable, os.path.join(HERE, "target_proc.py"), INFO, STATUS])
for _ in range(100):
    if os.path.exists(INFO) and os.path.getsize(INFO) > 0: break
    time.sleep(0.05)
time.sleep(0.2)
a = json.load(open(INFO))

ok = fail = 0
def check(name, got, want):
    global ok, fail
    good = got == want
    ok, fail = ok + good, fail + (not good)
    print(f"  {'PASS' if good else 'FAIL'}  {name:<22} got={got!r} want={want!r}")

def gcc_string(proc, at, data, ptr, size=None, letters=None):
    """Monta um std::string do GCC em `at`: ponteiro, tamanho, buffer curto (16 bytes).
    Ate 15 letras o ponteiro aponta para o buffer; senao, para `letters`."""
    buf = at + 2 * ptr
    where = buf if letters is None else letters
    proc.write_bytes(where, data + b"\0")
    n = len(data) if size is None else size
    proc.write_bytes(at, where.to_bytes(ptr, "little") + n.to_bytes(ptr, "little"))


def gcc_cases(proc, m, ptr, tag):
    """Curto, longo, vazio e tamanho absurdo, em `m` (memoria de proc.alloc)."""
    gcc_string(proc, m, b"Ash", ptr)
    gcc_string(proc, m + 0x40, b"Professor Carvalho de Pallet", ptr, letters=m + 0x400)
    gcc_string(proc, m + 0x80, b"", ptr)
    proc.write_bytes(m + 0x500, b"lixo" * 32)
    gcc_string(proc, m + 0xC0, b"", ptr, size=0x41414141, letters=m + 0x600)
    proc.write_bytes(m + 0x100, (m + 0x500).to_bytes(ptr, "little") + (0x41414141).to_bytes(ptr, "little"))
    proc.write_bytes(m + 0x140, (0x10).to_bytes(ptr, "little") + (0x7FFFFFF0).to_bytes(ptr, "little"))
    gcc_string(proc, m + 0x180, "Ação".encode("latin-1"), ptr)
    gcc_string(proc, m + 0x1C0, "Olá".encode("utf-16-le"), ptr, size=3)
    gcc_string(proc, m + 0x200, b"x" * 16, ptr, letters=m + 0x700)   # exatamente o maximo
    r = proc.read_gcc_string
    check(f"read_gcc_string curto {tag}", r(m), "Ash")
    check(f"read_gcc_string longo {tag}", r(m + 0x40), "Professor Carvalho de Pallet")
    check(f"read_gcc_string vazio {tag}", r(m + 0x80), "")
    check(f"read_gcc_string absurdo {tag}", r(m + 0x100), "")
    check(f"absurdo, ponteiro invalido {tag}", r(m + 0x140), "")
    check(f"read_gcc_string max_len {tag}", (r(m + 0x40, max_len=27), r(m + 0x40, max_len=28)),
          ("", "Professor Carvalho de Pallet"))
    check(f"read_gcc_string latin-1 {tag}", r(m + 0x180, encoding="latin-1"), "Ação")
    check(f"read_gcc_string utf-16 {tag}", r(m + 0x1C0, encoding="utf-16"), "Olá")
    cut = pk.Struct({"a": (0, "gcc_string", 16), "b": (0x100, "gcc_string", 16), "c": (0x200, "gcc_string", 16)})
    empty = pk.Struct({"a": (0, "gcc_string", 16), "b": (0x100, "gcc_string", 16), "c": (0x200, "gcc_string", 16),
                       "d": (0x140, "gcc_string", 16), "e": (0x40, "gcc_string", 16)}, oversize="empty")
    got = proc.read_struct(m, cut)
    check(f"Struct cut (padrao) {tag}", (got["a"], got["b"], got["c"]), ("Ash", "lixo" * 4, "x" * 16))
    got = proc.read_struct(m, empty)
    check(f"Struct oversize=empty {tag}", (got["a"], got["b"], got["c"], got["d"], got["e"]),
          ("Ash", "", "x" * 16, "", ""))
    lat = pk.Struct({"s": (0x180, "gcc_string")}, encoding="latin-1", oversize="empty")
    check(f"Struct latin-1 empty {tag}", proc.read_struct(m, lat)["s"], "Ação")
    # msvc_string: 16 bytes (letras curtas ou ponteiro), tamanho, capacidade
    proc.write_bytes(m + 0x240, (m + 0x500).to_bytes(ptr, "little").ljust(16, b"\0")
                     + (0x41414141).to_bytes(ptr, "little") + (0x41414141).to_bytes(ptr, "little"))
    ms = lambda o: pk.Struct({"s": (0x240, "msvc_string", 8)}, oversize=o)
    check(f"msvc_string cut / empty {tag}", (proc.read_struct(m, ms("cut"))["s"], proc.read_struct(m, ms("empty"))["s"]),
          ("lixo" * 2, ""))


try:
    p = pk.Process(a["pid"])
    print(f"\nProcess aberto: {p!r}  (pid alvo {a['pid']})\n")

    print("-- leitura tipada --")
    check("read_f32",   round(p.read_float32(a["f32"]), 3), 123.456)
    check("read_i32",   p.read_int32(a["i32"]), 1337)
    check("read_u8",    p.read_uint8(a["u8"]), 200)
    check("read_bool",  p.read_bool(a["u8"]), True)
    check("read_vec3",  tuple(round(x,1) for x in p.read_vector3(a["vec3"])), (1.5,-2.5,3.5))
    check("read_string", p.read_string(a["text"], 32), "PEEKMEM_HELLO")
    check("read_bytes", p.read_bytes(a["patt"]+1, 3), b"\x48\x8b\x05")

    print("\n-- cadeia de ponteiros --")
    addr = p.follow(a["chain"], [0, 0, 0])
    check("follow", p.read_int32(addr), 4242)

    print("\n-- scan --")
    hit = p.scan("48 8B 05 ?? ?? ?? ??", start=a["patt"], size=64)
    check("scan (offset)", None if hit is None else hit - a["patt"], 1)
    check("scan ausente", p.scan("DE AD C0 DE FA CE", start=a["patt"], size=64), None)
    multi = p.scan_all("48 8B 05", start=a["patt"], size=64)
    check("scan_all", len(multi) >= 1, True)

    print("\n-- batch --")
    mixed = [a["i32"], a["f32"], a["i32"]]  # fora de ordem e com repetido
    check("read_many ordem", p.read_many(mixed, "bytes", 4), [p.read_bytes(x, 4) for x in mixed])
    check("read_many sobrepoe", p.read_many([a["patt"]+2, a["patt"]], "bytes", 3), [b"\x8b\x05\xde", b"\x00\x48\x8b"])
    idx = list(range(0, 20000, 3))[::-1]
    check("read_many float32 denso", p.read_many([a["arr"]+4*i for i in idx], "float32") == [float(i) for i in idx], True)
    idx = list(range(0, 20000, 1500))  # buracos grandes: nao agrupa no Windows
    check("read_many float32 esparso", p.read_many([a["arr"]+4*i for i in idx], "float32") == [float(i) for i in idx], True)
    check("read_many vazio", p.read_many([], "bytes", 4), [])
    check("read_many size 0", p.read_many([a["i32"]], "bytes", 0), [b""])

    print("\n-- modulo --")
    base = p.module_base(MODULE)
    check("module_base > 0", base > 0, True)
    check("module_base cache", p.module_base(MODULE), base)

    print("\n-- regioes / scan de modulo --")
    regs = p.regions()
    inside = [r for r in regs if r[0] <= a["f32"] < r[0] + r[1]]
    check("regiao do f32", [r[2] for r in inside], ["rw-"])
    check("regioes ordenadas", regs == sorted(regs), True)
    check("base do modulo legivel", any(r[0] == base for r in regs), True)
    def legivel(r):
        try:
            p.read_bytes(r[0], 1); return True
        except pk.MemoryAccessError:
            return False
    mod = []  # regioes coladas a partir da base do modulo
    end = base
    for r in regs:
        if r[0] == end:
            mod.append(r); end += r[1]
    check("modulo com 2+ regioes", len(mod) >= 2, True)
    check("regioes legiveis", [r for r in regs if not legivel(r)], [])
    hexa = lambda b: " ".join(f"{x:02X}" for x in b)
    magic = p.read_bytes(base, 16)
    check("scan modulo: base", p.scan(hexa(magic), MODULE), base)
    # bytes a cavalo na fronteira entre duas regioes do modulo
    want = None
    for r in mod[1:]:
        b = p.read_bytes(r[0] - 16, 32)
        if any(b[:16]) and any(b[16:]):
            want, pat = r[0] - 16, b; break
    if want is None:  # fronteiras so com padding: usa 32 bytes da ultima regiao
        want = mod[-1][0] ; pat = p.read_bytes(want, 32)
    hit = p.scan(hexa(pat), MODULE)
    check("scan modulo: adiante", hit is not None and hit <= want and p.read_bytes(hit, 32) == pat, True)
    check("scan modulo: ausente", p.scan(hexa(os.urandom(24)), MODULE), None)

    SIG = hexa(bytes.fromhex("8877665544332211" "01ffeeddccbbaa99"))
    check("scan regioes", p.scan(SIG), a["sig"])
    check("scan regioes rw-", p.scan(SIG, prot="rw-"), a["sig"])
    check("scan regioes r-x", p.scan(SIG, prot="r-x"), None)
    check("scan regioes ausente", p.scan(hexa(os.urandom(24))), None)

    MANY = hexa(bytes.fromhex("78695a4b3c2d1e0f" "f0e1d2c3b4a59687"))
    copies = [a["many"], a["many"] + 16, a["many"] + 32]
    check("scan regioes all", p.scan_all(MANY), copies)
    check("scan regioes all rw-", p.scan_all(MANY, prot="rw-"), copies)
    check("scan regioes all ausente", p.scan_all(hexa(os.urandom(24))), [])
    allmod = p.scan_all(hexa(magic), MODULE)
    check("scan modulo all", allmod[0] == base and all(p.read_bytes(x, 16) == magic for x in allmod), True)
    check("scan modulo all ausente", p.scan_all(hexa(os.urandom(24)), MODULE), [])

    print("\n-- listas --")
    check("list_processes", (a["pid"], "python.exe") in [(i, n.lower()) for i, n in pk.list_processes()], True)
    mods = p.modules()
    check("modules", [b for n, b, _ in mods if n.lower() == MODULE], [base])
    check("modules tamanhos", all(b > 0 and s > 0 for _, b, s in mods), True)

    print("\n-- escrita (o alvo precisa VER a mudanca) --")
    p.write_float32(a["f32"], 999.5)
    check("write_f32 relido", round(p.read_float32(a["f32"]), 3), 999.5)
    # o alvo reescreve o arquivo a cada 50 ms: repete ate ver o valor (ou 5 s),
    # porque uma leitura unica pode cair no instante em que ele esta vazio
    seen, limit = None, time.time() + 5
    while seen != "999.5" and time.time() < limit:
        time.sleep(0.05)
        with open(STATUS) as fh: seen = fh.read()
    check("alvo confirma", seen, "999.5")

    p.write_int32(a["i32"], -5)
    check("write_i32", p.read_int32(a["i32"]), -5)
    p.write_vector3(a["vec3"], (9.0, 8.0, 7.0))
    check("write_vec3", tuple(round(x,1) for x in p.read_vector3(a["vec3"])), (9.0,8.0,7.0))
    p.write_bytes(a["patt"]+1, b"\xAA\xBB\xCC")
    check("write_bytes", p.read_bytes(a["patt"]+1, 3), b"\xAA\xBB\xCC")

    w = a["wbuf"]
    p.write_many([(w, b"AB"), (w + 2, b"CD"), (w + 10, b"XY"), (w, b"Z"), (w + 20, b"")])  # colados, buraco, repetido
    check("write_many", p.read_bytes(w, 12), b"ZBCD\0\0\0\0\0\0XY")
    p.write_many([])
    p.write_string(w + 30, "olá")
    check("write_string", p.read_string(w + 30), "olá")
    p.write_string(w + 30, "XX", nul=False)
    check("write_string sem NUL", p.read_string(w + 30), "XXá")
    try:
        p.write_many([(w + 40, b"ok"), (0x10, b"no"), (w + 44, b"??")])
        check("write_many c/ invalido", "sem excecao", "MemoryAccessError")
    except pk.MemoryAccessError as e:
        check("write_many c/ invalido", "0x0000000000000010" in str(e), True)
        check("write_many para no erro", (p.read_bytes(w + 40, 2), p.read_bytes(w + 44, 2)), (b"ok", b"\0\0"))

    print("\n-- arrays e batch tipado --")
    check("read_array_f32", p.read_array(a["arr"], "float32", 20000) == [float(i) for i in range(20000)], True)
    check("read_array vazio", p.read_array(a["arr"], "float32", 0), [])
    for t, f in [("int8", "b"), ("uint8", "B"), ("int16", "h"), ("uint16", "H"), ("int32", "i"), ("uint32", "I"),
                 ("int64", "q"), ("uint64", "Q"), ("float32", "f"), ("float64", "d"), ("pointer", "Q"), ("pointer32", "I")]:
        vals = [-1, 2, -100] if t.startswith(("int", "float")) else [1, 2, 100]
        p.write_bytes(w, struct.pack(f"<3{f}", *vals))
        n = struct.calcsize("<" + f)
        check(f"read_array {t}", p.read_array(w, t, 3), vals)
        check(f"read_many {t}", p.read_many([w + 2 * n, w], t), [vals[2], vals[0]])
        wvals = [-7, 1, 2**(8 * n - 1) - 1] if t.startswith("int") else [5, 0, 2**(8 * n) - 1]
        if t.startswith("float"): wvals = [-1.5, 0.25, 3e9]
        p.write_bytes(w, b"\xee" * 32)
        p.write_array(w, t, wvals)
        check(f"write_array {t}", (p.read_array(w, t, 3), p.read_bytes(w + 3 * n, 1)), (wvals, b"\xee"))
    p.write_bytes(w, b"\xee" * 8)
    p.write_array(w, "int32", (-1, -2))
    check("write_array tupla", p.read_array(w, "int32", 2), [-1, -2])
    p.write_array(w, "float32", [1, 2])
    check("write_array float32 com int", p.read_array(w, "float32", 2), [1.0, 2.0])
    p.write_array(0x10, "int32", [])
    check("write_array vazio", "ok", "ok")
    p.write_bytes(w, b"\xee" * 8)
    for name, fn in [("write_array uint8 300", lambda: p.write_array(w, "uint8", [1, 300])),
                     ("write_array uint32 negativo", lambda: p.write_array(w, "uint32", [5, -1])),
                     ("write_array int8 -129", lambda: p.write_array(w, "int8", [-129]))]:
        try:
            fn(); check(name, "sem excecao", "OverflowError")
        except OverflowError:
            check(name, "OverflowError", "OverflowError")
    check("write_array: nada gravado", p.read_bytes(w, 8), b"\xee" * 8)

    print("\n-- UTF-16 --")
    check("read_string utf-16", p.read_string(a["wide"], 10, "utf-16"), "Olá, 世界")
    p.write_bytes(w, b"\xff" * 64)
    p.write_string(w, "é😀", encoding="utf-16")
    check("write_string utf-16", (p.read_string(w, 8, "utf-16"), p.read_bytes(w, 10)), ("é😀", "é😀\0".encode("utf-16-le") + b"\xff\xff"))
    p.write_string(w, "X", nul=False, encoding="utf-16")
    check("write_string utf-16 sem NUL", p.read_string(w, 8, "utf-16"), "X😀")
    check("read_string utf-16 max", p.read_string(a["wide"], 3, "utf-16"), "Olá")

    print("\n-- protecao e alocacao --")
    m = p.alloc(8192)
    prot_at = lambda addr: [r[2] for r in p.regions() if r[0] <= addr < r[0] + r[1]]
    check("alloc", (p.read_bytes(m, 4), prot_at(m)), (b"\0" * 4, ["rw-"]))
    check("protect devolve antiga", p.protect(m, 4096, "r--"), "rw-")
    check("protect vale", (prot_at(m), prot_at(m + 4096)), (["r--"], ["rw-"]))
    for prot in ["r-x", "rwx", "--x", "---"]:
        p.protect(m, 4096, prot)
        check(f"protect {prot}", prot_at(m), [prot] if prot[0] == "r" else [])
    check("protect restaura", (p.protect(m, 4096, "rw-"), prot_at(m)), ("---", ["rw-"]))
    p.free(m)
    check("free", prot_at(m), [])

    print("\n-- scan alinhado e scan_value --")
    m = p.alloc(4096)
    V = 0x6ADEB790
    for off in (0x100, 0x205, 0x302):  # alinhado em 4, desalinhado, alinhado em 2
        p.write_uint32(m + off, V)
    pat = "90 B7 DE 6A"
    check("scan_all align=1 (padrao)", p.scan_all(pat, start=m, size=4096), [m + 0x100, m + 0x205, m + 0x302])
    check("scan_all align=2", p.scan_all(pat, start=m, size=4096, align=2), [m + 0x100, m + 0x302])
    check("scan_all align=4", p.scan_all(pat, start=m, size=4096, align=4), [m + 0x100])
    check("scan align=2 pula desalinhado", p.scan(pat, start=m + 0x101, size=3000, align=2), m + 0x302)
    check("scan align=4 sem achado", p.scan(pat, start=m + 0x101, size=3000, align=4), None)
    hits = p.scan_all(pat, prot="rw-", align=4)
    check("scan_all prot + align", (m + 0x100 in hits, m + 0x205 in hits, m + 0x302 in hits), (True, False, False))
    check("scan_value uint32 (align do tipo)", p.scan_value(V, "uint32", start=m, size=4096), [m + 0x100])
    check("scan_value align=1", p.scan_value(V, "uint32", start=m, size=4096, align=1),
          [m + 0x100, m + 0x205, m + 0x302])
    hits = p.scan_value(V, "uint32", prot="rw-")
    check("scan_value na memoria toda", (m + 0x100 in hits, m + 0x205 in hits), (True, False))
    p.write_int32(m + 0x400, -123456)
    p.write_float32(m + 0x408, 1.5)
    p.write_uint64(m + 0x500, m)
    p.write_int16(m + 0x602, -3)
    check("scan_value int32 negativo", p.scan_value(-123456, "int32", start=m, size=4096), [m + 0x400])
    check("scan_value float32", p.scan_value(1.5, "float32", start=m, size=4096), [m + 0x408])
    check("scan_value pointer", p.scan_value(m, "pointer", start=m, size=4096), [m + 0x500])
    check("scan_value int16", p.scan_value(-3, "int16", start=m, size=4096), [m + 0x602])
    for name, fn, exc in [("align=3", lambda: p.scan_all(pat, start=m, size=64, align=3), ValueError),
                          ("align=0", lambda: p.scan(pat, start=m, size=64, align=0), ValueError),
                          ("scan_value tipo", lambda: p.scan_value(1, "int", start=m, size=64), ValueError),
                          ("scan_value uint8 300", lambda: p.scan_value(300, "uint8", start=m, size=64),
                           OverflowError)]:
        try:
            fn(); check(name, "sem excecao", exc.__name__)
        except exc:
            check(name, exc.__name__, exc.__name__)

    print("\n-- tipo das regioes --")
    short, full = p.regions(), p.regions(detail=True)
    check("regions(): tuplas de 3", {len(r) for r in short}, {3})
    check("regions(detail=True): tuplas de 4", {len(r) for r in full}, {4})
    check("detail: mesmas regioes", [r[:3] for r in full] == short, True)
    kind_at = lambda addr: [r[3] for r in p.regions(detail=True) if r[0] <= addr < r[0] + r[1]]
    check("alloc e private", kind_at(m), ["private"])
    check("modulo e image", kind_at(p.module_base(MODULE)), ["image"])
    check("tipos conhecidos", {r[3] for r in full} <= {"private", "image", "mapped"}, True)
    check("ha regiao mapped", "mapped" in {r[3] for r in full}, True)
    hits = p.scan_value(V, "uint32", prot="rw-", kind="private")
    check("scan_value kind=private", m + 0x100 in hits, True)
    check("scan_value kind=image", m + 0x100 in p.scan_value(V, "uint32", kind="image"), False)
    check("scan_all kind=private", m + 0x100 in p.scan_all(pat, kind="private", align=4), True)
    check("scan kind=mapped nao acha", p.scan(pat, kind="mapped", align=4) != m + 0x100, True)
    for name, fn in [("kind desconhecido", lambda: p.scan_all(pat, kind="heap")),
                     ("kind com modulo", lambda: p.scan(pat, MODULE, kind="image")),
                     ("kind com faixa", lambda: p.scan_value(V, "uint32", start=m, size=64, kind="private"))]:
        try:
            fn(); check(name, "sem excecao", "ValueError")
        except ValueError as e:
            check(name, "ValueError", "ValueError")
            print(f"        -> {e}")
    p.free(m)

    print("\n-- std::string do GCC --")
    m = p.alloc(4096)
    gcc_cases(p, m, 8, "(64 bits)")
    for name, fn in [("oversize desconhecido", lambda: pk.Struct({"s": (0, "gcc_string")}, oversize="zero")),
                     ("read_gcc_string encoding", lambda: p.read_gcc_string(m, encoding="ascii"))]:
        try:
            fn(); check(name, "sem excecao", "ValueError")
        except ValueError as e:
            check(name, "ValueError", "ValueError")
            print(f"        -> {e}")
    try:
        p.read_gcc_string(0x10); check("read_gcc_string invalido", "sem excecao", "MemoryAccessError")
    except pk.MemoryAccessError:
        check("read_gcc_string invalido", "MemoryAccessError", "MemoryAccessError")
    p.free(m)

    print("\n-- informacoes e 32 bits --")
    check("is_alive", p.is_alive, True)
    check("is_64bit", p.is_64bit, sys.maxsize > 2**32)
    cmd32 = os.path.join(os.environ["SystemRoot"], "SysWOW64", "cmd.exe")
    sub32 = subprocess.Popen([cmd32], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
    try:
        p32 = pk.Process(sub32.pid)
        check("is_64bit (32 bits)", p32.is_64bit, False)
        check("path", os.path.samefile(p32.path, cmd32), True)
        m = p32.alloc(4096)
        check("alloc 32 bits", m < 2**32, True)
        p32.write_uint32(m, m + 0x100)
        p32.write_uint32(m + 4, 0xFFFFFFFF)  # lixo ao lado: read_pointer leria 8 bytes
        p32.write_uint32(m + 0x110, m + 0x200)
        check("read_pointer32", p32.read_pointer32(m), m + 0x100)
        check("follow32", p32.follow32(m, [0, 0x10, 0x8]), m + 0x208)
        check("chain32 offset negativo", p32.follow32(m + 4, [0xFFFFFFFC, 0x10, 0]), m + 0x200)
        check("chain32 vazia", p32.follow32(m, []), m)
        # "pointer" segue o alvo: 4 bytes aqui, mesmo com o lixo 0xFFFFFFFF ao lado
        check("read_pointer (32 bits)", p32.read_pointer(m), m + 0x100)
        check("follow (32 bits)", p32.follow(m, [0, 0x10, 0x8]), m + 0x208)
        check("follow (32 bits) negativo", p32.follow(m + 4, [0xFFFFFFFC, 0x10, 0]), m + 0x200)
        check("read_array pointer (32 bits)", p32.read_array(m, "pointer", 2), [m + 0x100, 0xFFFFFFFF])
        p32.write_array(m + 0x40, "pointer", [m, 0xFFFFFFFF])
        check("write_array pointer (32 bits)", p32.read_bytes(m + 0x40, 8), m.to_bytes(4, "little") + b"\xff" * 4)
        gcc_cases(p32, p32.alloc(4096), 4, "(32 bits)")
        check("scan_value pointer (32 bits)", p32.scan_value(m, "pointer", start=m, size=4096), [m + 0x40])
        check("read_many pointer (32 bits)", p32.read_many([m, m + 0x110], "pointer"), [m + 0x100, m + 0x200])
        S32 = pk.Struct({"p": (0, "pointer"), "lixo": (4, "uint32")})
        check("Struct pointer (32 bits)", p32.read_struct(m, S32), {"p": m + 0x100, "lixo": 0xFFFFFFFF, "_address": m})
        p32.write_struct(m + 0x20, S32, p=0x12345678, lixo=7)
        check("write_struct pointer (32 bits)", p32.read_bytes(m + 0x20, 8), bytes.fromhex("78563412") + (7).to_bytes(4, "little"))
        try:
            p32.write_struct(m, S32, p=2**32); check("pointer grande (32 bits)", "sem excecao", "OverflowError")
        except OverflowError:
            check("pointer grande (32 bits)", "OverflowError", "OverflowError")
        try:
            p32.follow32(m, [0x300, 0]); check("chain32 nulo", "sem excecao", "MemoryAccessError")
        except pk.MemoryAccessError as e:
            check("chain32 nulo", "null pointer at hop 0" in str(e), True)
        sub32.kill(); sub32.wait()
        check("is_alive (fechado)", p32.is_alive, False)
    finally:
        sub32.kill(); sub32.wait()

    print("\n-- world_to_screen --")
    # camera na origem olhando para +z: w = z, x e y divididos por z
    row = [1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,1,0]
    col = [row[i * 4 + j] for j in range(4) for i in range(4)]
    for layout, mat in [("row", row), ("column", col)]:
        w2s = lambda pos: pk.world_to_screen(mat, pos, 800, 600, layout)
        check(f"centro {layout}", w2s((0, 0, 10)), (400.0, 300.0))
        check(f"direita e acima {layout}", w2s((5, 5, 10)), (600.0, 150.0))
        check(f"atras {layout}", w2s((5, 5, -10)), None)
    shift = [1,0,0,2, 0,1,0,0, 0,0,1,0, 0,0,0,1]  # desloca x em 2
    check("translacao", pk.world_to_screen(shift, (-2, 0, 0), 800, 600, "row"), (400.0, 300.0))
    for name, args in [("layout", (row, (0, 0, 1), 8, 6, "x")), ("matriz curta", (row[:9], (0, 0, 1), 8, 6))]:
        try:
            pk.world_to_screen(*args); check(f"w2s {name} invalido", "sem excecao", "ValueError")
        except ValueError:
            check(f"w2s {name} invalido", "ValueError", "ValueError")

    print("\n-- nomes da 0.8.0 --")
    exe = os.path.basename(sys.executable)
    check("Process pelo nome", pk.Process(exe).is_alive, True)
    check("read_matrix4", p.read_matrix4(a["arr"]), [float(i) for i in range(16)])
    check("read_array uint8: lista", p.read_array(a["text"], "uint8", 2), [ord("P"), ord("E")])
    check("read_string UTF16", p.read_string(a["wide"], 10, encoding="UTF16"), "Olá, 世界")
    p.write_string(w, "abc", encoding="utf8")
    check("write_string utf8", p.read_string(w, 8), "abc")
    check("scan com modulo", p.scan(hexa(magic), MODULE), base)
    # o write_bytes acima trocou o padrao por AA BB CC
    check("scan_all com faixa", p.scan_all("AA BB CC", start=a["patt"], size=64), [a["patt"] + 1])
    p.write_bool(w, True)
    check("write_bool", (p.read_bool(w), p.read_uint8(w)), (True, 1))
    for name, fn in [("tipo desconhecido", lambda: p.read_array(w, "int", 1)),
                     ("write_array tipo desconhecido", lambda: p.write_array(w, "int", [1])),
                     ("tipo no read_many", lambda: p.read_many([w], "f32")),
                     ("bytes sem size", lambda: p.read_many([w], "bytes")),
                     ("size sem bytes", lambda: p.read_many([w], "int32", 4)),
                     ("encoding desconhecido", lambda: p.read_string(w, 4, "latin-1")),
                     ("encoding na escrita", lambda: p.write_string(w, "a", encoding="ascii")),
                     ("scan modulo e faixa", lambda: p.scan("90", MODULE, start=w, size=4)),
                     ("scan so start", lambda: p.scan("90", start=w)),
                     ("scan so size", lambda: p.scan_all("90", size=4)),
                     ("scan modulo e prot", lambda: p.scan_all("90", MODULE, prot="rw-"))]:
        try:
            fn(); check(name, "sem excecao", "ValueError")
        except ValueError as e:
            check(name, "ValueError", "ValueError"); print(f"        -> {e}")

    print("\n-- entidades (Struct) --")
    E = a["ents"]
    S = pk.Struct({"next": (0, "pointer"), "id": (8, "uint32"), "hp": (12, "int32"),
                   "hp_pct": (16, "float32"), "alive": (20, "bool"), "pos": (24, "vector3"),
                   "name": (36, "string", 16), "pname": (56, "pointer_string"),
                   "gcc": (64, "gcc_string"), "dono": (80, "msvc_string")})
    check("Struct len/names", (len(S), S.names[:3]), (10, ["next", "id", "hp"]))
    e0 = p.read_struct(E, S)
    check("read_struct", {k: e0[k] for k in ("id", "hp", "alive", "pos", "name", "pname", "gcc", "dono")},
          {"id": 100, "hp": 35, "alive": True, "pos": (0.5, 0.0, 0.0), "name": "Pikachu",
           "pname": "PIKACHU", "gcc": "Pikachu", "dono": "Ash"})
    check("read_struct float32/_address", (round(e0["hp_pct"], 2), e0["_address"], e0["next"]), (0.7, E, E + 112))
    names = lambda ds: [d and d["name"] for d in ds]
    check("read_structs", names(p.read_structs([E + 224, E, E + 112], S)), ["Bulbasaur", "Pikachu", "Charmander"])
    check("msvc_string longa", p.read_struct(E + 112, S)["dono"], "Professor Carvalho")
    check("read_structs skip", names(p.read_structs([E, 0x10, E + 224], S, errors="skip")), ["Pikachu", None, "Bulbasaur"])
    arr = p.read_struct_array(E, S, 3, 112)
    check("read_struct_array", ([d["id"] for d in arr], arr[2]["_address"]), ([100, 101, 102], E + 224))
    check("read_struct_array 0", p.read_struct_array(E, S, 0, 112), [])
    check("walk", names(p.walk(E, S, "next")), ["Pikachu", "Charmander", "Bulbasaur"])
    check("walk limit/end", (names(p.walk(E, S, "next", limit=2)), names(p.walk(E, S, "next", end=E + 224))),
          (["Pikachu", "Charmander"], ["Pikachu", "Charmander"]))
    # campos fora de ordem e com buraco no comeco: o mapa nao precisa comecar no 0
    small = pk.Struct({"hp": (12, "int32"), "id": (8, "uint32"), "raw": (36, "bytes", 4), "c": (36, "uint8")})
    check("Struct parcial", p.read_struct(E + 112, small), {"hp": 39, "id": 101, "raw": b"Char", "c": 67, "_address": E + 112})
    check("Struct latin-1", p.read_struct(a["text"], pk.Struct({"t": (0, "string", 8)}, encoding="latin-1"))["t"], "PEEKMEM_")
    check("Struct utf-16", p.read_struct(a["wide"], pk.Struct({"t": (0, "string", 16)}, encoding="utf-16"))["t"], "Olá, 世界")
    ps = pk.Struct({"p": (56, "pointer_string", 4)})
    check("pointer_string max", p.read_struct(E, ps)["p"], "PIKA")

    p.write_struct(E + 224, S, hp=-7, hp_pct=0.25, alive=False, pos=(1.0, 2.0, 3.0), name="Venusaur", id=7)
    e2 = p.read_struct(E + 224, S)
    check("write_struct", (e2["hp"], e2["hp_pct"], e2["alive"], e2["pos"], e2["name"], e2["id"], e2["gcc"]),
          (-7, 0.25, False, (1.0, 2.0, 3.0), "Venusaur", 7, "Bulbasaur"))
    p.write_struct(E + 224, S, next=E)  # vira um anel: walk para ao voltar ao primeiro
    check("walk anel", names(p.walk(E, S, "next")), ["Pikachu", "Charmander", "Venusaur"])
    check("walk anel do meio", names(p.walk(E + 112, S, "next")), ["Charmander", "Venusaur", "Pikachu"])
    p.write_struct(E + 224, S, next=0x10)  # aponta pro nada
    check("walk errors=stop", names(p.walk(E, S, "next", errors="stop")), ["Pikachu", "Charmander", "Venusaur"])
    try:
        p.walk(E, S, "next"); check("walk invalido", "sem excecao", "MemoryAccessError")
    except pk.MemoryAccessError:
        check("walk invalido", "MemoryAccessError", "MemoryAccessError")
    p.write_struct(E + 224, S, next=0)
    before = p.read_bytes(E, 112)
    for name, fn in [("Struct vazio", lambda: pk.Struct({})),
                     ("Struct tipo", lambda: pk.Struct({"a": (0, "int")})),
                     ("Struct string sem tamanho", lambda: pk.Struct({"a": (0, "string")})),
                     ("Struct int com tamanho", lambda: pk.Struct({"a": (0, "int32", 4)})),
                     ("Struct formato", lambda: pk.Struct({"a": 4})),
                     ("Struct _address", lambda: pk.Struct({"_address": (0, "int32")})),
                     ("Struct encoding", lambda: pk.Struct({"a": (0, "int32")}, encoding="ascii")),
                     ("write campo inexistente", lambda: p.write_struct(E, S, hp=1, mana=2)),
                     ("write string longa", lambda: p.write_struct(E, S, hp=1, name="x" * 16)),
                     ("write pointer_string", lambda: p.write_struct(E, S, pname="x")),
                     ("write sem campos", lambda: p.write_struct(E, S)),
                     ("write bytes tamanho", lambda: p.write_struct(E, small, raw=b"abc")),
                     ("walk next nao ponteiro", lambda: p.walk(E, S, "hp")),
                     ("walk next inexistente", lambda: p.walk(E, S, "prox")),
                     ("read_structs errors", lambda: p.read_structs([E], S, errors="x")),
                     ("stride 0", lambda: p.read_struct_array(E, S, 2, 0))]:
        try:
            fn(); check(name, "sem excecao", "ValueError")
        except ValueError as e:
            check(name, "ValueError", "ValueError"); print(f"        -> {e}")
    check("write recusado nao escreve", p.read_bytes(E, 112) == before, True)
    for name, fn in [("read_struct invalido", lambda: p.read_struct(0x10, S)),
                     ("read_structs c/ invalido", lambda: p.read_structs([E, 0x10], S)),
                     ("struct_array overflow", lambda: p.read_struct_array(E, S, 2**60, 2**10)),
                     ("struct_array gigante", lambda: p.read_struct_array(E, S, 2**40, 112)),
                     ("read_struct gigante", lambda: p.read_struct(E, pk.Struct({"b": (0, "bytes", 2**39)}))),
                     ("pointer_string gigante", lambda: p.read_struct(E, pk.Struct({"p": (56, "pointer_string", 2**39)}))),
                     ("read_structs gigante", lambda: p.read_structs([E], pk.Struct({"b": (0, "bytes", 2**39)}))),
                     ("write_struct invalido", lambda: p.write_struct(0x10, S, hp=1))]:
        try:
            fn(); check(name, "sem excecao", "MemoryAccessError")
        except pk.MemoryAccessError as e:
            check(name, "MemoryAccessError", "MemoryAccessError"); print(f"        -> {e}")

    print("\n-- nomes antigos sairam na 0.9.0 --")
    gone = ([f"read_{t}" for t in ("i8", "u8", "i16", "u16", "i32", "u32", "i64", "u64", "f32", "f64", "ptr", "ptr32",
                                     "vec3", "mat4", "wstring", "batch", "ptr_chain", "ptr_chain32", "array_f32", "batch_i32")]
            + ["write_i32", "write_f32", "write_vec3", "write_wstring", "write_batch", "list_modules", "aob_scan",
               "aob_scan_all", "aob_scan_module", "aob_scan_module_all", "aob_scan_regions", "aob_scan_regions_all",
               "from_name"])
    check("Process sem nomes antigos", [n for n in gone if hasattr(p, n)], [])
    check("pk sem nomes antigos", [n for n in ("open_process", "MemoryError", "key_pressed", "wait_key", "mouse_pos")
                                   if hasattr(pk, n)], [])
    try:
        p.read_string(a["text"], max=4); check("read_string(max=)", "sem excecao", "TypeError")
    except TypeError:
        check("read_string(max=)", "TypeError", "TypeError")

    print("\n-- erros nao sao silenciosos --")
    for name, fn in [("endereco invalido", lambda: p.read_int32(0x10)),
                     ("read_string gigante", lambda: p.read_string(a["text"], 2**60)),
                     ("read_string > isize", lambda: p.read_string(a["text"], 2**63)),
                     ("scan gigante",  lambda: p.scan("90", start=a["patt"], size=2**60)),
                     ("scan_all gigante", lambda: p.scan_all("90", start=a["patt"], size=2**60)),
                     ("_all generico demais", lambda: p.scan_all("00")),
                     ("_all prot invalida", lambda: p.scan_all("90", prot="abc")),
                     ("_all modulo ausente", lambda: p.scan_all("90", "nope.dll")),
                     ("prot invalida",     lambda: p.scan("90", prot="abc")),
                     ("scan modulo ausente", lambda: p.scan("90", "nope.dll")),
                     ("batch c/ invalido", lambda: p.read_many([a["i32"], 0x10, 0x20], "bytes", 4)),
                     ("batch fim do espaco", lambda: p.read_many([2**64-2, 2**64-1], "bytes", 4)),
                     ("batch overflow",    lambda: p.read_many([a["i32"]]*4, "bytes", 2**62)),
                     ("batch gigante",     lambda: p.read_many([a["i32"]]*2, "bytes", 2**60)),
                     ("array gigante",     lambda: p.read_array(a["arr"], "float32", 2**58)),
                     ("array overflow",    lambda: p.read_array(a["arr"], "float64", 2**62)),
                     ("array invalido",    lambda: p.read_array(0x10, "int32", 4)),
                     ("write_array invalido", lambda: p.write_array(0x10, "int32", [1, 2])),
                     ("read_string utf-16 gigante", lambda: p.read_string(a["wide"], 2**60, "utf-16")),
                     ("protect invalido",  lambda: p.protect(a["wbuf"], 8, "xyz")),
                     ("protect nao mapeado", lambda: p.protect(0x10, 8, "rw-")),
                     ("alloc zero",        lambda: p.alloc(0)),
                     ("free invalido",     lambda: p.free(0x10)),
                     ("modulo inexistente", lambda: p.module_base("nope.dll")),
                     ("processo pelo nome inexistente", lambda: pk.Process("nao_existe_xyz.exe")),
                     ("padrao invalido",    lambda: p.scan("ZZ", start=a["patt"], size=64))]:
        try:
            fn(); check(name, "sem excecao", "MemoryAccessError")
        except pk.MemoryAccessError as e:
            check(name, type(e).__name__, "MemoryAccessError")
            print(f"        -> {e}")

    try:
        pk.Process(999999); check("pid inexistente", "sem excecao", "MemoryAccessError")
    except pk.MemoryAccessError:
        check("pid inexistente", "MemoryAccessError", "MemoryAccessError")

    check("pid_by_name(None)", pk.pid_by_name("nao_existe_xyz"), None)
    proc.terminate(); proc.wait(); time.sleep(0.3)
    try:
        p.scan(SIG); check("processo morto", "sem excecao", "MemoryAccessError")
    except pk.MemoryAccessError as e:
        check("processo morto", "MemoryAccessError", "MemoryAccessError")
        print(f"        -> {e}")
finally:
    proc.terminate(); proc.wait()

print(f"\n{'='*52}\nRESULTADO: {ok} passaram, {fail} falharam\n{'='*52}")
sys.exit(1 if fail else 0)

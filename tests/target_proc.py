import ctypes, json, os, sys, time

# valores plantados na memoria, com referencias mantidas vivas
f32   = ctypes.c_float(123.456)
i32   = ctypes.c_int32(1337)
u8    = ctypes.c_uint8(200)
vec3  = (ctypes.c_float * 3)(1.5, -2.5, 3.5)
text  = ctypes.create_string_buffer(b"PEEKMEM_HELLO")
patt  = ctypes.create_string_buffer(b"\x00\x48\x8b\x05\xde\xad\xbe\xef\x11", 9)

# cadeia de ponteiros: p1 -> p2 -> val
val = ctypes.c_int32(4242)
p2  = ctypes.c_void_p(ctypes.addressof(val))
p1  = ctypes.c_void_p(ctypes.addressof(p2))

# vetor grande pro teste de batch (passa de 1024 enderecos e de 64 KB)
arr = (ctypes.c_float * 20000)(*range(20000))

# assinatura que so existe neste endereco: como ints, nao aparece em constantes
sig = (ctypes.c_uint64 * 2)(0x1122334455667788, 0x99AABBCCDDEEFF01)
# tres copias de outra assinatura, pros scans _all
many = (ctypes.c_uint64 * 6)(*[0x0F1E2D3C4B5A6978, 0x8796A5B4C3D2E1F0] * 3)
wbuf = (ctypes.c_uint8 * 64)()
wide = ctypes.create_unicode_buffer("Olá, 世界")

info = {
    "pid":   os.getpid(),
    "f32":   ctypes.addressof(f32),
    "i32":   ctypes.addressof(i32),
    "u8":    ctypes.addressof(u8),
    "vec3":  ctypes.addressof(vec3),
    "text":  ctypes.addressof(text),
    "patt":  ctypes.addressof(patt),
    "arr":   ctypes.addressof(arr),
    "sig":   ctypes.addressof(sig),
    "many":  ctypes.addressof(many),
    "wbuf":  ctypes.addressof(wbuf),
    "wide":  ctypes.addressof(wide),
    "chain": ctypes.addressof(p1),
}
with open(sys.argv[1], "w") as fh:
    json.dump(info, fh)

# fica vivo e reporta o que ELE ve no proprio f32 (prova de escrita real)
status = sys.argv[2]
for _ in range(300):
    with open(status, "w") as fh:
        fh.write(repr(round(f32.value, 3)))
    time.sleep(0.05)

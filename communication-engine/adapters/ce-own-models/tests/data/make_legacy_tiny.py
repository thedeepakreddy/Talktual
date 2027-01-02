# Writes a tiny checkpoint in PyTorch's legacy (non-zip) layout without
# PyTorch: stand-in modules named like torch's give the same pickle globals.
import sys, types, pickle, struct, collections
torch = types.ModuleType("torch"); utils = types.ModuleType("torch._utils")
class FloatStorage: pass
FloatStorage.__module__ = "torch"; FloatStorage.__qualname__ = "FloatStorage"
torch.FloatStorage = FloatStorage
class Storage:
    def __init__(self, key, n): self.key, self.n = key, n
def _rebuild_tensor_v2(*a): pass
_rebuild_tensor_v2.__module__ = "torch._utils"
utils._rebuild_tensor_v2 = _rebuild_tensor_v2
sys.modules["torch"] = torch; sys.modules["torch._utils"] = utils; torch._utils = utils
class T:
    def __init__(self, st, off, size, stride): self.a = (st, off, size, stride, False, collections.OrderedDict())
    def __reduce__(self): return (_rebuild_tensor_v2, self.a)
class P(pickle.Pickler):
    def persistent_id(self, o):
        if isinstance(o, Storage): return ("storage", FloatStorage, o.key, "cpu", o.n)
        return None
s0, s1 = Storage("0", 6), Storage("1", 2)
state = collections.OrderedDict([("a.weight", T(s0, 0, (2, 3), (3, 1))), ("tied", T(s0, 0, (2, 3), (3, 1))), ("b.bias", T(s1, 0, (2,), (1,)))])
out = open(sys.argv[1], "wb")
pickle.dump(0x1950a86a20f9469cfc6c, out, protocol=2)
pickle.dump(1001, out, protocol=2)
pickle.dump({"protocol_version": 1001, "little_endian": True}, out, protocol=2)
P(out, protocol=2).dump(state)
pickle.dump(["0", "1"], out, protocol=2)
for vals in ([1, 2, 3, 4, 5, 6], [0.5, -0.25]):
    out.write(struct.pack("<q", len(vals))); out.write(struct.pack("<%df" % len(vals), *vals))
out.close()

"""Exclusive warm CPU samples. Pass engine (exact/hermes), symbols.py JSON, and source revision."""
from collections import Counter
from functools import cache
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ENGINE, TRACE, REVISION = sys.argv[1:]
DISPATCH = "decode, dispatch and unresolved inline work"
REG = "registers and frame traffic"
PROP = "property machinery"
CALL = "calls and returns"
GC = "collection"
ALLOC = "allocation and rooting"
CLOSURE = "closures, environments and generators"
FUEL = "fuel, work and heap charge"
TAG = "explicit type and range tests"
HANDLE = "handle, page and reference access"
KEY = "keys and strings"
NATIVE = "native built-ins"
OTHER = "other"

def operation(name):
    if re.search("Cell|Upvalue|Environment|Closure|Generator|Local|Yield|Suspend|Resume", name):
        return CLOSURE
    if re.search("Call|Construct|Return|^Ret$", name):
        return CALL
    if re.search("(^New|^Create).*(Object|Array|This)", name):
        return ALLOC
    if re.search("Property|ById|ByVal|BySlot|ByIndex|Prop$|Elem$|Own|^IsIn|InstanceOf|PrivateIs", name):
        return PROP
    if re.search("Move?|LoadParam|LoadConst|Load(Int|Global|Undef|Bool|Null)|StoreGlobal", name):
        return REG
    if re.search("TypeOf|CheckBinding|Object$|ThrowIf|IsObject|ToNumeric", name):
        return TAG
    if "Fuel" in name:
        return FUEL
    return DISPATCH

@cache
def lines(path):
    if ENGINE == "hermes":
        return (Path(os.environ["TMPDIR"]) / "hermes-src/lib/VM/Interpreter.cpp").read_text().splitlines()
    return subprocess.check_output(["git", "show", f"{REVISION}:js/{path}"], text=True).splitlines()

@cache
def interpreter(path, number):
    source = lines(path)
    if number < 1 or number > len(source):
        return DISPATCH
    line = source[number - 1].strip()
    if ENGINE == "hermes":
        if line == "DISPATCH;" or number < 1086:
            return DISPATCH
        for line in reversed(source[:number]):
            match = re.search(r'^\s*(?:CASE(?:_OUTOFLINE)?|LOAD_CONST|BINOP|CONDOP)\((\w+)', line)
            if match:
                return operation(match[1])
        return DISPATCH
    if path.endswith("vm.rs") and any(fragment in line for fragment in
            ["self.remaining", "self.spend(", "extra += fuel"]):
        return FUEL
    if any(fragment in line for fragment in ["let reg = |", "let regs = &", "regs[a] = v;",
            "regs[dest] = value", "let f = self.frames.last()", "let (func, base, closure)"]):
        return REG
    span = path.endswith("dispatch.rs") and 244 <= number < next(
        i for i, text in enumerate(source, 1) if text.startswith("/// Word `i`"))
    execute = path.endswith("vm.rs") and number >= 617
    if span or execute:
        for arm in reversed(source[:number]):
            match = re.match(r'^ {12}([A-Z][\w |]+)(?: if .*?)? =>', arm)
            if match:
                return operation(match[1].title().replace("_", "") if match[1].isupper() else match[1])
    return DISPATCH

@cache
def exact(func, path, number):
    if not path.startswith("vm/src/") and not path.startswith("vm-api/src/"):
        if "exact_js_builtins" in func:
            return NATIVE
        return None
    file = Path(path).stem
    if file == "heap":
        if "charge" in func or "additional" in func:
            return FUEL
        if 299 <= number <= 362 or "word_at" in func or "set_word" in func:
            return HANDLE
        if "type_error" in func:
            return TAG
        return ALLOC
    if file in {"work", "cap_tests"} or re.search("(?:^|::)(spend|charge|charged_bytes|slot_charge|pay_work)\\b", func):
        return FUEL
    if path == "vm-api/src/bytecode.rs":
        return DISPATCH
    if path == "vm/src/value.rs":
        if re.search(r"(?:^|::)(native|core_operation|builtin)\b", func):
            return NATIVE
        if re.search(r"(?:^|::)(decode|as_number|number|as_bool|core_id|typed_id|intl_id|reference|"
                     r"handle_id|is_object|valid_immediate)\b", func):
            return TAG
        # Constructing or copying a tagged word inherits the caller's purpose.
        return None
    if re.search("(?:^|::)(kind_matches|kind|builtin_truthy|numeric)\\b", func):
        return TAG
    if re.search("(?:^|::)(frame|pop|store_call|stack_text)\\b", func):
        return REG
    if re.search("(?:^|::)(record|root|ensure|ensure_roots|root_all|reserve|text)\\b", func):
        return ALLOC
    if file in {"string", "strings"} or re.search("constant_string|name_string|to_property_key|element_index|key_equal|equal_bytes", func):
        return KEY
    if file in {"vm", "dispatch", "verify"}:
        if re.search("return_segment|constructor_result|special_return|unwind_throw", func):
            return CALL
        if (func == "word" or func.endswith("::word")) or "record_word" in func:
            return HANDLE
        return interpreter(path, number)
    if path == "vm/src/bytecode.rs":
        if number < 40 or 262 <= number <= 291:
            return KEY
        if 254 <= number <= 258 or 301 <= number < 326:
            return TAG
        if 293 <= number <= 300:
            return ALLOC
        if number < 326:
            return PROP
        for arm in reversed(lines(path)[:number]):
            match = re.match(r'^ {12}([A-Z][\w |]+) =>', arm)
            if match:
                return operation(match[1])
        return DISPATCH
    if file in {"ic", "properties", "object", "shape", "internal_methods", "descriptors", "seam", "intrinsics", "views"}:
        return PROP
    if file in {"suspension", "generators", "asynchronous"}:
        return CLOSURE
    if file == "call" or re.search("(?:^|::)(dispatch_call|construct|constructor_frame|callback)", func):
        return CALL
    if file == "lib" and re.search("(?:^|::)(word|first_word)", func):
        return HANDLE
    if file in {"arrays", "iter", "functions", "classes", "core_builtin", "iterator_helpers", "collections", "array_iteration", "array_mutation"}:
        return NATIVE
    return None

@cache
def hermes(func, path, number):
    file = Path(path).name
    if file == "Interpreter.cpp" and "interpretFunction" in func:
        return interpreter(path, number)
    if re.search("PointerBase|CompressedPointer|GCPointer|BasedPointer", file):
        return HANDLE
    if re.search("Casting.h|CellKind.h", file) or re.search("toBoolean|matchTypeOfIs", func):
        return TAG
    if "HermesValue" in file:
        if re.search(r"(?:^|::)(?:is[A-Z]|get(?:E?Tag)|getNumber|encode)", func):
            return TAG
        if "getPointer" in func:
            return HANDLE
        # A plain word move can store into a register or into an object.
        # Its caller names the operation.
        return None
    if re.search("IdentifierTable|StringPrimitive|StringView|SymbolID|StringRef", file):
        return KEY
    if re.search("Environment|Generator", file) or re.search("Generator|[Cc]losure", func):
        return CLOSURE
    if re.search("StackFrame|RegisterStack|StackOverflow", file) or "AllocStack" in func:
        return REG
    if re.search("getBy|GetBy|PutBy|putBy|Descriptor|[Pp]roperty|HiddenClass|JSObject::(get|put|define|has|set)|instanceOf", func):
        return PROP
    if re.search("alloc|::create|[Cc]reateObject|GCScope|GCRoot", func):
        return ALLOC
    if re.search("NativeFunction|Callable|BoundFunction|StackOverflow", file):
        return CALL
    if "/JSLib/" in path or re.search("caseIterator|JSArray::|HermesInternal", func):
        return NATIVE
    if "Interpreter" in func or file == "Inst.h":
        return DISPATCH
    return None

def classify(frames):
    if ENGINE == "exact":
        if any(f["s"] == "vm/src/gc.rs" for f in frames):
            return GC
        classify_frame = exact
    else:
        if any(re.search("HadesGC::(youngGenCollection|collect|evacuate|scan|sweep)|EvacAcceptor|MarkAcceptor", f["f"]) for f in frames):
            return GC
        classify_frame = hermes
    for frame in frames:
        group = classify_frame(frame["f"], frame["s"], frame["l"])
        if group is not None:
            return group
    return OTHER

stacks = json.loads(Path(TRACE).read_text())
# The first quarter contains module startup and at least one complete call.
# Each profile is many calls in one process on the reading's CPU.
counts = Counter(classify(stack) for stack in stacks[len(stacks) // 4:])
print("category\tsamples\tpercent")
for category, n in counts.most_common():
    print(f"{category}\t{n}\t{100*n/counts.total():.3f}")

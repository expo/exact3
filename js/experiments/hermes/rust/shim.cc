// The C side of the Rust driver: rows built from columns Rust owns, and rows
// read back into buffers Rust owns. Nothing here copies a column; strings are
// copied once, into or out of the engine.

#include <hermes/hermes.h>
#include <jsi/instrumentation.h>
#include <jsi/jsi.h>
#ifdef HERMES_COLUMNS
#include <hermes/hermes_columns.h>
#endif

#include <cstdint>
#include <cstring>
#include <functional>
#include <memory>
#include <string>
#include <vector>

using namespace facebook;

extern "C" {
struct J2Field {
  const char *name;
  size_t name_len;
  uint8_t kind; // 0 number, 1 string, 2 object
  uint32_t children;
};
struct J2Str {
  const uint8_t *bytes;
  const uint32_t *offsets; // rows + 1, bytes
  const uint32_t *offsets16; // rows + 1, UTF-16 units (equal to offsets when ascii)
  uint8_t ascii;
};
struct J2Cols {
  size_t rows;
  const double *const *nums;
  const J2Str *strs;
};
/// Where rows come back: `numbers` returns Rust storage for `rows` values of
/// a number column; `string` appends one row's UTF-8 to a string column.
struct J2Sink {
  void *ctx;
  double *(*numbers)(void *ctx, size_t col, size_t rows);
  void (*string)(void *ctx, size_t col, const uint8_t *p, size_t n);
  uint32_t *(*offsets16)(void *ctx, size_t col, size_t rows); // rows + 1
  /// A whole string column at once: UTF-8 bytes and rows + 1 end offsets.
  void (*column)(void *ctx, size_t col, const uint8_t *bytes, size_t nbytes, const uint32_t *offsets, size_t rows);
};
typedef void (*J2Release)(void *);
}

namespace {

struct Node {
  std::string name;
  uint8_t kind;
  std::vector<Node> kids;
  int col = -1;
};

void appendUtf8(std::string &out, const char16_t *p, size_t n) {
  for (size_t i = 0; i < n; i++) {
    uint32_t cp = p[i];
    if (cp >= 0xd800 && cp < 0xdc00 && i + 1 < n) cp = 0x10000 + ((cp - 0xd800) << 10) + (p[++i] - 0xdc00);
    if (cp < 0x80) out += char(cp);
    else if (cp < 0x800) { out += char(0xc0 | cp >> 6); out += char(0x80 | (cp & 63)); }
    else if (cp < 0x10000) { out += char(0xe0 | cp >> 12); out += char(0x80 | (cp >> 6 & 63)); out += char(0x80 | (cp & 63)); }
    else { out += char(0xf0 | cp >> 18); out += char(0x80 | (cp >> 12 & 63)); out += char(0x80 | (cp >> 6 & 63)); out += char(0x80 | (cp & 63)); }
  }
}

// Rust memory as an ArrayBuffer: the engine calls `release` when the buffer
// is collected, which drops Rust's reference.
struct RustBuffer final : jsi::MutableBuffer {
  uint8_t *p;
  size_t n;
  void *ctx;
  J2Release release;
  RustBuffer(void *data, size_t len, void *c, J2Release r) : p((uint8_t *)data), n(len), ctx(c), release(r) {}
  ~RustBuffer() override { release(ctx); }
  size_t size() const override { return n; }
  uint8_t *data() override { return p; }
};

struct Handle {
  std::unique_ptr<facebook::hermes::HermesRuntime> rt = facebook::hermes::makeHermesRuntime();
  std::vector<Node> fields;
  std::vector<jsi::PropNameID> names;
  int nnum = 0, nstr = 0;
  std::unique_ptr<jsi::Function> make;
#ifdef HERMES_COLUMNS
  std::unique_ptr<facebook::hermes::columns::Shape> shape;
#endif
  std::string error;

  jsi::Function fn(const char *n) { return rt->global().getPropertyAsFunction(*rt, n); }

  void number(std::vector<Node> &fs) {
    for (auto &f : fs) {
      names.push_back(jsi::PropNameID::forAscii(*rt, f.name));
      if (f.kind == 0) f.col = nnum++;
      else if (f.kind == 1) f.col = nstr++;
      else number(f.kids);
    }
  }

  jsi::Object row(const std::vector<Node> &fs, const J2Cols &c, size_t i, size_t &name) {
    auto &r = *rt;
    jsi::Object o(r);
    for (auto &f : fs) {
      auto &pn = names[name++];
      if (f.kind == 0) o.setProperty(r, pn, c.nums[f.col][i]);
      else if (f.kind == 1) {
        const J2Str &s = c.strs[f.col];
        const char *p = (const char *)s.bytes + s.offsets[i];
        size_t n = s.offsets[i + 1] - s.offsets[i];
        if (s.ascii) o.setProperty(r, pn, jsi::String::createFromAscii(r, p, n));
        else o.setProperty(r, pn, jsi::String::createFromUtf8(r, (const uint8_t *)p, n));
      } else o.setProperty(r, pn, row(f.kids, c, i, name));
    }
    return o;
  }
  jsi::Array rows(const J2Cols &c) {
    jsi::Array a(*rt, c.rows);
    for (size_t i = 0; i < c.rows; i++) {
      size_t name = 0;
      a.setValueAtIndex(*rt, i, row(fields, c, i, name));
    }
    return a;
  }

  void read(const std::vector<Node> &fs, const jsi::Object &o, double *const *nums, J2Sink &sink, size_t i,
            size_t &name, std::string &tmp) {
    auto &r = *rt;
    for (auto &f : fs) {
      jsi::Value v = o.getProperty(r, names[name++]);
      if (f.kind == 0) {
        if (!v.isNumber()) throw std::runtime_error("row " + std::to_string(i) + " field " + f.name + ": expected a number");
        nums[f.col][i] = v.getNumber();
      } else if (f.kind == 1) {
        if (!v.isString()) throw std::runtime_error("row " + std::to_string(i) + " field " + f.name + ": expected a string");
        auto take = [&](bool ascii, const void *data, size_t n) {
          if (ascii) sink.string(sink.ctx, f.col, (const uint8_t *)data, n);
          else {
            tmp.clear();
            appendUtf8(tmp, (const char16_t *)data, n);
            sink.string(sink.ctx, f.col, (const uint8_t *)tmp.data(), tmp.size());
          }
        };
        v.getString(r).getStringData(r, take);
      } else {
        if (!v.isObject()) throw std::runtime_error("row " + std::to_string(i) + " field " + f.name + ": expected an object");
        read(f.kids, v.getObject(r), nums, sink, i, name, tmp);
      }
    }
  }
  void readAll(const jsi::Value &v, J2Sink &sink) {
    auto &r = *rt;
    jsi::Array a = v.asObject(r).asArray(r);
    size_t n = a.size(r);
    std::vector<double *> nums(nnum);
    for (int k = 0; k < nnum; k++) nums[k] = sink.numbers(sink.ctx, k, n);
    std::string tmp;
    for (size_t i = 0; i < n; i++) {
      size_t name = 0;
      read(fields, a.getValueAtIndex(r, i).getObject(r), nums.data(), sink, i, name, tmp);
    }
  }

  // Columns as typed arrays over Rust memory and one string per column.
  void columnArgs(const J2Cols &c, void *keep, J2Release retain, J2Release release, jsi::Array &N, jsi::Array &S,
                  jsi::Array &O) {
    auto &r = *rt;
    auto ext = [&](const void *p, size_t bytes, const char *kind) {
      retain(keep);
      jsi::ArrayBuffer ab(r, std::make_shared<RustBuffer>((void *)p, bytes, keep, release));
      return make->call(r, ab, jsi::String::createFromAscii(r, kind)).getObject(r);
    };
    for (int k = 0; k < nnum; k++) N.setValueAtIndex(r, k, ext(c.nums[k], c.rows * 8, "f64"));
    for (int k = 0; k < nstr; k++) {
      const J2Str &s = c.strs[k];
      size_t len = s.offsets[c.rows];
      if (s.ascii) S.setValueAtIndex(r, k, jsi::String::createFromAscii(r, (const char *)s.bytes, len));
      else S.setValueAtIndex(r, k, jsi::String::createFromUtf8(r, s.bytes, len));
      O.setValueAtIndex(r, k, ext(s.offsets16, (c.rows + 1) * 4, "u32"));
    }
  }
  // Rows the module holds, written by script into Rust's number columns.
  void writeBack(size_t n, jsi::Function &writer, const jsi::Value *rowsArg, J2Sink &sink) {
    auto &r = *rt;
    jsi::Array N(r, nnum), O(r, nstr);
    auto noop = [](void *) {};
    std::vector<uint32_t *> o16(nstr);
    for (int k = 0; k < nnum; k++) {
      double *p = sink.numbers(sink.ctx, k, n);
      jsi::ArrayBuffer ab(r, std::make_shared<RustBuffer>(p, n * 8, nullptr, noop));
      N.setValueAtIndex(r, k, make->call(r, ab, jsi::String::createFromAscii(r, "f64")));
    }
    for (int k = 0; k < nstr; k++) {
      o16[k] = sink.offsets16(sink.ctx, k, n);
      jsi::ArrayBuffer ab(r, std::make_shared<RustBuffer>(o16[k], (n + 1) * 4, nullptr, noop));
      O.setValueAtIndex(r, k, make->call(r, ab, jsi::String::createFromAscii(r, "u32")));
    }
    jsi::Value joinedV = rowsArg ? writer.call(r, *rowsArg, N, O) : writer.call(r, N, O);
    jsi::Array joined = joinedV.asObject(r).asArray(r);
    std::string tmp;
    for (int k = 0; k < nstr; k++) {
      jsi::String js = joined.getValueAtIndex(r, k).getString(r);
      auto take = [&](bool ascii, const void *data, size_t) {
        for (size_t i = 0; i < n; i++) {
          uint32_t a = o16[k][i], b = o16[k][i + 1];
          if (ascii) sink.string(sink.ctx, k, (const uint8_t *)data + a, b - a);
          else {
            tmp.clear();
            appendUtf8(tmp, (const char16_t *)data + a, b - a);
            sink.string(sink.ctx, k, (const uint8_t *)tmp.data(), tmp.size());
          }
        }
      };
      js.getStringData(r, take);
    }
  }

#ifdef HERMES_COLUMNS
  jsi::Array created(const J2Cols &c) {
    std::vector<facebook::hermes::columns::StringColumn> s;
    for (int k = 0; k < nstr; k++) s.push_back({c.strs[k].bytes, c.strs[k].offsets, c.strs[k].ascii != 0});
    return facebook::hermes::columns::createObjects(*rt, *shape, c.rows, c.nums, s.data());
  }
  void readPatched(const jsi::Value &v, J2Sink &sink) {
    auto &r = *rt;
    jsi::Array a = v.asObject(r).asArray(r);
    size_t n = a.size(r);
    std::vector<double *> nums(nnum);
    for (int k = 0; k < nnum; k++) nums[k] = sink.numbers(sink.ctx, k, n);
    std::vector<std::vector<uint8_t>> bytes(nstr);
    std::vector<std::vector<uint32_t>> offs(nstr);
    std::vector<facebook::hermes::columns::StringSink> sinks;
    for (int k = 0; k < nstr; k++) sinks.push_back({&bytes[k], &offs[k]});
    facebook::hermes::columns::readObjects(r, *shape, a, n, nums.data(), sinks.data());
    // One copy of each column into Rust's vectors.
    for (int k = 0; k < nstr; k++)
      sink.column(sink.ctx, k, bytes[k].data(), bytes[k].size(), offs[k].data(), n);
  }
#endif
};

template <typename F> int guard(Handle *h, F f) {
  try {
    f();
    return 0;
  } catch (const std::exception &e) {
    h->error = e.what();
    return 1;
  }
}

} // namespace

extern "C" {

void *j2_open(const uint8_t *script, size_t len, const J2Field *f, size_t nf) {
  auto *h = new Handle();
  std::string bytes((const char *)script, len);
  h->rt->evaluateJavaScript(std::make_shared<jsi::StringBuffer>(std::move(bytes)), "j2.hbc");
  h->rt->evaluateJavaScript(
      std::make_shared<jsi::StringBuffer>(
          "globalThis.__make=function(b,c){return c==='f64'?new Float64Array(b):new Uint32Array(b)}"),
      "make.js");
  h->make = std::make_unique<jsi::Function>(h->fn("__make"));
  // Preorder fields into a tree.
  size_t i = 0;
  std::function<std::vector<Node>(size_t)> take = [&](size_t count) {
    std::vector<Node> out;
    for (size_t k = 0; k < count; k++) {
      const J2Field &x = f[i++];
      Node n{std::string(x.name, x.name_len), x.kind, {}};
      if (x.kind == 2) n.kids = take(x.children);
      out.push_back(std::move(n));
    }
    return out;
  };
  size_t top = 0;
  for (size_t k = 0, skip = 0; k < nf; k++) {
    if (skip) { skip--; if (f[k].kind == 2) skip += f[k].children; continue; }
    top++;
    if (f[k].kind == 2) skip = f[k].children;
  }
  h->fields = take(top);
  h->number(h->fields);
#ifdef HERMES_COLUMNS
  std::vector<facebook::hermes::columns::Field> cf;
  for (size_t k = 0; k < nf; k++)
    cf.push_back({std::string(f[k].name, f[k].name_len), (facebook::hermes::columns::Kind)f[k].kind, f[k].children});
  h->shape = std::make_unique<facebook::hermes::columns::Shape>(*h->rt, cf);
#endif
  return h;
}
void j2_close(void *p) { delete (Handle *)p; }
const char *j2_error(void *p) { return ((Handle *)p)->error.c_str(); }
void j2_collect(void *p) { ((Handle *)p)->rt->instrumentation().collectGarbage("j2"); }

int j2_prepare_out(void *p, const uint8_t *json, size_t len) {
  auto *h = (Handle *)p;
  return guard(h, [&] { h->fn("incomingJson").call(*h->rt, jsi::String::createFromUtf8(*h->rt, json, len)); });
}
int j2_check_in(void *p, const uint8_t *json, size_t len) {
  auto *h = (Handle *)p;
  bool ok = false;
  int s = guard(h, [&] { ok = h->fn("check").call(*h->rt, jsi::String::createFromUtf8(*h->rt, json, len)).getBool(); });
  return s ? s : ok ? 0 : 2;
}

// scheme: 0 per-property JSI, 1 columns read by script, 2 patched engine.
int j2_in(void *p, int scheme, const J2Cols *c, void *keep, J2Release retain, J2Release release) {
  auto *h = (Handle *)p;
  auto &r = *h->rt;
  return guard(h, [&] {
    if (scheme == 0) h->fn("incoming").call(r, h->rows(*c));
    else if (scheme == 1) {
      jsi::Array N(r, h->nnum), S(r, h->nstr), O(r, h->nstr);
      h->columnArgs(*c, keep, retain, release, N, S, O);
      h->fn("incomingCols").call(r, jsi::Value((double)c->rows), N, S, O);
    }
#ifdef HERMES_COLUMNS
    else if (scheme == 2) h->fn("incoming").call(r, h->created(*c));
#endif
    else throw std::runtime_error("scheme not built");
  });
}
int j2_out(void *p, int scheme, J2Sink *sink) {
  auto *h = (Handle *)p;
  auto &r = *h->rt;
  return guard(h, [&] {
    if (scheme == 0) h->readAll(h->fn("outgoing").call(r), *sink);
    else if (scheme == 1) {
      size_t n = (size_t)h->fn("outLen").call(r).getNumber();
      auto w = h->fn("outgoingCols");
      h->writeBack(n, w, nullptr, *sink);
    }
#ifdef HERMES_COLUMNS
    else if (scheme == 2) h->readPatched(h->fn("outgoing").call(r), *sink);
#endif
    else throw std::runtime_error("scheme not built");
  });
}
int j2_full(void *p, int scheme, const J2Cols *c, void *keep, J2Release retain, J2Release release, J2Sink *sink) {
  auto *h = (Handle *)p;
  auto &r = *h->rt;
  return guard(h, [&] {
    if (scheme == 0) h->readAll(h->fn("transform").call(r, h->rows(*c)), *sink);
    else if (scheme == 1) {
      jsi::Array N(r, h->nnum), S(r, h->nstr), O(r, h->nstr);
      h->columnArgs(*c, keep, retain, release, N, S, O);
      size_t n = (size_t)h->fn("transformCols").call(r, jsi::Value((double)c->rows), N, S, O).getNumber();
      auto w = h->fn("takePending");
      h->writeBack(n, w, nullptr, *sink);
    }
#ifdef HERMES_COLUMNS
    else if (scheme == 2) h->readPatched(h->fn("transform").call(r, h->created(*c)), *sink);
#endif
    else throw std::runtime_error("scheme not built");
  });
}
}

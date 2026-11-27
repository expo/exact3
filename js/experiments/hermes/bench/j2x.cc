// J2 over every way of moving records between host columns and Hermes.
//
// Host data is columnar, laid out as a Rust `Vec<f64>` per number field and a
// `Vec<u8>` arena plus `Vec<u32>` end offsets per string field. Each scheme
// moves it in (host columns -> the module holds rows), out (rows the module
// built -> fresh host columns) and through the full transform (in, J2's map,
// out). Every result is checked against the expected columns outside the
// timer.
//
// Usage: j2x <scheme> <shape: j2|wide> <rows> <trials>
// Prints one CSV line per timed sample: scheme,shape,rows,leg,ms.

#include <hermes/hermes.h>
#include <jsi/jsi.h>
#ifdef HERMES_COLUMNS
#include <hermes/hermes_columns.h>
#endif
#ifdef HERMES_ABI
#include <hermes_abi/hermes_abi.h>
#include <hermes_abi/hermes_vtable.h>
#endif

#include <charconv>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <functional>
#include <iterator>
#include <iostream>
#include <memory>
#include <sstream>
#include <string>
#include <string_view>
#include <vector>

using namespace facebook;
using Clock = std::chrono::steady_clock;

// ---- shapes and host columns ----------------------------------------------

enum class K { Num, Str, Obj };
struct Node {
  std::string name;
  K k;
  std::vector<Node> kids;
  int col = -1;
};
struct Shape {
  std::vector<Node> fields;
  int nnum = 0, nstr = 0;
  int bump = 0; // the number column the transform adds one to
};

void number(Shape &s, std::vector<Node> &fields) {
  for (auto &f : fields) {
    if (f.k == K::Num) f.col = s.nnum++;
    else if (f.k == K::Str) f.col = s.nstr++;
    else number(s, f.kids);
  }
}

Shape j2Shape() {
  Shape s;
  s.fields = {{"id", K::Num},   {"platform", K::Num}, {"minute", K::Num},
              {"line", K::Str}, {"station", K::Str},  {"notice", K::Str}};
  number(s, s.fields);
  s.bump = 2;
  return s;
}

// 26 leaves over two nested records: twelve numbers, eight strings, then
// place{lat, lon, name} and meta{rank, tag}.
Shape wideShape() {
  Shape s;
  for (int k = 0; k < 12; k++) s.fields.push_back({"n" + std::to_string(k), K::Num});
  for (int k = 0; k < 8; k++) s.fields.push_back({"s" + std::to_string(k), K::Str});
  s.fields.push_back({"place", K::Obj, {{"lat", K::Num}, {"lon", K::Num}, {"name", K::Str}}});
  s.fields.push_back({"meta", K::Obj, {{"rank", K::Num}, {"tag", K::Str}}});
  number(s, s.fields);
  s.bump = 0;
  return s;
}

struct StrCol {
  std::vector<uint8_t> bytes;
  std::vector<uint32_t> off{0};
  bool ascii = true;
  void push(std::string_view v) {
    for (unsigned char c : v) ascii &= c < 0x80;
    bytes.insert(bytes.end(), v.begin(), v.end());
    off.push_back(bytes.size());
  }
  std::string_view at(size_t i) const {
    return {reinterpret_cast<const char *>(bytes.data()) + off[i], off[i + 1] - off[i]};
  }
};
struct Cols {
  size_t n = 0;
  std::vector<std::vector<double>> num;
  std::vector<StrCol> str;
  Cols() = default;
  Cols(const Shape &s, size_t rows) : n(rows), num(s.nnum), str(s.nstr) {}
};
bool same(const Cols &a, const Cols &b) {
  if (a.n != b.n || a.num.size() != b.num.size() || a.str.size() != b.str.size()) return false;
  for (size_t c = 0; c < a.num.size(); c++)
    for (size_t i = 0; i < a.n; i++)
      if (a.num[c][i] != b.num[c][i]) return false;
  for (size_t c = 0; c < a.str.size(); c++)
    if (a.str[c].bytes != b.str[c].bytes || a.str[c].off != b.str[c].off) return false;
  return true;
}

Cols makeData(const std::string &shape, const Shape &s, size_t n, double shift) {
  Cols c(s, n);
  for (auto &v : c.num) v.resize(n);
  if (shape == "j2") {
    std::string notice;
    for (int j = 0; j < 14; j++) notice += "Next stop. ";
    notice += "Check signs.";
    std::string longNotice = notice + " ";
    for (size_t i = 0; i < n; i++) {
      c.num[0][i] = i;
      c.num[1][i] = 2;
      c.num[2][i] = i % 60 + shift;
      c.str[0].push("local");
      c.str[1].push("Central");
      c.str[2].push(i < 1799 ? longNotice : notice);
    }
    return c;
  }
  for (size_t i = 0; i < n; i++) {
    for (int k = 0; k < 12; k++) c.num[k][i] = i * (k + 1) + k / 4.0 + (k == 0 ? shift : 0);
    for (int k = 0; k < 8; k++) {
      std::string v = "field " + std::to_string(k) + " row " + std::to_string(i);
      if (k % 3 == 0) v += " with a longer description that runs on for a while";
      if (k == 7 && i % 16 == 0) v += " caf\xc3\xa9";
      c.str[k].push(v);
    }
    c.num[12][i] = 51.5 + i * 1e-4;
    c.num[13][i] = -0.12 - i * 1e-4;
    c.str[8].push("Stop " + std::to_string(i));
    c.num[14][i] = i % 7;
    c.str[9].push("m" + std::to_string(i % 13));
  }
  return c;
}

// ---- JSON (the product's path today) ----------------------------------------

void jsonString(std::string &o, std::string_view v) {
  o += '"';
  for (unsigned char ch : v) {
    if (ch == '"' || ch == '\\') { o += '\\'; o += ch; }
    else if (ch < 0x20) { char b[8]; snprintf(b, 8, "\\u%04x", ch); o += b; }
    else o += ch;
  }
  o += '"';
}
void jsonRow(std::string &o, const std::vector<Node> &fields, const Cols &c, size_t i) {
  o += '{';
  bool first = true;
  for (auto &f : fields) {
    if (!first) o += ',';
    first = false;
    jsonString(o, f.name);
    o += ':';
    if (f.k == K::Num) {
      char b[32];
      auto r = std::to_chars(b, b + 32, c.num[f.col][i]);
      o.append(b, r.ptr);
    } else if (f.k == K::Str) jsonString(o, c.str[f.col].at(i));
    else jsonRow(o, f.kids, c, i);
  }
  o += '}';
}
std::string toJson(const Shape &s, const Cols &c) {
  std::string o = "[";
  for (size_t i = 0; i < c.n; i++) {
    if (i) o += ',';
    jsonRow(o, s.fields, c, i);
  }
  return o + "]";
}

// A shape-directed reader of what JSON.stringify writes; it fails loudly.
struct JsonIn {
  const char *p, *e;
  [[noreturn]] void fail(const char *why) { throw std::runtime_error(std::string("json: ") + why); }
  void ws() { while (p < e && (*p == ' ' || *p == '\n' || *p == '\t' || *p == '\r')) p++; }
  void eat(char c) { ws(); if (p >= e || *p != c) fail("unexpected character"); p++; }
  bool peek(char c) { ws(); return p < e && *p == c; }
  void str(std::string &o) {
    eat('"');
    o.clear();
    while (true) {
      if (p >= e) fail("unterminated string");
      char c = *p++;
      if (c == '"') return;
      if (c != '\\') { o += c; continue; }
      char x = *p++;
      switch (x) {
        case 'n': o += '\n'; break;
        case 't': o += '\t'; break;
        case 'r': o += '\r'; break;
        case 'b': o += '\b'; break;
        case 'f': o += '\f'; break;
        case 'u': {
          unsigned cp = std::stoul(std::string(p, 4), nullptr, 16);
          p += 4;
          if (cp >= 0xd800 && cp < 0xdc00 && p + 6 <= e && p[0] == '\\' && p[1] == 'u') {
            unsigned lo = std::stoul(std::string(p + 2, 4), nullptr, 16);
            p += 6;
            cp = 0x10000 + ((cp - 0xd800) << 10) + (lo - 0xdc00);
          }
          if (cp < 0x80) o += char(cp);
          else if (cp < 0x800) { o += char(0xc0 | cp >> 6); o += char(0x80 | (cp & 63)); }
          else if (cp < 0x10000) { o += char(0xe0 | cp >> 12); o += char(0x80 | (cp >> 6 & 63)); o += char(0x80 | (cp & 63)); }
          else { o += char(0xf0 | cp >> 18); o += char(0x80 | (cp >> 12 & 63)); o += char(0x80 | (cp >> 6 & 63)); o += char(0x80 | (cp & 63)); }
          break;
        }
        default: o += x;
      }
    }
  }
  double num() {
    ws();
    double d;
    auto r = std::from_chars(p, e, d);
    if (r.ec != std::errc()) fail("bad number");
    p = r.ptr;
    return d;
  }
  std::string key, sval;
  void row(const std::vector<Node> &fields, Cols &c, size_t i) {
    eat('{');
    size_t seen = 0;
    while (!peek('}')) {
      if (seen) eat(',');
      str(key);
      eat(':');
      const Node *f = nullptr;
      for (auto &x : fields) if (x.name == key) { f = &x; break; }
      if (!f) fail("unknown key");
      if (f->k == K::Num) c.num[f->col][i] = num();
      else if (f->k == K::Str) { str(sval); c.str[f->col].push(sval); }
      else row(f->kids, c, i);
      seen++;
    }
    eat('}');
    if (seen != fields.size()) fail("missing key");
  }
};
Cols fromJson(const Shape &s, std::string_view text) {
  JsonIn in{text.data(), text.data() + text.size()};
  Cols c(s, 0);
  in.eat('[');
  size_t i = 0;
  while (!in.peek(']')) {
    if (i) in.eat(',');
    for (auto &v : c.num) v.push_back(0);
    in.row(s.fields, c, i);
    i++;
  }
  in.eat(']');
  c.n = i;
  return c;
}

// ---- generated script -------------------------------------------------------

struct Gen {
  const Shape &s;
  // An expression copying `r`'s fields, with the bump applied.
  std::string copy(const std::vector<Node> &fields, const std::string &r) {
    std::string o = "{";
    for (size_t i = 0; i < fields.size(); i++) {
      auto &f = fields[i];
      if (i) o += ",";
      o += f.name + ":";
      if (f.k == K::Obj) o += copy(f.kids, r + "." + f.name);
      else if (f.k == K::Num && f.col == s.bump) o += r + "." + f.name + "+1";
      else o += r + "." + f.name;
    }
    return o + "}";
  }
  // Eager reader: an object literal per row from typed arrays and big strings.
  std::string literal(const std::vector<Node> &fields) {
    std::string o = "{";
    for (size_t i = 0; i < fields.size(); i++) {
      auto &f = fields[i];
      if (i) o += ",";
      o += f.name + ":";
      if (f.k == K::Num) o += "n" + std::to_string(f.col) + "[i]";
      else if (f.k == K::Str) {
        auto c = std::to_string(f.col);
        o += "s" + c + ".substring(o" + c + "[i],o" + c + "[i+1])";
      } else o += literal(f.kids);
    }
    return o + "}";
  }
  std::string locals() {
    std::string o;
    for (int c = 0; c < s.nnum; c++) o += "const n" + std::to_string(c) + "=N[" + std::to_string(c) + "];";
    for (int c = 0; c < s.nstr; c++) {
      auto k = std::to_string(c);
      o += "const s" + k + "=S[" + k + "],o" + k + "=O[" + k + "];";
    }
    return o;
  }
  // Lazy views: one constructor per record, getters on its prototype.
  std::string views(const std::vector<Node> &fields, std::string name, std::string &defs) {
    std::string o = "function " + name + "(i){this._i=i}\n";
    for (auto &f : fields) {
      std::string get;
      if (f.k == K::Num) get = "return n" + std::to_string(f.col) + "[this._i]";
      else if (f.k == K::Str) {
        auto c = std::to_string(f.col);
        get = "const i=this._i;return s" + c + ".substring(o" + c + "[i],o" + c + "[i+1])";
      } else {
        std::string sub = name + "_" + f.name;
        o += views(f.kids, sub, defs);
        get = "return new " + sub + "(this._i)";
      }
      o += "Object.defineProperty(" + name + ".prototype,'" + f.name +
           "',{get(){" + get + "},enumerable:true});\n";
    }
    return o;
  }
  // Writer into host-owned typed arrays; strings joined per column.
  void writes(const std::vector<Node> &fields, const std::string &r, std::string &body) {
    for (auto &f : fields) {
      std::string v = r + "." + f.name;
      if (f.k == K::Num) {
        auto c = std::to_string(f.col);
        body += "{const v=" + v + ";if(typeof v!=='number')bad(i,'" + f.name + "');n" + c + "[i]=v}";
      } else if (f.k == K::Str) {
        auto c = std::to_string(f.col);
        body += "{const v=" + v + ";if(typeof v!=='string')bad(i,'" + f.name + "');p" + c + "[i]=v;e" + c +
                "+=v.length;o" + c + "[i+1]=e" + c + "}";
      } else {
        body += "{const q=" + v + ";if(typeof q!=='object'||q===null)bad(i,'" + f.name + "');";
        writes(f.kids, "q", body);
        body += "}";
      }
    }
  }
  std::string script(bool j2Bench) {
    std::string o = "\"use strict\";\nvar saved, pending;\n";
    o += "function incoming(rows){saved=rows}\nfunction outgoing(){return saved}\n";
    if (j2Bench)
      o += "function change(rows){return rows.map(r=>({id:r.id,platform:r.platform,minute:r.minute+1,"
           "line:r.line,station:r.station,notice:r.notice}))}\n";
    else
      o += "function change(rows){return rows.map(r=>(" + copy(s.fields, "r") + "))}\n";
    o += "function transform(rows){return change(rows)}\n";
    o += "function incomingJson(t){saved=JSON.parse(t)}\n";
    o += "function outgoingJson(){return JSON.stringify(saved)}\n";
    o += "function transformJson(t){return JSON.stringify(change(JSON.parse(t)))}\n";
    o += "function transformValue(v){return JSON.stringify(change(v))}\n";
    o += "function callee(){pending=change(saved)}\n";
    o += "function readCols(n,N,S,O){" + locals() + "const out=new Array(n);for(let i=0;i<n;i++){out[i]=" +
         literal(s.fields) + "}return out}\n";
    std::string defs;
    o += "function viewCols(n,N,S,O){" + locals() + "\n" + views(s.fields, "Row", defs) +
         "const out=new Array(n);for(let i=0;i<n;i++)out[i]=new Row(i);return out}\n";
    o += "function bad(i,f){throw new TypeError('row '+i+' field '+f+' has the wrong kind')}\n";
    std::string w;
    writes(s.fields, "r", w);
    std::string wl;
    for (int c = 0; c < s.nnum; c++) wl += "const n" + std::to_string(c) + "=N[" + std::to_string(c) + "];";
    for (int c = 0; c < s.nstr; c++) {
      auto k = std::to_string(c);
      wl += "const o" + k + "=O[" + k + "],p" + k + "=new Array(n);let e" + k + "=0;o" + k + "[0]=0;";
    }
    std::string joins = "return [";
    for (int c = 0; c < s.nstr; c++) joins += (c ? ",p" : "p") + std::to_string(c) + ".join('')";
    joins += "]";
    o += "function writeCols(rows,N,O){const n=rows.length;" + wl + "for(let i=0;i<n;i++){const r=rows[i];" + w +
         "}" + joins + "}\n";
    o += "function incomingCols(n,N,S,O){saved=readCols(n,N,S,O)}\n";
    o += "function incomingView(n,N,S,O){saved=viewCols(n,N,S,O)}\n";
    o += "function outLen(){return saved.length}\n";
    o += "function outgoingCols(N,O){return writeCols(saved,N,O)}\n";
    o += "function transformCols(n,N,S,O){pending=change(readCols(n,N,S,O));return pending.length}\n";
    o += "function transformView(n,N,S,O){pending=change(viewCols(n,N,S,O));return pending.length}\n";
    o += "function transformHeld(rows){pending=change(rows);return pending}\n";
    o += "function takePending(N,O){return writeCols(pending,N,O)}\n";
    o += "function pendingLen(){return pending.length}\n";
    o += "function check(t){const x=JSON.parse(t);const a=saved;if(a.length!==x.length)return false;"
         "const eq=(p,q)=>{for(const k in q){const u=p[k],v=q[k];if(typeof v==='object'){if(!eq(u,v))return false}"
         "else if(u!==v)return false}return true};for(let i=0;i<x.length;i++)if(!eq(a[i],x[i]))return false;return true}\n";
    o += "function nthKeys(i){return JSON.stringify(Object.keys(saved[i]))}\n";
    return o;
  }
};

// ---- the engine side ---------------------------------------------------------

struct HostBuf final : jsi::MutableBuffer {
  std::shared_ptr<void> owner;
  uint8_t *p;
  size_t n;
  HostBuf(std::shared_ptr<void> o, void *d, size_t len) : owner(std::move(o)), p((uint8_t *)d), n(len) {}
  size_t size() const override { return n; }
  uint8_t *data() override { return p; }
};

jsi::Object external(jsi::Runtime &rt, std::shared_ptr<void> owner, void *data, size_t bytes, const char *ctor,
                     jsi::Function &make) {
  jsi::ArrayBuffer ab(rt, std::make_shared<HostBuf>(owner, data, bytes));
  return make.call(rt, ab, jsi::String::createFromAscii(rt, ctor)).asObject(rt);
}

// Converts UTF-16 offsets for a non-ASCII column; ASCII columns pass through.
std::vector<uint32_t> utf16Offsets(const StrCol &c) {
  std::vector<uint32_t> o(c.off.size());
  uint32_t u = 0;
  o[0] = 0;
  for (size_t i = 0; i + 1 < c.off.size(); i++) {
    for (uint32_t b = c.off[i]; b < c.off[i + 1]; b++) {
      uint8_t ch = c.bytes[b];
      if ((ch & 0xc0) != 0x80) u += ch >= 0xf0 ? 2 : 1;
    }
    o[i + 1] = u;
  }
  return o;
}

void appendUtf8(std::vector<uint8_t> &out, const char16_t *p, size_t n) {
  for (size_t i = 0; i < n; i++) {
    uint32_t cp = p[i];
    if (cp >= 0xd800 && cp < 0xdc00 && i + 1 < n) cp = 0x10000 + ((cp - 0xd800) << 10) + (p[++i] - 0xdc00);
    if (cp < 0x80) out.push_back(cp);
    else if (cp < 0x800) { out.push_back(0xc0 | cp >> 6); out.push_back(0x80 | (cp & 63)); }
    else if (cp < 0x10000) { out.push_back(0xe0 | cp >> 12); out.push_back(0x80 | (cp >> 6 & 63)); out.push_back(0x80 | (cp & 63)); }
    else { out.push_back(0xf0 | cp >> 18); out.push_back(0x80 | (cp >> 12 & 63)); out.push_back(0x80 | (cp >> 6 & 63)); out.push_back(0x80 | (cp & 63)); }
  }
}

struct Engine {
  std::unique_ptr<facebook::hermes::HermesRuntime> rt = facebook::hermes::makeHermesRuntime();
  const Shape &s;
  std::vector<jsi::PropNameID> names; // per node, preorder
  std::unique_ptr<jsi::Function> make;
#ifdef HERMES_COLUMNS
  std::unique_ptr<facebook::hermes::columns::Shape> cshape;
#endif
  Engine(const Shape &shape, const std::string &src) : s(shape) {
    // J2X_HBC names the same script compiled ahead of time (hermesc -O), as
    // the product ships it; without it the source is compiled at load.
    if (const char *hbc = getenv("J2X_HBC")) {
      std::ifstream f(hbc, std::ios::binary);
      std::string bytes{std::istreambuf_iterator<char>(f), std::istreambuf_iterator<char>()};
      if (bytes.empty()) throw std::runtime_error("cannot read J2X_HBC");
      rt->evaluateJavaScript(std::make_shared<jsi::StringBuffer>(std::move(bytes)), "j2x.hbc");
    } else {
      rt->evaluateJavaScript(std::make_shared<jsi::StringBuffer>(src), "j2x.js");
    }
    rt->evaluateJavaScript(std::make_shared<jsi::StringBuffer>(
                               "globalThis.__make=function(b,c){return c==='f64'?new Float64Array(b):new Uint32Array(b)}"),
                           "make.js");
    make = std::make_unique<jsi::Function>(fn("__make"));
    std::function<void(const std::vector<Node> &)> walk = [&](const std::vector<Node> &fs) {
      for (auto &f : fs) {
        names.push_back(jsi::PropNameID::forAscii(*rt, f.name));
        if (f.k == K::Obj) walk(f.kids);
      }
    };
    walk(s.fields);
#ifdef HERMES_COLUMNS
    std::vector<facebook::hermes::columns::Field> fields;
    std::function<void(const std::vector<Node> &)> flat = [&](const std::vector<Node> &fs) {
      for (auto &f : fs) {
        fields.push_back({f.name,
                          f.k == K::Num   ? facebook::hermes::columns::Kind::Number
                          : f.k == K::Str ? facebook::hermes::columns::Kind::String
                                          : facebook::hermes::columns::Kind::Object,
                          (uint32_t)f.kids.size()});
        if (f.k == K::Obj) flat(f.kids);
      }
    };
    flat(s.fields);
    cshape = std::make_unique<facebook::hermes::columns::Shape>(*rt, fields);
#endif
  }
  jsi::Function fn(const char *name) { return rt->global().getPropertyAsFunction(*rt, name); }

  // Columns as typed arrays over host memory (no copy) and one string per
  // string column (one copy).
  struct Args {
    jsi::Array N, S, O;
  };
  Args columnArgs(std::shared_ptr<Cols> c, std::vector<std::shared_ptr<std::vector<uint32_t>>> &keep) {
    auto &r = *rt;
    Args a{jsi::Array(r, s.nnum), jsi::Array(r, s.nstr), jsi::Array(r, s.nstr)};
    for (int k = 0; k < s.nnum; k++)
      a.N.setValueAtIndex(r, k, external(r, c, c->num[k].data(), c->n * 8, "f64", *make));
    for (int k = 0; k < s.nstr; k++) {
      auto &col = c->str[k];
      auto *bytes = reinterpret_cast<const char *>(col.bytes.data());
      if (col.ascii) {
        a.S.setValueAtIndex(r, k, jsi::String::createFromAscii(r, bytes, col.bytes.size()));
        a.O.setValueAtIndex(r, k, external(r, c, col.off.data(), col.off.size() * 4, "u32", *make));
      } else {
        a.S.setValueAtIndex(r, k, jsi::String::createFromUtf8(r, col.bytes.data(), col.bytes.size()));
        auto u = std::make_shared<std::vector<uint32_t>>(utf16Offsets(col));
        keep.push_back(u);
        a.O.setValueAtIndex(r, k, external(r, u, u->data(), u->size() * 4, "u32", *make));
      }
    }
    return a;
  }

  // Host columns of `n` rows wrapped for writeCols, then read back.
  Cols writeBack(size_t n, const std::function<jsi::Value(jsi::Array &, jsi::Array &)> &call) {
    auto &r = *rt;
    auto out = std::make_shared<Cols>(s, n);
    for (auto &v : out->num) v.resize(n);
    std::vector<std::vector<uint32_t>> u16(s.nstr, std::vector<uint32_t>(n + 1));
    jsi::Array N(r, s.nnum), O(r, s.nstr);
    for (int k = 0; k < s.nnum; k++) N.setValueAtIndex(r, k, external(r, out, out->num[k].data(), n * 8, "f64", *make));
    for (int k = 0; k < s.nstr; k++) O.setValueAtIndex(r, k, external(r, out, u16[k].data(), (n + 1) * 4, "u32", *make));
    jsi::Array joined = call(N, O).asObject(r).asArray(r);
    for (int k = 0; k < s.nstr; k++) {
      auto &col = out->str[k];
      jsi::String js = joined.getValueAtIndex(r, k).asString(r);
      struct Ctx { StrCol *col; std::vector<uint32_t> *u16; size_t n; } ctx{&col, &u16[k], n};
      auto take = [&](bool ascii, const void *data, size_t num) {
        if (ascii) {
          auto *p = static_cast<const uint8_t *>(data);
          col.bytes.assign(p, p + num);
          col.off.assign(u16[k].begin(), u16[k].end());
        } else {
          col.ascii = false;
          auto *p = static_cast<const char16_t *>(data);
          col.bytes.clear();
          col.off.assign(1, 0);
          for (size_t i = 0; i < n; i++) {
            appendUtf8(col.bytes, p + u16[k][i], u16[k][i + 1] - u16[k][i]);
            col.off.push_back(col.bytes.size());
          }
        }
      };
      js.getStringData(r, take);
      if (col.ascii)
        for (unsigned char ch : col.bytes) if (ch >= 0x80) { col.ascii = false; break; }
    }
    return std::move(*out);
  }

  // Ordinary objects built through JSI, one call per property.
  jsi::Object jsiRow(const std::vector<Node> &fields, const Cols &c, size_t i, size_t &name) {
    auto &r = *rt;
    jsi::Object o(r);
    for (auto &f : fields) {
      auto &pn = names[name++];
      if (f.k == K::Num) o.setProperty(r, pn, c.num[f.col][i]);
      else if (f.k == K::Str) {
        auto v = c.str[f.col].at(i);
        if (c.str[f.col].ascii) o.setProperty(r, pn, jsi::String::createFromAscii(r, v.data(), v.size()));
        else o.setProperty(r, pn, jsi::String::createFromUtf8(r, (const uint8_t *)v.data(), v.size()));
      } else o.setProperty(r, pn, jsiRow(f.kids, c, i, name));
    }
    return o;
  }
  jsi::Array jsiRows(const Cols &c) {
    jsi::Array a(*rt, c.n);
    for (size_t i = 0; i < c.n; i++) {
      size_t name = 0;
      a.setValueAtIndex(*rt, i, jsiRow(s.fields, c, i, name));
    }
    return a;
  }
  void jsiRead(const std::vector<Node> &fields, const jsi::Object &o, Cols &c, size_t i, size_t &name) {
    auto &r = *rt;
    for (auto &f : fields) {
      auto &pn = names[name++];
      jsi::Value v = o.getProperty(r, pn);
      if (f.k == K::Num) {
        if (!v.isNumber()) throw std::runtime_error("row " + std::to_string(i) + " " + f.name + " is not a number");
        c.num[f.col][i] = v.getNumber();
      } else if (f.k == K::Str) {
        if (!v.isString()) throw std::runtime_error("row " + std::to_string(i) + " " + f.name + " is not a string");
        auto &col = c.str[f.col];
        auto take = [&](bool ascii, const void *data, size_t num) {
          if (ascii) {
            auto *p = static_cast<const uint8_t *>(data);
            col.bytes.insert(col.bytes.end(), p, p + num);
          } else {
            col.ascii = false;
            appendUtf8(col.bytes, static_cast<const char16_t *>(data), num);
          }
        };
        v.getString(r).getStringData(r, take);
        col.off.push_back(col.bytes.size());
      } else jsiRead(f.kids, v.asObject(r), c, i, name);
    }
  }
  Cols jsiReadAll(const jsi::Value &v) {
    auto &r = *rt;
    jsi::Array a = v.asObject(r).asArray(r);
    size_t n = a.size(r);
    Cols c(s, n);
    for (auto &x : c.num) x.resize(n);
    for (size_t i = 0; i < n; i++) {
      size_t name = 0;
      jsiRead(s.fields, a.getValueAtIndex(r, i).asObject(r), c, i, name);
    }
    return c;
  }

#ifdef HERMES_COLUMNS
  jsi::Array createRows(const Cols &c, bool share) {
    std::vector<const double *> nums;
    for (auto &v : c.num) nums.push_back(v.data());
    std::vector<facebook::hermes::columns::StringColumn> strs;
    for (auto &v : c.str) strs.push_back({v.bytes.data(), v.off.data(), v.ascii});
    facebook::hermes::columns::CreateOptions opt;
    opt.shareEqualStrings = share;
    return facebook::hermes::columns::createObjects(*rt, *cshape, c.n, nums.data(), strs.data(), opt);
  }
  facebook::hermes::columns::ReadResult last{};
  Cols readRows(const jsi::Value &v) {
    auto &r = *rt;
    jsi::Array a = v.asObject(r).asArray(r);
    size_t n = a.size(r);
    Cols c(s, n);
    std::vector<double *> nums;
    for (auto &x : c.num) { x.resize(n); nums.push_back(x.data()); }
    for (auto &x : c.str) { x.off.clear(); x.off.reserve(n + 1); }
    std::vector<facebook::hermes::columns::StringSink> sinks;
    for (auto &x : c.str) sinks.push_back({&x.bytes, &x.off});
    last = facebook::hermes::columns::readObjects(r, *cshape, a, n, nums.data(), sinks.data());
    for (auto &x : c.str)
      for (unsigned char ch : x.bytes) if (ch >= 0x80) { x.ascii = false; break; }
    return c;
  }
#endif
};

// Host objects over the columns: every property read calls back into C++.
struct RowHO final : jsi::HostObject {
  std::shared_ptr<Cols> c;
  const std::vector<Node> *fields;
  size_t i;
  RowHO(std::shared_ptr<Cols> cols, const std::vector<Node> *f, size_t row) : c(std::move(cols)), fields(f), i(row) {}
  jsi::Value get(jsi::Runtime &rt, const jsi::PropNameID &name) override {
    const auto key = name.utf8(rt);
    for (auto &f : *fields) {
      if (f.name != key) continue;
      if (f.k == K::Num) return jsi::Value(c->num[f.col][i]);
      if (f.k == K::Str) {
        auto v = c->str[f.col].at(i);
        if (c->str[f.col].ascii) return jsi::String::createFromAscii(rt, v.data(), v.size());
        return jsi::String::createFromUtf8(rt, (const uint8_t *)v.data(), v.size());
      }
      return jsi::Object::createFromHostObject(rt, std::make_shared<RowHO>(c, &f.kids, i));
    }
    return jsi::Value::undefined();
  }
  std::vector<jsi::PropNameID> getPropertyNames(jsi::Runtime &rt) override {
    std::vector<jsi::PropNameID> v;
    for (auto &f : *fields) v.push_back(jsi::PropNameID::forAscii(rt, f.name));
    return v;
  }
};

#ifdef HERMES_ABI
// The engine's C interface, one call per property, beside the C++ one.
struct Abi {
  const HermesABIVTable *vt = get_hermes_abi_vtable();
  HermesABIRuntime *rt = vt->make_hermes_runtime(nullptr);
  ~Abi() { rt->vt->release(rt); }
};
#endif

// ---- measurement ------------------------------------------------------------

double ms(Clock::duration d) { return std::chrono::duration<double, std::milli>(d).count(); }

int run(int argc, char **argv) {
  if (argc == 3 && std::string(argv[1]) == "emit") {
    std::string shapeName = argv[2];
    Shape s = shapeName == "j2" ? j2Shape() : wideShape();
    std::cout << Gen{s}.script(shapeName == "j2");
    return 0;
  }
  if (argc < 5) { std::cerr << "usage: j2x scheme shape rows trials\n"; return 2; }
  std::string scheme = argv[1], shapeName = argv[2];
  size_t n = std::stoul(argv[3]);
  int trials = std::stoi(argv[4]);
  const int warm = 10;
  Shape s = shapeName == "j2" ? j2Shape() : wideShape();
  auto input = std::make_shared<Cols>(makeData(shapeName, s, n, 0));
  Cols expected = makeData(shapeName, s, n, 1);
  std::string inputJson = toJson(s, *input);
  std::string src = Gen{s}.script(shapeName == "j2");
  auto emit = [&](const char *leg, double t) {
    printf("%s,%s,%zu,%s,%.6f\n", scheme.c_str(), shapeName.c_str(), n, leg, t);
  };
  auto require = [](bool ok, const char *what) {
    if (!ok) { std::cerr << "check failed: " << what << "\n"; exit(1); }
  };

  for (int trial = 0; trial < trials; trial++) {
    Engine e(s, src);
    auto &rt = *e.rt;
    auto incoming = e.fn("incoming"), check = e.fn("check"), transform = e.fn("transform");
    auto checkIn = [&] {
      require(check.call(rt, jsi::String::createFromUtf8(rt, (const uint8_t *)inputJson.data(), inputJson.size()))
                  .getBool(),
              "in");
    };
    // Rows the module built itself, for the out leg.
    auto prepareOut = [&] {
      e.fn("incomingJson").call(rt, jsi::String::createFromUtf8(rt, (const uint8_t *)inputJson.data(), inputJson.size()));
    };
    auto measure = [&](std::function<void()> in, std::function<Cols()> out, std::function<Cols()> full) {
      for (int w = 0; w < warm; w++) in();
      auto t0 = Clock::now();
      in();
      emit("in", ms(Clock::now() - t0));
      checkIn();

      prepareOut();
      for (int w = 0; w < warm; w++) require(same(out(), *input), "out warm");
      t0 = Clock::now();
      Cols got = out();
      emit("out", ms(Clock::now() - t0));
      require(same(got, *input), "out");

      for (int w = 0; w < warm; w++) require(same(full(), expected), "full warm");
      t0 = Clock::now();
      got = full();
      emit("full", ms(Clock::now() - t0));
      require(same(got, expected), "full");
    };
    std::function<void()> in;
    std::function<Cols()> out, full;

    if (scheme == "json" || scheme == "json-native") {
      auto inJ = e.fn("incomingJson"), outJ = e.fn("outgoingJson"), fullJ = e.fn("transformJson"),
           fullV = e.fn("transformValue");
      bool native = scheme == "json-native";
      auto enc = [&] { return toJson(s, *input); };
      in = [&] {
        std::string t = enc();
        if (native) incoming.call(rt, jsi::Value::createFromJsonUtf8(rt, (const uint8_t *)t.data(), t.size()));
        else inJ.call(rt, jsi::String::createFromUtf8(rt, (const uint8_t *)t.data(), t.size()));
      };
      auto readText = [&](const jsi::Value &v) {
        Cols c;
        auto take = [&](bool ascii, const void *data, size_t num) {
          if (ascii) c = fromJson(s, std::string_view((const char *)data, num));
          else {
            std::vector<uint8_t> u;
            appendUtf8(u, (const char16_t *)data, num);
            c = fromJson(s, std::string_view((const char *)u.data(), u.size()));
          }
        };
        v.getString(rt).getStringData(rt, take);
        return c;
      };
      out = [&] { return readText(outJ.call(rt)); };
      full = [&] {
        std::string t = enc();
        if (native) return readText(fullV.call(rt, jsi::Value::createFromJsonUtf8(rt, (const uint8_t *)t.data(), t.size())));
        return readText(fullJ.call(rt, jsi::String::createFromUtf8(rt, (const uint8_t *)t.data(), t.size())));
      };
      measure(in, out, full);
    } else if (scheme == "jsi") {
      in = [&] { incoming.call(rt, e.jsiRows(*input)); };
      out = [&] { return e.jsiReadAll(e.fn("outgoing").call(rt)); };
      full = [&] { return e.jsiReadAll(transform.call(rt, e.jsiRows(*input))); };
      measure(in, out, full);
    } else if (scheme == "host-object") {
      auto rows = [&] {
        jsi::Array a(rt, n);
        for (size_t i = 0; i < n; i++)
          a.setValueAtIndex(rt, i, jsi::Object::createFromHostObject(rt, std::make_shared<RowHO>(input, &s.fields, i)));
        return a;
      };
      in = [&] { incoming.call(rt, rows()); };
      out = [&] { return e.jsiReadAll(e.fn("outgoing").call(rt)); };
      full = [&] { return e.jsiReadAll(transform.call(rt, rows())); };
      measure(in, out, full);
    } else if (scheme == "columns-eager" || scheme == "columns-lazy") {
      bool lazy = scheme == "columns-lazy";
      auto inC = e.fn(lazy ? "incomingView" : "incomingCols"), fullC = e.fn(lazy ? "transformView" : "transformCols");
      auto outLen = e.fn("outLen"), outC = e.fn("outgoingCols"), take = e.fn("takePending");
      in = [&] {
        std::vector<std::shared_ptr<std::vector<uint32_t>>> keep;
        auto a = e.columnArgs(input, keep);
        inC.call(rt, jsi::Value((double)n), a.N, a.S, a.O);
      };
      out = [&] {
        size_t m = (size_t)outLen.call(rt).getNumber();
        return e.writeBack(m, [&](jsi::Array &N, jsi::Array &O) { return outC.call(rt, N, O); });
      };
      full = [&] {
        std::vector<std::shared_ptr<std::vector<uint32_t>>> keep;
        auto a = e.columnArgs(input, keep);
        size_t m = (size_t)fullC.call(rt, jsi::Value((double)n), a.N, a.S, a.O).getNumber();
        return e.writeBack(m, [&](jsi::Array &N, jsi::Array &O) { return take.call(rt, N, O); });
      };
      measure(in, out, full);
#ifdef HERMES_COLUMNS
    } else if (scheme == "patch-create" || scheme == "patch-create-shared") {
      bool share = scheme == "patch-create-shared";
      in = [&] { incoming.call(rt, e.createRows(*input, share)); };
      out = [&] { return e.readRows(e.fn("outgoing").call(rt)); };
      full = [&] { return e.readRows(transform.call(rt, e.createRows(*input, share))); };
      measure(in, out, full);
#endif
#ifdef HERMES_ABI
    } else if (scheme == "c-abi") {
      // Only the in leg: rows built through the C vtable, one call per property.
      Abi abi;
      in = nullptr;
      std::vector<HermesABIPropNameID> pn;
      for (auto &f : s.fields) {
        auto st = abi.rt->vt->create_string_from_utf8(abi.rt, (const uint8_t *)f.name.data(), f.name.size());
        auto p = abi.rt->vt->create_propnameid_from_string(abi.rt, abi_get_string(st));
        pn.push_back(abi_get_propnameid(p));
      }
      for (int t = 0; t <= warm; t++) {
        auto t0 = Clock::now();
        auto arrOr = abi.rt->vt->create_array(abi.rt, n);
        auto arr = abi_get_array(arrOr);
        for (size_t i = 0; i < n; i++) {
          auto o = abi_get_object(abi.rt->vt->create_object(abi.rt));
          size_t name = 0;
          for (auto &f : s.fields) {
            HermesABIValue v;
            if (f.k == K::Num) v = abi_create_number_value(input->num[f.col][i]);
            else {
              auto sv = input->str[f.col].at(i);
              v = abi_create_string_value(abi_get_string(abi.rt->vt->create_string_from_utf8(abi.rt, (const uint8_t *)sv.data(), sv.size())));
            }
            abi.rt->vt->set_object_property_from_propnameid(abi.rt, o, pn[name++], &v);
            if (f.k == K::Str) abi_release_value(&v);
          }
          HermesABIValue ov = abi_create_object_value(o);
          abi.rt->vt->set_array_value_at_index(abi.rt, arr, i, &ov);
          abi_release_object(o);
        }
        auto t1 = Clock::now();
        abi_release_array(arr);
        if (t == warm) emit("in", ms(t1 - t0));
      }
      continue;
#endif
    } else if (scheme == "callee") {
      auto callee = e.fn("callee");
      prepareOut();
      for (int w = 0; w < warm; w++) callee.call(rt);
      auto t0 = Clock::now();
      callee.call(rt);
      emit("transform", ms(Clock::now() - t0));
      continue;
    } else {
      std::cerr << "unknown scheme " << scheme << "\n";
      return 2;
    }

  }
  return 0;
}

int main(int argc, char **argv) {
  try {
    return run(argc, argv);
  } catch (const std::exception &e) {
    std::cerr << "error: " << e.what() << "\n";
    return 1;
  }
}

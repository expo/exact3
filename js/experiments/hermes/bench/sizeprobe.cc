// The smallest product over the engine, for comparing linked sizes: a runtime
// that evaluates one script, and with USE_COLUMNS one call of each new entry.
#include <hermes/hermes.h>
#include <jsi/jsi.h>
#ifdef USE_COLUMNS
#include <hermes/hermes_columns.h>
#endif
#include <cstdio>
using namespace facebook;
int main(int argc, char **argv) {
  auto rt = facebook::hermes::makeHermesRuntime();
  auto v = rt->evaluateJavaScript(std::make_shared<jsi::StringBuffer>(argc > 1 ? argv[1] : "1+1"), "p.js");
#ifdef USE_COLUMNS
  namespace c = facebook::hermes::columns;
  c::Shape shape(*rt, {{"x", c::Kind::Number, 0}});
  double xs[1] = {2};
  const double *cols[1] = {xs};
  auto rows = c::createObjects(*rt, shape, 1, cols, nullptr);
  double out[1];
  double *outs[1] = {out};
  c::readObjects(*rt, shape, rows, 1, outs, nullptr);
  printf("%g\n", out[0]);
#endif
  printf("%g\n", v.isNumber() ? v.getNumber() : -1);
}

#include <chrono>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>
#include <vector>

#ifdef AOT_EMBEDDED
extern "C" const char aot_start[], aot_end[];
#endif

#ifdef QUICK
#include "quickjs.h"
#else
#include <hermes/hermes.h>
#endif

using Clock = std::chrono::steady_clock;
using std::string;
void require(bool ok, const string &why) {
    if (!ok) throw std::runtime_error(why);
}
string read(const string &path) {
    std::ifstream stream(path, std::ios::binary);
    require(stream.good(), "open " + path);
    return {std::istreambuf_iterator<char>(stream), {}};
}
string loadavg() {
    std::ifstream f("/proc/loadavg");
    string word;
    f >> word;
    return word;
}
string rss() {
    std::ifstream f("/proc/self/status");
    for (string key; f >> key;) {
        if (key == "VmHWM:") {
            string value;
            f >> value;
            return value;
        }
        string line;
        getline(f,line);
    }
    throw std::runtime_error("VmHWM unavailable");
}
double ms(Clock::duration dt) {
    return std::chrono::duration<double,std::milli>(dt).count();
}

const string asyncShim =
    "globalThis.benchCall=function(x) {"
    "globalThis.benchError=undefined;globalThis.benchResult=undefined;"
    "main(x).then(v=>globalThis.benchResult=v,e=>globalThis.benchError=String(e));"
    "}";

#ifdef QUICK
struct Engine {
    using V = JSValue;
    JSRuntime *runtime = JS_NewRuntime();
    JSContext *context = JS_NewContext(runtime);
    V global = JS_GetGlobalObject(context);

    explicit Engine(const string&) {}
    ~Engine() {
        JS_FreeValue(context,global);
        JS_FreeContext(context);
        JS_FreeRuntime(runtime);
    }
    string text(V result) {
        size_t size = 0;
        const char *ptr = JS_ToCStringLen(context, &size, result);
        require(ptr != nullptr, "QuickJS string conversion");
        string resultText(ptr,size);
        JS_FreeCString(context,ptr);
        return resultText;
    }
    V validate(V result) {
        if (JS_IsException(result)) {
            V error = JS_GetException(context);
            string msg = text(error);
            V stack = JS_GetPropertyStr(context,error,"stack");
            msg += "\n" + text(stack);
            JS_FreeValue(context,stack);
            JS_FreeValue(context,error);
            throw std::runtime_error(msg);
        }
        return result;
    }
    void drop(V result) { JS_FreeValue(context, result); }
    void load(const string &kind, std::string_view payload) {
        if (kind == "bytecode") {
            V code = validate(JS_ReadObject(context,reinterpret_cast<const uint8_t*>(payload.data()),
                payload.size(),JS_READ_OBJ_BYTECODE));
            drop(validate(JS_EvalFunction(context,code)));
        } else {
            drop(validate(JS_Eval(context,payload.data(),payload.size(),"app.js",JS_EVAL_TYPE_GLOBAL)));
        }
    }
    V call(const char *name, const string *input) {
        V fn = validate(JS_GetPropertyStr(context,global,name));
        V arg = input ? JS_NewStringLen(context,input->data(),input->size()) : JS_UNDEFINED;
        V result = validate(JS_Call(context,fn,JS_UNDEFINED,input ? 1 : 0,&arg));
        drop(arg);
        drop(fn);
        return result;
    }
    V complete() {
        JSContext *pending = nullptr;
        int steps=0;
        for (int n; (n=JS_ExecutePendingJob(runtime,&pending))!=0;) {
            require(++steps<1000,"pending-job bound");
            if (n<0) validate(JS_EXCEPTION);
        }
        V error = validate(JS_GetPropertyStr(context,global,"benchError"));
        require(JS_IsUndefined(error),text(error));
        drop(error);
        return validate(JS_GetPropertyStr(context,global,"benchResult"));
    }
    double number(V v) {
        double n=0;
        require(JS_IsNumber(v) && JS_ToFloat64(context,&n,v)==0,"expected QuickJS number");
        return n;
    }
    void build(const string &input, const string &path) {
        V unit = validate(JS_Eval(context,input.data(),input.size(),"app.js",
            JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY));
        size_t size=0;
        uint8_t *bytes=JS_WriteObject(context,&size,unit,JS_WRITE_OBJ_BYTECODE);
        require(bytes!=nullptr,"QuickJS bytecode writer");
        std::ofstream out(path,std::ios::binary);
        out.write(reinterpret_cast<const char*>(bytes),size);
        require(out.good(),"write QuickJS bytecode");
        js_free(context,bytes);
        drop(unit);
    }
};

#else
namespace jsi = facebook::jsi;
namespace vm = ::hermes::vm;
using facebook::hermes::HermesRuntime;
#ifdef NATIVE_UNIT
extern "C" SHUnit *NATIVE_UNIT();
#endif
struct Engine {
    using V = jsi::Value;
    std::unique_ptr<HermesRuntime> runtime;
    explicit Engine(const string &kind) {
        auto mode = kind=="lazy" ? vm::ForceLazyCompilation : vm::ForceEagerCompilation;
        runtime = facebook::hermes::makeHermesRuntime(vm::RuntimeConfig::Builder()
            .withCompilationMode(mode).withMicrotaskQueue(true).withEnableJIT(false).build());
    }
    void load(const string &kind, std::string_view payload) {
#ifdef NATIVE_UNIT
        if (kind=="native") {
            runtime->evaluateSHUnit(NATIVE_UNIT);
            return;
        }
#endif
        if (kind=="bytecode") {
            string message;
            auto *api = facebook::hermes::makeHermesRootAPI();
            auto *hermes = static_cast<facebook::hermes::IHermesRootAPI*>(
                api->castInterface(facebook::hermes::IHermesRootAPI::uuid));
            bool good = hermes->hermesBytecodeSanityCheck(
                reinterpret_cast<const uint8_t*>(payload.data()),payload.size(),&message);
            require(good,message);
        }
#ifdef AOT_EMBEDDED
        struct View final : jsi::Buffer {
            explicit View(std::string_view bytes) : bytes(bytes) {}
            size_t size() const override { return bytes.size(); }
            const uint8_t *data() const override {
                return reinterpret_cast<const uint8_t*>(bytes.data());
            }
            std::string_view bytes;
        };
        runtime->evaluateJavaScript(std::make_shared<View>(payload),"app.js");
#else
        runtime->evaluateJavaScript(std::make_shared<jsi::StringBuffer>(string(payload)),"app.js");
#endif
    }
    V call(const char *name, const string *input) {
        auto fn = runtime->global().getPropertyAsFunction(*runtime,name);
        if (input) return fn.call(*runtime,
            jsi::String::createFromUtf8(*runtime,reinterpret_cast<const uint8_t*>(input->data()),input->size()));
        return fn.call(*runtime);
    }
    V complete() {
        runtime->drainMicrotasks();
        auto error = runtime->global().getProperty(*runtime,"benchError");
        if (!error.isUndefined()) throw std::runtime_error(text(error));
        return runtime->global().getProperty(*runtime,"benchResult");
    }
    string text(const V &v) { return v.asString(*runtime).utf8(*runtime); }
    double number(const V &v) { return v.asNumber(); }
    void drop(const V &) {}
};
#endif

int main(int argc, char **argv) try {
    require(argc>=4,"mode artifact job input type expected warm");
    string kind=argv[1];
#ifdef AOT_EMBEDDED
    string file;
    std::string_view payload(aot_start,aot_end-aot_start);
#else
    string file=kind=="native" ? "" : read(argv[2]);
    std::string_view payload(file);
#endif
#ifdef QUICK
    if (kind=="build") {
        Engine engine(kind);
        engine.build(file,argv[3]);
        return 0;
    }
#endif
    require(argc==8,"mode artifact job input type expected warm");
    string job=argv[3];
    const bool async = job=="bell" || job=="tide";
    const bool hasInput = string(argv[4])!="-";
    const string input=hasInput ? read(argv[4]) : "";
    bool numeric=string(argv[5])=="number";
    double expectedNumber=numeric ? std::stod(argv[6]) : 0;
    string expectedText=numeric ? "" : read(argv[6]);
    const auto run = [&](Engine &engine) {
        auto result=engine.call(async ? "benchCall" : "main",hasInput ? &input : nullptr);
        if (async) {
            engine.drop(result);
            result=engine.complete();
        }
        if (numeric) require(engine.number(result)==expectedNumber,"wrong number");
        else require(engine.text(result)==expectedText,"wrong text");
        engine.drop(result);
    };
    auto load=loadavg();
    auto start=Clock::now();
    Engine engine(kind);
    if (job=="effect") engine.load("source",
        "function unusedHostEffect(){throw new Error('unexpected host effect')}"
        "globalThis.console=new Proxy({}, {get:()=>unusedHostEffect});"
        "globalThis.setTimeout=unusedHostEffect;globalThis.clearTimeout=unusedHostEffect;"
        "globalThis.URL=class {constructor(){unusedHostEffect()}};"
        "globalThis.TextEncoder=class {encode(){unusedHostEffect()}};"
        "globalThis.TextDecoder=class {decode(){unusedHostEffect()}};");
    engine.load(kind,payload);
    if (async) engine.load("source",asyncShim);
    auto opened=Clock::now()-start;
    run(engine);
    auto elapsed=Clock::now()-start;
    std::cout << std::fixed << std::setprecision(9) << "launch," << ms(elapsed)
              << ',' << ms(opened) << ',' << load << ',' << rss() << std::endl;
    if (string(argv[7])=="warm") {
        for (int i=1;i<10;i++) run(engine);
        load=loadavg();
        start=Clock::now();
        run(engine);
        auto elapsed=Clock::now()-start;
        std::cout << "warm," << ms(elapsed) << ",0," << load << ',' << rss() << std::endl;
    }
    return 0;
} catch (const std::exception &e) {
    std::cerr << e.what() << '\n';
    return 1;
}

#include <algorithm>
#include <chrono>
#include <cstdlib>
#include <fstream>
#include <functional>
#include <iomanip>
#include <iostream>
#include <iterator>
#include <memory>
#include <string>
#include <vector>
#ifdef HERMES
#include <hermes/hermes.h>
#include <jsi/jsi.h>
#include <jsi/instrumentation.h>
using namespace facebook;
#else
#include <quickjs.h>
#endif
using Clock = std::chrono::steady_clock;
using namespace std::string_literals;

std::string read(std::string path) {
    std::ifstream file(path, std::ios::binary);
    if (!file) throw std::runtime_error("open " + path);
    return {std::istreambuf_iterator<char>(file), std::istreambuf_iterator<char>()};
}
std::string loadavg() {
    std::ifstream f("/proc/loadavg"); std::string s; f >> s; return s;
}
int peak() {
    std::ifstream f("/proc/self/status"); std::string s;
    while (std::getline(f,s)) if (s.starts_with("VmHWM:")) return std::stoi(s.substr(6));
    throw std::runtime_error("no VmHWM");
}
void row(std::string kind, Clock::duration time, std::string load) {
    std::cout << kind << ',' << std::fixed << std::setprecision(9)
              << std::chrono::duration<double, std::milli>(time).count()
              << ',' << load << ',' << peak() << ",0\n";
}
void require(bool condition) { if (!condition) throw std::runtime_error("answer mismatch"); }

#ifdef HERMES
struct Hermes {
    using V = jsi::Value;
    std::unique_ptr<facebook::hermes::HermesRuntime> rt=facebook::hermes::makeHermesRuntime();
    void eval(std::shared_ptr<const jsi::Buffer> s) { rt->evaluateJavaScript(s,"input.js"); }
    V call(const char* fn, const std::string* arg=nullptr) {
        auto f=rt->global().getPropertyAsFunction(*rt,fn);
        if (arg) return f.call(*rt,jsi::String::createFromAscii(*rt,*arg));
        return f.call(*rt);
    }
    double number(const V& v) { return v.getNumber(); }
    std::string string(const V& v) { return v.getString(*rt).utf8(*rt); }
    bool truth(const V& v) { return v.isBool() && v.getBool(); }
    bool unit(const V& v) { return v.isUndefined(); }
};
using Engine=Hermes;
using Program=std::shared_ptr<const jsi::Buffer>;
Program program(std::string s) { return std::make_shared<jsi::StringBuffer>(std::move(s)); }
void eval(Engine& r, const Program& p, bool) { r.eval(p); }

#ifdef CORE_TRIAL_HERMES_COUNTS
// The memory-instrumented build calls this hook for each new GC cell,
// including each half of a paired allocation. Only the measured mutator
// thread binds the counter. The timed adapter links the unmodified bundle.
struct CellCounter {
    static thread_local CellCounter* current;
    CellCounter* previous = current;
    uint64_t cells = 0;
    CellCounter() { current = this; }
    ~CellCounter() { current = previous; }
    CellCounter(const CellCounter&) = delete;
    CellCounter& operator=(const CellCounter&) = delete;
};
thread_local CellCounter* CellCounter::current;
extern "C" void __real__ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj(
    void*, const void*, uint32_t);
extern "C" void __wrap__ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj(
    void* gc, const void* cell, uint32_t bytes) {
    if (CellCounter::current) ++CellCounter::current->cells;
    __real__ZN6hermes2vm6GCBase8newAllocEPKNS0_6GCCellEj(gc, cell, bytes);
}
#endif

struct HostRow final : jsi::HostObject {
    explicit HostRow(int index):i(index) {}
    int i;
    jsi::Value get(jsi::Runtime& rt, const jsi::PropNameID& name) override {
        const auto key=name.utf8(rt);
        if (key=="id") return jsi::Value(i);
        if (key=="platform") return jsi::Value(2);
        if (key=="minute") return jsi::Value(i%60);
        if (key=="line") return jsi::String::createFromAscii(rt,"local");
        if (key=="station") return jsi::String::createFromAscii(rt,"Central");
        if (key=="notice") return jsi::String::createFromAscii(rt,notice(i));
        return jsi::Value::undefined();
    }
    static const std::string& notice(int i) {
        static const std::string short_text=[]{
            std::string s;
            for (int j=0;j<14;j++) s+="Next stop. ";
            return s+"Check signs.";
        }();
        static const std::string long_text=short_text+" ";
        return i<1799 ? long_text : short_text;
    }
};
void check_rows(jsi::Runtime& rt, const jsi::Value& v, int count, int shift) {
    auto arr=v.asObject(rt).getArray(rt);
    require(arr.size(rt)==static_cast<size_t>(count));
    for (int i=0;i<count;i++) {
        auto o=arr.getValueAtIndex(rt,i).asObject(rt);
        require(o.getProperty(rt,"id").asNumber()==i);
        require(o.getProperty(rt,"platform").asNumber()==2);
        require(o.getProperty(rt,"minute").asNumber()==i%60+shift);
        require(o.getProperty(rt,"line").asString(rt).utf8(rt)=="local");
        require(o.getProperty(rt,"station").asString(rt).utf8(rt)=="Central");
        require(o.getProperty(rt,"notice").asString(rt).utf8(rt)==HostRow::notice(i));
    }
}
// One seam leg in a fresh runtime: warm-ups of the same leg, then the timed
// call. The incoming leg's retained rows are checked after the clock.
void host_seam(int n,const Program& p,int warmups,const std::string& leg) {
    Engine r; r.eval(p); auto& rt=*r.rt;
    auto fn=[&](const char* name){return rt.global().getPropertyAsFunction(rt,name);};
    auto in=fn("incoming"), out=fn("outgoing"), transform=fn("transform");
    auto rows=[&]{
        jsi::Array arr(rt,n);
        for (int i=0;i<n;i++)
            arr.setValueAtIndex(rt,i,jsi::Object::createFromHostObject(rt,std::make_shared<HostRow>(i)));
        return arr;
    };
    if (leg=="in") {
        for (int j=0;j<warmups;j++) require(in.call(rt,rows()).isUndefined());
        auto load=loadavg(); auto t=Clock::now();
        require(in.call(rt,rows()).isUndefined());
        auto elapsed=Clock::now()-t;
        check_rows(rt,out.call(rt),n,0);
        row("in",elapsed,load);
    } else if (leg=="out") {
        require(in.call(rt,rows()).isUndefined());
        for (int j=0;j<warmups;j++) check_rows(rt,out.call(rt),n,0);
        auto load=loadavg(); auto t=Clock::now();
        check_rows(rt,out.call(rt),n,0);
        row("out",Clock::now()-t,load);
    } else if (leg=="host_total") {
        for (int j=0;j<warmups;j++) check_rows(rt,transform.call(rt,rows()),n,1);
        auto load=loadavg(); auto t=Clock::now();
        check_rows(rt,transform.call(rt,rows()),n,1);
        row("host_total",Clock::now()-t,load);
    } else throw std::runtime_error("unknown seam leg " + leg);
}

// The engine's own heap statistics around one warm call.
void stats(Engine& r, const std::function<void()>& call) {
    auto before=r.rt->instrumentation().getHeapInfo(false);
#ifdef CORE_TRIAL_HERMES_COUNTS
    r.rt->instrumentation().dumpOpcodeStats(std::cout);
    {
        CellCounter counter;
        call();
        std::cout << "stat,cells," << counter.cells << "\n";
    }
    r.rt->instrumentation().dumpOpcodeStats(std::cout);
#else
    call();
#endif
    for (auto& [name, value] : r.rt->instrumentation().getHeapInfo(false))
        std::cout << "stat," << name << ',' << value - before[name] << '\n';
}

#else
struct Interpreter {
    JSRuntime* rt=JS_NewRuntime();
    JSContext* cx=JS_NewContext(rt);
    ~Interpreter() { JS_FreeContext(cx); JS_FreeRuntime(rt); }
    JSValue checked(JSValue v) {
        if (JS_IsException(v)) {
            const auto err=JS_GetException(cx);
            auto message=error(err);
            JS_FreeValue(cx,err);
            throw std::runtime_error(message);
        }
        return v;
    }
    struct V {
        JSContext* cx; JSValue v;
        ~V() { JS_FreeValue(cx,v); }
    };
    std::string error(JSValueConst value) {
        const char* text=JS_ToCString(cx,value);
        std::string message=text ? text : "JavaScript exception";
        JS_FreeCString(cx,text);
        return message;
    }
    V call(const char* f, const std::string* arg=nullptr) {
        V global{cx, JS_GetGlobalObject(cx)};
        V fn{cx, checked(JS_GetPropertyStr(cx,global.v,f))};
        V input{cx, arg ? checked(JS_NewStringLen(cx,arg->data(),arg->size())) : JS_UNDEFINED};
        return {cx,checked(JS_Call(cx,fn.v,JS_UNDEFINED,arg ? 1 : 0,&input.v))};
    }
    double number(const V& v) {
        double n; require(JS_IsNumber(v.v) && JS_ToFloat64(cx,&n,v.v)==0); return n;
    }
    std::string string(const V& v) {
        size_t n; require(JS_IsString(v.v));
        auto* s=JS_ToCStringLen(cx,&n,v.v); require(s); std::string answer(s,n);
        JS_FreeCString(cx,s); return answer;
    }
    bool truth(const V& v) { return JS_IsBool(v.v) && JS_ToBool(cx,v.v)==1; }
    bool unit(const V& v) { return JS_IsUndefined(v.v); }
};
using Engine=Interpreter;
using Program=std::string;
// The interpreter keeps no cumulative counts; its memory usage after the call
// gives the live counts.
void stats(Engine& r, const std::function<void()>& call) {
    call();
    JSMemoryUsage u; JS_ComputeMemoryUsage(r.rt,&u);
    for (auto [name, value] : {std::pair{"live allocations",u.malloc_count},{"live bytes",u.malloc_size},
                               {"objects",u.obj_count},{"strings",u.str_count},{"functions",u.js_func_count},
                               {"shapes",u.shape_count},{"properties",u.prop_count}})
        std::cout << "stat," << name << ',' << value << '\n';
}
Program program(std::string s) { return s; }
void eval(Engine& r, const Program& p, bool binary) {
    auto v = binary ?
        JS_EvalFunction(r.cx,r.checked(JS_ReadObject(r.cx,(const uint8_t*)p.data(),
                      p.size(),JS_READ_OBJ_BYTECODE))) :
        JS_Eval(r.cx,p.data(),p.size(),"input.mjs",JS_EVAL_TYPE_MODULE);
    Engine::V result{r.cx,r.checked(v)};
    if (JS_IsPromise(result.v)) {
        JSContext* pending;
        int jobs;
        while ((jobs=JS_ExecutePendingJob(r.rt,&pending)) > 0) {}
        if (jobs<0) r.checked(JS_EXCEPTION);
        auto state=JS_PromiseState(r.cx,result.v);
        if (state==JS_PROMISE_REJECTED) {
            Engine::V error{r.cx,JS_PromiseResult(r.cx,result.v)};
            throw std::runtime_error(r.error(error.v));
        }
        require(state==JS_PROMISE_FULFILLED);
    }
}
#endif

int main(int argc, char** argv) {
    if (argc<2) return 2;
    std::string job=argv[1];
    if (job=="empty") {
        row("process",Clock::duration::zero(),loadavg());
        Engine realm;
        row("realm",Clock::duration::zero(),loadavg());
        return 0;
    }
#ifndef HERMES
    if (job=="compile") {
        auto s=read(argv[2]); Engine r;
        auto v=r.checked(JS_Eval(r.cx,s.data(),s.size(),"input.mjs",
                                 JS_EVAL_TYPE_MODULE|JS_EVAL_FLAG_COMPILE_ONLY));
        size_t len; auto* data=JS_WriteObject(r.cx,&len,v,JS_WRITE_OBJ_BYTECODE);
        require(data);
        std::ofstream(argv[3],std::ios::binary).write((const char*)data,len);
        js_free(r.cx,data); JS_FreeValue(r.cx,v);
        return 0;
    }
#endif
#ifdef HERMES
    if (job=="host-seam") {
        int n=std::stoi(argv[2]); int warmups=std::stoi(argv[3]);
        host_seam(n,program(read("input/j2-"+std::to_string(n)+".hbc")),warmups,argv[4]);
        return 0;
    }
#endif
    bool j2=job.starts_with("j2-");
    bool j3=job.starts_with("j3-"), j7=job=="j7", j8=job.starts_with("j8-"), j6=job=="j6";
    const int warmups=std::stoi(argv[2]);
    const int repetitions=argc>5 ? std::stoi(argv[5]) : 1;
    bool binary=std::string(argv[3])=="bytecode";
    auto p=program(read("input/" + job + argv[4]));
    std::string input=j2||j3 ? read("input/"+job+".json") : "";
    std::string answer=j2 ? read("input/"+job+"-answer.json") : j6 ? read("input/j6.answer") : "";
    const int strings=j8 ? std::stoi(job.substr(3)) : 0;
    double expected=j8 ? 125.*strings+std::max(strings-1000,0) : j7 ? 3.*16777216.+4. :
        job=="j4" ? 49995000 : job=="j5" ? 10000 : job=="package" ? 2 :
        job.starts_with("j1-") ? 8192.*(19+std::stoi(job.substr(3))) :
        job.starts_with("m-") ? std::stod(read("input/"+job+".answer")) : 0;
    auto run=[&](Engine& r) {
        if (j3) require(r.string(r.call("main",&input))==input);
        else if (j2) require(r.unit(r.call("benchRun")));
        else if (j6) require(r.string(r.call("main"))==answer);
        else require(r.number(r.call("main"))==expected);
    };
    {
        if (j8) {
            const auto load=loadavg(); const auto t=Clock::now();
            { Engine r; eval(r,p,binary); run(r); row(binary?"bytecode":"eval",Clock::now()-t,load); }
        } else if (argc>6 && std::string(argv[6])=="stats") {
            Engine r; eval(r,p,binary);
            for (int j=0;j<warmups;j++) run(r);
            stats(r,[&]{ run(r); });
        } else {
            Engine r; eval(r,p,binary);
            if (j2) require(r.unit(r.call("benchPrep",&input)));
            for (int j=0;j<warmups;j++) run(r);
            const auto load=loadavg(); const auto t=Clock::now();
            for (int i=0; i<repetitions; ++i) run(r);
            auto elapsed=Clock::now()-t;
            if (j2) require(r.truth(r.call("benchCheck",&answer)));
            row(warmups ? "warm" : "cold",elapsed,load);
        }
    }
}

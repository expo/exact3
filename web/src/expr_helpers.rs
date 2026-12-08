//! JavaScript helpers selected by the expressions that reach them.
use super::{Checked, Plan, Stdlib};

macro_rules! range_source {
    ($limit:literal) => {
        concat!(
            "const $range=n=>{if(!(n>=0&&n%1===0))throw Error('RangeCount');",
            $limit,
            "return Array.from({length:n},(_,i)=>i)};",
        )
    };
}

#[derive(Clone, Copy)]
pub(crate) enum Helper {
    Equal,
    Slice,
    Number,
    Parsed,
    Fixed,
    Range,
    RangeLimit,
    Time,
    Sort,
    StringExtent,
    CheckedConcat,
    CheckedText,
    CheckedJoin,
    CheckedList,
    Finite,
    Data,
    I53,
    FloatToInt,
    ScalarToUtf16,
    Utf16ToScalar,
    SliceScalars,
    Clamp,
    UnicodeCmp,
    JsonIntScan,
}

impl Helper {
    pub(crate) const ALL: [Self; 24] = [
        Self::Equal,
        Self::Slice,
        Self::Number,
        Self::Parsed,
        Self::Fixed,
        Self::Range,
        Self::RangeLimit,
        Self::Time,
        Self::Sort,
        Self::StringExtent,
        Self::CheckedConcat,
        Self::CheckedText,
        Self::CheckedJoin,
        Self::CheckedList,
        Self::Finite,
        Self::Data,
        Self::I53,
        Self::FloatToInt,
        Self::ScalarToUtf16,
        Self::Utf16ToScalar,
        Self::SliceScalars,
        Self::Clamp,
        Self::UnicodeCmp,
        Self::JsonIntScan,
    ];

    pub(crate) fn require(self, plan: &Plan) {
        let bits = &plan.facts.expr_helpers;
        bits.set(bits.get().with(self));
    }

    pub(crate) fn needed(self, plan: &Plan) -> bool {
        plan.facts.expr_helpers.get().has(self)
    }

    pub(crate) fn source(self) -> &'static str {
        match self {
            Self::Equal => "const equal=(a,b)=>a===b||(Array.isArray(a)&&Array.isArray(b)&&a.length===b.length&&a.every((v,i)=>equal(v,b[i])));",
            Self::Slice => "const $slice=(v,a,b)=>typeof v=='string'?v.slice(a,b).toWellFormed():v.slice(a,b);",
            Self::Number => "const $num=s=>{s=s.trim();if(!/^[+-]?(\\d+\\.?\\d*|\\.\\d+)([eE][+-]?\\d+)?$/.test(s))return null;const n=+s;return isFinite(n)&&(n||!/[1-9]/.test(s.split(/e/i)[0]))?n:null};",
            Self::Parsed => include_str!("number-rows.js"),
            Self::Fixed => "const $fixed=(n,d)=>isFinite(n)?n.toFixed(d):'';",
            Self::Range => range_source!(""),
            Self::RangeLimit => range_source!("if(n>$rangeLimit)throw Error('IterationLimit');"),

            Self::Time => "const $time=(t,o,s)=>{const w=Math.trunc(t)+o*6e4;if(!isFinite(w)||Math.abs(o)>1080||w<-621355968e5||w>2534023007999.99e2)return'';const m=Math.floor((w%864e5+864e5)%864e5/6e4),h=m/60|0,d=h%12||12;return(s=='2-digit'&&d<10?'0':'')+d+':'+String(m%60).padStart(2,'0')+(h<12?' AM':' PM')};",
            Self::Sort => "const $sort=(a,k,d)=>{const c=(x,y)=>(x=x!==x?0:x,y=y!==y?0:y,x<y?-1:x>y?1:0);return a.map((_,i)=>i).sort((i,j)=>d?c(k[j],k[i]):c(k[i],k[j])).map(i=>a[i])};",
            Self::StringExtent => concat_limit(),
            Self::CheckedConcat => "const $concat=(a,b,limit)=>{if(!$fits(a,b,limit))throw Error('StringTooLong');return a+b};",
            Self::CheckedText => "const $checkedText=(v,limit)=>{if(!$fits(v,'',limit))throw Error('StringTooLong');return v};",
            Self::CheckedJoin => concat!(
                "function $checkedJoin(items,sep,limit){if(!items.length)return '';",
                "const gaps=items.length-1,size=s=>{let n=0;for(const c of s){const v=c.codePointAt(0);n+=v<128?1:v<2048?2:v<65536?3:4}return n};",
                "let n=gaps*sep.length;for(const s of items)n+=String(s).length;",
                "if(n*3>limit){if(n>limit)throw Error('StringTooLong');n=gaps*size(sep);",
                "for(const s of items){n+=size(String(s));if(n>limit)throw Error('StringTooLong')}}return items.join(sep)};"
            ),
            Self::CheckedList => concat!(
                "function $checkedList(value,maxBytes,maxNodes,maxDepth){let bytes=0,nodes=0;",
                "function measure(v,depth){if(depth>maxDepth)throw Error('ValueTooDeep');",
                "if(++nodes>maxNodes)throw Error('ValueTooLarge');",
                "if(Array.isArray(v)){for(const part of v)measure(part,depth+1);return}",
                "if(typeof v!=='string')return;if(bytes+v.length>maxBytes)throw Error('ValueTooLarge');",
                "if(/^[\\x00-\\x7f]*$/.test(v))bytes+=v.length;",
                "else for(const c of v){const n=c.codePointAt(0);bytes+=n<128?1:n<2048?2:n<65536?3:4;",
                "if(bytes>maxBytes)throw Error('ValueTooLarge')}}measure(value,0);return value};"
            ),
            Self::Finite => include_str!("finite.js"),
            Self::Data => include_str!("dataset.js"),
            Self::I53 => concat!(
                "const $i53=n=>{if(!Number.isSafeInteger(n))throw Error('NumericFault');return n+0};",
                "const $i53Add=(a,b)=>$i53(a+b),$i53Sub=(a,b)=>$i53(a-b),$i53Mul=(a,b)=>$i53(a*b),",
                "$i53Div=(a,b)=>{if(b===0)throw Error('NumericFault');return $i53(Math.trunc(a/b))},",
                "$i53Rem=(a,b)=>{if(b===0)throw Error('NumericFault');return $i53(a%b)},",
                "$i53Neg=a=>$i53(-a);"
            ),
            Self::FloatToInt => concat!(
                "const $f2i=(x,m)=>{if(!Number.isFinite(x))throw Error('NumericFault');",
                "let r;if(m===0)r=Math.trunc(x);else if(m===1){const t=Math.trunc(x),f=Math.abs(x-t);r=f>=0.5?t+(x<0?-1:1):t}else r=Math.floor(x);",
                "if(!Number.isSafeInteger(r))throw Error('NumericFault');return r+0};"
            ),
            Self::ScalarToUtf16 => concat!(
                "const $s2u16=(s,idx)=>{if(idx<0)return null;let u=0,i=0;",
                "for(const c of s){if(i===idx)return u;u+=c.length;i++}return i===idx?u:null};"
            ),
            Self::Utf16ToScalar => concat!(
                "const $u162s=(s,idx)=>{if(idx<0||idx>s.length)return null;let u=0,i=0;",
                "for(const c of s){if(u===idx)return i;if(u>idx)return null;u+=c.length;i++}",
                "return u===idx?i:null};"
            ),
            Self::SliceScalars => concat!(
                "const $sliceScalars=(s,a,b)=>{const cs=[...s];",
                "const lo=Math.max(0,Math.min(cs.length,Math.trunc(a)));",
                "const hi=Math.max(lo,Math.min(cs.length,Math.trunc(b)));",
                "return cs.slice(lo,hi).join('')};"
            ),
            Self::Clamp => concat!(
                "const $clamp=(v,lo,hi)=>{if(!Number.isFinite(v)||!Number.isFinite(lo)||!Number.isFinite(hi)||lo>hi)throw Error('NumericFault');",
                "return v<lo?lo:v>hi?hi:v+0};"
            ),
            Self::UnicodeCmp => concat!(
                "const $ucmp=(a,b)=>{const ia=a[Symbol.iterator](),ib=b[Symbol.iterator]();",
                "for(;;){const ra=ia.next(),rb=ib.next();if(ra.done&&rb.done)return 0;",
                "if(ra.done)return -1;if(rb.done)return 1;",
                "const ca=ra.value.codePointAt(0),cb=rb.value.codePointAt(0);",
                "if(ca!==cb)return ca<cb?-1:1}};"
            ),
            Self::JsonIntScan => concat!(
                "const $jsonInt=raw=>{const s=String(raw).trim();",
                "const m=/^(-?)(0|[1-9]\\d*)(?:\\.(\\d+))?(?:[eE]([+-]?\\d+))?$/.exec(s);",
                "if(!m)throw Error('InvalidIntJson');",
                "const sign=m[1],frac=m[3]||'',expStr=m[4]||'';",
                "let d=(m[2]+frac).replace(/^0+/,'');if(!d)return 0;",
                "const e=expStr?Number(expStr):0;if(!Number.isSafeInteger(e))throw Error('NumericFault');",
                "let tz=0;while(tz<d.length&&d.charCodeAt(d.length-1-tz)===48)tz++;",
                "const sig=d.slice(0,d.length-tz),shift=e-frac.length+tz;",
                "if(shift<0)throw Error('InvalidIntJson');",
                "if(sig.length+shift>16)throw Error('NumericFault');",
                "const bi=BigInt(sign+sig+'0'.repeat(shift));",
                "if(bi<-9007199254740991n||bi>9007199254740991n)throw Error('NumericFault');",
                "return Number(bi)};",
                "function $jsonCheckInts(src,schema,ptr){if(!schema)return;let i=0,n=src.length;",
                "const ws=()=>{while(i<n&&' \\t\\r\\n'.includes(src[i]))i++};",
                "const str=()=>{if(src[i]!=='\"')throw Error('InvalidJson');const st=i++;while(i<n){const c=src[i++];if(c==='\\\\'){if(i>=n)throw Error('InvalidJson');i++}else if(c==='\"')return JSON.parse(src.slice(st,i))}throw Error('InvalidJson')};",
                "const skip=()=>{ws();const c=src[i];if(c==='\"'){str();return}if(c==='{'){i++;ws();if(src[i]==='}'){i++;return}for(;;){ws();str();ws();if(src[i++]!==':')throw Error('InvalidJson');skip();ws();if(src[i]===','){i++;continue}if(src[i]==='}'){i++;return}throw Error('InvalidJson')}}if(c==='['){i++;ws();if(src[i]===']'){i++;return}for(;;){skip();ws();if(src[i]===','){i++;continue}if(src[i]===']'){i++;return}throw Error('InvalidJson')}}while(i<n&&!',}] \\t\\r\\n'.includes(src[i]))i++};",
                "const check=sc=>{ws();if(sc===0){skip();return}if(sc===1){const st=i;while(i<n&&!',}] \\t\\r\\n'.includes(src[i]))i++;$jsonInt(src.slice(st,i));return}if(Array.isArray(sc)){if(sc[0]==='o'){if(src.startsWith('null',i)){i+=4;return}check(sc[1]);return}if(src[i]!=='[')return skip();i++;ws();if(src[i]===']'){i++;return}for(;;){check(sc[1]);ws();if(src[i]===','){i++;continue}if(src[i]===']'){i++;return}return}}if(src[i]!=='{')return skip();i++;ws();if(src[i]==='}'){i++;return}for(;;){ws();const k=str();ws();if(src[i++]!==':')return;if(Object.hasOwn(sc,k))check(sc[k]);else skip();ws();if(src[i]===','){i++;continue}if(src[i]==='}'){i++;return}return}};",
                "const segs=ptr?ptr.split('/').filter(Boolean).map(p=>p.replace(/~1/g,'/').replace(/~0/g,'~')):[];",
                "const walk=(d)=>{if(d===segs.length){check(schema);return}ws();if(src[i]!=='{')return;i++;ws();if(src[i]==='}')return;for(;;){ws();const k=str();ws();if(src[i++]!==':')return;if(k===segs[d])walk(d+1);else skip();ws();if(src[i]===','){i++;continue}if(src[i]==='}')return;return}};walk(0)}"
            ),
        }
    }
}

pub(crate) fn function_helper(f: Stdlib) -> Option<Helper> {
    match f {
        Stdlib::Slice => Some(Helper::Slice),
        Stdlib::ParseNumber => Some(Helper::Number),
        Stdlib::ToFixed => Some(Helper::Fixed),
        Stdlib::Range => Some(Helper::Range),
        Stdlib::FormatTime => Some(Helper::Time),
        Stdlib::SortBy => Some(Helper::Sort),
        Stdlib::ScalarToUtf16 => Some(Helper::ScalarToUtf16),
        Stdlib::Utf16ToScalar => Some(Helper::Utf16ToScalar),
        Stdlib::SliceScalars => Some(Helper::SliceScalars),
        Stdlib::Clamp => Some(Helper::Clamp),
        _ => None,
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Helpers(u32);

impl Helpers {
    pub(crate) fn with(self, helper: Helper) -> Self {
        Self(self.0 | 1 << helper as u8)
    }

    fn has(self, helper: Helper) -> bool {
        self.0 & (1 << helper as u8) != 0
    }

    pub(crate) fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) fn definitions(self, development: bool, has_equality: bool) -> Checked<String> {
        use Helper::*;
        let selected = if self.has(Parsed) {
            self.with(Number)
        } else {
            self
        };
        let selected = if selected.has(CheckedConcat) || selected.has(CheckedText) {
            selected.with(StringExtent)
        } else {
            selected
        };
        let mut definitions = String::new();
        for helper in Helper::ALL {
            if !selected.has(helper) {
                continue;
            }
            match helper {
                Data => definitions.push_str(&super::dataset::definitions()),
                Range if selected.has(RangeLimit) => definitions.push_str(&format!(
                    "const $rangeLimit={};{}",
                    exact_runner::vm::MAX_LIST_STEPS,
                    RangeLimit.source(),
                )),
                RangeLimit => (),
                Equal if has_equality => (),
                Number if development => {
                    definitions.push_str(&crate::turn_work::number(Number.source())?)
                }
                _ => definitions.push_str(helper.source()),
            }
        }
        Ok(definitions)
    }
}

fn concat_limit() -> &'static str {
    concat!(
        "const $fits=(a,b,limit)=>{const length=a.length+b.length;",
        "if(length*3<=limit)return true;if(length>limit)return false;",
        "let bytes=0;for(const s of [a,b])for(const c of s){const n=c.codePointAt(0);",
        "bytes+=n<128?1:n<2048?2:n<65536?3:4;if(bytes>limit)return false}return true};",
    )
}

pub(crate) fn concat_fits(left: &str, right: &str) -> String {
    format!("$fits({left},{right},{})", exact_plan::strings::MAX_STRING)
}

pub(crate) fn checked_concat(left: &str, right: &str) -> String {
    format!(
        "$concat({left},{right},{})",
        exact_plan::strings::MAX_STRING
    )
}

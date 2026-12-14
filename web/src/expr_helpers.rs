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

// Ordinary lists start at depth zero. A page joins an existing list one level down.
macro_rules! measure_value {
    () => {
        concat!(
            "function measure(v,depth){if(depth>maxDepth)throw Error('ValueTooDeep');",
            "if(++nodes>maxNodes)throw Error('ValueTooLarge');",
            "if(Array.isArray(v)){for(const part of v)measure(part,depth+1);return}",
            "if(typeof v!=='string')return;if(bytes+v.length>maxBytes)throw Error('ValueTooLarge');",
            "if(/^[\\x00-\\x7f]*$/.test(v))bytes+=v.length;",
            "else for(const c of v){const n=c.codePointAt(0);bytes+=n<128?1:n<2048?2:n<65536?3:4;",
            "if(bytes>maxBytes)throw Error('ValueTooLarge')}}"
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
    EscapeHtml,
    StringExtent,
    CheckedConcat,
    CheckedText,
    CheckedJoin,
    CheckedList,
    Finite,
    Data,
}

impl Helper {
    pub(crate) const fn measure_value() -> &'static str {
        measure_value!()
    }

    pub(crate) const ALL: [Self; 17] = [
        Self::Equal,
        Self::Slice,
        Self::Number,
        Self::Parsed,
        Self::Fixed,
        Self::Range,
        Self::RangeLimit,
        Self::Time,
        Self::Sort,
        Self::EscapeHtml,
        Self::StringExtent,
        Self::CheckedConcat,
        Self::CheckedText,
        Self::CheckedJoin,
        Self::CheckedList,
        Self::Finite,
        Self::Data,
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
            Self::EscapeHtml => concat!(
                r#"const $entities={'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'};"#,
                "const $escapeHtml=s=>{if(s.length*6>$htmlLimit){",
                "let bytes=0;for(const c of s){const n=c.codePointAt(0);",
                "bytes+=$entities[c]?.length??(n<128?1:n<2048?2:n<65536?3:4);",
                "if(bytes>$htmlLimit)throw Error('StringTooLong')}}",
                r#"return s.replace(/[&<>"']/g,c=>$entities[c])};"#,
            ),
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
                measure_value!(),
                "measure(value,0);return value};"
            ),
            Self::Finite => include_str!("finite.js"),
            Self::Data => include_str!("dataset.js"),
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
        Stdlib::EscapeHtml => Some(Helper::EscapeHtml),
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
                    exact_plan::bytecode::MAX_LIST_STEPS,
                    RangeLimit.source(),
                )),
                RangeLimit => (),
                EscapeHtml => definitions.push_str(&format!(
                    "const $htmlLimit={};{}",
                    exact_plan::strings::MAX_STRING,
                    EscapeHtml.source(),
                )),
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

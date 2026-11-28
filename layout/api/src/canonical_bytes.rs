//! Little-endian encoding of the canonical tables. Collection lengths are u64.
use crate::*;

trait Encode {
    fn encode(&self, out: &mut Vec<u8>);
}
macro_rules! integers {
    ($($ty:ty),*) => {$(
        impl Encode for $ty {
            fn encode(&self,out:&mut Vec<u8>){out.extend(self.to_le_bytes())}
        }
    )*};
}
integers!(u8, i32, u32, u64);
impl Encode for bool {
    fn encode(&self, out: &mut Vec<u8>) {
        out.push(u8::from(*self))
    }
}
impl Encode for LayoutUnit {
    fn encode(&self, out: &mut Vec<u8>) {
        self.raw().encode(out)
    }
}
macro_rules! ids {
    ($($ty:ty),*) => {$(
        impl Encode for $ty {
            fn encode(&self,out:&mut Vec<u8>){self.0.encode(out)}
        }
    )*};
}
ids!(
    SpaceId,
    FragmentId,
    ExclusionSpaceId,
    LinesId,
    BreakTokenId,
    EstimateRevision,
    Epoch,
    EnvRevision,
    Definite,
    BreakRules
);
impl<T: Encode> Encode for Option<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        self.is_some().encode(out);
        if let Some(v) = self {
            v.encode(out)
        }
    }
}
impl<A: Encode, B: Encode> Encode for (A, B) {
    fn encode(&self, out: &mut Vec<u8>) {
        self.0.encode(out);
        self.1.encode(out)
    }
}
impl<T: Encode> Encode for [T] {
    fn encode(&self, out: &mut Vec<u8>) {
        (self.len() as u64).encode(out);
        for v in self {
            v.encode(out)
        }
    }
}
impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, out: &mut Vec<u8>) {
        self.as_slice().encode(out)
    }
}

macro_rules! record {
    ($name:ident {$($field:ident),+}) => {
        impl Encode for $name {
            fn encode(&self,out:&mut Vec<u8>){
                let Self{$($field),+}=self;
                $($field.encode(out);)+
            }
        }
    };
}
record!(NodeKey { index, generation });
record!(Writing { mode, direction });
record!(LayoutPoint { x, y });
record!(LayoutSize { width, height });
record!(LayoutRect {
    x,
    y,
    width,
    height
});
record!(LayoutSides {
    top,
    right,
    bottom,
    left
});
record!(MarginStrut { positive, negative });
record!(Fragmentainer {
    available_block,
    break_rules
});
record!(Baselines { first, last });
record!(ScrollGeometry { port, overflow });
record!(OutOfFlow {
    node,
    static_position,
    static_writing,
    static_rect,
    containing_block
});
record!(StaticPositionRect { size, align });
record!(PositioningContainer {
    padding_box,
    writing
});
record!(ExclusionRect { rect, side });
record!(ExclusionSpace { rects });
record!(PlacedChild { offset, fragment });
record!(ConstraintSpace {
    available,
    fixed,
    percent_basis,
    ignore_own_size,
    ignore_own_bounds,
    layout_root,
    new_formatting_context,
    margin_strut,
    bfc_offset,
    clearance_floor,
    exclusions,
    fragmentainer,
    incoming_break,
    writing,
    env
});
record!(Fragment {
    node,
    index,
    key,
    size,
    children,
    lines,
    overflow,
    scroll,
    baselines,
    padding,
    border,
    bfc_block_offset,
    self_collapsing,
    end_margin_strut,
    exclusions_out,
    break_token,
    out_of_flow,
    proof,
    provisional
});
record!(CanonicalTree {
    root,
    fragments,
    spaces,
    exclusions,
    lines,
    breaks
});

macro_rules! tags {
    ($ty:ident {$($variant:ident=$tag:literal),+}) => {
        impl Encode for $ty {
            fn encode(&self,out:&mut Vec<u8>){out.push(match self{$(Self::$variant=>$tag),+})}
        }
    };
}
tags!(WritingMode{HorizontalTb=0,VerticalRl=1,VerticalLr=2});
tags!(Direction{Ltr=0,Rtl=1});
tags!(StaticAlignment{Near=0,Far=1,Center=2,SafeCenterNear=3,SafeCenterFar=4,SafeFar=5,SafeNear=6});
tags!(FloatSide{None=0,Left=1,Right=2,InlineStart=3,InlineEnd=4});
tags!(HeightProof{Definite=0,Measured=1,Unproved=2});
impl Encode for Available {
    fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Available::Definite(v) => {
                out.push(0);
                v.encode(out)
            }
            Available::MinContent => out.push(1),
            Available::MaxContent => out.push(2),
        }
    }
}
impl Encode for ChildList {
    fn encode(&self, out: &mut Vec<u8>) {
        (self.len() as u64).encode(out);
        for v in self.iter() {
            v.encode(out)
        }
    }
}
impl CanonicalTree {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode(&mut out);
        out
    }
}

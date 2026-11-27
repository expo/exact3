use super::{metal::translate, reflect::Shader};
use exact_gpu_device::{VertexLayout, VertexStep};

#[test]
fn size_words_match_the_emitted_msl_struct() {
    let shader = Shader::parse(
        "
@group(0) @binding(7) var<storage,read> last_slot: array<f32>;
@group(0) @binding(1) var<storage,read> first_slot: array<f32>;
@vertex fn v(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(last_slot[i]+first_slot[i]);
}",
    )
    .unwrap();
    let layouts = vec![
        VertexLayout {
            stride: 8,
            step: VertexStep::Vertex,
            attributes: vec![]
        };
        2
    ];
    let (msl, stages) = translate(&shader, &layouts).unwrap();
    let members = msl
        .split_once("struct _mslBufferSizes {")
        .unwrap()
        .1
        .split_once("};")
        .unwrap()
        .0;
    let fields: Vec<_> = members.split_whitespace().collect();
    assert_eq!(
        fields,
        [
            "uint",
            "size0;",
            "uint",
            "size1;",
            "uint",
            "buffer_size29;",
            "uint",
            "buffer_size28;"
        ]
    );
    assert_eq!(
        stages[0].pack_sizes_buffer(|slot| u64::from(slot) * 16),
        [16, 0, 464, 448]
    );
    assert!(msl.contains("[[buffer(30)]]"));
    assert!(msl.contains("_buffer_sizes.buffer_size29 / 8"));
}

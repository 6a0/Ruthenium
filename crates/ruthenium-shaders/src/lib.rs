//! Ruthenium's shaders, as SPIR-V compiled offline from `glsl/` by `cargo xtask shaders`
//! (a pinned glslc; CI fails if the committed SPIR-V is stale). Nothing is compiled at
//! build time or at run time.

mod generated;
pub mod interface;

pub use generated::*;

/// Bytes of the one push-constant range every pipeline layout has (`glsl/include/push.glsl`).
pub const PUSH_CONSTANT_BYTES: u32 = 128;

/// Storage for `include_bytes!` with SPIR-V's 4-byte alignment.
#[doc(hidden)]
#[repr(C, align(4))]
pub struct Aligned<T: ?Sized>(pub T);

impl<T: ?Sized> std::fmt::Debug for Aligned<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Aligned(..)")
    }
}

/// One compiled shader stage.
pub struct Spirv {
    /// Source file name, e.g. `background.frag`.
    pub name: &'static str,
    #[doc(hidden)]
    pub bytes: &'static Aligned<[u8]>,
}

impl std::fmt::Debug for Spirv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Spirv")
            .field("name", &self.name)
            .field("bytes", &self.bytes.0.len())
            .finish()
    }
}

impl Spirv {
    /// The module as 32-bit words, as `vkCreateShaderModule` takes it.
    pub fn words(&self) -> &'static [u32] {
        let bytes = &self.bytes.0;
        assert!(
            bytes.len().is_multiple_of(4),
            "{}: SPIR-V length is not a multiple of 4",
            self.name
        );
        // SAFETY: `Aligned` gives the bytes 4-byte alignment, the length is a multiple of 4,
        // and every bit pattern is a valid u32.
        unsafe { std::slice::from_raw_parts(bytes.as_ptr().cast::<u32>(), bytes.len() / 4) }
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! spirv {
    ($name:literal) => {
        $crate::Spirv {
            name: $name,
            bytes: &$crate::Aligned(*include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/spirv/",
                $name,
                ".spv"
            ))),
        }
    };
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// What a fragment shader is given may differ between the instances of one draw. An
    /// index into the textures or samplers that comes from it has to be marked
    /// (`nonuniformEXT`), or a GPU may read them all with one instance's.
    #[test]
    fn an_index_from_a_fragments_inputs_is_marked_as_non_uniform() {
        let mut found = 0;
        for s in ALL.iter().filter(|s| s.name.ends_with(".frag")) {
            let words = s.words();
            let mut code = Vec::new();
            let mut at = 5;
            while at < words.len() {
                let len = (words[at] >> 16) as usize;
                code.push((words[at] & 0xFFFF, &words[at + 1..at + len]));
                at += len;
            }
            let (mut varies, mut tables, mut marked) = (HashSet::new(), Vec::new(), Vec::new());
            for &(op, w) in &code {
                match op {
                    // OpDecorate NonUniform; OpVariable: an input, or a table (the storage
                    // class of samplers and images is UniformConstant).
                    71 if w[1] == 5300 => marked.push(w[0]),
                    59 if w[2] == 1 => _ = varies.insert(w[1]),
                    59 if w[2] == 0 => tables.push(w[1]),
                    _ => {}
                }
            }
            // What is computed from an input, until nothing more is (loops go backwards).
            loop {
                let before = varies.len();
                for &(op, w) in &code {
                    let from = match op {
                        // OpStore: into the variable.
                        62 => {
                            if varies.contains(&w[1]) {
                                varies.insert(w[0]);
                            }
                            continue;
                        }
                        // OpExtInst: a set and a number before the operands.
                        12 => &w[4..],
                        // OpLoad, OpCompositeExtract, OpCopyObject: the first operand.
                        61 | 81 | 83 => &w[2..3],
                        // OpAccessChain, OpVectorShuffle's vectors, conversions,
                        // arithmetic, comparisons, bits, OpPhi.
                        65 | 80 | 109..=205 | 245 => &w[2..],
                        79 => &w[2..4],
                        _ => continue,
                    };
                    if from.iter().any(|id| varies.contains(id)) {
                        varies.insert(w[1]);
                    }
                }
                if varies.len() == before {
                    break;
                }
            }
            for &(op, w) in &code {
                if op == 65 && tables.contains(&w[2]) && varies.contains(&w[3]) {
                    found += 1;
                    assert!(
                        marked.contains(&w[1]),
                        "{}: an index that may differ within a draw is not marked",
                        s.name
                    );
                }
            }
        }
        assert!(found > 0, "no shader picks by an input");
    }

    #[test]
    fn every_module_is_spirv() {
        assert!(!ALL.is_empty());
        for s in ALL {
            let w = s.words();
            assert_eq!(w[0], 0x0723_0203, "{}: bad SPIR-V magic", s.name);
            // Version word: SPIR-V 1.5 at most (Vulkan 1.2).
            assert!(
                w[1] <= 0x0001_0500,
                "{}: SPIR-V version {:#x}",
                s.name,
                w[1]
            );
        }
    }
}

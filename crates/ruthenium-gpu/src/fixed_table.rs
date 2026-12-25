//! Shaders for a texture table without descriptor indexing ([`TextureTablePath::Fixed`]).
//!
//! The committed SPIR-V declares the table as a runtime array and marks every index that
//! may differ between the invocations of one draw as non-uniform. A device without
//! `runtimeDescriptorArray` or `shaderSampledImageArrayNonUniformIndexing` (Intel Gen7) accepts
//! neither, so for it each module is rewritten as it is loaded, into what the same GLSL
//! gives with `u_textures[SLOTS]` and without `nonuniformEXT`:
//!
//! - the runtime array of images becomes an array of the table's size, indexed as core
//!   Vulkan lets one be (`shaderSampledImageArrayDynamicIndexing`, whose capability the
//!   module declares in the runtime array's place);
//! - the `NonUniform` decorations go, and with them the capabilities only they and the
//!   runtime array needed.
//!
//! Nothing else changes: the same bindings, the same code. What the decorations promised
//! the driver is then kept by how the draws are made: a pipeline whose shaders had them
//! draws one instance per draw ([`crate::Pass`]), and an instance reads one texture.
//!
//! [`TextureTablePath::Fixed`]: crate::TextureTablePath::Fixed

const MAGIC: u32 = 0x0723_0203;
const HEADER_WORDS: usize = 5;

const OP_EXTENSION: u32 = 10;
const OP_CAPABILITY: u32 = 17;
const OP_TYPE_INT: u32 = 21;
const OP_TYPE_IMAGE: u32 = 25;
const OP_TYPE_SAMPLER: u32 = 26;
const OP_TYPE_SAMPLED_IMAGE: u32 = 27;
const OP_TYPE_ARRAY: u32 = 28;
const OP_TYPE_RUNTIME_ARRAY: u32 = 29;
const OP_CONSTANT: u32 = 43;
const OP_DECORATE: u32 = 71;

const DECORATION_NON_UNIFORM: u32 = 5300;
const CAPABILITY_SAMPLED_IMAGE_ARRAY_DYNAMIC_INDEXING: u32 = 29;
const CAPABILITY_SHADER_NON_UNIFORM: u32 = 5301;
const CAPABILITY_RUNTIME_DESCRIPTOR_ARRAY: u32 = 5302;
const CAPABILITY_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING: u32 = 5307;
/// The capabilities of descriptor indexing, each behind a device feature (5301 to 5312).
const INDEXING_CAPABILITIES: std::ops::RangeInclusive<u32> = 5301..=5312;
const DESCRIPTOR_INDEXING_EXTENSION: &[u8] = b"SPV_EXT_descriptor_indexing";

/// The instructions of a module, each as its opcode and all its words.
fn instructions(words: &[u32]) -> impl Iterator<Item = Result<(u32, &[u32]), String>> {
    let mut rest = words.get(HEADER_WORDS..).unwrap_or(&[]);
    std::iter::from_fn(move || {
        let &first = rest.first()?;
        let len = (first >> 16) as usize;
        if len == 0 || len > rest.len() {
            rest = &[];
            return Some(Err(format!("an instruction of {len} words")));
        }
        let (instruction, after) = rest.split_at(len);
        rest = after;
        Some(Ok((first & 0xFFFF, instruction)))
    })
}

fn check_header(words: &[u32]) -> Result<(), String> {
    if words.len() < HEADER_WORDS || words[0] != MAGIC {
        return Err("not SPIR-V".into());
    }
    Ok(())
}

/// Whether the literal string that starts at `words` is `text`.
fn literal_is(words: &[u32], text: &[u8]) -> bool {
    let mut bytes = words.iter().flat_map(|w| w.to_le_bytes());
    text.iter().all(|&t| bytes.next() == Some(t)) && bytes.next() == Some(0)
}

/// Whether a module indexes with values that may differ between the invocations of one
/// draw (`nonuniformEXT` in its source).
pub fn indexes_non_uniformly(words: &[u32]) -> bool {
    check_header(words).is_ok()
        && instructions(words)
            .any(|i| matches!(i, Ok((OP_DECORATE, w)) if w.get(2) == Some(&DECORATION_NON_UNIFORM)))
}

/// The module rewritten for a table of `slots` textures on a device without descriptor
/// indexing (see the module docs). `Err` says why it can't be: it is not SPIR-V, or
/// it needs something of descriptor indexing that the rewrite does not take away.
pub fn fixed_table_spirv(words: &[u32], slots: u32) -> Result<Vec<u32>, String> {
    check_header(words)?;
    if slots == 0 {
        return Err("a table of no textures".into());
    }
    // What the types section says before anything is written: where the 32-bit unsigned
    // type is (an array's length is a constant of it), and which types are images.
    let mut uint: Option<(u32, usize)> = None;
    let mut images = Vec::new();
    let mut opaque = Vec::new();
    let mut indexes_dynamically = false;
    for (at, i) in instructions(words).enumerate() {
        let (op, w) = i?;
        match (op, w) {
            (OP_CAPABILITY, &[_, CAPABILITY_SAMPLED_IMAGE_ARRAY_DYNAMIC_INDEXING]) => {
                indexes_dynamically = true;
            }
            (OP_TYPE_INT, &[_, id, 32, 0]) if uint.is_none() => uint = Some((id, at)),
            (OP_TYPE_IMAGE, &[_, id, ..]) => images.push(id),
            (OP_TYPE_SAMPLER | OP_TYPE_SAMPLED_IMAGE, &[_, id, ..]) => opaque.push(id),
            _ => {}
        }
    }
    let mut bound = words[3];
    let mut fresh = || {
        let id = bound;
        bound += 1;
        id
    };
    let mut out = Vec::with_capacity(words.len() + 8);
    out.extend_from_slice(&words[..HEADER_WORDS]);
    let mut uint_written = false;
    for (at, i) in instructions(words).enumerate() {
        let (op, w) = i?;
        match (op, w) {
            (OP_CAPABILITY, &[_, CAPABILITY_RUNTIME_DESCRIPTOR_ARRAY]) => {
                // The array it was for is indexed as before, now as one of a known size.
                if !indexes_dynamically {
                    indexes_dynamically = true;
                    out.extend_from_slice(&[
                        2 << 16 | OP_CAPABILITY,
                        CAPABILITY_SAMPLED_IMAGE_ARRAY_DYNAMIC_INDEXING,
                    ]);
                }
            }
            (
                OP_CAPABILITY,
                &[
                    _,
                    CAPABILITY_SHADER_NON_UNIFORM
                    | CAPABILITY_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING,
                ],
            ) => {}
            (OP_CAPABILITY, &[_, c]) if INDEXING_CAPABILITIES.contains(&c) => {
                return Err(format!("capability {c} of descriptor indexing"));
            }
            (OP_EXTENSION, w) if literal_is(&w[1..], DESCRIPTOR_INDEXING_EXTENSION) => {}
            (OP_DECORATE, w) if w.get(2) == Some(&DECORATION_NON_UNIFORM) => {}
            (OP_TYPE_INT, &[_, id, 32, 0]) if uint == Some((id, at)) => {
                // Unless an array before it needed it and has it written already.
                if !uint_written {
                    out.extend_from_slice(w);
                    uint_written = true;
                }
            }
            (OP_TYPE_RUNTIME_ARRAY, &[_, id, element]) if images.contains(&element) => {
                let uint_id = match uint {
                    Some((id, _)) => id,
                    None => {
                        let id = fresh();
                        uint = Some((id, usize::MAX));
                        id
                    }
                };
                if !uint_written {
                    out.extend_from_slice(&[4 << 16 | OP_TYPE_INT, uint_id, 32, 0]);
                    uint_written = true;
                }
                let length = fresh();
                out.extend_from_slice(&[4 << 16 | OP_CONSTANT, uint_id, length, slots]);
                out.extend_from_slice(&[4 << 16 | OP_TYPE_ARRAY, id, element, length]);
            }
            (OP_TYPE_RUNTIME_ARRAY, &[_, _, element]) if opaque.contains(&element) => {
                return Err("a runtime array of samplers".into());
            }
            _ => out.extend_from_slice(w),
        }
    }
    out[3] = bound;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(opcode: u32, operands: &[u32]) -> Vec<u32> {
        let mut w = vec![(operands.len() as u32 + 1) << 16 | opcode];
        w.extend_from_slice(operands);
        w
    }

    fn module(bound: u32, instructions: &[Vec<u32>]) -> Vec<u32> {
        let mut w = vec![MAGIC, 0x0001_0500, 0, bound, 0];
        w.extend(instructions.iter().flatten());
        w
    }

    fn text(s: &str) -> Vec<u32> {
        let mut bytes = s.as_bytes().to_vec();
        bytes.push(0);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_le_bytes(c))
            .collect()
    }

    const OP_TYPE_FLOAT: u32 = 22;
    const OP_TYPE_POINTER: u32 = 32;
    const OP_TYPE_STRUCT: u32 = 30;
    /// An image type's operands after its id: sampled float 2D, as `texture2D`.
    const IMAGE: [u32; 7] = [1, 1, 0, 0, 0, 1, 0];

    #[test]
    fn the_runtime_array_of_images_gets_the_tables_size() {
        // uint first, as glslang writes it when the shader indexes with one.
        let image = [&[3u32, 2][..], &IMAGE[1..]].concat();
        let before = module(
            8,
            &[
                op(OP_CAPABILITY, &[1]),
                op(OP_CAPABILITY, &[CAPABILITY_RUNTIME_DESCRIPTOR_ARRAY]),
                op(OP_TYPE_INT, &[1, 32, 0]),
                op(OP_TYPE_FLOAT, &[2, 32]),
                op(OP_TYPE_IMAGE, &image),
                op(OP_TYPE_RUNTIME_ARRAY, &[4, 3]),
                op(OP_TYPE_POINTER, &[5, 0, 4]),
                // A buffer's runtime array stays one.
                op(OP_TYPE_RUNTIME_ARRAY, &[6, 1]),
                op(OP_TYPE_STRUCT, &[7, 6]),
            ],
        );
        assert!(!indexes_non_uniformly(&before));
        let after = fixed_table_spirv(&before, 128).unwrap();
        let expected = module(
            9,
            &[
                op(OP_CAPABILITY, &[1]),
                op(
                    OP_CAPABILITY,
                    &[CAPABILITY_SAMPLED_IMAGE_ARRAY_DYNAMIC_INDEXING],
                ),
                op(OP_TYPE_INT, &[1, 32, 0]),
                op(OP_TYPE_FLOAT, &[2, 32]),
                op(OP_TYPE_IMAGE, &image),
                op(OP_CONSTANT, &[1, 8, 128]),
                op(OP_TYPE_ARRAY, &[4, 3, 8]),
                op(OP_TYPE_POINTER, &[5, 0, 4]),
                op(OP_TYPE_RUNTIME_ARRAY, &[6, 1]),
                op(OP_TYPE_STRUCT, &[7, 6]),
            ],
        );
        assert_eq!(after, expected);
    }

    #[test]
    fn the_length_finds_its_type_wherever_it_is() {
        let image = [&[2u32, 1][..], &IMAGE[1..]].concat();
        // Declared after the array: it moves up, and is not written twice.
        let late = module(
            5,
            &[
                op(OP_TYPE_FLOAT, &[1, 32]),
                op(OP_TYPE_IMAGE, &image),
                op(OP_TYPE_RUNTIME_ARRAY, &[3, 2]),
                op(OP_TYPE_INT, &[4, 32, 0]),
            ],
        );
        assert_eq!(
            fixed_table_spirv(&late, 64).unwrap(),
            module(
                6,
                &[
                    op(OP_TYPE_FLOAT, &[1, 32]),
                    op(OP_TYPE_IMAGE, &image),
                    op(OP_TYPE_INT, &[4, 32, 0]),
                    op(OP_CONSTANT, &[4, 5, 64]),
                    op(OP_TYPE_ARRAY, &[3, 2, 5]),
                ],
            )
        );
        // Not declared at all (a signed one is another type): it is made.
        let none = module(
            5,
            &[
                op(OP_TYPE_FLOAT, &[1, 32]),
                op(OP_TYPE_IMAGE, &image),
                op(OP_TYPE_INT, &[4, 32, 1]),
                op(OP_TYPE_RUNTIME_ARRAY, &[3, 2]),
            ],
        );
        assert_eq!(
            fixed_table_spirv(&none, 64).unwrap(),
            module(
                7,
                &[
                    op(OP_TYPE_FLOAT, &[1, 32]),
                    op(OP_TYPE_IMAGE, &image),
                    op(OP_TYPE_INT, &[4, 32, 1]),
                    op(OP_TYPE_INT, &[5, 32, 0]),
                    op(OP_CONSTANT, &[5, 6, 64]),
                    op(OP_TYPE_ARRAY, &[3, 2, 6]),
                ],
            )
        );
    }

    #[test]
    fn what_marks_an_index_as_non_uniform_goes() {
        let extension = text("SPV_EXT_descriptor_indexing");
        let other = text("SPV_KHR_other");
        let before = module(
            4,
            &[
                op(OP_CAPABILITY, &[1]),
                op(OP_CAPABILITY, &[CAPABILITY_SHADER_NON_UNIFORM]),
                op(
                    OP_CAPABILITY,
                    &[CAPABILITY_SAMPLED_IMAGE_ARRAY_NON_UNIFORM_INDEXING],
                ),
                op(OP_EXTENSION, &extension),
                op(OP_EXTENSION, &other),
                op(OP_DECORATE, &[2, DECORATION_NON_UNIFORM]),
                // Another decoration of the same id stays (30: Location).
                op(OP_DECORATE, &[2, 30, 0]),
            ],
        );
        assert!(indexes_non_uniformly(&before));
        let after = fixed_table_spirv(&before, 128).unwrap();
        assert_eq!(
            after,
            module(
                4,
                &[
                    op(OP_CAPABILITY, &[1]),
                    op(OP_EXTENSION, &other),
                    op(OP_DECORATE, &[2, 30, 0]),
                ],
            )
        );
        assert!(!indexes_non_uniformly(&after));
    }

    #[test]
    fn what_the_rewrite_cannot_take_away_is_refused() {
        // Non-uniform indexing of storage buffers: another feature.
        let buffers = module(2, &[op(OP_CAPABILITY, &[5308])]);
        assert!(fixed_table_spirv(&buffers, 128).is_err());
        // The capability of indexing the array is declared once.
        let twice = module(
            1,
            &[
                op(
                    OP_CAPABILITY,
                    &[CAPABILITY_SAMPLED_IMAGE_ARRAY_DYNAMIC_INDEXING],
                ),
                op(OP_CAPABILITY, &[CAPABILITY_RUNTIME_DESCRIPTOR_ARRAY]),
            ],
        );
        assert_eq!(
            fixed_table_spirv(&twice, 128).unwrap(),
            module(
                1,
                &[op(
                    OP_CAPABILITY,
                    &[CAPABILITY_SAMPLED_IMAGE_ARRAY_DYNAMIC_INDEXING],
                )],
            )
        );
        let samplers = module(
            3,
            &[
                op(OP_TYPE_SAMPLER, &[1]),
                op(OP_TYPE_RUNTIME_ARRAY, &[2, 1]),
            ],
        );
        assert!(fixed_table_spirv(&samplers, 128).is_err());
        assert!(fixed_table_spirv(&[1, 2, 3], 128).is_err());
        assert!(fixed_table_spirv(&module(1, &[]), 0).is_err());
        // An instruction that runs past the end.
        let cut = module(2, &[vec![9 << 16 | OP_TYPE_INT, 1]]);
        assert!(fixed_table_spirv(&cut, 128).is_err());
        assert!(!indexes_non_uniformly(&cut));
        assert!(!indexes_non_uniformly(&[]));
    }
}

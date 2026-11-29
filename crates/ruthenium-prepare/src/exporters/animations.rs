//! Code-defined keyframe animations (`animations` v1, `AnimationsExporter`):
//! every `AnimationDefinition` from `net.minecraft.client.animation.definitions.*`.

use super::Reader;

/// Which part transform component an animation channel offsets (`AnimationChannel.Targets`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimTarget {
    Position,
    Rotation,
    Scale,
}

/// Interpolation mode between keyframes (`AnimationChannel.Interpolations`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimInterp {
    Linear,
    CatmullRom,
}

/// One keyframe in an `AnimationChannel`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyframeData {
    pub timestamp: f32,
    pub pre_target: [f32; 3],
    pub post_target: [f32; 3],
    pub interp: AnimInterp,
}

/// One animation channel on a model bone (`AnimationChannel`).
#[derive(Debug, Clone, PartialEq)]
pub struct AnimChannelData {
    pub target: AnimTarget,
    pub keyframes: Vec<KeyframeData>,
}

/// One `AnimationDefinition`, with bones sorted by name.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationDef {
    pub length_in_seconds: f32,
    pub looping: bool,
    /// `(bone_name, channels)` sorted by `bone_name`.
    pub bones: Vec<(String, Vec<AnimChannelData>)>,
}

impl AnimationDef {
    /// Channels targeting `bone`, if any.
    pub fn bone(&self, bone: &str) -> Option<&[AnimChannelData]> {
        let i = self
            .bones
            .binary_search_by(|(n, _)| n.as_str().cmp(bone))
            .ok()?;
        Some(&self.bones[i].1)
    }
}

/// `animations.bin`: every exported keyframe animation, sorted by `ClassName.FIELD_NAME`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Animations {
    defs: Vec<(String, AnimationDef)>,
}

impl Animations {
    /// Looks up a definition by `ClassName.FIELD_NAME` (e.g. `"FrogAnimation.FROG_WALK"`).
    pub fn get(&self, name: &str) -> Option<&AnimationDef> {
        let i = self
            .defs
            .binary_search_by(|(n, _)| n.as_str().cmp(name))
            .ok()?;
        Some(&self.defs[i].1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &AnimationDef)> {
        self.defs.iter().map(|(n, d)| (n.as_str(), d))
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }
}

impl FromIterator<(String, AnimationDef)> for Animations {
    fn from_iter<T: IntoIterator<Item = (String, AnimationDef)>>(iter: T) -> Animations {
        let mut defs: Vec<_> = iter.into_iter().collect();
        defs.sort_by(|a, b| a.0.cmp(&b.0));
        Animations { defs }
    }
}

/// Parses `animations.bin`.
pub fn read_animations(bytes: &[u8]) -> Result<Animations, String> {
    let mut r = Reader::open(bytes, "animations", 1)?;
    let def_count = r.u32()? as usize;
    let mut defs: Vec<(String, AnimationDef)> = Vec::with_capacity(def_count.min(256));
    for _ in 0..def_count {
        let name = r.string()?;
        if defs.last().is_some_and(|(last, _)| *last >= name) {
            return Err(format!("animation {name} out of order"));
        }
        let length_in_seconds = r.f32()?;
        let looping = match r.u8()? {
            0 => false,
            1 => true,
            b => return Err(format!("animation {name}: invalid looping flag {b}")),
        };
        let bone_count = r.u32()? as usize;
        let mut bones: Vec<(String, Vec<AnimChannelData>)> = Vec::with_capacity(bone_count.min(64));
        for _ in 0..bone_count {
            let bone = r.string()?;
            if bones.last().is_some_and(|(last, _)| *last >= bone) {
                return Err(format!("animation {name}: bone {bone} out of order"));
            }
            let ch_count = r.u32()? as usize;
            let mut channels = Vec::with_capacity(ch_count.min(16));
            for _ in 0..ch_count {
                let target = match r.u8()? {
                    0 => AnimTarget::Position,
                    1 => AnimTarget::Rotation,
                    2 => AnimTarget::Scale,
                    t => return Err(format!("animation {name}: unknown target {t}")),
                };
                let kf_count = r.u32()? as usize;
                let mut keyframes = Vec::with_capacity(kf_count.min(256));
                for _ in 0..kf_count {
                    let timestamp = r.f32()?;
                    let pre_target = [r.f32()?, r.f32()?, r.f32()?];
                    let post_target = [r.f32()?, r.f32()?, r.f32()?];
                    let interp = match r.u8()? {
                        0 => AnimInterp::Linear,
                        1 => AnimInterp::CatmullRom,
                        i => return Err(format!("animation {name}: unknown interp {i}")),
                    };
                    keyframes.push(KeyframeData {
                        timestamp,
                        pre_target,
                        post_target,
                        interp,
                    });
                }
                channels.push(AnimChannelData { target, keyframes });
            }
            bones.push((bone, channels));
        }
        defs.push((
            name,
            AnimationDef {
                length_in_seconds,
                looping,
                bones,
            },
        ));
    }
    r.finish()?;
    Ok(Animations { defs })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_str(b: &mut Vec<u8>, s: &str) {
        b.extend((s.len() as u16).to_le_bytes());
        b.extend(s.as_bytes());
    }

    #[test]
    fn reads_animations_and_rejects_bad_input() {
        let mut b = b"RTHX".to_vec();
        b.extend(1u32.to_le_bytes());
        push_str(&mut b, "animations");
        b.extend(1u32.to_le_bytes()); // def count
        push_str(&mut b, "FrogAnimation.FROG_WALK");
        b.extend(1.25f32.to_le_bytes());
        b.push(1); // looping
        b.extend(1u32.to_le_bytes()); // bone count
        push_str(&mut b, "body");
        b.extend(1u32.to_le_bytes()); // channel count
        b.push(1); // Rotation
        b.extend(2u32.to_le_bytes()); // keyframe count
        for (ts, x, interp) in [(0.0f32, 0.0f32, 0u8), (0.5f32, 1.0f32, 1u8)] {
            b.extend(ts.to_le_bytes());
            for v in [x, 0.0, 0.0, x, 0.0, 0.0] {
                b.extend(v.to_le_bytes());
            }
            b.push(interp);
        }

        let anims = read_animations(&b).unwrap();
        assert_eq!(anims.len(), 1);
        let def = anims.get("FrogAnimation.FROG_WALK").unwrap();
        assert_eq!(def.length_in_seconds, 1.25);
        assert!(def.looping);
        let chs = def.bone("body").unwrap();
        assert_eq!(chs.len(), 1);
        assert_eq!(chs[0].target, AnimTarget::Rotation);
        assert_eq!(chs[0].keyframes.len(), 2);
        assert_eq!(chs[0].keyframes[0].interp, AnimInterp::Linear);
        assert_eq!(chs[0].keyframes[1].interp, AnimInterp::CatmullRom);

        // Truncated input rejected.
        assert!(read_animations(&b[..b.len() - 1]).is_err());
    }
}

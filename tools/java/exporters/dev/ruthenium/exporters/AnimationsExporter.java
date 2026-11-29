/*
 * Original Ruthenium code, GPL-3.0-or-later.
 */
package dev.ruthenium.exporters;

import java.io.IOException;
import java.lang.reflect.Field;
import java.lang.reflect.Modifier;
import java.nio.file.Path;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;

import net.minecraft.client.animation.AnimationChannel;
import net.minecraft.client.animation.AnimationDefinition;
import net.minecraft.client.animation.Keyframe;
import net.minecraft.client.animation.definitions.ArmadilloAnimation;
import net.minecraft.client.animation.definitions.BabyArmadilloAnimation;
import net.minecraft.client.animation.definitions.BabyAxolotlAnimation;
import net.minecraft.client.animation.definitions.BabyRabbitAnimation;
import net.minecraft.client.animation.definitions.BatAnimation;
import net.minecraft.client.animation.definitions.BreezeAnimation;
import net.minecraft.client.animation.definitions.CamelAnimation;
import net.minecraft.client.animation.definitions.CamelBabyAnimation;
import net.minecraft.client.animation.definitions.CopperGolemAnimation;
import net.minecraft.client.animation.definitions.CreakingAnimation;
import net.minecraft.client.animation.definitions.FoxBabyAnimation;
import net.minecraft.client.animation.definitions.FrogAnimation;
import net.minecraft.client.animation.definitions.NautilusAnimation;
import net.minecraft.client.animation.definitions.RabbitAnimation;
import net.minecraft.client.animation.definitions.SnifferAnimation;
import net.minecraft.client.animation.definitions.WardenAnimation;
import org.joml.Vector3fc;

/**
 * Every code-defined keyframe animation ({@code AnimationDefinition}) in
 * {@code net.minecraft.client.animation.definitions}.
 *
 * <p>Format {@code animations} v1, after the header: u32 definition count, then per
 * definition, ordered by {@code ClassName.FIELD_NAME}: string name, f32 length in
 * seconds, u8 looping (0 or 1), u32 bone count; per bone, ordered by name: string bone
 * name, u32 channel count; per channel: u8 target (0 position, 1 rotation, 2 scale),
 * u32 keyframe count; per keyframe: f32 timestamp, three f32 pre-target, three f32
 * post-target, u8 interpolation (0 linear, 1 catmullrom).
 */
final class AnimationsExporter {
    static final String FILE = "animations.bin";

    private static final Class<?>[] DEFINITION_CLASSES = new Class<?>[] {
        ArmadilloAnimation.class,
        BabyArmadilloAnimation.class,
        BabyAxolotlAnimation.class,
        BabyRabbitAnimation.class,
        BatAnimation.class,
        BreezeAnimation.class,
        CamelAnimation.class,
        CamelBabyAnimation.class,
        CopperGolemAnimation.class,
        CreakingAnimation.class,
        FoxBabyAnimation.class,
        FrogAnimation.class,
        NautilusAnimation.class,
        RabbitAnimation.class,
        SnifferAnimation.class,
        WardenAnimation.class,
    };

    private AnimationsExporter() {}

    static void export(Path file) throws IOException, ReflectiveOperationException {
        Map<String, AnimationDefinition> defs = new TreeMap<>();
        for (Class<?> cls : DEFINITION_CLASSES) {
            for (Field field : cls.getDeclaredFields()) {
                int mods = field.getModifiers();
                if (!Modifier.isStatic(mods) || field.getType() != AnimationDefinition.class) {
                    continue;
                }
                field.setAccessible(true);
                AnimationDefinition def = (AnimationDefinition) field.get(null);
                if (def != null) {
                    defs.put(cls.getSimpleName() + "." + field.getName(), def);
                }
            }
        }

        ExportWriter w = new ExportWriter("animations", 1);
        w.u32(defs.size());
        for (Map.Entry<String, AnimationDefinition> entry : defs.entrySet()) {
            w.string(entry.getKey());
            AnimationDefinition def = entry.getValue();
            w.f32(def.lengthInSeconds());
            w.u8(def.looping() ? 1 : 0);

            Map<String, List<AnimationChannel>> bones = new TreeMap<>(def.boneAnimations());
            w.u32(bones.size());
            for (Map.Entry<String, List<AnimationChannel>> bone : bones.entrySet()) {
                w.string(bone.getKey());
                List<AnimationChannel> channels = bone.getValue();
                w.u32(channels.size());
                for (AnimationChannel ch : channels) {
                    w.u8(targetId(ch.target()));
                    Keyframe[] frames = ch.keyframes();
                    w.u32(frames.length);
                    for (Keyframe kf : frames) {
                        w.f32(kf.timestamp());
                        vec3(w, kf.preTarget());
                        vec3(w, kf.postTarget());
                        w.u8(interpId(kf.interpolation()));
                    }
                }
            }
        }
        w.writeTo(file);
    }

    private static void vec3(ExportWriter w, Vector3fc v) {
        w.f32(v.x());
        w.f32(v.y());
        w.f32(v.z());
    }

    private static int targetId(AnimationChannel.Target target) {
        if (target == AnimationChannel.Targets.POSITION) {
            return 0;
        }
        if (target == AnimationChannel.Targets.ROTATION) {
            return 1;
        }
        if (target == AnimationChannel.Targets.SCALE) {
            return 2;
        }
        throw new IllegalStateException("unknown AnimationChannel.Target: " + target);
    }

    private static int interpId(AnimationChannel.Interpolation interp) {
        if (interp == AnimationChannel.Interpolations.LINEAR) {
            return 0;
        }
        if (interp == AnimationChannel.Interpolations.CATMULLROM) {
            return 1;
        }
        throw new IllegalStateException("unknown AnimationChannel.Interpolation: " + interp);
    }
}

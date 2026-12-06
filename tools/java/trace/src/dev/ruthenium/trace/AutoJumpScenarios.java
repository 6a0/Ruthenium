package dev.ruthenium.trace;

import java.util.ArrayList;
import java.util.List;
import java.util.function.Function;
import net.fabricmc.fabric.api.client.gametest.v1.context.ClientGameTestContext;
import net.fabricmc.fabric.api.client.gametest.v1.context.TestServerContext;
import net.minecraft.client.KeyMapping;
import net.minecraft.client.Options;

/**
 * Auto-Jump (\`LocalPlayer.updateAutoJump\`): the scenarios whose names start with
 * {@code auto_jump} run with the option on ({@link TraceGameTests} sets it before the header
 * records it).
 */
public final class AutoJumpScenarios {
    private AutoJumpScenarios() {
    }

    private static final Function<Options, KeyMapping> W = o -> o.keyUp;
    private static final Function<Options, KeyMapping> A = o -> o.keyLeft;
    private static final Function<Options, KeyMapping> S = o -> o.keyDown;
    private static final Function<Options, KeyMapping> D = o -> o.keyRight;
    private static final Function<Options, KeyMapping> JUMP = o -> o.keyJump;
    private static final Function<Options, KeyMapping> SNEAK = o -> o.keyShift;
    private static final Function<Options, KeyMapping> SPRINT = o -> o.keySprint;

    private static double[] start(double x, double y, double z, double yaw, double pitch) {
        return new double[] {x, y, z, yaw, pitch};
    }

    /** Holds the keys for {@code ticks} ticks, then releases them. */
    @SafeVarargs
    private static void hold(ClientGameTestContext ctx, int ticks, Function<Options, KeyMapping>... keys) {
        for (var key : keys) {
            ctx.getInput().holdKey(key);
        }
        ctx.waitTicks(ticks);
        for (var key : keys) {
            ctx.getInput().releaseKey(key);
        }
    }

    /** Teleports the player and waits for the teleport to land. */
    private static void tp(ClientGameTestContext ctx, TestServerContext server, double x, double y, double z,
            double yaw, double pitch) {
        server.runCommand(String.format(java.util.Locale.ROOT, "tp @p %.4f %.4f %.4f %.4f %.4f", x, y, z, yaw, pitch));
        ctx.waitTicks(4);
    }

    /** Back to the west end of the lane at {@code z}, facing east, then {@code keys} held for {@code ticks}. */
    @SafeVarargs
    private static void lane(ClientGameTestContext ctx, TestServerContext server, double z, int ticks,
            Function<Options, KeyMapping>... keys) {
        tp(ctx, server, 0.5, -60, z, -90, 0);
        ctx.waitTicks(4);
        hold(ctx, ticks, keys);
        ctx.waitTicks(10);
    }

    /** Waits until the client's player has passed x = {@code x} going east (at most {@code max} ticks). */
    private static void waitUntilEastOf(ClientGameTestContext ctx, double x, int max) {
        for (int i = 0; i < max && ctx.computeOnClient(mc -> mc.player.getX()) < x; i++) {
            ctx.waitTick();
        }
    }

    /** Waits until the client's player has risen past y = {@code y} (at most {@code max} ticks). */
    private static void waitUntilAbove(ClientGameTestContext ctx, double y, int max) {
        for (int i = 0; i < max && ctx.computeOnClient(mc -> mc.player.getY()) <= y; i++) {
            ctx.waitTick();
        }
    }


    private static List<String> list(String... commands) {
        return new ArrayList<>(List.of(commands));
    }

    public static final List<Scenario> ALL = List.of(
            new Scenario("auto_jump_steps",
                    "Auto-Jump on, walking east into what stands at x = 3 in lanes 2 apart: a full block (jumps), a bottom slab (steps up), a top slab (jumps), a lone fence post (no jump: too thin for the look-ahead lines at the sides of the box), stairs facing east (jumps), 5 snow layers (half a block: steps up), 6 layers (jumps), a 2-high wall (stops), a block under a roof over the way just above the head (no jump), a block with another 2 above it (jumps twice, the top block keeps the player off), a carpet (walks over) and a block at x = 5 (jumps).",
                    list("setblock 3 -60 -10 minecraft:stone",
                            "setblock 3 -60 -8 minecraft:smooth_stone_slab",
                            "setblock 3 -60 -6 minecraft:smooth_stone_slab[type=top]",
                            "setblock 3 -60 -4 minecraft:oak_fence",
                            "setblock 3 -60 -2 minecraft:oak_stairs[facing=east]",
                            "setblock 3 -60 0 minecraft:snow[layers=5]",
                            "setblock 3 -60 2 minecraft:snow[layers=6]",
                            "fill 3 -60 4 3 -59 4 minecraft:stone",
                            "setblock 3 -60 6 minecraft:stone", "fill 0 -58 6 2 -58 6 minecraft:stone",
                            "setblock 3 -60 8 minecraft:stone", "setblock 3 -58 8 minecraft:stone",
                            "setblock 2 -60 10 minecraft:white_carpet", "setblock 5 -60 10 minecraft:stone"),
                    start(0.5, -60, -9.5, -90, 0), (ctx, server) -> {
                        ctx.waitTicks(3);
                        for (int z = -10; z <= 10; z += 2) {
                            lane(ctx, server, z + 0.5, 30, W);
                        }
                    }),
            new Scenario("auto_jump_moves",
                    "Auto-Jump on, a 1-high wall along x = 3 (2 high at z = 8): walking diagonally into it (forward and right), facing 45 degrees off it, strafing into it facing along it (jumps: sideways is not away from the look), backing into it (no jump), sprinting, sneaking (no jump), pressed against the 2-high part until its top block goes (jumps from standing), and walking into it with jump held.",
                    list("fill 3 -60 -10 3 -60 10 minecraft:stone", "setblock 3 -59 8 minecraft:stone"),
                    start(0.5, -60, -9.5, -90, 0), (ctx, server) -> {
                        ctx.waitTicks(3);
                        lane(ctx, server, -9.5, 20, W, D);
                        tp(ctx, server, 0.5, -60, -6.5, -45, 0);
                        hold(ctx, 20, W);
                        ctx.waitTicks(10);
                        tp(ctx, server, 1.5, -60, -3.5, 0, 0);
                        hold(ctx, 20, A);
                        ctx.waitTicks(10);
                        tp(ctx, server, 1.5, -60, -0.5, 90, 0);
                        hold(ctx, 20, S);
                        ctx.waitTicks(10);
                        lane(ctx, server, 2.5, 20, W, SPRINT);
                        lane(ctx, server, 5.5, 30, W, SNEAK);
                        tp(ctx, server, 1.5, -60, 8.5, -90, 0);
                        ctx.getInput().holdKey(W);
                        ctx.waitTicks(20);
                        server.runCommand("setblock 3 -59 8 minecraft:air");
                        ctx.waitTicks(12);
                        ctx.getInput().releaseKey(W);
                        ctx.waitTicks(10);
                        lane(ctx, server, 10.5, 25, W, JUMP);
                    }),
            new Scenario("auto_jump_water",
                    "Auto-Jump on: from dry ground into a 1-deep pool and across it into its 1-high east edge (auto-jumps again and again, but a jump in water only swims up: it stays in); then into a 2-deep pool and across it into its 2-high edge (no jump).",
                    list("fill 0 -61 -6 6 -61 -2 minecraft:water", "fill 0 -62 2 6 -61 6 minecraft:water"),
                    start(-1.5, -60, -3.5, -90, 0), (ctx, server) -> {
                        ctx.waitTicks(3);
                        ctx.getInput().holdKey(W);
                        waitUntilEastOf(ctx, 8.0, 150);
                        ctx.getInput().releaseKey(W);
                        ctx.waitTicks(15);
                        tp(ctx, server, -1.5, -60, 4.5, -90, 0);
                        ctx.getInput().holdKey(W);
                        waitUntilEastOf(ctx, 6.6, 150);
                        ctx.waitTicks(20);
                        ctx.getInput().releaseKey(W);
                        ctx.waitTicks(20);
                    }),
            new Scenario("auto_jump_effects",
                    "Auto-Jump on, walking east into what stands at x = 3: with Jump Boost I a line of two fences (jumps) and a 2-high wall (stops); with Jump Boost II a 2-high wall (jumps), a 3-high wall (stops) and a block under a roof 2 above the head (no jump); on honey (no jump) and soul sand (jumps); with Slowness III (jumps) and V (no jump); with Speed II (jumps); at scale 0.5 (jumps).",
                    list("setblock 3 -60 -11 minecraft:oak_fence[south=true]",
                            "setblock 3 -60 -10 minecraft:oak_fence[north=true]", "fill 3 -60 -8 3 -59 -8 minecraft:stone",
                            "fill 3 -60 -6 3 -59 -6 minecraft:stone", "fill 3 -60 -4 3 -58 -4 minecraft:stone",
                            "setblock 3 -60 -2 minecraft:stone", "fill 0 -57 -2 2 -57 -2 minecraft:stone",
                            "fill 0 -61 0 2 -61 0 minecraft:honey_block", "setblock 3 -60 0 minecraft:stone",
                            "fill 0 -61 2 2 -61 2 minecraft:soul_sand", "setblock 3 -60 2 minecraft:stone",
                            "setblock 3 -60 4 minecraft:stone", "setblock 3 -60 6 minecraft:stone",
                            "setblock 3 -60 8 minecraft:stone", "setblock 3 -60 10 minecraft:stone"),
                    start(0.5, -60, -9.5, -90, 0), (ctx, server) -> {
                        server.runCommand("effect give @a minecraft:jump_boost 120 0 true");
                        ctx.waitTicks(3);
                        lane(ctx, server, -9.5, 30, W);
                        lane(ctx, server, -7.5, 30, W);
                        server.runCommand("effect give @a minecraft:jump_boost 120 1 true");
                        ctx.waitTicks(3);
                        lane(ctx, server, -5.5, 30, W);
                        lane(ctx, server, -3.5, 30, W);
                        lane(ctx, server, -1.5, 30, W);
                        server.runCommand("effect clear @a minecraft:jump_boost");
                        ctx.waitTicks(3);
                        lane(ctx, server, 0.5, 60, W);
                        lane(ctx, server, 2.5, 60, W);
                        server.runCommand("effect give @a minecraft:slowness 120 2 true");
                        ctx.waitTicks(3);
                        lane(ctx, server, 4.5, 60, W);
                        server.runCommand("effect give @a minecraft:slowness 120 4 true");
                        ctx.waitTicks(3);
                        lane(ctx, server, 6.5, 70, W);
                        server.runCommand("effect clear @a minecraft:slowness");
                        server.runCommand("effect give @a minecraft:speed 120 1 true");
                        ctx.waitTicks(3);
                        lane(ctx, server, 8.5, 20, W);
                        server.runCommand("effect clear @a minecraft:speed");
                        server.runCommand("attribute @p minecraft:scale base set 0.5");
                        ctx.waitTicks(3);
                        lane(ctx, server, 10.5, 40, W);
                        server.runCommand("attribute @p minecraft:scale base set 1");
                        ctx.waitTicks(10);
                    }),
            new Scenario("auto_jump_creative",
                    "Auto-Jump on, in creative mode: walking into a block, jump pressed a few ticks after the auto-jump (the auto-jump's press doesn't count towards the double tap: no flight), walking on into another block (jumps); then a double tap of jump takes off, and sneak lands.",
                    list("setblock 3 -60 0 minecraft:stone", "setblock 9 -60 0 minecraft:stone"),
                    start(0.5, -60, 0.5, -90, 0), (ctx, server) -> {
                        server.runCommand("gamemode creative @a");
                        ctx.waitTicks(5);
                        ctx.getInput().holdKey(W);
                        waitUntilAbove(ctx, -59.95, 40);
                        ctx.waitTicks(2);
                        hold(ctx, 1, JUMP);
                        ctx.waitTicks(40);
                        ctx.getInput().releaseKey(W);
                        ctx.waitTicks(10);
                        hold(ctx, 1, JUMP);
                        ctx.waitTicks(2);
                        hold(ctx, 8, JUMP);
                        ctx.waitTicks(10);
                        hold(ctx, 30, SNEAK);
                        ctx.waitTicks(10);
                        server.runCommand("gamemode survival @a");
                        ctx.waitTicks(5);
                    }),
            new Scenario("auto_jump_ahead",
                    "Auto-Jump on, walking east along a block boundary (z = -6, then z = 5) so that each look-ahead line meets its own block at x = 3: a 1-high block on the north side and a 2-high wall on the south side (the block comes first in BlockCollisions' order and decides: it jumps, and the wall stops it), then the wall on the north side and the block on the south side (the wall decides: no jump); then a block at x = 3 with a 2-high wall right behind it at x = 4 (jumps onto the block, then onto the wall).",
                    list("setblock 3 -60 -7 minecraft:stone", "fill 3 -60 -6 3 -59 -6 minecraft:stone",
                            "fill 3 -60 4 3 -59 4 minecraft:stone", "setblock 3 -60 5 minecraft:stone",
                            "setblock 3 -60 9 minecraft:stone", "fill 4 -60 9 4 -59 9 minecraft:stone"),
                    start(0.5, -60, -6.0, -90, 0), (ctx, server) -> {
                        ctx.waitTicks(3);
                        lane(ctx, server, -6.0, 30, W);
                        lane(ctx, server, 5.0, 30, W);
                        lane(ctx, server, 9.5, 30, W);
                    }),
            new Scenario("auto_jump_vehicle",
                    "Auto-Jump on: walking into a boat on the ground (a collision box 0.5625 high: jumps onto it); then riding a boat on land into a block (a passenger never auto-jumps), and getting off.",
                    list("setblock 6 -60 4 minecraft:stone"),
                    start(0.5, -60, 0.5, -90, 0), (ctx, server) -> {
                        server.runCommand("summon minecraft:oak_boat 3.5 -60 0.5 {Rotation:[-90f,0f]}");
                        ctx.waitTicks(10);
                        hold(ctx, 25, W);
                        ctx.waitTicks(10);
                        server.runCommand("kill @e[type=minecraft:oak_boat]");
                        ctx.waitTicks(30);
                        tp(ctx, server, 0.5, -60, 4.5, -90, 0);
                        server.runCommand("summon minecraft:oak_boat 2.5 -60 4.5 {Rotation:[-90f,0f]}");
                        ctx.waitTicks(10);
                        server.runCommand("ride @p mount @e[type=minecraft:oak_boat,limit=1,sort=nearest]");
                        ctx.waitTicks(5);
                        hold(ctx, 60, W);
                        ctx.waitTicks(5);
                        hold(ctx, 3, SNEAK);
                        ctx.waitTicks(10);
                        server.runCommand("kill @e[type=minecraft:oak_boat]");
                        ctx.waitTicks(30);
                    }));
}
